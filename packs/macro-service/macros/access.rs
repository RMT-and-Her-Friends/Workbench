//! Trust belongs to this installation and the local copy of a macro. Imported programs never supply
//! their own trust. One review covers the listed dependencies and triggers.
mod automation;
mod automation_status;
mod plan;
#[cfg(test)]
mod tests;
use super::{CONFLICT, Manager, Registry, key, triggers};
use crate::domain::Entry;
use plan::Plan;
pub(super) use plan::identity;
use rmt_runtime::storage;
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
    trusted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    automation: Option<automation::Grant>,
}

impl Row {
    fn trusted(&self) -> bool {
        !self.blocked && self.trusted
    }
    fn reset(&mut self) {
        self.automation = None;
        self.generation = storage::unique();
        self.trusted = false;
    }
}

type Rows = BTreeMap<String, Row>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Document<S, R> {
    version: u8,
    provider_stamp: S,
    storage_id: Option<S>,
    rows: R,
}

// A previous release stored either scoped exceptions or source-based trust.
// Neither identifies the service installation. Preserve the original bytes
// and import only provenance, content and explicit prohibitions.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    source: String,
    content: String,
    generation: String,
    blocked: bool,
    #[serde(rename = "trusted")]
    _trusted: Option<bool>,
    #[serde(rename = "revoked")]
    _revoked: Option<bool>,
    #[serde(rename = "auto_revoked")]
    _auto_revoked: Option<bool>,
    #[serde(rename = "manual")]
    _manual: Option<Scope>,
    #[serde(rename = "automatic")]
    _automatic: Option<Scope>,
    #[serde(rename = "inherited")]
    _inherited: Option<serde_json::Map<String, Value>>,
}

fn load(root: &Path, stamp: &str, storage_id: &str, bytes: &[u8]) -> Result<Rows, String> {
    let mut rows = if let Ok(doc) = serde_json::from_slice::<Document<String, Rows>>(bytes) {
        if !match (doc.version, doc.storage_id.as_deref()) {
            (1, None) => true,
            (2, Some(id)) => id.len() == 64 && id.bytes().all(|v| v.is_ascii_hexdigit()),
            _ => false,
        } || doc.provider_stamp.len() != 64
            || !doc.provider_stamp.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(INVALID.into());
        }
        if doc.provider_stamp == stamp && doc.storage_id.as_deref() == Some(storage_id) {
            return Ok(doc.rows);
        }
        doc.rows
    } else {
        let old: BTreeMap<String, Legacy> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        old.into_iter()
            .map(|(id, row)| {
                (
                    id,
                    Row {
                        source: row.source,
                        content: row.content,
                        generation: row.generation,
                        blocked: row.blocked,
                        trusted: false,
                        automation: None,
                    },
                )
            })
            .collect()
    };
    let backup = format!(
        "macros/access.before-{}.json",
        crate::plugins::digest(bytes)
    );
    crate::upgrade::preserve(&root.join(backup), bytes, "宏授权")?;
    for row in rows.values_mut() {
        row.reset();
    }
    Ok(rows)
}

struct Review {
    at: Instant,
    binding: String,
}

#[derive(Default)]
pub(super) struct Ledger {
    stamp: String,
    storage_id: String,
    rows: Rows,
    saved: Option<String>,
    valid: bool,
    reviews: HashMap<String, Review>,
    automation: HashMap<String, automation::Proposal>,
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
    launch: Option<Arc<LaunchScope>>,
    owners: Arc<BTreeSet<String>>,
    automatic: bool,
    input: bool,
}
struct LaunchScope {
    root: std::path::PathBuf,
    stamp: String,
    storage_id: String,
    scope: Scope,
    archive: Option<(String, automation::Grant)>,
}

impl Permit {
    pub(super) fn history_binding(&self) -> Option<(&Path, &str, &str)> {
        let l = self.launch.as_ref()?;
        Some((&l.root, &l.stamp, &l.storage_id))
    }
    // 新任务只读已提交的同一份宏库和授权，不执行迁移，不补写信任。
    pub(super) fn refresh(
        &self,
        target: &str,
        entries: &mut Vec<Entry>,
    ) -> Result<Arc<Value>, String> {
        let original = self.launch.as_ref().ok_or(STALE)?;
        let root = &original.root;
        let bytes = read(root)?.ok_or(INVALID)?;
        let doc: Document<String, Rows> = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if doc.version != 2
            || doc.provider_stamp != original.stamp
            || doc.storage_id.as_ref() != Some(&original.storage_id)
        {
            return Err(INVALID.into());
        }
        let ledger = Ledger {
            rows: doc.rows,
            ..Default::default()
        };
        let lib = super::library::Book::latest(root)?;
        if let Some((owner, expected)) = &original.archive {
            let item = macros(&lib).find(|(id, _)| *id == owner).ok_or(STALE)?.1;
            if ledger
                .rows
                .get(owner)
                .and_then(|row| row.automation.as_ref())
                != Some(expected)
            {
                return Err(STALE.into());
            }
            ledger.scheduled(&lib, owner, entries, &item["triggers"])?;
        }
        // 展开步骤的合成编号只在所属宏的执行快照内有效。
        let owner = target.split_once(':').map_or(target, |(id, _)| id);
        let mut plan = ledger.plan(&lib, owner, entries, self.automatic.then_some(&Value::Null))?;
        if self.automatic && plan.archive {
            if original.archive.is_none() {
                return Err(STALE.into());
            }
            plan.bind_directories(&lib, entries)?;
        }
        if plan.needs_review
            || !plan.owners.is_subset(&self.owners)
            || !plan.scope.is_subset(&original.scope)
        {
            return Err(STALE.into());
        }
        for (id, item) in macros(&lib).filter(|(id, _)| plan.owners.contains(*id)) {
            if ledger.rows[id].content != hash(item) {
                return Err(STALE.into());
            }
        }
        if read(root)?.as_deref() != Some(bytes.as_slice()) {
            return Err(STALE.into());
        }
        plan.restrict(entries);
        self.guard_archive(entries);
        super::inline::snapshot(super::references::projection(Arc::unwrap_or_clone(lib)))
            .map(Arc::new)
    }

    pub(super) fn check_stop_key(&self, armed: bool) -> Result<(), String> {
        if self.automatic && self.input && !armed {
            return Err("没有可用的急停键，已暂缓自动输入。".into());
        }
        Ok(())
    }

    pub(super) fn matches(&self, id: &str, auto: bool) -> bool {
        (!auto || self.automatic) && self.owners.contains(id)
    }
}
impl Ledger {
    pub(super) fn history_identity(&self) -> (&str, &str) {
        (&self.stamp, &self.storage_id)
    }

    pub(super) fn saved_step<'a>(lib: &'a Value, owner: &str, id: &str) -> Option<&'a Value> {
        let item = macros(lib).find(|(k, _)| *k == owner)?.1;
        let mut steps = vec![];
        plan::steps(&item["steps"], &mut steps);
        steps.into_iter().find(|step| step["id"] == id)
    }
    pub(super) fn for_provider(stamp: String, storage_id: String) -> Self {
        Self {
            stamp,
            storage_id,
            ..Default::default()
        }
    }

    pub(super) fn reconcile(
        &mut self,
        root: &Path,
        lib: &Value,
        method: &str,
        params: &Value,
        previous: Option<&Value>,
    ) -> Result<(), String> {
        let result = self
            .sync(root, lib, method, params, previous)
            .and_then(|_| self.save(root));
        if result.is_err() {
            self.valid = false;
        }
        result
    }

    pub(super) fn reset_reviews(&mut self) {
        self.reviews.clear();
        self.automation.clear();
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
        let bytes = serde_json::to_vec(&Document {
            version: 2,
            provider_stamp: self.stamp.as_str(),
            storage_id: Some(self.storage_id.as_str()),
            rows: &self.rows,
        })
        .map_err(|_| INVALID)?;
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
            if [&self.stamp, &self.storage_id]
                .into_iter()
                .any(|value| value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(INVALID.into());
            }
            let bytes = read(root)?;
            self.rows = match &bytes {
                Some(b) => load(root, &self.stamp, &self.storage_id, b)?,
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
                // importPackage runs only after the host confirms the exact
                // request. Package validation requires fresh IDs and disabled triggers.
                row.trusted = !row.blocked
                    && (local
                        || (method == "macro.importPackage"
                            && before.is_none()
                            && previous.is_some()));
            }
            if !enabled(&item["triggers"]) {
                row.automation = None;
            }
            row.content = content;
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
        let ticket = rmt_runtime::token().map_err(|_| STALE)?;
        self.reviews.insert(
            ticket.clone(),
            Review {
                binding,
                at: Instant::now(),
            },
        );
        // Keep trust and automatic execution warnings ahead of details when
        // the native confirmation window has to bound its display.
        let summary: Vec<_> = plan.warnings.iter().chain(&plan.summary).collect();
        Ok(json!({"ticket":ticket,"summary":summary}))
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
            row.trusted = true;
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
            self.guard_arguments(e);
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
    ) -> Result<(), String> {
        if let Err(error) = self.access.check(root) {
            self.access.valid = false;
            return Err(error);
        }
        let lib = self.book.current().ok_or(CONFLICT)?;
        let item = macros(lib).find(|(k, _)| *k == id).ok_or(CONFLICT)?.1;
        let auto = params.get("trigger").is_some();
        let p = if auto {
            self.access.scheduled(lib, id, entries, &item["triggers"])?
        } else {
            self.access.plan(lib, id, entries, None)?
        };
        if p.needs_review {
            return Err(REVIEW.into());
        }
        if params.get("review").is_some() {
            return Err(STALE.into());
        }
        p.restrict(entries);
        *permit = Permit {
            launch: Some(Arc::new(LaunchScope {
                root: root.to_owned(),
                stamp: self.access.stamp.clone(),
                storage_id: self.access.storage_id.clone(),
                archive: if auto {
                    self.access.rows[id]
                        .automation
                        .clone()
                        .map(|scope| (id.to_owned(), scope))
                } else {
                    None
                },
                scope: p.scope,
            })),
            owners: Arc::new(p.owners),
            automatic: auto,
            input: p.input,
        };
        permit.guard_archive(entries);
        Ok(())
    }

    // Only admitted bindings enter the scheduler, including the very first
    // monitor sample. Retain diagnostics for rules that did not enter it.
    pub(super) fn schedule(&mut self, entries: &[Entry], mut bindings: Vec<triggers::Binding>) {
        let mut errors = HashMap::new();
        let mut grants = HashMap::new();
        let mut automations = serde_json::Map::new();
        if let Some(lib) = self.book.current() {
            self.runs.tasks.instances.configure(lib);
            self.triggers.update_backup(lib, self.runs.running());
            #[cfg(windows)]
            if let Some(recording) = &self.recording {
                recording.exclude_controls(&self.triggers);
            }
            for (id, m) in macros(lib).filter(|(_, m)| enabled(&m["triggers"])) {
                let result = if self.access.valid {
                    self.access
                        .scheduled(lib, id, entries, &m["triggers"])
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
                if let Some(status) =
                    self.access
                        .automation_status(lib, id, entries, result.as_ref().err())
                {
                    automations.insert(id.to_owned(), status);
                }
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
        let previous = std::mem::replace(&mut self.triggers.automations, automations);
        for (owner, old) in &previous {
            if old["blocked"] == false
                && !self
                    .triggers
                    .automations
                    .get(owner)
                    .is_some_and(|new| new["blocked"] == false && new["grantId"] == old["grantId"])
            {
                self.stop_automation(owner, old["grantId"].as_str().unwrap_or_default());
            }
        }
        self.triggers.restrict(&mut bindings, errors, grants);
        self.triggers.configure(bindings, self.runs.running());
        self.notify_blocked(&previous);
    }

    pub(super) fn refresh_schedule(&mut self, entries: &[Entry]) -> Result<(), String> {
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
                let automatic =
                    auto.then(|| self.access.scheduled(lib, id, &entries, &item["triggers"]));
                let needs_trust = plan.as_ref().is_ok_and(|p| p.needs_review)
                    || automatic
                        .as_ref()
                        .is_some_and(|a| a.as_ref().is_ok_and(|p| p.needs_review));
                let problem = plan.err().or_else(|| automatic.and_then(Result::err));
                rows.push(
                    json!({"id":id,"name":item["name"],"source":row.source,"blocked":row.blocked,
                    "trusted":row.trusted(),"needsTrust":needs_trust,"enabled":auto,"problem":problem}),
                )
            }
            data["rows"] = json!(rows);
        } else if method != "macro.refreshPermissions" {
            let id = key(&params["macroId"])?;
            if !self.access.rows.contains_key(id) {
                return Err(CONFLICT.into());
            }
            let op = params["op"].as_str().ok_or(STALE)?;
            match op {
                "trust" => {
                    let p = self.access.plan(lib, id, &entries, None)?;
                    if !p.needs_review {
                        return Err(STALE.into());
                    }
                    let binding = p.binding(rev, id, op);
                    let Some(ticket) = params.get("ticket") else {
                        return self.access.issue(binding, &p);
                    };
                    self.access.consume(ticket, &binding)?;
                    self.access.trust(root, &p)?;
                }
                "revokeAutomation" => {
                    self.access
                        .revoke_automation(id, params["grantId"].as_str().ok_or(STALE)?)?;
                }
                "deny" | "revoke" | "unblock" => {
                    let row = self.access.rows.get_mut(id).ok_or(CONFLICT)?;
                    let automation = row.automation.take();
                    row.reset();
                    row.automation = automation.map(automation::Grant::revoked);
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
