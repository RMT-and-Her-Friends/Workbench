//! A host-owned ledger, separate from portable programs, backups and plugin
//! policies. A review is bound to one caller, one revision and one purpose.
mod plan;
#[cfg(test)]
mod tests;
use super::{CONFLICT, Manager, Registry, key, triggers};
use crate::domain::Entry;
use plan::Plan;
pub(super) use plan::identity;
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::Arc,
    time::Instant,
};

type Scope = BTreeSet<String>;
const INVALID: &str = "无法核对 macros/access.json，已暂停宏与自动化。请检查权限文件后重新打开。";
const REVIEW: &str = "请在「安全与权限」中核对并授权自动触发。";
const STALE: &str = "授权范围已变化，请重新核对。";
fn hash(v: &impl Serialize) -> String {
    crate::plugins::digest(&serde_json::to_vec(v).unwrap())
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Row {
    source: String,
    content: String,
    generation: String,
    blocked: bool,
    revoked: bool,
    manual: Option<Scope>,
    automatic: Option<Scope>,
    #[serde(default)]
    auto_revoked: bool,
}
impl Row {
    fn reset(&mut self) {
        self.generation = storage::unique();
        self.manual = None;
        self.automatic = None;
        self.revoked = true;
    }
}
struct Review {
    at: Instant,
    binding: String,
}

#[derive(Default)]
pub(super) struct Ledger {
    rows: BTreeMap<String, Row>,
    saved: Option<String>,
    valid: bool,
    reviews: HashMap<String, Review>,
}
fn read(root: &Path) -> Result<Option<Vec<u8>>, String> {
    let path = root.join("macros/access.json");
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) => {
            storage::read(&path, 16 * 1024 * 1024)
                .map(Some)
                .map_err(|_| INVALID.into())
        }
        _ => Err(INVALID.into()),
    }
}
fn macros(lib: &Value) -> impl Iterator<Item = (&str, &Value)> {
    lib["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["kind"] == "macro")
        .map(|m| (m["id"].as_str().unwrap(), m))
}
fn enabled(ts: &Value) -> bool {
    ts.as_array()
        .into_iter()
        .flatten()
        .any(|t| t["enabled"] == true)
}

#[derive(Clone, Default)]
pub(super) struct Permit {
    owners: Arc<BTreeSet<String>>,
    automatic: bool,
}
impl Permit {
    pub(super) fn matches(&self, id: &str, auto: bool) -> bool {
        (!auto || self.automatic) && self.owners.contains(id)
    }
}
impl Ledger {
    pub(super) fn reconcile(
        &mut self,
        root: &Path,
        lib: &Value,
        method: &str,
        params: &Value,
        previous: Option<&Value>,
        approval: Option<(String, Scope)>,
    ) -> Result<(), String> {
        let result = self
            .sync(root, lib, method, params, previous)
            .and_then(|_| {
                if let Some((id, scope)) = approval {
                    let row = self.rows.get_mut(&id).ok_or(STALE)?;
                    row.automatic = Some(scope.clone());
                    row.auto_revoked = false;
                    row.manual = Some(scope);
                    row.revoked = false;
                }
                self.save(root)
            });
        if result.is_err() {
            self.valid = false;
        }
        result
    }

    pub(super) fn reset_reviews(&mut self) {
        self.reviews.clear();
    }
    fn check(&self, root: &Path) -> Result<(), String> {
        if !self.valid || read(root)?.as_deref().map(crate::plugins::digest) != self.saved {
            return Err(INVALID.into());
        }
        Ok(())
    }
    fn save(&mut self, root: &Path) -> Result<(), String> {
        let checked = self.check(root);
        self.valid = false;
        checked?;
        let bytes = serde_json::to_vec(&self.rows).map_err(|_| INVALID)?;
        let stamp = crate::plugins::digest(&bytes);
        if self.saved.as_ref() != Some(&stamp) && !(self.saved.is_none() && self.rows.is_empty()) {
            if bytes.len() > 16 * 1024 * 1024 {
                return Err(INVALID.into());
            }
            storage::write(&root.join("macros/access.json"), &bytes).map_err(|_| INVALID)?;
            self.saved = Some(stamp);
        }
        self.valid = true;
        Ok(())
    }
    // Reconcile only after a successful commit. Missing sidecar entries on
    // open (including an interrupted two-file save) never imply authorship.
    fn sync(
        &mut self,
        root: &Path,
        lib: &Value,
        method: &str,
        params: &Value,
        previous: Option<&Value>,
    ) -> Result<(), String> {
        let open = method == "macro.open";
        if open || !self.valid {
            self.valid = false;
            let bytes = read(root)?;
            self.rows = match &bytes {
                Some(b) => serde_json::from_slice(b).map_err(|_| INVALID)?,
                None => BTreeMap::new(),
            };
            self.saved = bytes.as_deref().map(crate::plugins::digest);
            self.valid = true;
            self.reset_reviews();
        }
        let prior: HashMap<_, _> = previous.into_iter().flat_map(macros).collect();
        let mut rows = BTreeMap::new();
        for (id, item) in macros(lib) {
            let content = hash(item);
            let before = prior.get(id);
            let mut row = self.rows.remove(id).unwrap_or_default();
            let restore = method == "macro.restore"
                && (params.get("item").is_none() || params["item"] == id || before.is_none());
            if restore
                || row.content.is_empty()
                || (!open && before.is_none())
                || (open && row.content != content)
                || (!open && before.is_some_and(|old| hash(old) != row.content))
            {
                let local = method == "macro.put"
                    && before.is_none()
                    && previous.is_some()
                    && params["created"]
                        .as_array()
                        .is_some_and(|ids| ids.iter().any(|v| v == id));
                row.reset();
                row.source = if restore {
                    "历史恢复"
                } else if method == "macro.importPackage" && before.is_none() {
                    "导入"
                } else if local {
                    "自建"
                } else if open && row.content.is_empty() {
                    "来源未知"
                } else {
                    "外部变更或副本"
                }
                .into();
                row.revoked = !local;
            }
            row.content = content;
            if !enabled(&item["triggers"]) {
                row.automatic = None;
            }
            rows.insert(id.into(), row);
        }
        self.rows = rows;
        Ok(())
    }

    fn issue(&mut self, binding: String, plan: &Plan) -> Result<Value, String> {
        self.reviews.retain(|_, r| r.at.elapsed().as_secs() < 180);
        if self.reviews.len() >= 64 {
            return Err("请完成已有的授权核对。".into());
        }
        let ticket = rmt_workbench::token().map_err(|_| STALE)?;
        self.reviews.insert(
            ticket.clone(),
            Review {
                binding,
                at: Instant::now(),
            },
        );
        Ok(json!({"ticket":ticket,"summary":plan.summary}))
    }
    fn consume(&mut self, ticket: &Value, binding: &str) -> Result<(), String> {
        let r = self
            .reviews
            .remove(ticket.as_str().ok_or(STALE)?)
            .ok_or(STALE)?;
        if r.at.elapsed().as_secs() >= 180 || r.binding != binding {
            return Err(STALE.into());
        }
        Ok(())
    }
    fn allowed(&self, id: &str, p: &Plan, auto: bool) -> bool {
        let row = &self.rows[id];
        if auto {
            return row.automatic.as_ref().is_some_and(|s| p.scope.is_subset(s));
        }
        row.manual
            .as_ref()
            .map_or(!p.needs_review, |s| p.scope.is_subset(s))
    }
}

impl Plan {
    fn binding(&self, rev: &str, id: &str, purpose: &str) -> String {
        hash(&(rev, id, purpose, &self.scope, &self.tools, &self.monitors))
    }
    pub(super) fn restrict(&self, entries: &mut Vec<Entry>) {
        entries.retain_mut(|e| {
            let Some(strict) = self.tools.get(&identity(&e.spec)) else {
                return false;
            };
            e.spec["approval"] = json!(strict);
            e.spec["strict"] = json!(strict);
            true
        });
    }
}

impl Manager {
    pub(super) fn check_run(
        &mut self,
        root: &Path,
        id: &str,
        params: &Value,
        entries: &mut Vec<Entry>,
        permit: &mut Permit,
    ) -> Result<Option<Value>, String> {
        self.access.check(root)?;
        let lib = self.book.current().ok_or(CONFLICT)?;
        let item = macros(lib).find(|(k, _)| *k == id).ok_or(CONFLICT)?.1;
        let auto = params.get("trigger").is_some();
        let p = self
            .access
            .plan(lib, id, entries, auto.then_some(&item["triggers"]))?;
        if self.access.allowed(id, &p, auto) {
            if params.get("review").is_some() {
                return Err(STALE.into());
            }
        } else {
            if auto {
                return Err(REVIEW.into());
            }
            let binding = p.binding(self.book.revision(), id, "run");
            if let Some(ticket) = params.get("review") {
                self.access.consume(ticket, &binding)?;
                let row = self.access.rows.get_mut(id).unwrap();
                row.manual = Some(p.scope.clone());
                row.revoked = false;
                self.access.save(root)?;
            } else {
                return self.access.issue(binding, &p).map(Some);
            }
        }
        p.restrict(entries);
        *permit = Permit {
            owners: Arc::new(p.owners),
            automatic: auto,
        };
        Ok(None)
    }

    // Only admitted bindings enter the scheduler, including the very first
    // monitor sample. Retain diagnostics for rules that did not enter it.
    pub(super) fn schedule(&mut self, entries: &[Entry], mut bindings: Vec<triggers::Binding>) {
        let mut errors = HashMap::new();
        let mut grants = HashMap::new();
        if let Some(lib) = self.book.current() {
            for (id, m) in macros(lib).filter(|(_, m)| enabled(&m["triggers"])) {
                let result = if self.access.valid {
                    self.access
                        .plan(lib, id, entries, Some(&m["triggers"]))
                        .and_then(|p| {
                            if self.access.allowed(id, &p, true) {
                                Ok(p.monitors)
                            } else {
                                Err(REVIEW.to_owned())
                            }
                        })
                } else {
                    Err(INVALID.to_owned())
                };
                match result {
                    Ok(keys) => {
                        grants.insert(id.to_owned(), keys);
                    }
                    Err(e) => {
                        errors.insert(id.to_owned(), e);
                    }
                }
            }
        }
        self.triggers.restrict(&mut bindings, errors, grants);
        self.triggers.configure(bindings, self.runs.running());
    }

    fn automatic_review(
        &self,
        id: &str,
        params: &Value,
        entries: &[Entry],
    ) -> Result<Plan, String> {
        let lib = self.book.current().ok_or(CONFLICT)?;
        let ts = &params["triggers"];
        if !enabled(ts) {
            return Err("请先启用触发器。".into());
        }
        self.access.plan(lib, id, entries, Some(ts))
    }

    pub(super) fn precommit(
        &mut self,
        params: &Value,
        entries: &[Entry],
    ) -> Result<Option<(String, Scope)>, String> {
        let Some(review) = params.get("automation") else {
            return Ok(None);
        };
        let id = key(&review["macroId"])?;
        let lib = self.book.current().ok_or(CONFLICT)?;
        let mut projected = super::references::projection(lib.clone());
        let item = projected["items"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|i| i["id"] == id)
            .ok_or(CONFLICT)?;
        item["triggers"] = review["triggers"].clone();
        if review["maxRunSeconds"].is_null() {
            item.as_object_mut().unwrap().remove("maxRunSeconds");
        } else {
            item["maxRunSeconds"] = review["maxRunSeconds"].clone();
        }
        if params["library"] != projected {
            return Err(STALE.into());
        }
        let p = self.automatic_review(id, review, entries)?;
        self.access.consume(
            &review["ticket"],
            &p.binding(self.book.revision(), id, "save"),
        )?;
        Ok(Some((id.into(), p.scope)))
    }

    pub(super) fn permission_request(
        &mut self,
        root: &Path,
        registry: &Arc<Registry>,
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        if method == "macro.dismissReview" {
            self.access
                .reviews
                .remove(params["ticket"].as_str().unwrap_or(""));
            return Ok(Value::Null);
        }
        let rev = params["revision"].as_str().ok_or(CONFLICT)?;
        if rev != self.book.revision() {
            return Err(CONFLICT.into());
        }
        self.book.program(root, rev)?;
        self.access.check(root)?;
        let entries = registry.macro_entries();
        let lib = self.book.current().ok_or(CONFLICT)?;
        let mut data = json!({});
        if method == "macro.permissions" {
            let mut rows = vec![];
            for (id, item) in macros(lib) {
                let row = self.access.rows.get(id).ok_or(CONFLICT)?;
                let auto = enabled(&item["triggers"]);
                let plan = self.access.plan(lib, id, &entries, None);
                let active = plan
                    .as_ref()
                    .is_ok_and(|p| self.access.allowed(id, p, false));
                let automatic =
                    auto.then(|| self.access.plan(lib, id, &entries, Some(&item["triggers"])));
                let scheduled = automatic.as_ref().is_some_and(|result| {
                    result
                        .as_ref()
                        .is_ok_and(|p| self.access.allowed(id, p, true))
                });
                let interactive = plan.as_ref().is_ok_and(|p| !p.interactive.is_empty());
                let problem = plan.err().or_else(|| automatic.and_then(Result::err));
                rows.push(
                    json!({"id":id,"name":item["name"],"source":row.source,"blocked":row.blocked,
                    "manual":active,"automatic":scheduled,"enabled":auto,"interactive":interactive,"problem":problem}),
                )
            }
            data["rows"] = json!(rows);
        } else if method != "macro.refreshPermissions" {
            let id = key(&params["macroId"])?;
            let item = macros(lib).find(|(k, _)| *k == id).ok_or(CONFLICT)?.1;
            let op = params["op"].as_str().ok_or(STALE)?;
            match op {
                "save" => {
                    let p = self.automatic_review(id, params, &entries)?;
                    let hotkeys_only = params["triggers"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|t| t["enabled"] != true || t["kind"] == "hotkey");
                    let already_manual = hotkeys_only
                        && !self.access.rows[id].auto_revoked
                        && self
                            .access
                            .plan(lib, id, &entries, None)
                            .is_ok_and(|m| self.access.allowed(id, &m, false));
                    let required = !self.access.allowed(id, &p, true) && !already_manual;
                    let mut review = self.access.issue(p.binding(rev, id, op), &p)?;
                    review["required"] = json!(required);
                    return Ok(review);
                }
                "inspect" => {
                    let p = self.access.plan(lib, id, &entries, None)?;
                    let automatic = enabled(&item["triggers"])
                        .then(|| self.access.plan(lib, id, &entries, Some(&item["triggers"])));
                    let scope = automatic
                        .and_then(Result::ok)
                        .filter(|a| self.access.allowed(id, a, true))
                        .unwrap_or(p);
                    return Ok(json!({"summary":scope.summary}));
                }
                "manual" | "automatic" => {
                    let auto = op == "automatic";
                    if auto && !enabled(&item["triggers"]) {
                        return Err(STALE.into());
                    }
                    let p =
                        self.access
                            .plan(lib, id, &entries, auto.then_some(&item["triggers"]))?;
                    let binding = p.binding(rev, id, op);
                    if params.get("ticket").is_none() {
                        return self.access.issue(binding, &p);
                    }
                    self.access.consume(&params["ticket"], &binding)?;
                    let row = self.access.rows.get_mut(id).ok_or(CONFLICT)?;
                    if auto {
                        row.auto_revoked = false;
                        row.automatic = Some(p.scope.clone())
                    }
                    row.manual = Some(p.scope);
                    row.revoked = false;
                }
                "deny" | "revoke" | "unblock" | "stopAuto" => {
                    let row = self.access.rows.get_mut(id).ok_or(CONFLICT)?;
                    if op == "stopAuto" {
                        row.auto_revoked = true;
                        row.automatic = None;
                    } else {
                        row.auto_revoked = true;
                        row.reset();
                        if op != "revoke" {
                            row.blocked = op == "deny";
                        }
                    }
                    self.access.reset_reviews();
                    for run in self
                        .runs
                        .by_id
                        .values()
                        .filter(|r| r.permit.matches(id, op == "stopAuto"))
                    {
                        run.stop();
                    }
                    self.runs.tasks.revoke(id, op == "stopAuto");
                }
                _ => return Err(STALE.into()),
            }
            if let Err(error) = self.access.save(root) {
                self.schedule(&entries, triggers::bindings(lib)?);
                return Err(error);
            }
        }
        let startup = self.triggers.startup_revision.take();
        self.schedule(
            &entries,
            triggers::bindings(self.book.current().ok_or(CONFLICT)?)?,
        );
        self.triggers.startup_revision = startup;
        data["triggers"] = self.triggers.status();
        Ok(data)
    }
}
