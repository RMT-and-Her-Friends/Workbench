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

pub(super) fn expressions(item: &Value, vars: &Numbers) -> Result<Value, String> {
    let mut raw = json!({});
    let mut fixed = json!({"focus":item["focus"],"target":item["target"]});
    for key in [
        "delay",
        "times",
        "interval",
        "limit",
        "jitter",
        "retries",
        "retryDelay",
        "spread",
    ] {
        if let Some(value) = item[key].as_str() {
            raw[key] = json!(value);
            if value.contains('$') {
                crate::expression::validate_number(value, vars)?;
            } else {
                fixed[key] = json!(value);
            }
        }
    }
    Settings::parse(&fixed, vars)?;
    Ok(raw)
}

#[derive(Debug, Default)]
pub(super) struct Settings {
    pub delay: u64,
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
            delay: time("delay")?,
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
    let settings = Settings::parse(&plan.programs["m"].expressions, &Numbers::new()).unwrap();
    assert_eq!((settings.times, settings.interval), (2, 1));
    assert!((0..100).all(|_| (8..=12).contains(&settings.vary(10))));
    assert_eq!(resolved(&doc, "m").unwrap()["interval"], "3");
    doc["items"][0]["parent"] = json!("child");
    assert!(resolved(&doc, "m").is_err());
}

#[test]
fn each_call_uses_its_parameters_and_current_globals() {
    struct Probe(Library, usize);
    impl Host for Probe {
        fn library(&self) -> Option<&Library> {
            Some(&self.0)
        }
        fn press(&mut self, _: &str, _: &str) -> Result<(), String> {
            self.1 += 1;
            Ok(())
        }
    }
    let mut host = Probe(
        Library::open(&std::env::temp_dir().join(uuid::Uuid::new_v4().to_string())).unwrap(),
        0,
    );
    let mut doc = host.0.load().unwrap().document;
    doc["globals"] = json!([{"id":"g","name":"额外","value":"0","type":"number"}]);
    doc["items"] = json!([
        {"kind":"macro","name":"父宏","id":"a","steps":[
            {"kind":"call","id":"one","callee":"b","bindings":{"n":"3"}},
            {"kind":"set","id":"change","variable":"全局.额外","value":"2"},
            {"kind":"call","id":"two","callee":"b","bindings":{"n":"1"}}
        ]},
        {"kind":"macro","name":"子宏","id":"b","times":"=$次数 + $全局.额外","interval":"=3 / $次数",
         "variables":[{"id":"n","name":"次数","parameter":true,"value":"0","type":"number"}],
         "steps":[{"kind":"press","id":"p","value":"F"}]}
    ]);
    host.0.save(0, &doc).unwrap();
    let plan = Plan::build(&doc, "a").unwrap();
    perform(
        &plan,
        "a",
        &Control::default(),
        false,
        &mut Trace::default(),
        Values::new(),
        &mut host,
    )
    .unwrap();
    assert_eq!(host.1, 6);
}

#[test]
fn parameter_deadline_arms_monitor_before_blocking_input() {
    struct Blocking<'a>(&'a Control);
    impl Host for Blocking<'_> {
        fn press(&mut self, _: &str, _: &str) -> Result<(), String> {
            let start = Instant::now();
            while !self.0.stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err("取消".into())
        }
    }
    let doc = json!({"items":[{"kind":"macro","id":"a","limit":"$时限",
        "variables":[{"name":"时限","value":"0","parameter":true}],
        "steps":[{"id":"p","kind":"press","value":"F"}]}]});
    let plan = Plan::build(&doc, "a").unwrap();
    let control = Control::default();
    let start = Instant::now();
    let args = Values::from([("时限".into(), json!(60))]);
    let err = perform(
        &plan,
        "a",
        &control,
        false,
        &mut Trace::default(),
        args,
        &mut Blocking(&control),
    )
    .unwrap_err();
    assert!(err.contains("最长运行时间"));
    assert!(start.elapsed() < Duration::from_secs(1));
}
