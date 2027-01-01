//! Per-installation launch receipts. The manager serializes these requests.
//! Save the intent before admission and the host ID before the worker can run.
use super::{Manager, Registry, key, library, operation_history::digest, tasks};
use rmt_runtime::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, VecDeque},
    path::Path,
    sync::Arc,
};

const UNAVAILABLE: &str = "无法核实启动记录，请保留资料并核对原任务，不要重发。";
const UNKNOWN: &str = "启动结果未知，请按原运行号核对任务和写入记录，不要重发。";
const LIMIT: usize = 1024 * 1024;
const RECENT: usize = 64;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    id: String,
    caller: String,
    request: String,
    run_id: String,
    outcome: Admission,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Admission {
    Pending,
    Blocked(String),
    Admitted(String),
}

impl Receipt {
    fn response(&self) -> Value {
        let (state, task, reason) = match &self.outcome {
            Admission::Pending => ("unknown", "", UNKNOWN),
            Admission::Blocked(reason) => ("blocked", "", reason.as_str()),
            Admission::Admitted(id) => ("admitted", id.as_str(), ""),
        };
        response(&self.id, &self.run_id, task, state, reason)
    }
}

fn response(id: &str, run: &str, task: &str, state: &str, reason: &str) -> Value {
    json!({"operationId":id,"source":"macro","runId":run,"taskId":task,
           "state":state,"reason":reason,"writes":[]})
}

// Compact old details to spent IDs in the same atomic write. Never recycle
// an operation ID just because the task or write history has expired.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bucket {
    version: u8,
    recent: VecDeque<Receipt>,
    spent: Vec<String>,
}

impl Bucket {
    fn open(path: &Path) -> Result<Self, String> {
        let bytes = storage::read(path, LIMIT).map_err(|_| UNAVAILABLE)?;
        let bucket: Self = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
        if bucket.version != 1 || bucket.recent.is_empty() || bucket.recent.len() > RECENT {
            return Err(UNAVAILABLE.into());
        }
        Ok(bucket)
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let data = serde_json::to_vec(self).map_err(|_| UNAVAILABLE)?;
        if data.len() > LIMIT {
            return Err(UNAVAILABLE.into());
        }
        storage::write(path, &data).map_err(|_| UNAVAILABLE.into())
    }
}

fn receipt(
    root: &Path,
    caller: &str,
    id: &str,
    request: Option<&str>,
    launch: impl FnOnce(&str, &mut dyn FnMut(&str) -> Result<(), String>) -> Result<String, String>,
) -> Result<Value, String> {
    if id.len() != 32
        || !id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err("operationId 需要 32 位小写十六进制随机编号。".into());
    }
    // Keep the list of issued shards outside their directory. An incomplete
    // restore must never turn a previously used ID into a fresh request.
    let macros = root.join("macros");
    let dir = macros.join("headless-launches");
    let index = macros.join("headless-launches.index");
    let shard = digest(&json!(id))[..2].to_owned();
    let path = dir.join(format!("{shard}.json"));
    let missing = || {
        response(
            id,
            "",
            "",
            "missing",
            "未找到原启动记录，不能据此判定任务未运行。",
        )
    };
    let mut issued: BTreeSet<String> = match storage::read(&index, 4096) {
        Ok(data) => serde_json::from_slice(&data).map_err(|_| UNAVAILABLE)?,
        Err(e) if e.code == "notFound" && !dir.try_exists().map_err(|_| UNAVAILABLE)? => {
            BTreeSet::new()
        }
        _ => return Err(UNAVAILABLE.into()),
    };
    let fresh = !issued.contains(&shard);
    if fresh && request.is_none() {
        return Ok(missing());
    }
    if !fresh && !path.try_exists().map_err(|_| UNAVAILABLE)? {
        return Err(UNAVAILABLE.into());
    }
    library::directory(macros)?;
    library::directory(dir)?;
    let mut bucket = if fresh {
        if path.try_exists().map_err(|_| UNAVAILABLE)? {
            return Err(UNAVAILABLE.into());
        }
        Bucket {
            version: 1,
            recent: VecDeque::new(),
            spent: Vec::new(),
        }
    } else {
        Bucket::open(&path)?
    };
    if let Some(original) = bucket.recent.iter().find(|r| r.id == id) {
        if original.caller != caller || request.is_some_and(|r| r != original.request) {
            return Err("启动编号已用于其他安装、任务或授权，不能再次使用。".into());
        }
        return Ok(original.response());
    }
    if bucket.spent.iter().any(|old| old == id) {
        return Ok(response(
            id,
            "",
            "",
            "unknown",
            "原启动记录已归档，不能重发。",
        ));
    }
    let Some(request) = request else {
        return Ok(missing());
    };
    let run = rmt_runtime::token().map_err(|_| UNAVAILABLE)?;
    if bucket.recent.len() == RECENT {
        let oldest = bucket.recent.pop_back().unwrap();
        bucket.spent.push(oldest.id);
    }
    bucket.recent.push_front(Receipt {
        id: id.into(),
        caller: caller.into(),
        request: request.into(),
        run_id: run.clone(),
        outcome: Admission::Pending,
    });
    bucket.save(&path)?;
    if fresh {
        issued.insert(shard);
        storage::write(
            &index,
            &serde_json::to_vec(&issued).map_err(|_| UNAVAILABLE)?,
        )
        .map_err(|_| UNAVAILABLE)?;
    }
    let result = launch(&run, &mut |task| {
        bucket.recent[0].outcome = Admission::Admitted(task.into());
        bucket.save(&path)
    });
    if let Err(reason) = result {
        // Admission failed or the worker was never released.
        bucket.recent[0].outcome = Admission::Blocked(reason.chars().take(512).collect());
        bucket.save(&path)?;
    }
    Ok(bucket.recent[0].response())
}

impl Manager {
    pub(super) fn headless_request(
        &mut self,
        root: &Path,
        registry: &Arc<Registry>,
        method: &str,
        params: &Value,
        emit: tasks::Emit,
    ) -> Result<Value, String> {
        let id = params["operationId"].as_str().ok_or("请提供原启动编号。")?;
        let caller = digest(&json!(self.access.history_identity()));
        let start = method == "macro.headlessStart";
        let request = start.then(|| digest(params));
        let mut answer = receipt(root, &caller, id, request.as_deref(), |run, record| {
            self.start_headless(
                root,
                registry,
                run,
                key(&params["macroId"])?,
                key(&params["grantId"])?,
                emit,
                record,
            )
        })?;
        if !start && answer["state"] == "admitted" {
            let target = json!({"runId":answer["runId"],"taskId":answer["taskId"]});
            let history = self.operation_evidence(root, registry, &target)?;
            let writes: Vec<_> = history["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| {
                    json!({"operationId":r["operationId"],"attempt":r["attempt"],
                    "effect":r["effect"],"evidence":r["evidence"]})
                })
                .collect();
            answer["writes"] = json!(writes);
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    const ID: &str = "bed54bb142d24d989b123456789abcde";
    struct Home(PathBuf);
    impl Home {
        fn new() -> Self {
            let path = std::env::temp_dir().join(storage::unique());
            fs::create_dir(&path).unwrap();
            Self(dunce::canonicalize(path).unwrap())
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn lost_reply_keeps_original_admission_and_never_reissues_the_run() {
        let home = Home::new();
        let read = |scope, request| receipt(&home.0, scope, ID, request, |_, _| panic!("replayed"));
        assert_eq!(read("a", None).unwrap()["state"], "missing");
        assert!(!home.0.join("macros").exists());
        let original = receipt(&home.0, "a", ID, Some("one"), |run, record| {
            let pending = read("a", None)?;
            assert_eq!(pending["runId"], run);
            assert_eq!(pending["state"], "unknown");
            assert_eq!(read("a", Some("one"))?, pending);
            record("first")?;
            assert_eq!(read("a", None)?["taskId"], "first");
            Ok("first".into())
        })
        .unwrap();
        assert_eq!(original["state"], "admitted");
        assert_eq!(read("a", None).unwrap(), original);
        assert_eq!(read("a", Some("one")).unwrap(), original);
        assert!(read("a", Some("different")).is_err());
        assert!(read("b", None).is_err());
        assert!(read("b", Some("one")).is_err());
    }

    #[test]
    fn full_shard_keeps_recent_admissions_and_rejects_replay_of_the_oldest() {
        let home = Home::new();
        let ids: Vec<_> = (0..100_000u32)
            .map(|n| format!("{n:032x}"))
            .filter(|id| digest(&json!(id)).starts_with("00"))
            .take(RECENT + 1)
            .collect();
        assert_eq!(ids.len(), RECENT + 1);
        for (n, id) in ids.iter().enumerate() {
            receipt(&home.0, "a", id, Some("one"), |_, record| {
                let task = format!("task-{n}");
                record(&task)?;
                Ok(task)
            })
            .unwrap();
        }
        let lookup = |id: &str, request| {
            receipt(&home.0, "a", id, request, |_, _| panic!("replayed")).unwrap()
        };
        for (n, id) in ids.iter().enumerate().skip(1) {
            assert_eq!(lookup(id, None)["taskId"], format!("task-{n}"));
        }
        assert_eq!(lookup(&ids[0], None)["state"], "unknown");
        assert_eq!(lookup(&ids[0], Some("one"))["state"], "unknown");
    }

    #[test]
    fn a_blocked_start_stays_blocked_and_invalid_history_never_opens_a_new_run() {
        let home = Home::new();
        let blocked = receipt(&home.0, "a", ID, Some("one"), |_, _| {
            Err("需桌面确认".into())
        })
        .unwrap();
        assert_eq!(blocked["state"], "blocked");
        assert_eq!(blocked["reason"], "需桌面确认");
        assert_eq!(blocked["taskId"], "");
        let again = || receipt(&home.0, "a", ID, Some("one"), |_, _| panic!("replayed"));
        assert_eq!(again().unwrap(), blocked);
        let dir = home.0.join("macros/headless-launches");
        let file = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
        fs::write(&file, b"{").unwrap();
        assert!(again().is_err());
        assert_eq!(fs::read(&file).unwrap(), b"{");
        fs::remove_file(&file).unwrap();
        assert!(again().is_err());
        assert!(!file.exists());
        assert!(receipt(&home.0, "a", "../wrong", None, |_, _| panic!()).is_err());
    }
}
