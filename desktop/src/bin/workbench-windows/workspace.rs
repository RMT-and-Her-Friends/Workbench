use rmt_desktop::Library;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tauri::{State, WebviewWindow};

pub struct Store(pub Result<Library, String>);

impl Store {
    fn library(&self, window: &WebviewWindow) -> Result<&Library, String> {
        if window.label() != "layout" {
            return Err("只能在工作台中修改自动化库".into());
        }
        self.0.as_ref().map_err(Clone::clone)
    }
}

// 原始指令以 JSON 文本穿过 WebView，避免插件参数中的 64 位整数被 JS 舍入。
#[derive(Deserialize)]
struct Instruction {
    #[serde(default, rename = "copyPath")]
    copy_path: Vec<usize>,
    raw: String,
    id: String,
    #[serde(default)]
    edits: serde_json::Map<String, Value>,
}

fn renew_children(step: &mut Value, root: &str, count: &mut usize) {
    for key in ["children", "alternates"] {
        for child in step
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if child.get("id").is_some() {
                *count += 1;
                child["id"] = json!(format!("{root}-{count}"));
            }
            renew_children(child, root, count);
        }
    }
}

fn assemble(rows: Vec<Instruction>, copies: &[HashMap<String, String>]) -> Result<Value, String> {
    let mut seen = HashSet::new();
    let mut steps = Vec::with_capacity(rows.len());
    for row in rows {
        let mut step: Value = serde_json::from_str(&row.raw).map_err(|_| "指令数据无效")?;
        if row.id.is_empty()
            || !seen.insert(row.id.clone())
            || step["kind"].as_str().is_none_or(str::is_empty)
        {
            return Err("指令缺少类型或标识无效".into());
        }
        if step["id"] != row.id {
            renew_children(&mut step, &row.id, &mut 0);
            step["id"] = json!(row.id);
        }
        for (key, value) in row.edits {
            let valid = match key.as_str() {
                "disabled" | "breakpoint" => value.is_boolean(),
                "note" => value.is_string() || value.is_null(),
                "value" => value.is_string(),
                "button" if step["kind"] == "click" => matches!(
                    value.as_str(),
                    Some("left" | "right" | "middle" | "x1" | "x2")
                ),
                "clickMode" if step["kind"] == "click" => {
                    matches!(value.as_str(), Some("single" | "double" | "down" | "up"))
                }
                "space" | "offset" if matches!(step["kind"].as_str(), Some("click" | "move")) => {
                    if key == "space" {
                        value.is_null()
                            || matches!(
                                value.as_str(),
                                Some("client" | "screen" | "window" | "cursor")
                            )
                    } else {
                        value.is_string()
                    }
                }
                "horizontal" if step["kind"] == "scroll" => value.is_boolean(),
                "delta" if step["kind"] == "scroll" => value.as_str().is_some_and(|s| {
                    let digits = s.strip_prefix('-').unwrap_or(s);
                    matches!(digits.as_bytes().first(), Some(b'1'..=b'9'))
                        && digits.bytes().all(|b| b.is_ascii_digit())
                }),
                "duration" | "keyMode" | "sides" | "keyAction"
                    if matches!(step["kind"].as_str(), Some("press" | "chord")) =>
                {
                    match key.as_str() {
                        "duration" => value.as_str().is_some_and(|s| !s.trim().is_empty()),
                        "keyMode" => matches!(value.as_str(), Some("tap" | "down" | "up")),
                        "keyAction" => matches!(value.as_str(), Some("press" | "down" | "up")),
                        _ => value.is_boolean(),
                    }
                }
                _ => false,
            };
            if !valid {
                return Err("指令参数无效".into());
            }
            if value.is_null() {
                step.as_object_mut().unwrap().remove(&key);
            } else {
                step[key] = value;
            }
        }
        for index in row.copy_path {
            redirect_step(&mut step, copies.get(index).ok_or("缺少复制来源")?);
        }
        steps.push(step);
    }
    Ok(Value::Array(steps))
}

fn entries(items: &Value) -> Vec<Value> {
    items
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            json!({
                "id":item["id"], "parent":item["parent"], "kind":item["kind"],
                "name":item["name"], "enabled":item["enabled"],
                "localNames":item["variables"].as_array().map(|vars| vars.iter().filter_map(|v|v["name"].as_str()).collect::<Vec<_>>()),
                "instructions":item["steps"].as_array().map(|rows| rows.iter().map(Value::to_string).collect::<Vec<_>>())
            })
        })
        .collect()
}

#[tauri::command]
pub fn load_workspace(window: WebviewWindow, store: State<Store>) -> Result<Value, String> {
    let library = store.library(&window)?;
    let snapshot = library.load()?;
    let preferences = library.preferences()?;
    let doc = snapshot.document;
    let trash: Vec<_> = doc["trash"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|group| {
            json!({
                "id":group["id"], "roots":group["roots"], "items":entries(&group["items"])
            })
        })
        .collect();
    Ok(
        json!({"revision":snapshot.revision,"items":entries(&doc["items"]),
        "trash":trash,"workspace":doc["workspace"],"preferences":preferences}),
    )
}

#[tauri::command]
pub fn save_preferences(
    window: WebviewWindow,
    store: State<Store>,
    values: Value,
) -> Result<(), String> {
    store.library(&window)?.save_preferences(&values)
}

#[derive(Deserialize)]
pub struct Entry {
    #[serde(rename = "copyFrom")]
    copy_from: Option<String>,
    id: String,
    parent: Option<String>,
    name: String,
    kind: String,
    enabled: Option<bool>,
    instructions: Option<Vec<Instruction>>,
}

#[derive(Deserialize)]
pub struct Bin {
    id: String,
    roots: Vec<String>,
    items: Vec<Entry>,
}

#[derive(Deserialize)]
pub struct Changes {
    #[serde(default)]
    copies: Vec<HashMap<String, String>>,
    items: Vec<Entry>,
    trash: Vec<Bin>,
    workspace: Value,
}

fn redirect(value: Option<&mut Value>, ids: &HashMap<String, String>) {
    if let Some(Value::String(id)) = value {
        if let Some(target) = ids.get(id) {
            id.clone_from(target);
        }
    }
}
fn redirect_step(step: &mut Value, ids: &HashMap<String, String>) {
    redirect(step.get_mut("callee"), ids);
    for key in ["children", "alternates"] {
        for child in step
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            redirect_step(child, ids);
        }
    }
}
fn redirect_copy(row: &mut Value, ids: &HashMap<String, String>) {
    for step in row
        .get_mut("steps")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        redirect_step(step, ids);
    }
    for key in ["onStart", "onEnd", "onStop"] {
        redirect(row.get_mut(key), ids);
    }
    for key in ["wheel", "panel"] {
        for id in row
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            redirect(Some(id), ids);
        }
    }
    for rule in row
        .get_mut("rules")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        rule["id"] = json!(uuid::Uuid::new_v4().to_string());
        for action in rule
            .get_mut("actions")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            redirect(action.get_mut("target"), ids);
        }
    }
}

fn merge(mut doc: Value, changes: Changes) -> Result<Value, String> {
    let mut old = HashMap::new();
    let mut bins = HashMap::new();
    for bin in doc["trash"].as_array().into_iter().flatten() {
        bins.insert(
            bin["id"].as_str().ok_or("回收站记录缺少标识")?.to_owned(),
            bin.clone(),
        );
    }
    for item in std::iter::once(&doc["items"]).chain(bins.values().map(|b| &b["items"])) {
        for row in item.as_array().ok_or("内容清单无效")? {
            let id = row["id"].as_str().ok_or("缺少内容标识")?;
            if old.insert(id.to_owned(), row.clone()).is_some() {
                return Err("内容标识重复，未保存".into());
            }
        }
    }
    // 条目配置仅在创建时重定向。指令在会话中可跨条目粘贴，单独按自身复制顺序重定向。
    let mut paths = HashMap::<&str, Vec<_>>::new();
    for group in &changes.copies {
        for (source, target) in group {
            let mut path = paths.get(source.as_str()).cloned().unwrap_or_default();
            path.push(group);
            paths.insert(target.as_str(), path);
        }
    }
    let mut seen = HashSet::new();
    let mut update = |entry: Entry| -> Result<Value, String> {
        if !seen.insert(entry.id.clone()) || entry.name.trim().is_empty() {
            return Err("名称为空或内容标识重复".into());
        }
        let mut row = if let Some(row) = old.get(&entry.id).cloned() {
            if row["kind"] != entry.kind {
                return Err("不允许更改内容类型".into());
            }
            row
        } else {
            uuid::Uuid::parse_str(&entry.id).map_err(|_| "新内容标识无效")?;
            if let Some(source) = entry.copy_from {
                let mut copy = old.get(&source).ok_or("复制来源不存在")?.clone();
                if copy["kind"] != entry.kind {
                    return Err("复制来源类型不匹配".into());
                }
                copy["id"] = json!(entry.id);
                copy
            } else {
                json!({"id":entry.id,"kind":entry.kind,"steps":[],"parent":null})
            }
        };
        if !old.contains_key(&entry.id) {
            if let Some(path) = paths.get(entry.id.as_str()) {
                for group in path {
                    redirect_copy(&mut row, group);
                }
            }
        }
        if let Some(instructions) = entry.instructions {
            if entry.kind != "macro" {
                return Err("文件夹不能保存指令".into());
            }
            row["steps"] = assemble(instructions, &changes.copies)?;
        }
        if let Some(enabled) = entry.enabled {
            row["enabled"] = json!(enabled);
        }
        row["name"] = json!(entry.name);
        if entry.parent.is_some() || !row["parent"].is_null() {
            row["parent"] = json!(entry.parent);
        }
        Ok(row)
    };
    let parents: HashMap<_, _> = changes.items.iter().map(|e| (e.id.as_str(), e)).collect();
    for item in &changes.items {
        let mut chain = HashSet::new();
        let mut parent = item.parent.as_deref();
        while let Some(id) = parent {
            let folder = parents.get(id).ok_or("找不到上级文件夹")?;
            if folder.kind != "folder" || !chain.insert(id) {
                return Err("文件夹层级无效".into());
            }
            parent = folder.parent.as_deref();
        }
    }
    let items = changes
        .items
        .into_iter()
        .map(&mut update)
        .collect::<Result<Vec<_>, _>>()?;
    let mut trash = Vec::new();
    for bin in changes.trash {
        if bin.roots.is_empty()
            || bin
                .roots
                .iter()
                .any(|id| !bin.items.iter().any(|e| &e.id == id))
        {
            return Err("回收站缺少待恢复内容".into());
        }
        let mut group = bins.remove(&bin.id).unwrap_or_else(|| json!({"id":bin.id}));
        group["roots"] = json!(bin.roots);
        group["items"] = Value::Array(
            bin.items
                .into_iter()
                .map(&mut update)
                .collect::<Result<_, _>>()?,
        );
        trash.push(group);
    }
    if old.keys().any(|id| !seen.contains(id)) {
        return Err("清单缺少已有内容，已阻止覆盖".into());
    }
    doc["items"] = Value::Array(items);
    if !trash.is_empty() || doc.get("trash").is_some() {
        doc["trash"] = Value::Array(trash);
    }
    for key in [
        "active",
        "tabs",
        "recentlyOpened",
        "folded",
        "left",
        "right",
        "leftWidth",
        "rightWidth",
        "layoutA",
    ] {
        if let Some(value) = changes.workspace.get(key) {
            doc["workspace"][key] = value.clone();
        }
    }
    Ok(doc)
}

#[tauri::command]
pub fn save_workspace(
    window: WebviewWindow,
    store: State<Store>,
    revision: i64,
    changes: Changes,
) -> Result<i64, String> {
    let library = store.library(&window)?;
    let current = library.load()?;
    if current.revision != revision {
        return Err("自动化库已更新，请重新打开工作台".into());
    }
    let document = merge(current.document, changes)?;
    library.save(revision, &document)
}

#[tauri::command]
pub async fn run_wait(
    window: WebviewWindow,
    id: String,
    revision: i64,
    epoch: u64,
    progress: tauri::ipc::Channel<Value>,
) -> Result<Value, String> {
    use tauri::Manager;
    super::emergency::check(window.app_handle(), epoch)?;
    tauri::async_runtime::spawn_blocking(move || {
        let store = window.state::<Store>();
        let library = store.library(&window)?;
        window
            .state::<rmt_desktop::Runtime>()
            .run_wait(library, &id, revision, epoch, |event| {
                let _ = progress.send(event);
            })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn stop_wait(runtime: State<rmt_desktop::Runtime>, run: String) {
    runtime.cancel(Some(&run))
}

#[tauri::command]
pub fn wait_history(
    window: WebviewWindow,
    store: State<Store>,
    id: String,
) -> Result<Vec<Value>, String> {
    Ok(store
        .library(&window)?
        .history(&id, None, 0)?
        .into_iter()
        .filter_map(|r| {
            let mut details = r["details"].clone();
            details.get("run")?;
            match r["status"].as_str()? {
                "running" => return None,
                "interrupted" => details["result"] = json!("真实运行已中断"),
                _ => {}
            }
            Some(details)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_keeps_source_configuration() {
        let source = json!({"id":"src","kind":"macro","name":"原件","onStart":"src","onStop":"other","steps":[{"children":[{"callee":"src"}]}],"variables":{"基础延时":42},"window":{"opaque":9007199254740993_u64}});
        let copy = uuid::Uuid::new_v4().to_string();
        let changes = json!({"items":[source,{"id":copy,"kind":"macro","name":"副本","copyFrom":"src","enabled":false}],"copies":[{"src":copy}],"trash":[],"workspace":{}});
        let saved = merge(
            json!({"items":[source],"trash":[]}),
            serde_json::from_value(changes).unwrap(),
        )
        .unwrap();
        let row = &saved["items"][1];
        assert_eq!(row["variables"], source["variables"]);
        assert_eq!(row["window"], source["window"]);
        assert_eq!(row["enabled"], false);
        assert_eq!(row["id"], copy);
        assert_eq!(row["onStart"], copy);
        assert_eq!(row["onStop"], "other");
        assert_eq!(row["steps"][0]["children"][0]["callee"], copy);
    }

    #[test]
    fn pasted_call_keeps_copy_target() {
        let item = json!({"id":"c","kind":"macro","name":"粘贴目标","steps":[]});
        let step = json!({"id":"s","kind":"call","callee":"b"});
        let patch = json!({"items":[{"id":"c","name":"粘贴目标","kind":"macro","instructions":[{"id":"s","raw":step.to_string(),"copyPath":[0]}]}],"copies":[{"a":"a2","b":"b2"}],"trash":[],"workspace":{}});
        let saved = merge(
            json!({"items":[item],"trash":[]}),
            serde_json::from_value(patch).unwrap(),
        )
        .unwrap();
        assert_eq!(saved["items"][0]["steps"][0]["callee"], "b2");
    }

    #[test]
    fn mouse_edits_keep_hidden_parameters() {
        let rows = json!([
            {"id":"c","raw":json!({"id":"c","kind":"click","value":"1,2","extra":9007199254740993_u64}).to_string(),
             "edits":{"button":"right","clickMode":"double","space":"screen","offset":"-2,5"}},
            {"id":"s","raw":json!({"id":"s","kind":"scroll","value":"$位置","horizontal":true}).to_string(),
             "edits":{"delta":"-3","horizontal":false}}
        ]);
        let saved = assemble(serde_json::from_value(rows).unwrap(), &[]).unwrap();
        assert_eq!(
            saved,
            json!([
                {"id":"c","kind":"click","value":"1,2","extra":9007199254740993_u64,
                 "button":"right","clickMode":"double","space":"screen","offset":"-2,5"},
                {"id":"s","kind":"scroll","value":"$位置","horizontal":false,"delta":"-3"}
            ])
        );
    }

    #[test]
    fn round_trip_mixed_instructions() {
        let plugin = json!({"id":"p","kind":"extension","instruction":"a:b","params":{"n":9007199254740993_u64}});
        let group = json!({"id":"g","kind":"loop","children":[plugin]});
        let wait = json!({"id":"w","kind":"wait","value":"500","extra":42});
        let key = json!({"id":"k","kind":"press","value":"F","extra":9007199254740993_u64});
        let items = json!([{"id":"m","kind":"macro","name":"混合","steps":[wait,group,key]}]);
        let raw = entries(&items)[0]["instructions"].clone();
        let rows = json!([
            {"id":"g","raw":raw[1]},
            {"id":"w","raw":raw[0],"edits":{"value":"1000"}},
            {"id":"copy","raw":raw[1]},
            {"id":"k","raw":raw[2],"edits":{"value":"K","keyMode":"down","duration":"137","sides":true}}
        ]);
        let patch = json!({"items":[{"id":"m","kind":"macro","name":"混合","instructions":rows}],"trash":[],"workspace":{}});
        let doc = merge(
            json!({"items":items,"workspace":{}}),
            serde_json::from_value(patch).unwrap(),
        )
        .unwrap();
        let saved = &doc["items"][0]["steps"];
        assert_eq!(saved[0], group);
        assert_eq!(
            saved[1],
            json!({"id":"w","kind":"wait","value":"1000","extra":42})
        );
        assert_ne!(saved[2]["children"][0]["id"], "p");
        assert_eq!(saved[2]["children"][0]["params"], plugin["params"]);
        assert_eq!(
            saved[3],
            json!({"id":"k","kind":"press","value":"K","keyMode":"down","duration":"137",
                "sides":true,"extra":9007199254740993_u64})
        );
        let mut duplicate = rows;
        duplicate[2]["id"] = json!("w");
        assert!(assemble(serde_json::from_value(duplicate).unwrap(), &[]).is_err());
    }

    #[test]
    fn preserve_macro_payload_and_reject_missing_items() {
        let original = json!({
            "version":1,"workspace":{"tabs":[],"selections":{"m":"s"}},
            "items":[{"id":"m","name":"原名","kind":"macro","parent":null,
                "steps":[{"id":"s","kind":"extension","instruction":"test.ocr","value":"$图片"}],
                "rules":[{"kind":"event","event":"custom"}],"unknown":9007199254740993_u64}]
        });
        let mut patch = json!({"items":[],"trash":[],"workspace":{"tabs":[]}});
        assert!(
            merge(
                original.clone(),
                serde_json::from_value(patch.clone()).unwrap()
            )
            .is_err()
        );
        patch["trash"] = json!([{"id":"bin","roots":["m"],"items":[
            {"id":"m","kind":"macro","name":"新名","parent":null,"steps":[]}
        ]}]);
        let result = merge(original.clone(), serde_json::from_value(patch).unwrap()).unwrap();
        let mut expected = original["items"][0].clone();
        expected["name"] = json!("新名");
        assert_eq!(result["trash"][0]["items"][0], expected);
        assert_eq!(result["workspace"], original["workspace"]);
    }
}
