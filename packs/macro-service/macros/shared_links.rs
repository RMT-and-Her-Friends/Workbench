//! Stored shared and input references. Keep field selection and result shadowing in sync
//! with packs/macro/{step-links,variable-links}.js, including disabled drafts.
use crate::macro_engine::valid_variable;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Link {
    pub name: String,
    pub write: bool,
    pub disabled: bool,
    pub step: String,
    pub ambiguous: bool,
}

pub(super) fn links(item: &Value) -> Vec<Link> {
    scan(item, Source::Shared)
        .sites
        .into_iter()
        .flatten()
        .collect()
}

/// Keep every physical field, including several reads of one name on one step.
pub(super) fn shared_paths(item: &Value) -> Vec<(String, String)> {
    scan(item, Source::SharedPaths).shared
}

/// JSON pointer to each caller-owned 参数 path, plus possible result shadowing.
/// Whole-object reads must survive even though they have no field name.
pub(super) fn input_paths(item: &Value) -> Vec<(String, bool)> {
    scan(item, Source::Inputs).inputs
}

pub(super) fn remap(item: &mut Value, names: &HashMap<String, String>) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    let index = scan(item, Source::Rename(names));
    let mut destinations = HashMap::new();
    for link in index.sites.iter().flatten() {
        let next = names.get(&link.name).unwrap_or(&link.name);
        if next != &link.name {
            if link.ambiguous {
                return Err(format!(
                    "「共享.{}」也可能指向同名动作结果，请先调整结果名称。",
                    link.name
                ));
            }
            if !valid(next) {
                return Err("请填写变量名，不能包含点号、控制字符或首尾空格。".into());
            }
        }
        if destinations
            .insert(next, &link.name)
            .is_some_and(|old| old != &link.name)
        {
            return Err(format!("多个共享变量将改为「共享.{next}」，名称冲突。"));
        }
    }
    // Only string leaves change. All pointers and replacements were computed
    // against the original item, so swaps never cascade or partially apply.
    for (pointer, replacement) in index.edits {
        *item
            .pointer_mut(&pointer)
            .expect("indexed shared reference") = Value::String(replacement);
    }
    Ok(())
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && valid_variable(name)
        && !name.starts_with('\u{feff}')
        && !name.ends_with('\u{feff}')
}

// JSON pointers are needed only during a migration, not for ordinary indexing.
struct Slot<'a> {
    value: &'a Value,
    pointer: Option<String>,
}

impl<'a> Slot<'a> {
    fn field(&self, key: &str) -> Self {
        Self {
            value: &self.value[key],
            pointer: self
                .pointer
                .as_ref()
                .map(|p| format!("{p}/{}", key.replace('~', "~0").replace('/', "~1"))),
        }
    }

    fn rows(&self) -> impl Iterator<Item = Self> {
        self.value
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, value)| Self {
                value,
                pointer: self.pointer.as_ref().map(|p| format!("{p}/{i}")),
            })
    }

    fn fields(&self) -> impl Iterator<Item = (&'a str, Self)> {
        self.value
            .as_object()
            .into_iter()
            .flat_map(|m| m.keys())
            .map(|key| (key.as_str(), self.field(key)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shadow {
    None,
    Possible,
    Definite,
}

#[derive(Clone, Copy)]
struct Site<'a> {
    order: usize,
    step: &'a str,
    disabled: bool,
}

#[derive(Default)]
enum Source<'a> {
    #[default]
    Shared,
    SharedPaths,
    Rename(&'a HashMap<String, String>),
    Inputs,
}

impl Source<'_> {
    fn label(&self) -> &'static str {
        match self {
            Self::Inputs => "参数",
            _ => "共享",
        }
    }

    fn replacement(&self, name: &str) -> Option<&String> {
        match self {
            Self::Rename(names) => names.get(name).filter(|n| *n != name),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Index<'a> {
    sites: Vec<Vec<Link>>,
    hits: HashMap<(usize, &'a str, bool), usize>,
    source: Source<'a>,
    shared: Vec<(String, String)>,
    inputs: Vec<(String, bool)>,
    edits: Vec<(String, String)>,
}

fn scan<'a>(item: &'a Value, source: Source<'a>) -> Index<'a> {
    let mut index = Index {
        source,
        ..Default::default()
    };
    if item["kind"] == "macro" {
        let root = Slot {
            value: item,
            pointer: (!matches!(index.source, Source::Shared)).then(String::new),
        };
        let mut shadow = Shadow::None;
        index.run(root.field("steps"), &mut shadow, false);
        let output = index.site("", false);
        index.read(output, root.field("action").field("output"), shadow);
    }
    index
}

impl<'a> Index<'a> {
    fn site(&mut self, step: &'a str, disabled: bool) -> Site<'a> {
        let order = self.sites.len();
        if matches!(self.source, Source::Shared | Source::Rename(_)) {
            self.sites.push(Vec::new());
        }
        Site {
            order,
            step,
            disabled,
        }
    }

    fn record(&mut self, site: Site<'a>, name: &'a str, write: bool, ambiguous: bool) {
        let links = &mut self.sites[site.order];
        let i = self
            .hits
            .entry((site.order, name, write))
            .or_insert_with(|| {
                links.push(Link {
                    name: name.into(),
                    write,
                    disabled: site.disabled,
                    step: site.step.into(),
                    ambiguous,
                });
                links.len() - 1
            });
        links[*i].ambiguous |= ambiguous;
    }

    fn read(&mut self, site: Site<'a>, slot: Slot<'a>, shadow: Shadow) {
        if shadow == Shadow::Definite {
            return;
        }
        let Some(raw) = slot.value.as_str() else {
            return;
        };
        if matches!(self.source, Source::Inputs) {
            if (raw == "参数" || raw.starts_with("参数."))
                && let Some(pointer) = slot.pointer
            {
                self.inputs.push((pointer, shadow == Shadow::Possible));
            }
            return;
        }
        let Some(path) = raw.strip_prefix("共享.") else {
            return;
        };
        let name = path.split('.').next().unwrap();
        if !valid(name) {
            return;
        }
        if matches!(self.source, Source::SharedPaths) {
            self.shared.push((slot.pointer.unwrap(), name.into()));
            return;
        }
        self.record(site, name, false, shadow == Shadow::Possible);
        if let Some(pointer) = slot.pointer
            && let Some(next) = self.source.replacement(name)
        {
            self.edits
                .push((pointer, format!("共享.{next}{}", &path[name.len()..])));
        }
    }

    // Explicit variable targets use scope and name even under an output called 共享.
    fn target(&mut self, site: Site<'a>, node: &Slot<'a>) {
        let Some(name) = node.value["name"].as_str().filter(|s| valid(s)) else {
            return;
        };
        if matches!(self.source, Source::SharedPaths) {
            self.shared
                .push((node.field("name").pointer.unwrap(), name.into()));
            return;
        }
        let op = node.value["op"].as_str();
        if !matches!(op, Some("set" | "delete")) {
            self.record(site, name, false, false);
        }
        if !matches!(op, Some("read" | "wait")) {
            self.record(site, name, true, false);
        }
        if let Some(next) = self.source.replacement(name)
            && let Some(pointer) = node.field("name").pointer
        {
            self.edits.push((pointer, next.clone()));
        }
    }

    fn bindings(&mut self, site: Site<'a>, slot: Slot<'a>, shadow: Shadow) {
        match slot.value {
            Value::Object(m) if m.len() == 1 && m.contains_key("$var") => {
                self.read(site, slot.field("$var"), shadow)
            }
            Value::Object(_) => {
                for (_, field) in slot.fields() {
                    self.bindings(site, field, shadow);
                }
            }
            Value::Array(_) => {
                for row in slot.rows() {
                    self.bindings(site, row, shadow);
                }
            }
            _ => {}
        }
    }

    fn arguments(&mut self, site: Site<'a>, node: &Slot<'a>, shadow: Shadow) {
        for (_, arg) in node.field("args").fields() {
            self.bindings(site, arg, shadow);
        }
    }

    fn inspect(&mut self, site: Site<'a>, node: &Slot<'a>, shadow: Shadow) {
        let value = node.value;
        match value["kind"].as_str() {
            Some("if" | "while") => {
                let mut predicate = |term: &Slot<'a>| {
                    self.read(site, term.field("left"), shadow);
                    if !matches!(term.value["op"].as_str(), Some("exists" | "missing")) {
                        self.bindings(site, term.field("right"), shadow);
                    }
                };
                predicate(node);
                for term in node.field("extra").rows() {
                    predicate(&term);
                }
            }
            Some("task") => self.bindings(site, node.field("taskId"), shadow),
            Some("return") => self.bindings(site, node.field("value"), shadow),
            Some("variable") => {
                if !matches!(value["op"].as_str(), Some("read" | "delete")) {
                    self.bindings(site, node.field("value"), shadow);
                }
                if value["op"] == "compareSet" {
                    self.bindings(site, node.field("expected"), shadow);
                }
                if value["scope"] == "shared" && !matches!(self.source, Source::Inputs) {
                    self.target(site, node);
                }
            }
            Some("tool" | "flow" | "call" | "inline") => {
                self.arguments(site, node, shadow);
                if value["probe"]["kind"] == "tool" {
                    self.arguments(site, &node.field("probe"), shadow);
                }
                if matches!(value["kind"].as_str(), Some("call" | "inline")) {
                    for row in node.field("drafts").field("call").rows() {
                        self.bindings(site, row.field("value"), shadow);
                    }
                }
            }
            _ => {}
        }
    }

    fn run(&mut self, steps: Slot<'a>, parent: &mut Shadow, disabled: bool) -> bool {
        let mut falls = true;
        for node in steps.rows() {
            let value = node.value;
            let off = value["disabled"] == true;
            let site = self.site(value["id"].as_str().unwrap_or_default(), disabled || off);
            let mut shadow = *parent;
            self.inspect(site, &node, shadow);
            let kind = value["kind"].as_str().unwrap_or_default();
            let reaches = match kind {
                "break" | "continue" | "return" => false,
                "group" => self.run(node.field("body"), &mut shadow, site.disabled),
                "inline" if !matches!(self.source, Source::Inputs) => {
                    let mut inner = Shadow::None;
                    self.run(node.field("body"), &mut inner, site.disabled);
                    self.read(site, node.field("action").field("output"), inner);
                    true
                }
                "if" => {
                    let (mut yes, mut no) = (shadow, shadow);
                    let a = self.run(node.field("then"), &mut yes, site.disabled);
                    let b = self.run(node.field("else"), &mut no, site.disabled);
                    // If both paths stop, merge their outputs for dormant steps only.
                    shadow = match (a, b) {
                        (true, false) => yes,
                        (false, true) => no,
                        _ if yes == no => yes,
                        _ => Shadow::Possible,
                    };
                    a || b
                }
                "try" => {
                    let [body, catch, finally] = ["body", "catch", "finally"].map(|key| {
                        let mut child = shadow;
                        self.run(node.field(key), &mut child, site.disabled)
                    });
                    finally && (body || catch && has_executable(&value["catch"]))
                }
                "while" => {
                    let mut child = shadow;
                    self.run(node.field("body"), &mut child, site.disabled);
                    true
                }
                "flow" => {
                    for (key, branch) in node.field("branches").fields() {
                        let mut child = if value["itemAs"] == self.source.label() {
                            Shadow::Definite
                        } else {
                            shadow
                        };
                        self.run(branch, &mut child, site.disabled);
                        self.read(site, node.field("feedback").field(key), child);
                    }
                    true
                }
                _ => true,
            };
            if !off {
                falls &= reaches;
                *parent = if value["saveAs"] == self.source.label()
                    && matches!(
                        kind,
                        "tool" | "flow" | "call" | "inline" | "task" | "variable"
                    ) {
                    Shadow::Definite
                } else {
                    shadow
                };
            }
        }
        falls
    }
}

fn has_executable(steps: &Value) -> bool {
    steps.as_array().into_iter().flatten().any(|node| {
        node["disabled"] != true
            && node["kind"] != "comment"
            && (node["kind"] != "group" || has_executable(&node["body"]))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rename(item: &mut Value, to: &str) -> Result<(), String> {
        remap(item, &HashMap::from([("甲".into(), to.into())]))
    }

    #[test]
    fn shared_paths_keep_every_indexed_field_even_on_the_same_step() {
        let item = json!({"kind":"macro","steps":[
            {"kind":"variable","scope":"shared","op":"compareSet","name":"甲",
             "value":{"$var":"共享.甲.价格"},"expected":{"$var":"共享.甲"}},
            {"kind":"tool","args":{"a/~":[{"$var":"共享.甲"},{"$var":"共享.乙"}]},"saveAs":"共享"},
            {"kind":"variable","scope":"shared","op":"add","name":"乙","value":{"$var":"共享.甲"}}
        ],"action":{"output":"共享.甲"}});
        let fields = shared_paths(&item);
        assert_eq!(
            fields
                .iter()
                .map(|(p, n)| (p.as_str(), n.as_str()))
                .collect::<Vec<_>>(),
            [
                ("/steps/0/value/$var", "甲"),
                ("/steps/0/expected/$var", "甲"),
                ("/steps/0/name", "甲"),
                ("/steps/1/args/a~1~0/0/$var", "甲"),
                ("/steps/1/args/a~1~0/1/$var", "乙"),
                ("/steps/2/name", "乙")
            ]
        );
    }

    #[test]
    fn caller_input_pointers_skip_inline_frames_and_preserve_partial_shadows() {
        let item = json!({"kind":"macro","steps":[
            {"kind":"variable","scope":"shared","name":"总额","op":"set","value":{"$var":"参数.金额"}},
            {"kind":"inline","args":{"a/~":{"$var":"参数"}},"disabled":true,
             "drafts":{"call":[{"value":{"$var":"参数.来源.值"}}]},
             "body":[{"kind":"return","value":{"$var":"参数.内部"}}],"action":{"output":"参数.内部"}},
            {"kind":"flow","branches":{"yes":[{"kind":"tool","saveAs":"参数"}],"no":[]},
             "feedback":{"yes":"参数.结果","no":"参数.反馈"}},
            {"kind":"if","then":[{"kind":"tool","saveAs":"参数"}],"else":[]},
            {"kind":"return","value":{"$var":"参数.子项"}}
        ],"action":{"output":"参数"}});
        let paths = input_paths(&item);
        assert_eq!(
            paths
                .iter()
                .map(|(p, a)| (item.pointer(p).unwrap().as_str().unwrap(), *a))
                .collect::<Vec<_>>(),
            [
                ("参数.金额", false),
                ("参数", false),
                ("参数.来源.值", false),
                ("参数.反馈", false),
                ("参数.子项", true),
                ("参数", true)
            ]
        );
    }

    #[test]
    fn swap_reads_and_writes_once_without_touching_literals() {
        let mut item = json!({"kind":"macro","steps":[
            {"id":"cas","kind":"variable","name":"甲","scope":"shared","op":"compareSet",
             "value":{"$var":"共享.甲"},"expected":{"$var":"共享.乙.0"},"note":"共享.甲"},
            {"id":"args","kind":"call","args":{"a/~":[{"$var":"共享.甲.0.金额"},
              {"$var":"共享.乙","flag":true},"共享.甲",{"$var":"共享.甲二"}]},
             "drafts":{"call":[{"value":{"$var":"共享.乙"}}]}},
            {"id":"task","kind":"task","taskId":{"$var":"共享.乙"}},
            {"id":"target","kind":"target","locators":[{"args":{"x":{"$var":"共享.甲"}}}]}
        ],"action":{"output":"共享.甲.字段"},"triggers":[{"args":{"x":{"$var":"共享.乙"}}}]});
        let original = item.clone();
        let refs = links(&item);
        assert_eq!(
            refs.iter()
                .map(|r| (r.step.as_str(), r.name.as_str(), r.write))
                .collect::<Vec<_>>(),
            [
                ("cas", "甲", false),
                ("cas", "乙", false),
                ("cas", "甲", true),
                ("args", "甲", false),
                ("args", "甲二", false),
                ("args", "乙", false),
                ("task", "乙", false),
                ("", "甲", false)
            ]
        );
        let swap = HashMap::from([("甲".into(), "乙".into()), ("乙".into(), "甲".into())]);
        remap(&mut item, &swap).unwrap();
        let mut expected = original.clone();
        expected["steps"][0]["name"] = json!("乙");
        expected["steps"][0]["value"]["$var"] = json!("共享.乙");
        expected["steps"][0]["expected"]["$var"] = json!("共享.甲.0");
        expected["steps"][1]["args"]["a/~"][0]["$var"] = json!("共享.乙.0.金额");
        expected["steps"][1]["drafts"]["call"][0]["value"]["$var"] = json!("共享.甲");
        expected["steps"][2]["taskId"]["$var"] = json!("共享.甲");
        expected["action"]["output"] = json!("共享.乙.字段");
        assert_eq!(item, expected);
        remap(&mut item, &swap).unwrap();
        assert_eq!(item, original);
        for invalid in ["乙", "含.点", "", " 前", "后 ", "换\n行", "\u{feff}不可见"] {
            assert!(rename(&mut item, invalid).is_err());
            assert_eq!(item, original);
        }
    }

    #[test]
    fn disabled_nested_steps_and_inline_outputs_keep_their_own_scope() {
        let mut item = json!({"kind":"macro","steps":[
            {"kind":"group","disabled":true,"body":[
                {"kind":"tool","saveAs":"共享","args":{}},
                {"kind":"inline","id":"inline","args":{"n":{"$var":"共享.甲"}},
                 "action":{"output":"共享.甲.结果"},"body":[
                    {"kind":"variable","id":"wait","scope":"shared","op":"wait","name":"甲","value":{"$var":"共享.甲"}},
                    {"kind":"variable","id":"delete","scope":"shared","op":"delete","name":"甲","value":{"$var":"共享.甲"}}
                ]}
            ]},
            {"kind":"while","id":"loop","left":"共享.甲","op":"exists","right":{"$var":"共享.甲"},
             "extra":[{"left":"共享.甲.值","op":"eq","right":{"$var":"共享.甲"}}],"body":[
                {"kind":"variable","id":"add","scope":"shared","op":"add","name":"甲","value":1}
            ]}
        ]});
        let refs = links(&item);
        assert_eq!(
            refs.iter()
                .map(|r| (r.step.as_str(), r.write, r.disabled))
                .collect::<Vec<_>>(),
            [
                ("inline", false, true),
                ("wait", false, true),
                ("delete", true, true),
                ("loop", false, false),
                ("add", false, false),
                ("add", true, false)
            ]
        );
        rename(&mut item, "总额").unwrap();
        let inline = &item["steps"][0]["body"][1];
        assert_eq!(inline["args"]["n"]["$var"], "共享.甲");
        assert_eq!(inline["action"]["output"], "共享.总额.结果");
        assert_eq!(inline["body"][0]["value"]["$var"], "共享.总额");
        assert_eq!(inline["body"][1]["value"]["$var"], "共享.甲");
        assert_eq!(inline["body"][1]["name"], "总额");
        let predicate = &item["steps"][1];
        assert_eq!(predicate["left"], "共享.总额");
        assert_eq!(predicate["right"]["$var"], "共享.甲");
        assert_eq!(predicate["extra"][0]["left"], "共享.总额.值");
        assert_eq!(predicate["extra"][0]["right"]["$var"], "共享.总额");
    }

    #[test]
    fn only_continuing_paths_contribute_to_ambiguous_results() {
        let mut item = json!({"kind":"macro","steps":[
            {"kind":"variable","id":"set","scope":"shared","name":"甲","op":"set","value":1},
            {"kind":"if","then":[{"kind":"tool","saveAs":"共享","args":{}}],
             "else":[{"kind":"try","body":[{"kind":"return"}],"catch":[{"kind":"group","body":[{"kind":"comment"}]}],"finally":[]}]},
            {"kind":"return","id":"out","value":{"$var":"共享.甲"}}
        ]});
        assert_eq!(links(&item).len(), 1);
        item["steps"][1]["else"][0]["catch"] = json!([{"kind":"tool","args":{}}]);
        let original = item.clone();
        let refs = links(&item);
        assert_eq!(refs.len(), 2);
        assert!(refs[1].ambiguous);
        assert!(rename(&mut item, "乙").unwrap_err().contains("动作结果"));
        assert_eq!(item, original);
    }

    #[test]
    fn feedback_observes_the_branch_but_probe_and_arguments_use_the_caller() {
        let mut item = json!({"kind":"macro","steps":[
            {"kind":"flow","id":"flow","args":{"x":{"$var":"共享.甲"}},
             "probe":{"kind":"tool","args":{"x":{"$var":"共享.甲.条件"}}},
             "branches":{"a":[{"kind":"tool","saveAs":"共享"}],"b":[]},
             "feedback":{"a":"共享.甲","b":"共享.甲.返回","unused":"共享.甲"}},
            {"kind":"flow","itemAs":"共享","branches":{"body":[
                {"kind":"return","value":{"$var":"共享.甲"}}
            ]},"feedback":{"body":"共享.甲"}}
        ]});
        assert_eq!(links(&item).len(), 1);
        let before = item["steps"][1].clone();
        rename(&mut item, "$&").unwrap();
        let flow = &item["steps"][0];
        assert_eq!(flow["args"]["x"]["$var"], "共享.$&");
        assert_eq!(flow["probe"]["args"]["x"]["$var"], "共享.$&.条件");
        assert_eq!(
            flow["feedback"],
            json!({"a":"共享.甲","b":"共享.$&.返回","unused":"共享.甲"})
        );
        assert_eq!(item["steps"][1], before);
    }
}
