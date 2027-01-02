use crate::{
    engine::resolved, expression, runtime, shortcuts::rules::button, storage::Library,
    variables::Vars,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::LazyLock, sync::atomic::AtomicBool};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;

pub struct Context<'a> {
    pub vars: &'a Vars,
    pub target: &'a Value,
    pub db: Option<&'a Library>,
    pub stop: &'a AtomicBool,
}

type Probe = Box<dyn Fn(&Context, &Value) -> Result<Value, String> + Send + Sync>;
pub struct Registry {
    entries: BTreeMap<String, (Value, Probe)>,
    errors: Vec<String>,
}
impl Registry {
    pub fn register(
        &mut self,
        spec: Value,
        probe: impl Fn(&Context, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) {
        let id = spec["id"].as_str().unwrap_or_default().to_owned();
        if id.is_empty() || self.entries.contains_key(&id) {
            self.errors.push(format!("条件或事件标识重复或为空 {id}"));
            return;
        }
        self.entries.insert(id, (spec, Box::new(probe)));
    }
    fn load(&mut self, dir: std::path::PathBuf) {
        if !dir.exists() {
            return;
        }
        let Ok(files) = std::fs::read_dir(dir) else {
            self.errors.push("无法读取条件插件目录".into());
            return;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_none_or(|s| s != "json") {
                continue;
            }
            let result = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|raw| self.install(&raw));
            if let Err(e) = result {
                self.errors
                    .push(format!("{} · {e}", file.file_name().to_string_lossy()))
            }
        }
    }
    fn install(&mut self, raw: &str) -> Result<(), String> {
        #[derive(serde::Deserialize, serde::Serialize)]
        struct Extension {
            id: String,
            label: String,
            #[serde(default)]
            event: bool,
            hint: Option<String>,
            options: Option<Vec<String>>,
            test: Value,
        }
        let ext: Extension =
            serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
        if !ext.id.contains('.') || ext.label.trim().is_empty() {
            return Err("插件需要命名空间和显示名称".into());
        }
        fn check(n: &Value, depth: usize) -> Result<(), String> {
            if depth > 12 {
                return Err("插件条件嵌套过深".into());
            }
            match n["kind"].as_str() {
                Some("all" | "any") => {
                    for child in n["children"]
                        .as_array()
                        .filter(|a| !a.is_empty())
                        .ok_or("插件条件组不能为空")?
                    {
                        check(child, depth + 1)?
                    }
                    Ok(())
                }
                Some(
                    "front" | "key" | "expression" | "window" | "findColor" | "findImage"
                    | "keyboard.lock",
                ) => Ok(()),
                _ => Err("声明式插件只能组合内置条件".into()),
            }
        }
        check(&ext.test, 0)?;
        let mut spec = json!(ext);
        spec.as_object_mut().unwrap().remove("test");
        self.register(spec, move |ctx, node| {
            fn bind(n: &mut Value, v: &Value) {
                if n["value"] == "@value" {
                    n["value"] = v.clone()
                }
                if let Some(list) = n["children"].as_array_mut() {
                    for child in list {
                        bind(child, v)
                    }
                }
            }
            let mut tree = ext.test.clone();
            bind(&mut tree, &node["value"]);
            validate(&tree, Some(ctx.vars), 0)?;
            Ok(json!(ctx.evaluate(&tree)?))
        });
        Ok(())
    }
    fn get(&self, id: &str, event: bool) -> Result<&(Value, Probe), String> {
        self.entries
            .get(id)
            .filter(|(s, _)| (s["event"] == true) == event)
            .ok_or_else(|| format!("缺少条件或事件插件 {id}"))
    }
}
static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    let mut r = Registry {
        entries: BTreeMap::new(),
        errors: vec![],
    };
    r.register(
        json!({"id":"expression","label":"变量表达式","hint":"=$全局.次数 > 0"}),
        |c, n| Ok(json!(expression::condition(text(n)?, &c.vars.numbers)?)),
    );
    r.register(
        json!({"id":"key","label":"按键按住","hint":"Ctrl、F6、Mouse.Left、Pad.A"}),
        |_, n| Ok(json!(button(text(n)?).ok_or("设备按键无效")?)),
    );
    r.register(
        json!({"id":"front","label":"目标窗口在前台"}),
        |c, _| {
            if !c.target.is_object() {
                return Err("请先绑定目标窗口".into());
            }
            let fg = rmt_window::foreground().unwrap_or_default();
            Ok(json!(
                ["title", "class", "process"]
                    .iter()
                    .all(|&k| fg[k].is_string() && fg[k] == c.target[k])
            ))
        },
    );
    r.register(
        json!({"id":"window","label":"窗口标题包含","hint":"标题关键字"}),
        |_, n| {
            let word = text(n)?;
            Ok(json!(
                runtime::windows_list()?
                    .as_array()
                    .ok_or("无法读取窗口")?
                    .iter()
                    .any(|w| w["title"].as_str().is_some_and(|s| s.contains(word)))
            ))
        },
    );
    for (id, label, hint) in [
        ("findColor", "目标窗口有颜色", "#RRGGBB"),
        ("findImage", "目标窗口有图片", "图片资源或 $图片变量"),
    ] {
        r.register(json!({"id":id,"label":label,"hint":hint}), visual);
    }
    r.register(
        json!({"id":"clipboard","label":"剪贴板变化","event":true}),
        |_, _| Ok(json!(unsafe { GetClipboardSequenceNumber() })),
    );
    r.register(
        json!({"id":"foreground","label":"前台窗口变化","event":true}),
        |_, _| {
            rmt_window::foreground()
                .map(|v| v["id"].clone())
                .ok_or_else(|| "无法读取前台窗口".into())
        },
    );
    crate::condition_plugins::register(&mut r);
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        r.load(dir.join("condition-plugins"));
    }
    if let Some(dir) = crate::data_home::plugins() {
        r.load(dir.join("conditions"));
    }
    r
});

#[tauri::command]
pub fn condition_catalog() -> Value {
    json!({"entries":REGISTRY.entries.values().map(|(v,_)|v).collect::<Vec<_>>(),"errors":REGISTRY.errors})
}
pub fn text(n: &Value) -> Result<&str, String> {
    n["value"]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| "请填写条件参数".into())
}
fn visual(c: &Context, n: &Value) -> Result<Value, String> {
    let mut args = n.clone();
    args["value"] = c.vars.resolve(
        if n["kind"] == "findColor" {
            "color"
        } else {
            "image"
        },
        text(n)?,
    )?;
    args["type"] = json!("boolean");
    args["source"] = Value::Null;
    args["region"] = match n["region"].as_str().filter(|s| !s.is_empty()) {
        Some(s) => c.vars.resolve("region", s)?,
        None => Value::Null,
    };
    let windows = runtime::windows_list()?;
    let id = runtime::bind(c.target, windows.as_array().ok_or("无法读取窗口")?)?;
    crate::vision::process(c.db.ok_or("没有图片库")?, Some(&id), &args, c.stop)
}

pub fn step(s: &Value, vars: &Vars) -> Result<Value, String> {
    let n = s
        .get("guard")
        .cloned()
        .unwrap_or_else(|| json!({"kind":"expression","value":s["value"]}));
    validate(&n, Some(vars), 0)?;
    Ok(n)
}
pub fn validate(n: &Value, vars: Option<&Vars>, depth: usize) -> Result<(), String> {
    if depth > 12 {
        return Err("条件嵌套超过 12 层".into());
    }
    let kind = n["kind"].as_str().ok_or("条件类型无效")?;
    if n.get("not").is_some_and(|v| !v.is_boolean()) {
        return Err("条件反转无效".into());
    }
    if matches!(kind, "all" | "any") {
        let children = n["children"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("条件组不能为空")?;
        for child in children {
            validate(child, vars, depth + 1)?
        }
    } else {
        let (spec, _) = REGISTRY.get(kind, false)?;
        if spec["hint"].is_string() {
            text(n)?;
        }
        if let Some(options) = spec["options"].as_array()
            && !options.contains(&n["value"])
        {
            return Err("请选择有效条件选项".into());
        }
        if kind == "expression"
            && let Some(v) = vars
        {
            expression::validate_condition(text(n)?, &v.numbers)?;
        }
        if kind == "key" && button(text(n)?).is_none() {
            return Err("设备按键无效".into());
        }
        if n.get("tolerance")
            .is_some_and(|v| !v.as_u64().is_some_and(|i| i <= 255))
            || n.get("similarity")
                .is_some_and(|v| !v.as_u64().is_some_and(|i| (1..=100).contains(&i)))
        {
            return Err("颜色容差或图片相似度无效".into());
        }
    }
    Ok(())
}
impl Context<'_> {
    pub fn evaluate(&self, n: &Value) -> Result<bool, String> {
        let kind = n["kind"].as_str().ok_or("条件类型无效")?;
        let result = if matches!(kind, "all" | "any") {
            let all = kind == "all";
            let mut pass = all;
            for child in n["children"].as_array().ok_or("条件组无效")? {
                if self.evaluate(child)? != all {
                    pass = !all;
                    break;
                }
            }
            pass
        } else {
            let (_, probe) = REGISTRY.get(kind, false)?;
            probe(self, n)?.as_bool().ok_or("条件插件没有返回布尔值")?
        };
        Ok(result != (n["not"] == true))
    }
}

pub fn check_event(n: &Value) -> Result<(), String> {
    let (spec, _) = REGISTRY.get(n["event"].as_str().ok_or("请选择事件")?, true)?;
    if spec["hint"].is_string() {
        text(n)?;
    }
    Ok(())
}
pub fn sample(
    db: &Library,
    doc: &Value,
    item: &Value,
    n: &Value,
    event: bool,
) -> Result<Value, String> {
    let resolved_item = if item["kind"] == "macro" {
        resolved(doc, item["id"].as_str().ok_or("缺少宏")?)?
    } else {
        item.clone()
    };
    let mut vars = Vars::from_item(&resolved_item, &doc["globals"])?;
    db.refresh_globals(&mut vars)?;
    let c = Context {
        vars: &vars,
        target: &resolved_item["target"],
        db: Some(db),
        stop: &AtomicBool::new(false),
    };
    if event {
        let (spec, probe) = REGISTRY.get(n["event"].as_str().ok_or("请选择事件")?, true)?;
        if spec["hint"].is_string() {
            text(n)?;
        }
        probe(&c, n)
    } else {
        validate(n, Some(&vars), 0)?;
        Ok(json!(c.evaluate(n)?))
    }
}
pub fn require(
    db: &Library,
    doc: &Value,
    item: &Value,
    guard: Option<&Value>,
) -> Result<(), String> {
    if let Some(n) = guard
        && sample(db, doc, item, n, false)? != true
    {
        return Err("生效条件未满足".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plugin_loads_and_substitutes_parameter() {
        let mut r = Registry {
            entries: BTreeMap::new(),
            errors: vec![],
        };
        let vars = Vars::default();
        let c = Context {
            vars: &vars,
            target: &Value::Null,
            db: None,
            stop: &AtomicBool::new(false),
        };
        r.install(include_str!("../tests/example-condition.json"))
            .unwrap();
        assert!(r.get("example.modifiedWindow", false).is_ok());
        for event in [true, false] {
            let id = if event {
                "example.change"
            } else {
                "example.predicate"
            };
            r.install(&json!({"id":id,"event":event,"label":"示例","hint":"比较","test":{"kind":"expression","value":"@value"}}).to_string()).unwrap();
            let (_, probe) = r.get(id, event).unwrap();
            assert_eq!(probe(&c, &json!({"value":"=2 > 1"})).unwrap(), true);
            assert_eq!(probe(&c, &json!({"value":"=2 < 1"})).unwrap(), false);
            assert!(r.get(id, !event).is_err());
        }
        assert!(
            r.install(
                &json!({"id":"bad.recursive","label":"循环","test":{"kind":"bad.recursive"}})
                    .to_string()
            )
            .is_err()
        );
        assert!(validate(&json!({"kind":"any","children":[{"kind":"expression","value":"=1==1"},{"kind":"missing.plugin","not":true}]}),Some(&vars),0).is_err());
        assert!(validate(&json!({"kind":"all","children":[]}), None, 0).is_err());
    }
    #[test]
    fn rule_and_quick_gate_use_current_globals() {
        let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let db = Library::open(&path).unwrap();
        let mut doc = db.load().unwrap().document;
        doc["items"] = json!([{"id":"m","kind":"macro","steps":[]},{"id":"f","kind":"folder"}]);
        doc["globals"] = json!([{"id":"v","name":"开关","type":"boolean","value":"true"}]);
        let tree =
            json!({"kind":"all","children":[{"kind":"expression","value":"=$全局.开关 == 1"}]});
        db.save(db.load().unwrap().revision, &doc).unwrap();
        for item in doc["items"].as_array().unwrap() {
            require(&db, &doc, item, Some(&tree)).unwrap()
        }
        let mut vars = Vars::from_item(&doc["items"][0], &doc["globals"]).unwrap();
        db.write_global(&mut vars, "全局.开关", json!(false))
            .unwrap();
        for item in doc["items"].as_array().unwrap() {
            assert!(require(&db, &doc, item, Some(&tree)).is_err())
        }
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }
}
