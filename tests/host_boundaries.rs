//! Cargo checks package dependencies. This test also checks the explicit
//! references between top-level modules of the desktop binary, across OSes.
//! It does not infer callback flow or expand macros.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use syn::{
    Attribute, ItemMod, ItemUse, Meta, Token, UseTree,
    punctuated::Punctuated,
    visit::{self, Visit},
};

type Graph = BTreeMap<String, BTreeSet<String>>;

fn test_only(attrs: &[Attribute]) -> bool {
    fn excluded(meta: &Meta) -> bool {
        if let Meta::List(list) = meta
            && list.path.is_ident("all")
        {
            return list
                .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
                .is_ok_and(|terms| terms.iter().any(excluded));
        }
        meta.path().is_ident("test")
    }
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || a.path().is_ident("cfg") && a.parse_args::<Meta>().is_ok_and(|m| excluded(&m))
    })
}

fn read(path: &Path) -> syn::File {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    syn::parse_file(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

struct Imports<'a> {
    directory: PathBuf,
    depth: usize,
    references: &'a mut BTreeSet<String>,
}
impl Imports<'_> {
    // For a use group, walk the prefix once for each branch. At crate
    // scope only its first segment determines the top-level dependency.
    fn collect(&mut self, tree: &UseTree, depth: usize) {
        let ident = match tree {
            UseTree::Group(g) => {
                for t in &g.items {
                    self.collect(t, depth)
                }
                return;
            }
            UseTree::Path(p) if p.ident == "crate" => return self.collect(&p.tree, 0),
            UseTree::Path(p) if p.ident == "super" && depth > 0 => {
                return self.collect(&p.tree, depth - 1);
            }
            UseTree::Path(p) => &p.ident,
            UseTree::Name(n) => &n.ident,
            UseTree::Rename(r) => &r.ident,
            UseTree::Glob(_) => {
                assert_ne!(depth, 0, "crate-wide glob hides host dependencies");
                return;
            }
        };
        if depth == 0 || depth == self.depth && (ident == "tao" || ident == "wry") {
            self.references.insert(ident.to_string());
        }
    }
}
impl<'ast> Visit<'ast> for Imports<'_> {
    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        if test_only(&item.attrs) {
            return;
        }
        let dir = self.directory.join(item.ident.to_string());
        let mut child = Imports {
            directory: dir.clone(),
            depth: self.depth + 1,
            references: self.references,
        };
        if item.content.is_some() {
            return visit::visit_item_mod(&mut child, item);
        }
        let name = dir.with_extension("rs");
        let path = item
            .attrs
            .iter()
            .find(|a| a.path().is_ident("path"))
            .map(|a| {
                let Meta::NameValue(pair) = &a.meta else {
                    panic!("invalid path")
                };
                let syn::Expr::Lit(v) = &pair.value else {
                    panic!("nonliteral path")
                };
                let syn::Lit::Str(file) = &v.lit else {
                    panic!("invalid path")
                };
                self.directory.parent().unwrap().join(file.value())
            })
            .unwrap_or_else(|| {
                if name.exists() {
                    name
                } else {
                    dir.join("mod.rs")
                }
            });
        child.visit_file(&read(&path));
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        if !test_only(&item.attrs) {
            self.collect(&item.tree, self.depth)
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !test_only(&item.attrs) {
            visit::visit_item_fn(self, item)
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if !test_only(&item.attrs) {
            visit::visit_impl_item_fn(self, item)
        }
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let mut segments = path.segments.iter().map(|s| &s.ident).peekable();
        let target = match segments.peek() {
            Some(i) if **i == "crate" => segments.nth(1),
            Some(i) if **i == "tao" || **i == "wry" => segments.next(),
            _ => {
                let count = segments.by_ref().take_while(|i| **i == "super").count();
                (count == self.depth)
                    .then(|| path.segments.get(count))
                    .flatten()
                    .map(|s| &s.ident)
            }
        };
        if let Some(id) = target {
            self.references.insert(id.to_string());
        }
        visit::visit_path(self, path);
    }
}

fn host_graph() -> Graph {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut graph = Graph::new();
    for item in read(&src.join("main.rs")).items {
        if let syn::Item::Mod(module) = item
            && !test_only(&module.attrs)
        {
            let id = module.ident.to_string();
            let mut references = BTreeSet::new();
            Imports {
                directory: src.clone(),
                depth: 0,
                references: &mut references,
            }
            .visit_item_mod(&module);
            references.remove(&id);
            graph.insert(id, references);
        }
    }
    let modules: BTreeSet<_> = graph.keys().cloned().collect();
    for deps in graph.values_mut() {
        deps.retain(|id| modules.contains(id) || matches!(id.as_str(), "tao" | "wry"));
    }
    graph
}

fn violation(graph: &Graph) -> Option<String> {
    let headless = [
        "services",
        "mcp",
        "extensions",
        "plugins",
        "permissions",
        "tool_grants",
        "journal",
        "updates",
        "frontend",
    ];
    for start in graph.keys() {
        let mut seen = BTreeSet::new();
        let mut queue = std::collections::VecDeque::from([vec![start.as_str()]]);
        while let Some(route) = queue.pop_front() {
            let current = *route.last().unwrap();
            if !seen.insert(current) {
                continue;
            }
            for next in graph.get(current).into_iter().flatten() {
                let mut path = route.clone();
                path.push(next);
                if next == start
                    || (headless.contains(&start.as_str())
                        && matches!(
                            next.as_str(),
                            "host" | "window" | "overlay" | "tray" | "review" | "tao" | "wry"
                        ))
                    || (start == "plugins"
                        && matches!(next.as_str(), "updates" | "permissions" | "services"))
                    || (start == "permissions" && next == "plugins")
                {
                    return Some(path.join(" -> "));
                }
                queue.push_back(path);
            }
        }
    }
    None
}

#[test]
fn host_layers_are_acyclic_and_execution_is_independent_of_desktop() {
    let graph = host_graph();
    for root in [
        "host",
        "services",
        "extensions",
        "plugins",
        "permissions",
        "updates",
        "window",
    ] {
        assert!(graph.contains_key(root), "missing layer {root}");
    }
    if let Some(path) = violation(&graph) {
        panic!("invalid dependency: {path}")
    }
    for (name, deps) in &graph {
        println!(
            "{name} -> {}",
            deps.iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

#[test]
fn boundary_check_follows_indirect_and_grouped_references() {
    let file=syn::parse_file("use crate::{tool_grants, bridge::Type as T}; use super::super::mcp; #[cfg(test)] mod tests { use crate::host; }").unwrap();
    let mut references = BTreeSet::new();
    Imports {
        directory: PathBuf::new(),
        depth: 2,
        references: &mut references,
    }
    .visit_file(&file);
    assert_eq!(
        references,
        BTreeSet::from(["bridge".into(), "mcp".into(), "tool_grants".into()])
    );
    let mut graph = Graph::from([("services".into(), references)]);
    graph.insert("bridge".into(), BTreeSet::from(["wry".into()]));
    assert_eq!(violation(&graph).unwrap(), "services -> bridge -> wry");
    graph.insert("bridge".into(), BTreeSet::from(["services".into()]));
    assert_eq!(violation(&graph).unwrap(), "bridge -> services -> bridge");
}
