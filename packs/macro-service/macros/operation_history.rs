//! A local index into the host's operation receipts. Each run has one writer.
//! Publish the attempt before dispatch, then append its observation, if any.
//! A missing final line cannot turn an interrupted write into a safe retry.
use super::{access::Ledger, library};
use crate::domain::{DispatchEvidence, Effect};
use rmt_runtime::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const FAILED: &str = "无法保存或核对本机操作记录，请检查宏服务资料目录。";
const KEEP: usize = 128;
const MAX_LINE: usize = 4096;
const RETENTION: Duration = Duration::from_secs(30 * 86400);
static FILES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub(super) fn digest(value: &Value) -> String {
    crate::plugins::digest(&serde_json::to_vec(value).expect("JSON value"))
}

fn binding(stamp: &str, storage: &str, run: &str) -> String {
    digest(&json!([1, stamp, storage, run]))
}

fn directory(root: &Path) -> PathBuf {
    root.join("macros").join("operation-history")
}

pub(super) fn check_new(
    root: &Path,
    run: &str,
    (stamp, storage): (&str, &str),
) -> Result<(), String> {
    let key = binding(stamp, storage, run);
    if directory(root)
        .join(format!("{key}.jsonl"))
        .try_exists()
        .map_err(|_| FAILED)?
    {
        return Err("此运行编号仍有关联的操作记录，请使用新编号。".into());
    }
    Ok(())
}

fn files(root: &Path) -> Result<Vec<(SystemTime, PathBuf)>, &'static str> {
    let dir = directory(root);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    if dunce::canonicalize(&dir).as_ref().ok() != Some(&dir) {
        return Err(FAILED);
    }
    let mut files = Vec::new();
    for item in fs::read_dir(dir).map_err(|_| FAILED)? {
        let path = item.map_err(|_| FAILED)?.path();
        if path.extension().is_some_and(|ext| ext == "jsonl")
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            && let Ok(meta) = fs::symlink_metadata(&path)
            && meta.is_file()
            && rmt_local_path::ordinary(&meta)
            && let Ok(time) = meta.modified()
        {
            files.push((time, path));
        }
    }
    files.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
    Ok(files)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    task_id: Option<String>,
    owner_id: String,
    node_id: String,
    operation_id: String,
    attempt: u32,
    plugin: String,
    server: String,
    raw_name: String,
    source_stamp: String,
    definition: String,
    macro_definition: String,
    snapshot_digest: String,
    arguments_digest: String,
    parameters: String,
    target: String,
    state: String,
    evidence: DispatchEvidence,
    effect: Effect,
}

// The key is also in the file. Moving a record between runs or service
// installations must not change which receipt the caller can look up.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    key: String,
    run: String,
    at: u64,
    record: Record,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn load(path: &Path, stamp: &str, storage_id: &str) -> Result<(String, Vec<Record>), String> {
    let data = storage::read(path, KEEP * 2 * MAX_LINE).map_err(|_| FAILED)?;
    let mut run = String::new();
    let mut rows: Vec<Record> = vec![];
    let time = now();
    for bytes in data.split_inclusive(|b| *b == b'\n') {
        // A killed process may leave a torn final observation.
        if !bytes.ends_with(b"\n") {
            break;
        }
        let line: Line = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
        if line.key != binding(stamp, storage_id, &line.run)
            || path.file_stem().and_then(|s| s.to_str()) != Some(&line.key)
        {
            return Ok(Default::default());
        }
        if time
            .checked_sub(line.at)
            .is_none_or(|age| age >= RETENTION.as_secs())
        {
            continue;
        }
        let r = line.record;
        if !r.operation_id.is_empty()
            && rows
                .last()
                .is_some_and(|old| old.operation_id == r.operation_id && old.attempt == r.attempt)
        {
            rows.pop();
        }
        run = line.run;
        rows.push(r);
    }
    Ok((run, rows))
}

pub(super) fn read(
    root: &Path,
    run_id: &str,
    stamp: &str,
    storage_id: &str,
) -> Result<Vec<Value>, String> {
    let _lock = FILES.lock().map_err(|_| FAILED)?;
    let expected = directory(root).join(format!("{}.jsonl", binding(stamp, storage_id, run_id)));
    if !files(root)?.iter().any(|(_, p)| p == &expected) {
        return Ok(vec![]);
    }
    let (_, rows) = load(&expected, stamp, storage_id)?;
    Ok(rows.into_iter().map(|row| json!(row)).collect())
}

fn matching_runs<T>(
    root: &Path,
    stamp: &str,
    storage_id: &str,
    select: impl Fn(String, &[Record]) -> Option<T>,
) -> Result<Vec<T>, String> {
    let mut runs = vec![];
    for (_, path) in files(root)?.into_iter().take(KEEP) {
        if let Ok((run, rows)) = load(&path, stamp, storage_id)
            && let Some(selected) = select(run, &rows)
        {
            runs.push(selected);
            if runs.len() == 10 {
                break;
            }
        }
    }
    Ok(runs)
}

pub(super) fn recent(root: &Path, stamp: &str, storage_id: &str) -> Result<Vec<String>, String> {
    matching_runs(root, stamp, storage_id, |run, rows| {
        rows.iter().any(|r| r.state != "success").then_some(run)
    })
}

// A blocked preflight has no run of its own. Look up earlier uses of this
// step, including successful writes, before applying the ten-run limit.
pub(super) fn step_operations(
    root: &Path,
    stamp: &str,
    storage_id: &str,
    params: &Value,
) -> Result<Value, String> {
    let owner = super::key(&params["ownerId"])?;
    let node = super::key(&params["nodeId"])?;
    let field = |k: &str| params[k].as_str().filter(|s| !s.is_empty()).ok_or(FAILED);
    let (plugin, server, name) = (field("plugin")?, field("server")?, field("rawName")?);
    let runs = matching_runs(root, stamp, storage_id, |run, rows| {
        let row = rows.iter().find(|r| {
            r.owner_id == owner
                && r.node_id == node
                && r.plugin == plugin
                && r.server == server
                && r.raw_name == name
        })?;
        let mut item = json!({"runId":run});
        if let Some(id) = &row.task_id {
            item["taskId"] = json!(id);
        }
        Some(item)
    })?;
    Ok(json!({"runs":runs}))
}

// A small append to an already open file per observation. Avoid a synced
// rewrite of the full history on every mouse or keyboard event.
struct Journal {
    path: PathBuf,
    file: File,
    tail: VecDeque<Vec<u8>>,
    count: usize,
}

impl Journal {
    fn open(root: &Path, key: &str, active: &mut Vec<PathBuf>) -> Result<Self, &'static str> {
        let dir = library::directory(directory(root)).map_err(|_| FAILED)?;
        let path = dir.join(format!("{key}.jsonl"));
        for (i, (time, old)) in files(root)?.into_iter().enumerate() {
            if (i >= KEEP - 1 || time.elapsed().is_ok_and(|age| age >= RETENTION))
                && !active.contains(&old)
            {
                let _ = fs::remove_file(old);
            }
        }
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path).map_err(|_| FAILED)?;
        active.push(path.clone());
        Ok(Self {
            path,
            file,
            tail: VecDeque::new(),
            count: 0,
        })
    }

    fn append(&mut self, bytes: Vec<u8>) -> Result<(), &'static str> {
        if self.count < KEEP * 2 {
            self.file.write_all(&bytes).map_err(|_| FAILED)?;
            self.count += 1;
            self.tail.push_back(bytes);
            return Ok(());
        }

        // Only scan on rotation. Include the incoming observation so a
        // success across this boundary also retires its running intent.
        let current: Line = serde_json::from_slice(&bytes).map_err(|_| FAILED)?;
        let mut seen = std::collections::HashSet::from([(
            current.record.operation_id,
            current.record.attempt,
        )]);
        let mut candidates = Vec::new();
        for (i, line) in self.tail.drain(..).enumerate().rev() {
            let r = serde_json::from_slice::<Line>(&line)
                .map_err(|_| FAILED)?
                .record;
            if r.operation_id.is_empty() || seen.insert((r.operation_id, r.attempt)) {
                candidates.push((r.state == "success", i, line));
            }
        }
        // Keep the newest pending/failed attempts first, then fill any
        // remaining space with successes. Publish in chronological order.
        candidates.sort_by_key(|(success, _, _)| *success);
        candidates.truncate(KEEP);
        candidates.sort_unstable_by_key(|(_, i, _)| *i);
        self.tail
            .extend(candidates.into_iter().map(|(_, _, line)| line));
        self.tail.push_back(bytes);
        storage::write(&self.path, &self.tail.make_contiguous().concat()).map_err(|_| FAILED)?;
        self.file = File::options()
            .append(true)
            .open(&self.path)
            .map_err(|_| FAILED)?;
        self.count = self.tail.len();
        Ok(())
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        let _ = self.file.sync_data();
        if let Ok(mut active) = FILES.lock() {
            active.retain(|path| path != &self.path);
        }
    }
}

pub(crate) struct History {
    root: PathBuf,
    key: String,
    run: String,
    task_id: Option<String>,
    library: Arc<Value>,
    pub(crate) node_id: String,
    journal: RefCell<Option<Journal>>,
}

impl History {
    pub(super) fn new(
        (root, stamp, storage_id): (&Path, &str, &str),
        run: &str,
        library: Arc<Value>,
    ) -> Self {
        Self {
            root: root.into(),
            key: binding(stamp, storage_id, run),
            run: run.into(),
            task_id: crate::tasks::task_id(run),
            library,
            node_id: String::new(),
            journal: RefCell::default(),
        }
    }

    fn save(&self, record: Record) -> Result<(), &'static str> {
        let line = Line {
            key: self.key.clone(),
            run: self.run.clone(),
            at: now(),
            record,
        };
        let mut bytes = serde_json::to_vec(&line).map_err(|_| FAILED)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_LINE {
            return Err(FAILED);
        }
        let mut active = FILES.lock().map_err(|_| FAILED)?;
        let mut journal = self.journal.borrow_mut();
        if journal.is_none() {
            *journal = Some(Journal::open(&self.root, &self.key, &mut active)?);
        }
        journal.as_mut().unwrap().append(bytes)
    }

    fn record(&self, spec: &Value, args: Option<&Value>) -> Record {
        let owner = crate::trace::scope();
        let node = Ledger::saved_step(&self.library, &owner, &self.node_id);
        let field = |k: &str| spec[k].as_str().unwrap_or_default().to_owned();
        Record {
            task_id: self.task_id.clone(),
            owner_id: owner,
            node_id: self.node_id.clone(),
            operation_id: String::new(),
            attempt: 0,
            plugin: field("plugin"),
            server: field("server"),
            raw_name: field("rawName"),
            source_stamp: field("sourceStamp"),
            definition: field("definition"),
            macro_definition: field("macroDefinition"),
            snapshot_digest: node.map(|n| digest(&n["args"])).unwrap_or_default(),
            arguments_digest: args.map(digest).unwrap_or_default(),
            parameters: parameters(spec, args),
            target: target(spec, args),
            state: "error".into(),
            evidence: DispatchEvidence::NotSent,
            effect: Effect::None,
        }
    }

    pub(crate) fn not_sent(&self, spec: &Value) -> Result<(), &'static str> {
        if spec["readOnly"] != true {
            self.save(self.record(spec, None))?;
        }
        Ok(())
    }

    // Per invocation, including each repair. A missing completion must not
    // attach the previous arguments or operation ID to a later attempt.
    pub(crate) fn observer(
        &self,
        spec: &Value,
        arguments: &str,
    ) -> impl Fn(&Value) -> Result<(), &'static str> {
        let args = crate::tools::parse(arguments).ok().map(Value::Object);
        let initial = self.record(spec, args.as_ref());
        move |event| {
            let Some(state @ ("running" | "success" | "denied" | "error")) =
                event["step"]["state"].as_str()
            else {
                return Ok(());
            };
            let mut record = initial.clone();
            record.state = state.into();
            if let Some(op) = event.get("operation") {
                record.operation_id = op["id"].as_str().ok_or(FAILED)?.into();
                record.attempt = op["number"].as_u64().ok_or(FAILED)? as u32;
                record.evidence = if state == "success" {
                    DispatchEvidence::Responded { reported: None }
                } else {
                    serde_json::from_value(event["evidence"].clone()).unwrap_or_default()
                };
                record.effect = record.evidence.effect(false);
            } else if matches!(state, "running" | "success") {
                return Err(FAILED);
            }
            self.save(record)
        }
    }
}

fn parameters(spec: &Value, args: Option<&Value>) -> String {
    let Some(fields) = args.and_then(Value::as_object) else {
        return "参数未能解析".into();
    };
    if fields.is_empty() {
        return "无参数".into();
    }
    let mut parts = vec![];
    for (name, value) in fields.iter().take(8) {
        let name = if name.len() <= 40
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            && spec["parameters"]["properties"].get(name).is_some()
        {
            name.as_str()
        } else {
            "字段"
        };
        let label = match value {
            Value::String(s) => format!("文本 {} 字符", s.chars().count()),
            Value::Object(o) => format!("对象 {} 项", o.len()),
            Value::Array(a) => format!("列表 {} 项", a.len()),
            Value::Number(_) => "数字".into(),
            Value::Bool(_) => "布尔值".into(),
            Value::Null => "空值".into(),
        };
        parts.push(format!("{name}（{label}）"));
    }
    if fields.len() > 8 {
        parts.push(format!("共 {} 项", fields.len()));
    }
    parts.join("、")
}

fn target(spec: &Value, args: Option<&Value>) -> String {
    if spec["append"] == "jsonl-v1" {
        return "提供方私有目录中的 records.jsonl".into();
    }
    let args = args.unwrap_or(&Value::Null);
    let mut parts = vec![];
    for (key, label) in [
        ("path", "本机路径"),
        ("destination", "目标路径"),
        ("url", "网络地址"),
        ("window_id", "窗口"),
    ] {
        if let Some(value) = args.get(key) {
            parts.push(format!("{label}（指纹 {}）", &digest(value)[..12]));
        }
    }
    if parts.is_empty() {
        return "由原工具确定，未保存目标原文".into();
    }
    parts.join("、")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::{Engine, Manager, Registry, tasks::Context};

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(storage::unique());
            fs::create_dir_all(path.join("macros")).unwrap();
            Self(dunce::canonicalize(path).unwrap())
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn running_child_uses_resolved_arguments_and_never_exposes_private_history() {
        let Temp(ref root) = Temp::new();
        let stamp = "a".repeat(64);
        let storage = "b".repeat(64);
        let run = "r".repeat(512);
        let args = json!({"text":{"$var":"参数.text"}});
        let lib = json!({"version":1,"items":[
            {"kind":"macro","id":"parent","name":"parent","steps":[
                {"kind":"call","id":"first","macroId":"child","args":{"text":"sensitive-data"}}]},
            {"kind":"macro","id":"child","name":"child","action":{"enabled":true,"inputs":[{"name":"text","type":"text","required":true}]},
            "steps":[{"kind":"tool","id":"post","plugin":"demo","server":"demo/test","rawName":"write","definition":"v2:write","args":args}]}
        ]});
        let mut manager = Manager::new(
            Default::default(),
            stamp.clone(),
            storage.clone(),
            Default::default(),
        );
        fs::write(root.join("macros/library.json"), lib.to_string()).unwrap();
        let (saved, _) = manager.book.open(root, None).unwrap();
        manager
            .access
            .reconcile(
                root,
                manager.book.current().unwrap(),
                "macro.put",
                &json!({"created":["parent","child"]}),
                Some(&json!({"items":[]})),
            )
            .unwrap();
        let path = root.clone();
        let mut tools = vec![crate::domain::Entry {
            spec: json!({"plugin":"demo","name":"demo_write","server":"demo/test","rawName":"write",
                "definition":"full","macroDefinition":"v2:write","sourceStamp":"stamp","group":"external",
                "parameters":{"type":"object","properties":{"text":{"type":"string"}}},"approval":false,
                "append":"jsonl-v1","readOnly":false}),
            remember: None,
            invoke: Arc::new(move |actual, dispatch| {
                let rows = read(&path, &"r".repeat(512), &"a".repeat(64), &"b".repeat(64)).unwrap();
                assert_eq!(rows.len(), 1);
                let row = &rows[0];
                assert_eq!(row["operationId"], dispatch.operation.unwrap().id);
                assert_eq!(row["state"], "running");
                assert_eq!(row["ownerId"], "child");
                assert_eq!(row["nodeId"], "post");
                assert_eq!(row["argumentsDigest"], digest(&json!(actual)));
                assert_eq!(actual["text"], "sensitive-data");
                Ok(json!("sensitive-response"))
            }),
        }];
        let mut permit = Default::default();
        manager
            .check_run(root, "parent", &json!({}), &mut tools, &mut permit)
            .unwrap();
        let program = manager
            .book
            .program(root, saved["revision"].as_str().unwrap())
            .unwrap();
        let mut engine = Engine::from_library(&program, "parent", tools).unwrap();
        engine.tasks = Some(
            Context::root(
                Default::default(),
                program,
                (Arc::new(Registry::open(root)), permit),
                &engine,
                Arc::new(|_, _| true),
                &run,
                "parent",
            )
            .unwrap(),
        );
        let _scope = crate::trace::enter_scope("parent");
        engine
            .run(|event| {
                assert!(
                    event.get("argumentsDigest").is_none() && event.get("snapshotDigest").is_none()
                );
                true
            })
            .unwrap();
        let rows = read(root, &run, &stamp, &storage).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["snapshotDigest"], digest(&args));
        assert_eq!(rows[0]["state"], "success");
        assert_eq!(rows[0]["evidence"]["delivery"], "responded");
        assert_eq!(rows[0]["effect"], "unknown");
        assert!(
            rows[0]["target"]
                .as_str()
                .unwrap()
                .contains("records.jsonl")
        );
        assert!(rows[0]["parameters"].as_str().unwrap().contains("text"));
        assert!(check_new(root, &run, (&stamp, &storage)).is_err());
        assert!(recent(root, &stamp, &storage).unwrap().is_empty());
        let step = json!({"ownerId":"child","nodeId":"post","plugin":"demo","server":"demo/test","rawName":"write"});
        let found = step_operations(root, &stamp, &storage, &step).unwrap();
        crate::contract_tests::validate("stepOperations", "result", &found);
        assert_eq!(found, json!({"runs":[{"runId":run}]}));
        for key in ["ownerId", "nodeId", "plugin", "server", "rawName"] {
            let mut other = step.clone();
            other[key] = json!("other");
            assert_eq!(
                step_operations(root, &stamp, &storage, &other).unwrap(),
                json!({"runs":[]})
            );
        }
        let original = fs::read_to_string(&files(root).unwrap()[0].1).unwrap();
        assert!(!original.contains("sensitive"));
    }

    #[test]
    fn step_history_filters_before_limiting_and_preserves_task_identity() {
        let Temp(ref root) = Temp::new();
        let _scope = crate::trace::enter_scope("child");
        let spec = json!({"plugin":"demo","server":"demo/test","rawName":"write"});
        for n in 0..22 {
            let mut h = History::new((root, "service", "home"), &format!("r{n}"), Arc::default());
            h.task_id = Some(format!("t{n}"));
            h.node_id = if n < 12 { "post" } else { "other" }.into();
            h.not_sent(&spec).unwrap();
            h.not_sent(&spec).unwrap();
        }
        let step = json!({"ownerId":"child","nodeId":"post","plugin":"demo","server":"demo/test","rawName":"write"});
        let found = step_operations(root, "service", "home", &step).unwrap();
        crate::contract_tests::validate("stepOperations", "result", &found);
        let runs = found["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 10);
        let mut seen = std::collections::HashSet::new();
        for item in runs {
            let run = item["runId"].as_str().unwrap();
            assert!(seen.insert(run));
            let n = run[1..].parse::<u32>().unwrap();
            assert!(n < 12);
            assert_eq!(item["taskId"], format!("t{n}"));
        }
        for (stamp, storage) in [("other", "home"), ("service", "copy")] {
            assert_eq!(
                step_operations(root, stamp, storage, &step).unwrap(),
                json!({"runs":[]})
            );
        }
    }

    #[test]
    fn interrupted_attempt_and_denied_repair_are_distinct_after_restart() {
        let Temp(ref root) = Temp::new();
        let spec = json!({"plugin":"demo","rawName":"write"});
        let first = json!({"text":"first"});
        let second = json!({"text":"second"});
        {
            let h = History::new((root, "service", "home"), "job", Arc::default());
            h.observer(&spec, &first.to_string())(&json!({
                "step":{"state":"running"},"operation":{"id":"original","number":1}
            }))
            .unwrap();
            h.observer(&spec, &second.to_string())(&json!({
                "step":{"state":"denied"},"evidence":{"delivery":"notSent"}
            }))
            .unwrap();
        }
        let path = &files(root).unwrap()[0].1;
        File::options()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(b"{")
            .unwrap();
        let rows = read(root, "job", "service", "home").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["operationId"], "original");
        assert_eq!(rows[0]["argumentsDigest"], digest(&first));
        assert_eq!(rows[0]["evidence"]["delivery"], "unconfirmed");
        assert_eq!(rows[1]["operationId"], "");
        assert_eq!(rows[1]["argumentsDigest"], digest(&second));
        assert_eq!(rows[1]["evidence"]["delivery"], "notSent");
        assert_eq!(recent(root, "service", "home").unwrap(), ["job"]);
        for (service, storage) in [("other", "home"), ("service", "copy")] {
            assert!(recent(root, service, storage).unwrap().is_empty());
            assert!(read(root, "job", service, storage).unwrap().is_empty());
        }
    }

    #[test]
    fn long_successful_tail_preserves_failed_and_interrupted_attempts() {
        let Temp(ref root) = Temp::new();
        let spec = json!({"plugin":"demo","rawName":"write"});
        {
            let h = History::new((root, "service", "home"), "job", Arc::default());
            let observe = h.observer(&spec, "{}");
            let event = |id: &str, attempt: u32, state: &str| {
                observe(&json!({"step":{"state":state},"operation":{"id":id,"number":attempt}}))
                    .unwrap();
            };
            event("retry", 1, "running");
            event("retry", 1, "error");
            event("retry", 2, "running");
            event("retry", 2, "success");
            event("interrupted", 1, "running");
            for i in 0..KEEP * 3 {
                let id = format!("write{i}");
                event(&id, 1, "running");
                event(&id, 1, "success");
            }
        }
        let rows = read(root, "job", "service", "home").unwrap();
        assert!(rows.len() <= KEEP * 2);
        assert_eq!(rows[0]["operationId"], "retry");
        assert_eq!(rows[0]["attempt"], 1);
        assert_eq!(rows[0]["state"], "error");
        assert_eq!(rows[1]["operationId"], "interrupted");
        assert_eq!(rows[1]["state"], "running");
        assert!(rows[2..].iter().all(|r| r["state"] == "success"));
        assert_eq!(recent(root, "service", "home").unwrap(), ["job"]);
    }

    #[test]
    fn history_retains_a_bounded_tail_and_omits_expired_entries() {
        let Temp(ref root) = Temp::new();
        let spec = json!({"plugin":"demo","rawName":"write"});
        let mut h = History::new((root, "service", "home"), "job", Arc::default());
        h.not_sent(&json!({"readOnly":true})).unwrap();
        assert!(files(root).unwrap().is_empty());
        for i in 0..=KEEP * 2 {
            h.node_id = format!("s{i}");
            h.not_sent(&spec).unwrap();
        }
        drop(h);
        let rows = read(root, "job", "service", "home").unwrap();
        assert_eq!(rows.len(), KEEP + 1);
        assert_eq!(rows[0]["nodeId"], format!("s{KEEP}"));
        assert_eq!(rows[KEEP]["nodeId"], format!("s{}", KEEP * 2));
        let path = &files(root).unwrap()[0].1;
        let data = fs::read_to_string(path).unwrap();
        let mut oldest: Line = serde_json::from_str(data.lines().next().unwrap()).unwrap();
        oldest.at = 0;
        fs::write(path, format!("{}\n", json!(oldest))).unwrap();
        assert!(read(root, "job", "service", "home").unwrap().is_empty());
        assert!(recent(root, "service", "home").unwrap().is_empty());
    }
}
