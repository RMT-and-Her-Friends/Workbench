//! Trust belongs to the local copy of a macro. Imported programs never supply
//! their own trust. One review covers the listed dependencies and triggers.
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
const REVIEW: &str = "宏或子宏尚未信任，请在「安全与权限 → 宏信任」中检查。";
const STALE: &str = "宏或来源已变化，请重新确认。";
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
    // An explicit source decision takes precedence over legacy fields.
    #[serde(default)]
    trusted: Option<bool>,
    #[serde(default, skip_serializing)]
    revoked: bool,
    #[serde(default, skip_serializing)]
    auto_revoked: bool,
    #[serde(default, skip_serializing)]
    manual: Option<Scope>,
    #[serde(default, skip_serializing)]
    automatic: Option<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inherited: Option<Inherited>,
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Inherited {
    manual: Option<Scope>,
    automatic: Option<Scope>,
    #[serde(default)]
    local_manual: bool,
    pending: bool,
}
impl Row {
    fn trusted(&self) -> bool {
        !self.blocked
            && self
                .trusted
                .unwrap_or_else(|| self.source == "自建" && !self.revoked && !self.auto_revoked)
    }
    fn inherit(&mut self) {
        if self.trusted.is_some() || self.blocked || self.revoked {
            return;
        }
        // A revoked schedule must not suppress legitimate manual use or
        // silently become enabled again via the new source-based default.
        let local = self.source == "自建";
        if local && !self.auto_revoked && self.manual.is_none() && self.automatic.is_none() {
            return;
        }
        let manual = self.manual.take();
        let automatic = self.automatic.take().filter(|_| !self.auto_revoked);
        if local || manual.is_some() || automatic.is_some() {
            self.inherited = Some(Inherited {
                pending: manual.is_some() || automatic.is_some(),
                local_manual: local && manual.is_none(),
                manual,
                automatic,
            });
            self.trusted = Some(false);
        }
    }
    fn reset(&mut self) {
        self.inherited = None;
        self.generation = storage::unique();
        self.trusted = Some(false);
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
    #[cfg(test)]
    fn reconcile(
        &mut self,
        root: &Path,
        lib: &Value,
        method: &str,
        params: &Value,
        previous: Option<&Value>,
    ) -> Result<(), String> {
        self.reconcile_with_tools(root, lib, method, params, previous, &[])
    }
    pub(super) fn reconcile_with_tools(
        &mut self,
        root: &Path,
        lib: &Value,
        method: &str,
        params: &Value,
        previous: Option<&Value>,
        entries: &[Entry],
    ) -> Result<(), String> {
        let result = self
            .sync(root, lib, method, params, previous)
            .and_then(|_| {
                if method == "macro.open" {
                    self.pin_contracts(lib, entries);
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
            if let Some(original) = &bytes
                && self.rows.values().any(|row| row.trusted.is_none())
            {
                crate::upgrade::preserve(
                    &root.join("macros/access.pre-trust.json"),
                    original,
                    "宏授权",
                )?;
            }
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
                // importPackage runs only after the host confirms the exact
                // request. Package validation requires fresh IDs and disabled triggers.
                row.trusted = Some(
                    local
                        || (method == "macro.importPackage"
                            && before.is_none()
                            && previous.is_some()),
                );
            }
            row.inherit();
            row.content = content;
            row.trusted = Some(row.trusted());
            rows.insert(id.into(), row);
        }
        self.rows = rows;
        Ok(())
    }

    // Verify the old plugin-specific grant before carrying it across a
    // compatible replacement. Offline tools keep their original scope.
    pub(super) fn pending(&self) -> bool {
        self.rows
            .values()
            .any(|r| r.inherited.as_ref().is_some_and(|g| g.pending))
    }

    fn pin_contracts(&mut self, lib: &Value, entries: &[Entry]) -> bool {
        let mut changed = false;
        for (id, item) in macros(lib) {
            if !self.rows[id].inherited.as_ref().is_some_and(|g| g.pending) {
                continue;
            }
            let mut grant = self.rows[id].inherited.clone().unwrap();
            grant.pending = false;
            for (auto, scope) in [(false, &mut grant.manual), (true, &mut grant.automatic)] {
                let Some(scope) = scope else { continue };
                if auto && !enabled(&item["triggers"]) {
                    continue;
                }
                let Ok(p) = self.plan(lib, id, entries, auto.then_some(&item["triggers"])) else {
                    grant.pending = true;
                    continue;
                };
                if p.scope.is_subset(scope) {
                    *scope = p.compatible_scope();
                } else if !p.compatible_scope().is_subset(scope) {
                    grant.pending = true;
                }
            }
            if self.rows[id].inherited.as_ref() != Some(&grant) {
                self.rows.get_mut(id).unwrap().inherited = Some(grant);
                changed = true;
            }
        }
        changed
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
    fn trust(&mut self, root: &Path, p: &Plan) -> Result<(), String> {
        for id in &p.owners {
            let row = self.rows.get_mut(id).ok_or(STALE)?;
            if row.blocked {
                return Err(STALE.into());
            }
            row.inherited = None;
            row.trusted = Some(true);
        }
        self.reset_reviews();
        self.save(root)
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
        &self,
        root: &Path,
        id: &str,
        params: &Value,
        entries: &mut Vec<Entry>,
        permit: &mut Permit,
    ) -> Result<(), String> {
        self.access.check(root)?;
        let lib = self.book.current().ok_or(CONFLICT)?;
        let item = macros(lib).find(|(k, _)| *k == id).ok_or(CONFLICT)?.1;
        let auto = params.get("trigger").is_some();
        let p = self
            .access
            .plan(lib, id, entries, auto.then_some(&item["triggers"]))?;
        if p.needs_review {
            return Err(REVIEW.into());
        }
        if params.get("review").is_some() {
            return Err(STALE.into());
        }
        p.restrict(entries);
        *permit = Permit {
            owners: Arc::new(p.owners),
            automatic: auto,
        };
        Ok(())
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
                            if !p.needs_review {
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

    fn refresh_schedule(&mut self, entries: &[Entry]) -> Result<(), String> {
        let bindings = triggers::bindings(self.book.current().ok_or(CONFLICT)?)?;
        let startup = self.triggers.startup_revision.take();
        self.schedule(entries, bindings);
        self.triggers.startup_revision = startup;
        Ok(())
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
                let inherited = plan.as_ref().is_ok_and(|p| p.inherited);
                let automatic =
                    auto.then(|| self.access.plan(lib, id, &entries, Some(&item["triggers"])));
                let needs_trust = plan.as_ref().is_ok_and(|p| p.needs_review)
                    || automatic
                        .as_ref()
                        .is_some_and(|a| a.as_ref().is_ok_and(|p| p.needs_review));
                let problem = plan.err().or_else(|| automatic.and_then(Result::err));
                rows.push(
                    json!({"id":id,"name":item["name"],"source":row.source,"blocked":row.blocked,
                    "trusted":row.trusted() || inherited,"inherited":inherited,"needsTrust":needs_trust,"enabled":auto,"problem":problem}),
                )
            }
            data["rows"] = json!(rows);
        } else if method == "macro.refreshPermissions" {
            if self.access.pin_contracts(lib, &entries)
                && let Err(error) = self.access.save(root)
            {
                self.schedule(&entries, triggers::bindings(lib)?);
                return Err(error);
            }
            data["pendingMigration"] = json!(self.access.pending());
        } else {
            let id = key(&params["macroId"])?;
            if !self.access.rows.contains_key(id) {
                return Err(CONFLICT.into());
            }
            let op = params["op"].as_str().ok_or(STALE)?;
            match op {
                "trust" => {
                    let p = self.access.plan(lib, id, &entries, None)?;
                    if !p.needs_review && !p.inherited {
                        return Err(STALE.into());
                    }
                    let binding = p.binding(rev, id, op);
                    let Some(ticket) = params.get("ticket") else {
                        return self.access.issue(binding, &p);
                    };
                    self.access.consume(ticket, &binding)?;
                    self.access.trust(root, &p)?;
                }
                "deny" | "revoke" | "unblock" => {
                    let row = self.access.rows.get_mut(id).ok_or(CONFLICT)?;
                    row.reset();
                    if op != "revoke" {
                        row.blocked = op == "deny";
                    }
                    self.access.reset_reviews();
                    for run in self
                        .runs
                        .by_id
                        .values()
                        .filter(|r| r.permit.matches(id, false))
                    {
                        run.stop();
                    }
                    self.runs.tasks.revoke(id, false);
                }
                _ => return Err(STALE.into()),
            }
            if op != "trust"
                && let Err(error) = self.access.save(root)
            {
                self.schedule(&entries, triggers::bindings(lib)?);
                return Err(error);
            }
        }
        self.refresh_schedule(&entries)?;
        data["triggers"] = self.triggers.status();
        Ok(data)
    }
}
