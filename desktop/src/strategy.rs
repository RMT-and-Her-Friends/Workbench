//! 规则和本地插件都转换成同一组宿主动作。插件不能指定本机宏。
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Press,
    Hold,
    Toggle,
    Stop,
    Pause,
    Resume,
    TogglePause,
    Restart,
    HoldPause,
    HoldResume,
    Count,
    Continuous,
}
impl Kind {
    pub fn held(self) -> bool {
        matches!(self, Self::Hold | Self::HoldPause | Self::HoldResume)
    }
    pub fn starts(self) -> bool {
        matches!(
            self,
            Self::Press
                | Self::Hold
                | Self::Toggle
                | Self::Restart
                | Self::Count
                | Self::Continuous
        )
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Primitive {
    kind: Kind,
    #[serde(default)]
    release: bool,
    count: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plugin {
    id: String,
    label: String,
    actions: Vec<Primitive>,
}
#[derive(Default)]
struct Catalog {
    plugins: BTreeMap<String, Plugin>,
    errors: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct Command {
    pub kind: Kind,
    pub target: String,
    pub release: bool,
    pub count: Option<u32>,
}
fn validate(a: &Primitive) -> Result<(), String> {
    if a.kind.held() && a.release {
        return Err("按住策略只能用于按下阶段".into());
    }
    if a.kind == Kind::Count && !matches!(a.count, Some(1..=1000000)) {
        return Err("执行次数应为 1 至 1000000".into());
    }
    Ok(())
}
impl Catalog {
    fn register(&mut self, raw: &str) -> Result<(), String> {
        let p: Plugin =
            serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
        if !p.id.contains('.')
            || p.label.trim().is_empty()
            || self.plugins.contains_key(&p.id)
            || p.actions.is_empty()
        {
            return Err("策略插件标识重复或定义不完整".into());
        }
        for a in &p.actions {
            validate(a)?
        }
        self.plugins.insert(p.id.clone(), p);
        Ok(())
    }
    fn expand(&self, owner: &str, r: &Value) -> Result<Vec<Command>, String> {
        let legacy =
            json!([{"kind":r.get("action").cloned().unwrap_or(json!("press")),"count":r["count"]}]);
        let rows = r
            .get("actions")
            .unwrap_or(&legacy)
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or("请添加执行策略")?;
        let mut out = vec![];
        for row in rows {
            let key = row["kind"].as_str().ok_or("缺少执行策略")?;
            let target = match row.get("target") {
                None => owner,
                Some(v) => v.as_str().filter(|s| !s.is_empty()).ok_or("目标宏无效")?,
            };
            let release = row["release"] == true || key == "release";
            let actions = if let Some(p) = self.plugins.get(key) {
                p.actions.clone()
            } else {
                let kind = if key == "release" {
                    Kind::Press
                } else {
                    serde_json::from_value(row["kind"].clone())
                        .map_err(|_| format!("缺少执行策略插件 {key}"))?
                };
                vec![Primitive {
                    kind,
                    release: false,
                    count: row["count"].as_u64().and_then(|v| v.try_into().ok()),
                }]
            };
            for mut a in actions {
                a.release |= release;
                validate(&a)?;
                if (a.kind.held() || a.release) && r["kind"] != "device" {
                    return Err("只有设备事件支持按住和松开".into());
                }
                out.push(Command {
                    kind: a.kind,
                    target: target.into(),
                    release: a.release,
                    count: a.count,
                })
            }
        }
        Ok(out)
    }
}
static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let mut c = Catalog::default();
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("strategy-plugins")));
    for path in bundled
        .into_iter()
        .chain(crate::data_home::plugins().map(|dir| dir.join("strategies")))
    {
        if path.exists() {
            match std::fs::read_dir(path) {
                Err(e) => c.errors.push(e.to_string()),
                Ok(files) => {
                    for f in files.flatten() {
                        if f.path().extension().is_none_or(|s| s != "json") {
                            continue;
                        }
                        if let Err(e) = std::fs::read_to_string(f.path())
                            .map_err(|e| e.to_string())
                            .and_then(|raw| c.register(&raw))
                        {
                            c.errors
                                .push(format!("{} · {e}", f.file_name().to_string_lossy()))
                        }
                    }
                }
            }
        }
    }
    c
});
pub fn expand(owner: &str, rule: &Value) -> Result<Vec<Command>, String> {
    CATALOG.expand(owner, rule)
}
#[tauri::command]
pub fn strategy_catalog() -> Value {
    let entries:Vec<_>=CATALOG.plugins.values().map(|p|json!({"id":p.id,"label":p.label,"device":p.actions.iter().any(|a|a.release||a.kind.held())})).collect();
    json!({"entries":entries,"errors":CATALOG.errors})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plugin_and_combinations() {
        let mut c = Catalog::default();
        let raw = include_str!("../tests/example-strategy.json");
        c.register(raw).unwrap();
        assert!(c.register(raw).is_err());
        let rule = json!({"kind":"device","actions":[{"kind":"example.restartPause","target":"a"},{"kind":"count","count":3,"target":"b","release":true}]});
        let steps = c.expand("m", &rule).unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].kind, Kind::Restart);
        assert!(steps[1].release && steps[1].target == "a" && steps[1].kind == Kind::Pause);
        assert!(steps[2].release && steps[2].target == "b" && steps[2].count == Some(3));
        assert!(Catalog::default().expand("m", &rule).is_err());
        assert!(
            c.expand(
                "m",
                &json!({"kind":"once","actions":[{"kind":"holdPause"}]})
            )
            .is_err()
        );
        assert!(
            c.expand(
                "m",
                &json!({"kind":"device","actions":[{"kind":"count","count":0}]})
            )
            .is_err()
        );
        assert!(
            c.expand("m", &json!({"kind":"device","action":"release"}))
                .unwrap()[0]
                .release
        );
    }
}
