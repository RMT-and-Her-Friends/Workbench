//! A timer is authorized for one saved call graph and a fixed pair of
//! directories per archive action. A prepared approval never grants trust.
use super::automation_status::ArchiveStep;
use super::*;
use std::borrow::Cow;
use std::time::Duration;

const SCOPE_CHANGED: &str =
    "定时归档的任务、时间、目录或执行提供方已变化，请在触发器中重新核对自动化范围。";
const EXPIRED: &str = "归档确认已失效，请重新核对。";
const TTL: Duration = Duration::from_secs(180);

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::macros) struct Grant {
    digest: String,
    // A later confirmation of the same directories cannot revive old work.
    pub(super) instance: String,
    // Older grants only have a digest. Never reconstruct their original
    // scope from today's (potentially edited) library.
    #[serde(default)]
    pub(super) summary: Vec<String>,
    #[serde(default)]
    pub(super) steps: Vec<ArchiveStep>,
    #[serde(default)]
    pub(super) revoked: bool,
    // A timer approved before script support never permits an on-demand run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    headless: bool,
}

impl Grant {
    pub(super) fn revoked(mut self) -> Self {
        self.revoked = true;
        self
    }
}

pub(super) struct Proposal {
    at: Instant,
    revision: String,
    owner: String,
    digest: String,
    approved: bool,
    headless: bool,
}

fn directory(value: &Value) -> Result<&str, String> {
    let path = value
        .as_str()
        .ok_or("归档目录必须是固定的本机绝对路径，不能使用变量。")?;
    rmt_local_path::validate_path(path, true)?;
    let probe = Path::new(path).join("archive.txt");
    rmt_local_path::validate_mutation(probe.to_str().ok_or(STALE)?)?;
    Ok(path)
}

fn checked_lines(rows: Vec<String>) -> Result<Vec<String>, String> {
    let mut lines = vec![];
    for row in rows {
        if row
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        {
            return Err("确认内容含不可显示字符，请检查任务名和目录。".into());
        }
        for chunk in row.chars().collect::<Vec<_>>().chunks(180) {
            lines.push(chunk.iter().collect::<String>());
        }
    }
    if lines.len() > 40 || lines.join("\n").len() > 8192 {
        return Err("自动化范围过大，无法完整确认，请拆分任务。".into());
    }
    Ok(lines)
}

fn schedule_description(rule: &Value) -> Result<String, String> {
    if rule["kind"] == "interval" {
        let mut line = format!("间隔 · 每 {} 秒", rule["seconds"].as_u64().ok_or(STALE)?);
        for (key, label) in [("startAt", "开始"), ("endAt", "截止")] {
            if let Some(value) = rule.get(key) {
                let at = jiff::Timestamp::from_millisecond(value.as_i64().ok_or(STALE)?)
                    .map_err(|_| STALE)?;
                line.push_str(&format!(" · {label} {at}（UTC）"));
            }
        }
        return Ok(line);
    }
    let repeat = match rule["kind"].as_str() {
        Some("daily") => "daily",
        Some("schedule") => rule["repeat"].as_str().ok_or(STALE)?,
        _ => return Err("定时归档只支持间隔和定时规则，其他触发条件请单独核对。".into()),
    };
    let when = match repeat {
        "daily" => "每天".to_owned(),
        "once" => format!("仅 {} 当天", rule["date"].as_str().ok_or(STALE)?),
        "weekly" => {
            let days = rule["weekdays"]
                .as_array()
                .ok_or(STALE)?
                .iter()
                .map(|day| {
                    let n = day.as_u64().filter(|n| (1..=7).contains(n)).ok_or(STALE)?;
                    Ok(["一", "二", "三", "四", "五", "六", "日"][n as usize - 1])
                })
                .collect::<Result<Vec<_>, &str>>()?;
            format!("每周{}", days.join("、"))
        }
        "monthly" if rule["day"] == "last" => "每月最后一天".to_owned(),
        "monthly" => format!("每月 {} 日", rule["day"].as_u64().ok_or(STALE)?),
        _ => return Err(STALE.into()),
    };
    let mut line = format!("{when} {}（本地时间）", rule["time"].as_str().ok_or(STALE)?);
    for (key, label) in [("startDate", "开始"), ("endDate", "截止")] {
        if let Some(date) = rule[key].as_str() {
            line.push_str(&format!(" · {label} {date}"));
        }
    }
    Ok(line)
}

// The trigger editor saves the macro's own limit in the same write. Bind
// the preview to that draft without modifying the active library.
fn preview_library<'a>(lib: &'a Value, id: &str, params: &Value) -> Result<Cow<'a, Value>, String> {
    let mut preview = Cow::Borrowed(lib);
    if params["headless"] == true
        && let Some(limit) = params.get("maxRunSeconds")
    {
        if !limit.is_null() {
            triggers::runtime_limit(params)?;
        }
        let task = macros(lib).find(|(key, _)| *key == id).ok_or(STALE)?.1;
        if task["maxRunSeconds"] != *limit {
            let item = preview.to_mut()["items"]
                .as_array_mut()
                .ok_or(STALE)?
                .iter_mut()
                .find(|item| item["id"] == id)
                .ok_or(STALE)?;
            if limit.is_null() {
                item.as_object_mut().ok_or(STALE)?.remove("maxRunSeconds");
            } else {
                item["maxRunSeconds"] = limit.clone();
            }
        }
    }
    Ok(preview)
}

impl Plan {
    // Examine only executable steps, including probes and nested calls. Other
    // providers need their own target and disclosure checks before admission.
    pub(super) fn bind_directories(
        &mut self,
        lib: &Value,
        entries: &[Entry],
    ) -> Result<Vec<String>, String> {
        let mut rows = Vec::new();
        for (owner, item) in macros(lib).filter(|(id, _)| self.owners.contains(*id)) {
            let mut steps = vec![];
            plan::steps(&item["steps"], &mut steps);
            for node in steps {
                match node["kind"].as_str() {
                    Some("call") => {
                        let child = node["macroId"].as_str().ok_or(STALE)?;
                        let name = macros(lib).find(|(id, _)| *id == child).ok_or(STALE)?.1["name"]
                            .as_str()
                            .ok_or(STALE)?;
                        rows.push(format!("调用链　{owner} → 子宏「{name}」({child})"));
                        continue;
                    }
                    Some("tool" | "flow") => {}
                    Some("target" | "task") => {
                        return Err("定时归档无法限定额外的执行目标，请将其拆分为独立任务。".into());
                    }
                    _ => continue,
                }
                let spec = &entries
                    .iter()
                    .find(|e| {
                        ["plugin", "server", "rawName"]
                            .iter()
                            .all(|k| e.spec[*k] == node[*k])
                    })
                    .ok_or(STALE)?
                    .spec;
                if spec["plugin"] != "rmt-files"
                    || spec["server"] != "files"
                    || spec["rawName"] != "archive_files"
                    || spec["group"] != "files"
                {
                    let receiver = automation_status::receiver(node);
                    return Err(format!(
                        "定时归档包含额外工具 {} / {}，目标或外发接收方「{receiver}」需单独核对，请拆分任务。",
                        spec["plugin"], spec["rawName"]
                    ));
                }
                if spec["localOnly"] != true || spec["readOnly"] != false {
                    return Err("无法核实归档工具的本机写入范围，请检查执行提供方。".into());
                }
                let stamp = spec["sourceStamp"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(STALE)?;
                if !node["definition"].is_string()
                    || node["definition"] != spec["macroDefinition"]
                    || !spec["definition"].is_string()
                {
                    return Err("归档步骤未绑定或定义已变化，请先核对宏工具。".into());
                }
                let args = &node["args"];
                let from = directory(&args["path"])?;
                let to = directory(&args["destination"])?;
                if from == to || args.as_object().is_none_or(|a| a.len() != 2) {
                    return Err("请指定两个不同的固定目录。".into());
                }
                self.approved_args
                    .entry(identity(spec))
                    .or_default()
                    .insert(hash(args));
                self.archive_steps
                    .push(ArchiveStep::reviewed(owner, node, spec));
                rows.push(format!(
                    "执行提供方　{owner} → rmt-files / files / archive_files　安装指纹 {stamp}"
                ));
                rows.push(format!("读取并移出　{from}"));
                rows.push(format!("同名移入并写入　{to}"));
            }
        }
        if self.approved_args.is_empty() || self.approved_args.len() != self.tools.len() {
            return Err(SCOPE_CHANGED.into());
        }
        Ok(rows)
    }

    pub(super) fn guard_arguments(&self, entry: &mut Entry) {
        if let Some(allowed) = self.approved_args.get(&identity(&entry.spec)) {
            let allowed = allowed.clone();
            let invoke = entry.invoke.clone();
            entry.invoke = Arc::new(move |args, dispatch| {
                if !allowed.contains(&hash(&args)) {
                    return Err(crate::domain::CallError::Changed);
                }
                invoke(args, dispatch)
            });
        }
    }

    fn automation(
        &mut self,
        lib: &Value,
        id: &str,
        entries: &[Entry],
        ts: &Value,
        headless: bool,
    ) -> Result<(String, Vec<String>), String> {
        if self.needs_review {
            return Err(REVIEW.into());
        }
        if !self.archive || !enabled(ts) {
            return Err(SCOPE_CHANGED.into());
        }
        let task = macros(lib).find(|(k, _)| *k == id).ok_or(STALE)?.1;
        let name = task["name"].as_str().ok_or(STALE)?;
        let mut summary = vec![format!("任务　{name} ({id}) · 宏服务自动执行")];
        if headless {
            let override_seconds = triggers::runtime_limit(triggers::headless_rule(ts)?)?;
            let seconds = super::super::control::limit(lib, id, override_seconds);
            let source = if override_seconds.is_some() {
                "定时规则覆盖"
            } else {
                "宏设置"
            };
            let duration = if seconds == 0 {
                "不限".to_owned()
            } else {
                format!("{seconds} 秒")
            };
            summary.push("允许无界面脚本随时按本次确认的范围启动任务，使用已保存的定时参数和运行时限，不受定时时刻限制。".into());
            summary.push(format!("最长运行时间　{duration}（{source}）"));
        }
        for t in ts
            .as_array()
            .ok_or(STALE)?
            .iter()
            .filter(|t| t["enabled"] == true)
        {
            summary.push(format!("触发　{}", schedule_description(t)?));
        }
        summary.extend(self.bind_directories(lib, entries)?);
        summary.push(
            "仅移动来源本层的常见数据文件，不递归、不覆盖。每批最多 100 个文件，共 64 MiB。".into(),
        );
        summary.push("外发接收方　无。仅在本机同一卷内移动，范围内不逐文件询问。".into());
        for (key, item) in macros(lib).filter(|(key, _)| self.owners.contains(*key)) {
            self.scope
                .insert(hash(&(key, &item["name"], &item["steps"])));
            if headless {
                // Also pin the action's linked presets and fallback time limit.
                self.scope.insert(hash(&(
                    "headless",
                    key,
                    &item["action"],
                    &item["maxRunSeconds"],
                )));
            }
        }
        self.scope.insert(hash(&("schedule", ts)));
        Ok((
            hash(&(id, &self.scope, &self.approved_args)),
            checked_lines(summary)?,
        ))
    }
}

impl Ledger {
    fn headless_grant(&self, id: &str) -> Option<&Grant> {
        self.rows.get(id)?.automation.as_ref().filter(|grant| {
            self.valid && grant.headless && !grant.revoked && !grant.instance.is_empty()
        })
    }

    pub(in crate::macros) fn check_headless(&self, id: &str, grant_id: &str) -> Result<(), String> {
        if self
            .headless_grant(id)
            .is_some_and(|grant| grant.instance == grant_id)
        {
            return Ok(());
        }
        Err("缺少有效的无界面启动授权，请在桌面核对归档范围并明确允许脚本启动。".into())
    }

    pub(super) fn scheduled(
        &self,
        lib: &Value,
        id: &str,
        entries: &[Entry],
        ts: &Value,
    ) -> Result<Plan, String> {
        let grant = self.rows.get(id).and_then(|row| row.automation.as_ref());
        if grant.is_some_and(|g| g.revoked) {
            return Err("已撤销自动归档授权，请在触发器中重新核对自动化范围。".into());
        }
        let mut plan = self.plan(lib, id, entries, Some(ts))?;
        if plan.archive || grant.is_some() {
            let (digest, _) =
                plan.automation(lib, id, entries, ts, grant.is_some_and(|g| g.headless))?;
            if grant.map(|g| &g.digest) != Some(&digest) {
                return Err(SCOPE_CHANGED.into());
            }
        }
        Ok(plan)
    }

    pub(in crate::macros) fn take_automation(
        &mut self,
        root: &Path,
        params: &Value,
        entries: &[Entry],
    ) -> Result<(String, Grant), String> {
        self.check(root)?;
        let proposal = self
            .automation
            .remove(params["automationTicket"].as_str().ok_or(EXPIRED)?)
            .ok_or(EXPIRED)?;
        if !proposal.approved
            || proposal.at.elapsed() >= TTL
            || params["revision"] != proposal.revision
        {
            return Err(EXPIRED.into());
        }
        let lib = &params["library"];
        super::super::validate(lib)?;
        let id = &proposal.owner;
        let ts = &macros(lib).find(|(k, _)| *k == id).ok_or(STALE)?.1["triggers"];
        let mut p = self.plan(lib, id, entries, Some(ts))?;
        let (digest, summary) = p.automation(lib, id, entries, ts, proposal.headless)?;
        if proposal.digest != digest {
            return Err(SCOPE_CHANGED.into());
        }
        Ok((
            proposal.owner,
            Grant {
                digest,
                instance: storage::unique(),
                summary,
                steps: p.archive_steps,
                revoked: false,
                headless: proposal.headless,
            },
        ))
    }

    pub(in crate::macros) fn grant_automation(&mut self, id: &str, scope: Grant) {
        if let Some(row) = self.rows.get_mut(id) {
            row.automation = Some(scope);
        }
    }

    pub(super) fn revoke_automation(&mut self, id: &str, instance: &str) -> Result<(), String> {
        let grant = self
            .rows
            .get_mut(id)
            .and_then(|row| row.automation.as_mut())
            .filter(|grant| grant.instance == instance && !grant.revoked)
            .ok_or(STALE)?;
        grant.revoked = true;
        self.automation.retain(|_, pending| pending.owner != id);
        Ok(())
    }
}

impl Permit {
    pub(in crate::macros) fn for_automation(&self, owner: &str, instance: &str) -> bool {
        self.launch
            .as_ref()
            .and_then(|l| l.archive.as_ref())
            .is_some_and(|(id, grant)| id == owner && grant.instance == instance)
    }

    #[cfg(test)]
    pub(in crate::macros) fn test_automation(owner: &str, grant_id: &str) -> Self {
        Self {
            automatic: true,
            launch: Some(Arc::new(LaunchScope {
                root: Default::default(),
                stamp: String::new(),
                storage_id: String::new(),
                scope: Scope::new(),
                archive: Some((
                    owner.into(),
                    Grant {
                        instance: grant_id.into(),
                        ..Grant::default()
                    },
                )),
            })),
            ..Default::default()
        }
    }
    // A parent can already be running (or waiting on a child) when the user
    // disables its timer. Check the persisted grant at the actual call too.
    pub(super) fn guard_archive(&self, entries: &mut [Entry]) {
        let Some(launch) = self.launch.as_ref().filter(|l| l.archive.is_some()) else {
            return;
        };
        for entry in entries {
            let original = Arc::clone(launch);
            let owners = self.owners.clone();
            let invoke = entry.invoke.clone();
            entry.invoke = Arc::new(move |args, dispatch| {
                if !original.archive_current(&owners).unwrap_or(false) {
                    return Err(crate::domain::CallError::Changed);
                }
                invoke(args, dispatch)
            });
        }
    }
}
impl LaunchScope {
    fn archive_current(&self, owners: &BTreeSet<String>) -> Result<bool, String> {
        let (id, expected) = self.archive.as_ref().ok_or(STALE)?;
        let bytes = read(&self.root)?.ok_or(INVALID)?;
        let doc: Document<String, Rows> = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if doc.version != 2
            || doc.provider_stamp != self.stamp
            || doc.storage_id.as_ref() != Some(&self.storage_id)
            || doc.rows.get(id).and_then(|row| row.automation.as_ref()) != Some(expected)
        {
            return Ok(false);
        }
        let lib = super::super::library::Book::latest(&self.root)?;
        let mut seen = 0;
        for (owner, item) in macros(&lib).filter(|(owner, _)| owners.contains(*owner)) {
            let row = doc.rows.get(owner).ok_or(STALE)?;
            if !row.trusted()
                || row.content != hash(item)
                || !self.scope.contains(&hash(&(owner, &row.generation)))
                || !self
                    .scope
                    .contains(&hash(&(owner, &item["name"], &item["steps"])))
                || (owner == id && !self.scope.contains(&hash(&("schedule", &item["triggers"]))))
            {
                return Ok(false);
            }
            seen += 1;
        }
        Ok(seen == owners.len() && read(&self.root)?.as_deref() == Some(bytes.as_slice()))
    }
}

impl Manager {
    pub(in crate::macros) fn headless_plans(&self) -> Value {
        let Some(lib) = self.book.current() else {
            return json!([]);
        };
        Value::Array(
            macros(lib)
                .filter_map(|(id, item)| {
                    let grant = self.access.headless_grant(id)?;
                    Some(json!({"macroId":id, "grantId":grant.instance, "name":item["name"]}))
                })
                .collect(),
        )
    }

    pub(in crate::macros) fn automation_request(
        &mut self,
        root: &Path,
        registry: &Arc<Registry>,
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        self.access.check(root)?;
        self.access.automation.retain(|_, p| p.at.elapsed() < TTL);
        let ticket = rmt_runtime::token().map_err(|_| STALE)?;
        if method == "macro.commitAutomation" {
            let mut proposal = self
                .access
                .automation
                .remove(params["ticket"].as_str().ok_or(EXPIRED)?)
                .ok_or(EXPIRED)?;
            if proposal.approved || proposal.revision != self.book.revision() {
                return Err(EXPIRED.into());
            }
            proposal.approved = true;
            self.access.automation.insert(ticket.clone(), proposal);
            return Ok(json!({"automationTicket":ticket}));
        }
        if self.access.automation.len() >= 64 {
            return Err("请稍后重新核对自动化范围。".into());
        }
        let revision = params["revision"].as_str().ok_or(CONFLICT)?;
        self.book.program(root, revision)?;
        let lib = self.book.current().ok_or(CONFLICT)?;
        let id = key(&params["macroId"])?;
        let entries = registry.macro_entries();
        let ts = &params["triggers"];
        triggers::bindings(&json!({"items":[{"kind":"macro","id":id,"triggers":ts}]}))?;
        let preview = preview_library(lib, id, params)?;
        let mut p = self.access.plan(&preview, id, &entries, Some(ts))?;
        let headless = params["headless"] == true;
        let (digest, summary) = p.automation(&preview, id, &entries, ts, headless)?;
        self.access.automation.insert(
            ticket.clone(),
            Proposal {
                at: Instant::now(),
                revision: revision.into(),
                owner: id.into(),
                digest,
                approved: false,
                headless,
            },
        );
        Ok(
            json!({"review":{"ticket":ticket,"summary":summary},"headlessAvailable":triggers::headless_rule(ts).is_ok()}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn temp_root() -> std::path::PathBuf {
        // Windows CI may return an 8.3 alias for TEMP. Both the tool and
        // the macro library validate full paths.
        dunce::canonicalize(std::env::temp_dir()).unwrap()
    }

    fn fixture() -> (Value, Ledger, Entry) {
        let root = temp_root().join("archive-case");
        let mut ledger = Ledger::default();
        for id in ["parent", "child"] {
            ledger.rows.insert(
                id.into(),
                Row {
                    trusted: true,
                    generation: storage::unique(),
                    ..Default::default()
                },
            );
        }
        let lib = json!({"version":1,"items":[
          {"kind":"macro","id":"parent","name":"定时整理","steps":[
            {"id":"one","kind":"call","macroId":"child","args":{}}],
            "triggers":[{"kind":"daily","id":"timer","time":"20:00","enabled":true}]},
          {"kind":"macro","id":"child","name":"整理文件","steps":[
            {"id":"move","kind":"tool","plugin":"rmt-files","server":"files","rawName":"archive_files","definition":"macro-v1",
             "args":{"path":root.join("downloads"),"destination":root.join("sorted")}}]}
        ]});
        let tool = Entry {
            spec: json!({"plugin":"rmt-files","server":"files","rawName":"archive_files","group":"files",
                "definition":"complete","macroDefinition":"macro-v1","sourceStamp":"files-v1","approval":true,
                "localOnly":true,"readOnly":false}),
            remember: None,
            invoke: Arc::new(|_, _| Ok(json!(true))),
        };
        (lib, ledger, tool)
    }

    fn prepare(
        lib: &Value,
        ledger: &Ledger,
        tool: &Entry,
    ) -> Result<(String, Vec<String>), String> {
        let entries = std::slice::from_ref(tool);
        let ts = &lib["items"][0]["triggers"];
        ledger
            .plan(lib, "parent", entries, Some(ts))?
            .automation(lib, "parent", entries, ts, false)
    }

    #[test]
    fn headless_review_binds_the_draft_macro_limit_and_displays_the_effective_limit() {
        let (mut lib, ledger, tool) = fixture();
        let entries = std::slice::from_ref(&tool);
        lib["items"][0]["maxRunSeconds"] = json!(30);
        let review = |library: &Value, ts: &Value| {
            ledger
                .plan(library, "parent", entries, Some(ts))
                .unwrap()
                .automation(library, "parent", entries, ts, true)
                .unwrap()
        };
        let ts = &lib["items"][0]["triggers"];
        let preview = |value: Value| {
            preview_library(
                &lib,
                "parent",
                &json!({"headless":true,"maxRunSeconds":value}),
            )
        };
        let draft = preview(json!(60)).unwrap();
        let (digest, summary) = review(&draft, ts);
        assert!(summary.contains(&"最长运行时间　60 秒（宏设置）".to_owned()));
        assert_eq!(lib["items"][0]["maxRunSeconds"], 30);
        assert_ne!(digest, review(&lib, ts).0);
        let mut saved = lib.clone();
        saved["items"][0]["maxRunSeconds"] = json!(60);
        assert_eq!(digest, review(&saved, ts).0);

        let cleared = preview(Value::Null).unwrap();
        assert!(cleared["items"][0].get("maxRunSeconds").is_none());
        assert!(
            review(&cleared, ts)
                .1
                .contains(&"最长运行时间　不限（宏设置）".to_owned())
        );
        let mut timer = ts.clone();
        timer[0]["maxRunSeconds"] = json!(12);
        assert!(
            review(&draft, &timer)
                .1
                .contains(&"最长运行时间　12 秒（定时规则覆盖）".to_owned())
        );
        assert_ne!(review(&draft, &timer).0, review(&cleared, &timer).0);
        for invalid in [json!(-1), json!(604801), json!("60")] {
            assert!(preview(invalid).is_err());
        }
        let unchanged = preview_library(&lib, "parent", &json!({"headless":true})).unwrap();
        assert_eq!(unchanged["items"][0]["maxRunSeconds"], 30);
    }

    #[test]
    fn headless_start_needs_a_separate_review_for_one_timer_and_its_current_grant() {
        let (lib, mut ledger, tool) = fixture();
        let entries = std::slice::from_ref(&tool);
        let ts = &lib["items"][0]["triggers"];
        let (timer, _) = prepare(&lib, &ledger, &tool).unwrap();
        ledger.valid = true;
        let grant: Grant =
            serde_json::from_value(json!({"instance":"old","digest":timer})).unwrap();
        ledger.grant_automation("parent", grant);
        assert!(ledger.scheduled(&lib, "parent", entries, ts).is_ok());
        assert!(ledger.check_headless("parent", "old").is_err());

        let mut plan = ledger.plan(&lib, "parent", entries, Some(ts)).unwrap();
        let (digest, summary) = plan.automation(&lib, "parent", entries, ts, true).unwrap();
        assert_ne!(digest, timer);
        assert!(summary.join("\n").contains("无界面脚本随时"));
        let mut additional = ts[0].clone();
        additional["id"] = json!("another");
        assert!(
            plan.automation(&lib, "parent", entries, &json!([ts[0], additional]), true)
                .is_err()
        );
        ledger.grant_automation(
            "parent",
            Grant {
                instance: "approved".into(),
                digest,
                headless: true,
                ..Grant::default()
            },
        );
        assert!(ledger.check_headless("parent", "old").is_err());
        assert!(ledger.check_headless("parent", "approved").is_ok());
        assert!(ledger.scheduled(&lib, "parent", entries, ts).is_ok());
        for (key, value) in [
            ("maxRunSeconds", json!(60)),
            ("action", json!({"presets":[]})),
        ] {
            let mut changed = lib.clone();
            changed["items"][0][key] = value;
            assert!(ledger.scheduled(&changed, "parent", entries, ts).is_err());
        }
        ledger.revoke_automation("parent", "approved").unwrap();
        assert!(ledger.check_headless("parent", "approved").is_err());
    }

    #[test]
    fn a_paused_headless_plan_never_reaches_admission_and_revocation_hides_it() {
        let (lib, mut ledger, _) = fixture();
        let root = temp_root().join(storage::unique());
        std::fs::create_dir_all(root.join("macros")).unwrap();
        std::fs::write(
            root.join("macros/library.json"),
            serde_json::to_vec(&lib).unwrap(),
        )
        .unwrap();
        ledger.valid = true;
        ledger.grant_automation(
            "parent",
            Grant {
                instance: "grant".into(),
                headless: true,
                ..Grant::default()
            },
        );
        let mut manager = Manager {
            access: ledger,
            ..Default::default()
        };
        manager.book.open(&root, None).unwrap();
        assert_eq!(
            manager.headless_plans(),
            json!([{"macroId":"parent","grantId":"grant","name":"定时整理"}])
        );
        manager.triggers.pause(true, false);
        let registry = Arc::new(Registry::open(&root));
        let error = manager
            .start_headless(
                &root,
                &registry,
                "run",
                "parent",
                "grant",
                Arc::new(|_, _| true),
                &mut |_| panic!("paused plan was admitted"),
            )
            .unwrap_err();
        assert!(error.contains("暂停"));
        manager.access.revoke_automation("parent", "grant").unwrap();
        assert_eq!(manager.headless_plans(), json!([]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn archive_trust_does_not_grant_a_timer_and_actual_arguments_stay_bound() {
        let (lib, mut ledger, tool) = fixture();
        let plan = |l: &Ledger, v: &Value, t: &Entry| {
            l.scheduled(
                v,
                "parent",
                std::slice::from_ref(t),
                &v["items"][0]["triggers"],
            )
        };
        assert!(plan(&ledger, &lib, &tool).is_err());
        let (digest, summary) = prepare(&lib, &ledger, &tool).unwrap();
        for part in [
            "20:00",
            "子宏",
            "整理文件",
            "archive_files",
            "downloads",
            "sorted",
            "外发接收方",
        ] {
            assert!(summary.join("\n").contains(part));
        }
        ledger.grant_automation(
            "parent",
            Grant {
                digest,
                instance: storage::unique(),
                ..Grant::default()
            },
        );
        let p = plan(&ledger, &lib, &tool).unwrap();
        let mut entries = vec![tool.clone()];
        p.restrict(&mut entries);
        let stop = AtomicBool::new(false);
        let mut args = lib["items"][1]["steps"][0]["args"]
            .as_object()
            .unwrap()
            .clone();
        assert!(entries[0].call(args.clone(), &stop).is_ok());
        args.insert("destination".into(), json!("different"));
        assert!(matches!(
            entries[0].call(args, &stop),
            Err(crate::domain::CallError::Changed)
        ));
        for field in ["sourceStamp", "definition", "macroDefinition"] {
            let mut other = tool.clone();
            other.spec[field] = json!("replaced");
            assert!(plan(&ledger, &lib, &other).is_err());
        }
        let mut later = lib.clone();
        later["items"][0]["triggers"][0]["time"] = json!("20:01");
        assert!(plan(&ledger, &later, &tool).is_err());
        ledger.rows.get_mut("child").unwrap().reset();
        assert!(plan(&ledger, &lib, &tool).is_err());
    }

    #[test]
    fn blocked_archive_locates_the_changed_step_without_copying_request_contents() {
        let (lib, mut ledger, tool) = fixture();
        let entries = std::slice::from_ref(&tool);
        let ts = &lib["items"][0]["triggers"];
        let mut p = ledger.plan(&lib, "parent", entries, Some(ts)).unwrap();
        let (digest, summary) = p.automation(&lib, "parent", entries, ts, false).unwrap();
        ledger.grant_automation(
            "parent",
            Grant {
                digest,
                summary: summary.clone(),
                steps: p.archive_steps,
                instance: storage::unique(),
                revoked: false,
                headless: false,
            },
        );
        let blocked = |library: &Value, providers: &[Entry]| {
            let Err(reason) = ledger.scheduled(library, "parent", providers, ts) else {
                panic!("changed archive was admitted")
            };
            let status = ledger
                .automation_status(library, "parent", providers, Some(&reason))
                .unwrap();
            assert_eq!(status["original"], json!(summary));
            assert_eq!(status["blocked"], true);
            assert_eq!(status["ownerId"], "child");
            status
        };
        let mut other = tool.clone();
        other.spec["sourceStamp"] = json!("files-v2");
        for providers in [std::slice::from_ref(&other), &[]] {
            let status = blocked(&lib, providers);
            assert_eq!(status["nodeId"], "move");
            assert!(status["change"].as_str().unwrap().contains("提供方"));
        }
        let mut edited = lib.clone();
        edited["items"][1]["steps"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "id":"send","kind":"tool","plugin":"network","server":"http","rawName":"post",
                "args":{"url":"https://example.invalid/private?key=private","body":"private"}
            }));
        let status = blocked(&edited, entries);
        assert_eq!(status["nodeId"], "send");
        assert!(
            status["change"]
                .as_str()
                .unwrap()
                .contains("example.invalid")
        );
        assert!(!status.to_string().contains("private"));
        edited["items"][1]["steps"][1]["args"]["url"] = json!("https://private@example.invalid/");
        assert!(!blocked(&edited, entries).to_string().contains("private"));
        ledger.rows.get_mut("child").unwrap().blocked = true;
        let reason = ledger.scheduled(&lib, "parent", entries, ts).err().unwrap();
        let status = ledger
            .automation_status(&lib, "parent", entries, Some(&reason))
            .unwrap();
        assert_eq!(status["ownerId"], "parent");
        assert_eq!(status["nodeId"], "one");
    }

    #[test]
    fn background_start_notifies_once_even_if_the_tool_is_missing_before_ready() {
        let (lib, ledger, _) = fixture();
        let root = temp_root().join(storage::unique());
        std::fs::create_dir_all(root.join("macros")).unwrap();
        std::fs::write(
            root.join("macros/library.json"),
            serde_json::to_vec(&lib).unwrap(),
        )
        .unwrap();
        let mut manager = Manager {
            access: ledger,
            ..Default::default()
        };
        manager.access.valid = true;
        manager.book.open(&root, None).unwrap();
        manager.refresh_schedule(&[]).unwrap();
        assert_eq!(
            manager.triggers.status()["automations"]["parent"]["blocked"],
            true
        );
        let registry = Arc::new(Registry::open(&root));
        let (tx, rx) = std::sync::mpsc::channel();
        let ready = json!({"revision":manager.book.revision(),"blocked":false,"gateVersion":1});
        manager
            .handle(
                &root,
                &registry,
                ("macro.ready", &ready, None),
                None,
                move |name, event| {
                    if name == "macro.triggerError" {
                        crate::contract_tests::event(name, &event);
                        tx.send(event).unwrap();
                    }
                    true
                },
            )
            .unwrap();
        manager.refresh_schedule(&[]).unwrap();
        assert_eq!(rx.try_recv().unwrap()["macroId"], "parent");
        assert!(rx.try_recv().is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn archive_admission_is_one_shot_and_disabling_does_not_revive_a_prior_dispatch() {
        let (lib, mut ledger, tool) = fixture();
        let root = temp_root().join(storage::unique());
        std::fs::create_dir_all(root.join("macros")).unwrap();
        std::fs::write(
            root.join("macros/library.json"),
            serde_json::to_vec(&lib).unwrap(),
        )
        .unwrap();
        ledger.stamp = "a".repeat(64);
        ledger.storage_id = "b".repeat(64);
        ledger.valid = true;
        for (id, item) in macros(&lib) {
            ledger.rows.get_mut(id).unwrap().content = hash(item);
        }
        let (digest, _) = prepare(&lib, &ledger, &tool).unwrap();
        let proposal = || Proposal {
            at: Instant::now(),
            revision: "r1".into(),
            owner: "parent".into(),
            digest: digest.clone(),
            approved: true,
            headless: false,
        };
        let params = json!({"library":lib,"automationTicket":"one","revision":"r1"});
        let entries = std::slice::from_ref(&tool);
        ledger.automation.insert(
            "one".into(),
            Proposal {
                approved: false,
                ..proposal()
            },
        );
        assert!(ledger.take_automation(&root, &params, entries).is_err());
        ledger.automation.insert("one".into(), proposal());
        let mut changed = params.clone();
        changed["library"]["items"][0]["triggers"][0]["time"] = json!("20:01");
        assert!(ledger.take_automation(&root, &changed, entries).is_err());
        assert!(ledger.take_automation(&root, &params, entries).is_err());
        ledger.automation.insert("one".into(), proposal());
        let (id, scope) = ledger.take_automation(&root, &params, entries).unwrap();
        assert!(ledger.take_automation(&root, &params, entries).is_err());
        ledger.grant_automation(&id, scope);
        ledger.save(&root).unwrap();
        let mut reopened = Ledger::for_provider(ledger.stamp.clone(), ledger.storage_id.clone());
        reopened
            .reconcile(&root, &lib, "macro.open", &Value::Null, None)
            .unwrap();
        let p = reopened
            .scheduled(&lib, &id, entries, &lib["items"][0]["triggers"])
            .unwrap();
        let original = LaunchScope {
            root: root.clone(),
            stamp: ledger.stamp,
            storage_id: ledger.storage_id,
            scope: p.scope,
            archive: Some((id.clone(), reopened.rows[&id].automation.clone().unwrap())),
        };
        assert!(original.archive_current(&p.owners).unwrap());
        let (_, prior) = original.archive.as_ref().unwrap();
        reopened.automation.insert("pending".into(), proposal());
        assert!(reopened.revoke_automation(&id, "outdated").is_err());
        assert!(reopened.automation.contains_key("pending"));
        reopened.revoke_automation(&id, &prior.instance).unwrap();
        reopened.save(&root).unwrap();
        assert!(!reopened.automation.contains_key("pending"));
        assert!(!original.archive_current(&p.owners).unwrap());
        assert!(
            !reopened
                .plan(&lib, &id, entries, None)
                .unwrap()
                .needs_review
        );
        assert!(
            reopened
                .scheduled(&lib, &id, entries, &lib["items"][0]["triggers"])
                .is_err()
        );
        let status = reopened
            .automation_status(&lib, &id, entries, Some(&"已撤销".into()))
            .unwrap();
        assert_eq!(status["revoked"], true);
        assert_eq!(status["original"], json!(prior.summary));
        let mut disabled = lib.clone();
        disabled["items"][0]["triggers"][0]["enabled"] = json!(false);
        reopened
            .reconcile(&root, &disabled, "macro.put", &Value::Null, Some(&lib))
            .unwrap();
        assert!(reopened.rows[&id].automation.is_none());
        reopened
            .reconcile(&root, &lib, "macro.put", &Value::Null, Some(&disabled))
            .unwrap();
        reopened.grant_automation(
            &id,
            Grant {
                digest,
                instance: storage::unique(),
                ..Grant::default()
            },
        );
        reopened.save(&root).unwrap();
        assert!(!original.archive_current(&p.owners).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn archive_rejects_prompt_unbound_dynamic_and_unverified_destinations() {
        let (lib, ledger, mut tool) = fixture();
        tool.spec["strict"] = json!(true);
        assert!(
            prepare(&lib, &ledger, &tool)
                .unwrap_err()
                .contains("逐次询问")
        );
        tool.spec["strict"] = json!(false);
        let mut change = lib.clone();
        change["items"][1]["steps"][0]["definition"] = Value::Null;
        assert!(
            prepare(&change, &ledger, &tool)
                .unwrap_err()
                .contains("未绑定")
        );
        for value in [
            json!({"$var":"dest"}),
            json!("relative"),
            json!("../outside"),
        ] {
            let mut changed = lib.clone();
            changed["items"][1]["steps"][0]["args"]["destination"] = value;
            assert!(prepare(&changed, &ledger, &tool).is_err());
        }
        let mut extra = tool.clone();
        extra.spec["rawName"] = json!("send");
        extra.spec["plugin"] = json!("network");
        let mut changed = lib.clone();
        changed["items"][0]["steps"]
            .as_array_mut()
            .unwrap()
            .push(json!({
           "id":"external","kind":"tool","plugin":"network","server":"files","rawName":"send",
           "args":{"url":"https://example.invalid"}}));
        let entries = [tool, extra];
        let ts = &changed["items"][0]["triggers"];
        let mut plan = ledger.plan(&changed, "parent", &entries, Some(ts)).unwrap();
        assert!(
            plan.automation(&changed, "parent", &entries, ts, false)
                .unwrap_err()
                .contains("example.invalid")
        );
    }
}
