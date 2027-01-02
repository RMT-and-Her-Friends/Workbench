use super::*;
use std::collections::HashSet;

const FIELDS: [&str; 14] = [
    "retries",
    "retryDelay",
    "spread",
    "target",
    "focus",
    "delay",
    "times",
    "interval",
    "limit",
    "jitter",
    "restart",
    "onStart",
    "onEnd",
    "onStop",
];

pub fn resolved(doc: &Value, id: &str) -> Result<Value, String> {
    let mut item = macro_item(doc, id)?.clone();
    let mut seen = HashSet::new();
    let mut next = item["parent"].as_str().map(str::to_owned);
    while let Some(parent) = next {
        if !seen.insert(parent.clone()) {
            return Err("文件夹层级循环".into());
        }
        let folder = doc["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["kind"] == "folder" && f["id"] == parent && f["deleted"] != true)
            .ok_or("上级文件夹不存在")?;
        for key in FIELDS {
            if item.get(key).is_none() && folder.get(key).is_some() {
                item[key] = folder[key].clone()
            }
        }
        next = folder["parent"].as_str().map(str::to_owned);
    }
    for key in FIELDS {
        if item.get(key).is_none() && doc["defaults"].get(key).is_some() {
            item[key] = doc["defaults"][key].clone()
        }
    }
    Ok(item)
}

#[derive(Debug)]
pub(super) struct Settings {
    pub times: i64,
    pub interval: u64,
    pub limit: u64,
    pub jitter: u64,
    pub retries: u64,
    pub retry_delay: u64,
    pub spread: i64,
}
impl Settings {
    pub fn parse(item: &Value, vars: &Numbers) -> Result<Self, String> {
        let time = |key: &str| millis(item[key].as_str().unwrap_or("0"), vars);
        if !matches!(
            item["focus"].as_str(),
            None | Some("continue" | "pause" | "stop")
        ) {
            return Err("失焦行为无效".into());
        }
        if matches!(item["focus"].as_str(), Some("pause" | "stop")) && !item["target"].is_object() {
            return Err("失焦策略需要绑定目标窗口".into());
        }
        let retries = time("retries")?;
        if retries > 20 {
            return Err("匹配重试次数应为 0 至 20".into());
        }
        let spread = time("spread")? as i64;
        if spread > 10000 {
            return Err("坐标浮动应为 0 至 10000 像素".into());
        }
        Ok(Self {
            retries,
            spread,
            retry_delay: millis(item["retryDelay"].as_str().unwrap_or("200"), vars)?,
            times: count(item["times"].as_str().unwrap_or("1"), vars)?,
            interval: time("interval")?,
            limit: time("limit")?,
            jitter: time("jitter")?,
        })
    }
    pub fn vary(&self, ms: u64) -> u64 {
        if self.jitter == 0 || ms == 0 {
            return ms;
        }
        let min = ms.saturating_sub(self.jitter);
        let max = (ms + self.jitter).min(86400000);
        min + uuid::Uuid::new_v4().as_u128() as u64 % (max - min + 1)
    }
}

#[test]
fn deadline_cancels_in_flight_input_without_replaying_it() {
    let item = json!({"limit":"75","steps":[
        {"kind":"press","id":"hold","value":"F"},
        {"kind":"press","id":"next","value":"G"}]});
    let control = Control::default();
    let mut trace = Trace::default();
    let mut keys = Vec::new();
    let start = Instant::now();
    let result = execute(
        compile(&item).unwrap(),
        &control,
        false,
        &mut trace,
        |key| {
            keys.push(key.to_string());
            while !control.stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(2)
            {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err("操作取消".into())
        },
    );
    assert!(result.unwrap_err().contains("最长运行时间"));
    assert_eq!(keys, ["F"]);
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(trace.unknown);
    assert_eq!(trace.entries[0]["unknown"], true);
}

#[test]
fn completed_run_disarms_its_timer() {
    let control = Control::default();
    execute(
        compile(&json!({"limit":"50","steps":[{"kind":"return","id":"done"}]})).unwrap(),
        &control,
        false,
        &mut Trace::default(),
        |_| Ok(()),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(80));
    assert!(!control.stop.load(Ordering::Acquire));
}

#[test]
fn repetitions_and_deadlines() {
    let mut item = json!({"times":"3","delay":"15","interval":"10","steps":[{"kind":"wait","id":"one","value":"1"}]});
    let mut trace = Trace::default();
    let start = Instant::now();
    execute(
        compile(&item).unwrap(),
        &Control::default(),
        false,
        &mut trace,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(trace.entries.len(), 3);
    assert!(start.elapsed() >= Duration::from_millis(38));
    item["limit"] = json!("10");
    let mut trace = Trace::default();
    assert!(
        execute(
            compile(&item).unwrap(),
            &Control::default(),
            false,
            &mut trace,
            |_| Ok(())
        )
        .unwrap_err()
        .contains("最长运行时间")
    );
    assert!(trace.entries.is_empty());
}
#[test]
fn individual_fields_and_frozen_plan() {
    let mut doc = json!({"defaults":{"times":"5","interval":"10"},"items":[
        {"kind":"folder","id":"root","interval":"3","times":"2"},
        {"kind":"folder","id":"child","parent":"root","jitter":"2"},
        {"kind":"macro","id":"m","parent":"child","interval":"1","steps":[{"id":"s","kind":"wait","value":"0"}]}]});
    let plan = Plan::build(&doc, "m").unwrap();
    doc["items"][2].as_object_mut().unwrap().remove("interval");
    doc["items"][0]["times"] = json!("6");
    let settings = &plan.programs["m"].settings;
    assert_eq!((settings.times, settings.interval), (2, 1));
    assert!((0..100).all(|_| (8..=12).contains(&settings.vary(10))));
    assert_eq!(resolved(&doc, "m").unwrap()["interval"], "3");
    doc["items"][0]["parent"] = json!("child");
    assert!(resolved(&doc, "m").is_err());
}
