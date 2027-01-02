use crate::variables::{Definition, Vars};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::{path::Path, sync::Mutex};
mod drafts;
mod migration;
#[cfg(test)]
mod recovery;

pub struct Library(
    Mutex<Connection>,
    #[allow(dead_code)] std::fs::File,
    pub(crate) std::path::PathBuf,
    // 保存失败时保留待写文档，避免自动触发读取旧内容。
    Mutex<Option<Value>>,
);

#[derive(Serialize)]
pub struct Snapshot {
    pub revision: i64,
    pub document: Value,
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Library {
    pub fn first_fire(&self, id: &str, at: u64) -> Result<bool, String> {
        self.0
            .lock()
            .map_err(error)?
            .execute("INSERT OR IGNORE INTO fired VALUES(?,?)", params![id, at])
            .map(|n| n == 1)
            .map_err(error)
    }
    fn refresh(db: &Connection, vars: &mut Vars) -> Result<(), String> {
        let mut query = db
            .prepare_cached("SELECT id,kind,value FROM live_values")
            .map_err(error)?;
        let mut rows = query.query([]).map_err(error)?;
        let names: std::collections::HashMap<_, _> = vars
            .defs
            .iter()
            .filter(|(name, _)| name.starts_with("全局."))
            .map(|(name, def)| (def.id.clone(), name.clone()))
            .collect();
        while let Some(row) = rows.next().map_err(error)? {
            let id: String = row.get(0).map_err(error)?;
            if let Some(name) = names.get(&id) {
                let kind: String = row.get(1).map_err(error)?;
                if kind != vars.defs[name].kind {
                    return Err(format!("运行期间变量类型已更改 {name}"));
                }
                vars.set(
                    name,
                    serde_json::from_str(&row.get::<_, String>(2).map_err(error)?)
                        .map_err(error)?,
                );
            }
        }
        Ok(())
    }
    pub fn refresh_globals(&self, vars: &mut Vars) -> Result<(), String> {
        if vars.defs.keys().any(|n| n.starts_with("全局.")) {
            Self::refresh(&*self.0.lock().map_err(error)?, vars)?;
        }
        Ok(())
    }
    pub fn assign_global(
        &self,
        vars: &mut Vars,
        name: &str,
        source: &str,
    ) -> Result<Value, String> {
        self.update_global(vars, name, |scope, kind| scope.resolve(kind, source))
    }
    pub fn write_global(&self, vars: &mut Vars, name: &str, value: Value) -> Result<Value, String> {
        self.update_global(vars, name, |_, _| Ok(value))
    }
    fn update_global(
        &self,
        vars: &mut Vars,
        name: &str,
        resolve: impl FnOnce(&Vars, &str) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let mut db = self.0.lock().map_err(error)?;
        let tx = db.transaction().map_err(error)?;
        Self::refresh(&tx, vars)?;
        let Definition { id, kind, .. } = vars.definition(name)?;
        let persistent: bool = tx
            .query_row(
                "SELECT persistent FROM global_defs WHERE id=? AND kind=?",
                params![id, kind],
                |r| r.get(0),
            )
            .map_err(|_| format!("全局变量已移除或类型改变 {name}"))?;
        let value = resolve(vars, kind)?;
        let encoded = value.to_string();
        tx.execute(
            "INSERT OR REPLACE INTO live_values VALUES(?,?,?)",
            params![id, kind, encoded],
        )
        .map_err(error)?;
        if persistent {
            tx.execute(
                "INSERT OR REPLACE INTO persistent_values VALUES(?,?,?)",
                params![id, kind, encoded],
            )
            .map_err(error)?;
        }
        tx.commit().map_err(error)?;
        vars.set(name, value.clone());
        Ok(value)
    }
    fn sync_globals(db: &Connection, doc: &Value) -> Result<(), String> {
        db.execute("DELETE FROM global_defs", []).map_err(error)?;
        for row in doc["globals"].as_array().into_iter().flatten() {
            let id = row["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("全局变量缺少标识")?;
            db.execute(
                "INSERT INTO global_defs VALUES(?,?,?)",
                params![
                    id,
                    row["type"].as_str().unwrap_or("number"),
                    row["persistent"] == true
                ],
            )
            .map_err(error)?;
        }
        db.execute_batch("DELETE FROM live_values WHERE (id,kind) NOT IN (SELECT id,kind FROM global_defs);
            DELETE FROM persistent_values WHERE (id,kind) NOT IN (SELECT id,kind FROM global_defs WHERE persistent=1);
            INSERT OR IGNORE INTO persistent_values SELECT id,kind,value FROM live_values
                WHERE id IN (SELECT id FROM global_defs WHERE persistent=1);").map_err(error)?;
        Ok(())
    }
    pub fn set_paused(&self, paused: bool) -> Result<(), String> {
        let db = self.0.lock().map_err(error)?;
        if paused {
            db.execute("INSERT OR REPLACE INTO controls VALUES('paused',1)", [])
                .map_err(error)?;
        } else {
            db.execute(
                "INSERT OR REPLACE INTO controls VALUES('paused',0),('interrupted',0)",
                [],
            )
            .map_err(error)?;
        }
        Ok(())
    }
    pub fn diagnostic(&self) -> Result<Value, String> {
        let db = self.0.lock().map_err(error)?;
        let check: String = db
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
            .map_err(error)?;
        let interrupted: i64 = db
            .query_row(
                "SELECT count(*) FROM runs WHERE status='interrupted'",
                [],
                |row| row.get(0),
            )
            .map_err(error)?;
        let warn: bool = db
            .query_row(
                "SELECT COALESCE((SELECT value FROM controls WHERE name='interrupted'),0)",
                [],
                |row| row.get(0),
            )
            .map_err(error)?;
        Ok(
            json!({"directory":self.2.parent(),"check":check,"interrupted":interrupted,"warning":warn}),
        )
    }
    pub fn paused(&self) -> Result<bool, String> {
        self.0
            .lock()
            .map_err(error)?
            .query_row(
                "SELECT COALESCE((SELECT value FROM controls WHERE name='paused'),0)",
                [],
                |r| r.get(0),
            )
            .map_err(error)
    }
    pub fn begin(&self, run: &str, item: &Value) -> Result<(), String> {
        self.begin_with_details(run, item, json!({}))
    }
    pub(crate) fn begin_with_details(
        &self,
        run: &str,
        item: &Value,
        details: Value,
    ) -> Result<(), String> {
        self.0
            .lock()
            .map_err(error)?
            .execute(
                "INSERT INTO runs VALUES(?,?,unixepoch('subsec')*1000,'running',?,?)",
                params![
                    run,
                    item["id"].as_str().ok_or("缺少宏标识")?,
                    item.to_string(),
                    details.to_string()
                ],
            )
            .map_err(error)?;
        Ok(())
    }
    pub fn finish(&self, run: &str, status: &str, details: Value) -> Result<(), String> {
        self.0
            .lock()
            .map_err(error)?
            .execute(
                "UPDATE runs SET status=?, details=? WHERE id=?",
                params![status, details.to_string(), run],
            )
            .map_err(error)?;
        Ok(())
    }
    pub fn run_details(&self, id: &str, run: &str) -> Result<Value, String> {
        let db = self.0.lock().map_err(error)?;
        let (snapshot, details): (String, String) = db
            .query_row(
                "SELECT snapshot,details FROM runs WHERE macro_id=? AND id=?",
                params![id, run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(error)?;
        Ok(
            json!({"snapshot":serde_json::from_str::<Value>(&snapshot).map_err(error)?,"details":serde_json::from_str::<Value>(&details).map_err(error)?}),
        )
    }
    pub fn history(
        &self,
        id: &str,
        status: Option<&str>,
        offset: u32,
    ) -> Result<Vec<Value>, String> {
        let db = self.0.lock().map_err(error)?;
        let mut query=db.prepare("SELECT id,started,status,json_remove(details,'$.trace') FROM runs
            WHERE macro_id=?1 AND (?2 IS NULL OR status=?2) ORDER BY started DESC,rowid DESC LIMIT 50 OFFSET ?3").map_err(error)?;
        let mut result = vec![];
        let mut rows = query.query(params![id, status, offset]).map_err(error)?;
        while let Some(row) = rows.next().map_err(error)? {
            let details: Value =
                serde_json::from_str(&row.get::<_, String>(3).map_err(error)?).map_err(error)?;
            result.push(json!({"id":row.get::<_,String>(0).map_err(error)?,"started":row.get::<_,f64>(1).map_err(error)?,
                "status":row.get::<_,String>(2).map_err(error)?,"details":details}));
        }
        Ok(result)
    }
    pub fn open(root: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(root).map_err(error)?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("library.lock"))
            .map_err(error)?;
        lock.try_lock()
            .map_err(|e| format!("无法独占自动化库，请检查是否已在其他窗口打开。{e}"))?;
        let path = root.join("library.sqlite3");
        let existing = path.try_exists().map_err(error)?;
        let mut db = Connection::open(path).map_err(error)?;
        let version = migration::prepare(&db, root, existing)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(error)?;
        match version {
            0 => {
                tx.execute_batch(
                    "CREATE TABLE library (
                    id INTEGER PRIMARY KEY CHECK(id=1),
                    revision INTEGER NOT NULL, document TEXT NOT NULL);
                    CREATE TABLE runs (
                    id TEXT PRIMARY KEY, macro_id TEXT NOT NULL, started INTEGER NOT NULL,
                    status TEXT NOT NULL, snapshot TEXT NOT NULL, details TEXT NOT NULL);
                    CREATE INDEX by_macro ON runs(macro_id, started DESC);
                    PRAGMA user_version=1;",
                )
                .map_err(error)?;
                let blank = json!({"version":1,"items":[],"workspace":{"tabs":[],"active":null}});
                tx.execute("INSERT INTO library VALUES(1,0,?)", [blank.to_string()])
                    .map_err(error)?;
            }
            1..=3 => (),
            _ => {
                return Err(format!(
                    "不支持此自动化库版本 {version}，请使用对应版本的工作台"
                ));
            }
        }
        if version < 2 {
            tx.execute_batch(
                "ALTER TABLE library ADD COLUMN operation TEXT; PRAGMA user_version=2;",
            )
            .map_err(error)?;
        }
        if version < 3 {
            tx.execute_batch("ALTER TABLE library ADD COLUMN bases TEXT NOT NULL DEFAULT '{}'; PRAGMA user_version=3;").map_err(error)?;
        }
        tx.execute(
            "CREATE TABLE IF NOT EXISTS controls(name TEXT PRIMARY KEY,value INTEGER NOT NULL)",
            [],
        )
        .map_err(error)?;
        let interrupted = tx
            .execute(
                "UPDATE runs SET status='interrupted' WHERE status='running'",
                [],
            )
            .map_err(error)?;
        if interrupted > 0 {
            tx.execute_batch(
                "INSERT OR REPLACE INTO controls VALUES('paused',1),('interrupted',1);",
            )
            .map_err(error)?;
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS persistent_values(id TEXT PRIMARY KEY,kind TEXT NOT NULL,value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS fired(id TEXT NOT NULL,at INTEGER NOT NULL,PRIMARY KEY(id,at));
            CREATE TEMP TABLE global_defs(id TEXT PRIMARY KEY,kind TEXT NOT NULL,persistent INTEGER NOT NULL);
            CREATE TEMP TABLE live_values(id TEXT PRIMARY KEY,kind TEXT NOT NULL,value TEXT NOT NULL);
            INSERT INTO live_values SELECT * FROM persistent_values;").map_err(error)?;
        let raw: String = tx
            .query_row("SELECT document FROM library WHERE id=1", [], |r| r.get(0))
            .map_err(error)?;
        let doc = serde_json::from_str(&raw).map_err(error)?;
        validate_container(&doc)?;
        Self::sync_globals(&tx, &doc)?;
        tx.commit().map_err(error)?;
        let library = Self(
            Mutex::new(db),
            lock,
            root.join("resources"),
            Mutex::new(None),
        );
        library.load()?;
        Ok(library)
    }

    pub fn load(&self) -> Result<Snapshot, String> {
        let db = self.0.lock().map_err(error)?;
        let (revision, raw): (i64, String) = db
            .query_row(
                "SELECT revision,document FROM library WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(error)?;
        let document = serde_json::from_str(&raw).map_err(error)?;
        validate_container(&document)?;
        Ok(Snapshot { revision, document })
    }

    pub fn save(&self, revision: i64, document: &Value) -> Result<i64, String> {
        self.commit(revision, document, None)
    }
    pub fn commit(
        &self,
        revision: i64,
        document: &Value,
        backup: Option<&Value>,
    ) -> Result<i64, String> {
        self.write(revision, document, backup, None)
    }
    pub fn save_operation(
        &self,
        revision: i64,
        document: &Value,
        operation: &str,
    ) -> Result<i64, String> {
        uuid::Uuid::parse_str(operation).map_err(error)?;
        let mut pending = self.3.lock().map_err(error)?;
        let result = self.write(revision, document, None, Some(operation));
        *pending = result.is_err().then(|| document.clone());
        result
    }

    pub fn launch_snapshot(&self, id: &str) -> Result<Snapshot, String> {
        use crate::{
            engine::{Plan, resolved},
            shortcuts::rules::allowed,
        };
        let pending = self.3.lock().map_err(error)?;
        let snapshot = self.load()?;
        if let Some(draft) = pending.as_ref() {
            let saved = &snapshot.document;
            if validate_container(draft).is_err()
                || draft["globals"] != saved["globals"]
                || Plan::build(saved, id)?.items.iter().any(|(key, item)| {
                    resolved(draft, key).ok().is_none_or(|candidate| {
                        candidate != *item || allowed(saved, item) != allowed(draft, &candidate)
                    })
                })
            {
                return Err("宏或依赖尚未保存，请先重试保存".into());
            }
        }
        Ok(snapshot)
    }
    fn write(
        &self,
        revision: i64,
        document: &Value,
        backup: Option<&Value>,
        operation: Option<&str>,
    ) -> Result<i64, String> {
        validate_container(document)?;
        let mut db = self.0.lock().map_err(error)?;
        let tx = db.transaction().map_err(error)?;
        let raw = document.to_string();
        if let Some(id) = operation {
            let (same, replay): (bool, bool) = tx
                .query_row(
                    "SELECT operation IS ?1,revision=?2+1 AND document=?3 FROM library WHERE id=1",
                    params![id, revision, raw],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(error)?;
            if same {
                return if replay {
                    Ok(revision + 1)
                } else {
                    Err("保存操作标识重复，内容或修订不一致".into())
                };
            }
        }
        let bases = drafts::advance(&tx, revision, document, backup)?;
        let changed = tx
            .execute(
                "UPDATE library SET document=?,operation=?,bases=?,revision=revision+1 WHERE id=1 AND revision=?",
                params![raw,operation,bases.to_string(), revision],
            )
            .map_err(error)?;
        if changed != 1 {
            return Err("自动化库已更新，当前编辑仍保留在本窗口，请先核对其他窗口的修改".into());
        }
        if let Some(b) = backup {
            tx.execute_batch("DELETE FROM runs;DELETE FROM live_values;DELETE FROM persistent_values;DELETE FROM fired;
                INSERT OR REPLACE INTO controls VALUES('paused',1),('interrupted',0);").map_err(error)?;
            for row in b["values"].as_array().ok_or("备份缺少持久化值")? {
                let raw = row[2].as_str().ok_or("变量值格式无效")?;
                serde_json::from_str::<Value>(raw).map_err(error)?;
                tx.execute(
                    "INSERT INTO persistent_values VALUES(?,?,?)",
                    params![row[0].as_str(), row[1].as_str(), raw],
                )
                .map_err(error)?;
            }
            tx.execute_batch("INSERT INTO live_values SELECT * FROM persistent_values")
                .map_err(error)?;
            for row in b["fired"].as_array().ok_or("备份缺少定时记录")? {
                tx.execute(
                    "INSERT INTO fired VALUES(?,?)",
                    params![row[0].as_str(), row[1].as_i64()],
                )
                .map_err(error)?;
            }
            for row in b["runs"].as_array().ok_or("备份缺少历史清单")? {
                let status = match row[3].as_str() {
                    Some("running") => "interrupted",
                    Some(s) => s,
                    None => return Err("运行状态无效".into()),
                };
                let snapshot = row[4].as_str().ok_or("无效快照")?;
                let details = row[5].as_str().ok_or("无效记录")?;
                serde_json::from_str::<Value>(snapshot).map_err(error)?;
                serde_json::from_str::<Value>(details).map_err(error)?;
                tx.execute("INSERT INTO runs(id,macro_id,started,status,snapshot,details) VALUES(?,?,?,?,?,?)",
                    params![row[0].as_str(),row[1].as_str(),row[2].as_i64(),status,snapshot,details]).map_err(error)?;
            }
        }
        Self::sync_globals(&tx, document)?;
        tx.commit().map_err(error)?;
        Ok(revision + 1)
    }
    pub fn backup(&self, history: bool) -> Result<Value, String> {
        let db = self.0.lock().map_err(error)?;
        let raw: String = db
            .query_row("SELECT document FROM library WHERE id=1", [], |r| r.get(0))
            .map_err(error)?;
        let document: Value = serde_json::from_str(&raw).map_err(error)?;
        let read = |sql: &str| -> Result<Vec<Value>, String> {
            let mut query = db.prepare(sql).map_err(error)?;
            let rows = query
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(error)?;
            rows.map(|s| serde_json::from_str(&s.map_err(error)?).map_err(error))
                .collect()
        };
        let values = read("SELECT json_array(id,kind,value) FROM persistent_values")?;
        let fired = read("SELECT json_array(id,at) FROM fired")?;
        let runs = if history {
            read("SELECT json_array(id,macro_id,started,status,snapshot,details) FROM runs")?
        } else {
            vec![]
        };
        Ok(
            json!({"document":document,"bases":drafts::read(&db)?,"values":values,"runs":runs,"fired":fired}),
        )
    }
}

// Incomplete step parameters belong to the draft. Validate them before execution.
pub(crate) fn validate_container(doc: &Value) -> Result<(), String> {
    if doc["version"] != 1 || !doc["workspace"]["tabs"].is_array() {
        return Err("工作区格式不正确".into());
    }
    let mut ids = std::collections::HashSet::new();
    for item in doc["items"].as_array().ok_or("缺少自动化清单")? {
        let id = item["id"].as_str().ok_or("缺少内容标识")?;
        if id.is_empty() || !ids.insert(id) {
            return Err("内容标识为空或重复".into());
        }
        match item["kind"].as_str() {
            Some("folder") => (),
            Some("macro") if item["steps"].is_array() => (),
            _ => return Err("不支持的内容格式".into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_global_increments_and_persistent_rename() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let db = Library::open(&dir).unwrap();
        let mut doc = db.load().unwrap().document;
        doc["globals"] = json!([
            {"id":"x","name":"总计","value":"0","persistent":true},
            {"id":"y","name":"临时","type":"text","value":"初始"}
        ]);
        db.save(0, &doc).unwrap();
        let make = || Vars::from_item(&Value::Null, &doc["globals"]).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let mut vars = make();
                    for _ in 0..25 {
                        db.assign_global(&mut vars, "全局.总计", "=$全局.总计 + 1")
                            .unwrap();
                    }
                });
            }
        });
        db.assign_global(&mut make(), "全局.临时", "修改").unwrap();
        let mut reader = make();
        db.refresh_globals(&mut reader).unwrap();
        assert_eq!(reader.values["全局.临时"], "修改");
        assert_eq!(reader.values["全局.总计"], 100);
        doc["globals"][0]["name"] = json!("累计");
        db.save(1, &doc).unwrap();
        drop(db);
        let db = Library::open(&dir).unwrap();
        let mut reader = Vars::from_item(&Value::Null, &doc["globals"]).unwrap();
        db.refresh_globals(&mut reader).unwrap();
        assert_eq!(reader.values["全局.临时"], "初始");
        assert_eq!(reader.values["全局.累计"], 100);
        doc["globals"] = json!([]);
        db.save(2, &doc).unwrap();
        assert!(db.assign_global(&mut reader, "全局.累计", "1").is_err());
        drop(db);
        std::fs::remove_file(dir.join("library.sqlite3")).unwrap();
        std::fs::remove_file(dir.join("library.lock")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn restore_workspace_and_invalid_draft_without_stale_overwrite() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let db = Library::open(&dir).unwrap();
        let mut draft = db.load().unwrap().document;
        draft["items"] = json!([{"kind":"macro","id":"m","steps":[{"kind":"wait","value":"?"}]}]);
        draft["workspace"] = json!({"tabs":["m"],"active":"m"});
        assert_eq!(db.save(0, &draft).unwrap(), 1);
        assert!(db.save(0, &draft).is_err());
        let mut invalid = draft.clone();
        invalid["items"] = json!([draft["items"][0], draft["items"][0]]);
        assert!(db.save(1, &invalid).is_err());
        assert!(Library::open(&dir).is_err());
        db.begin("crashed", &draft["items"][0]).unwrap();
        drop(db);
        assert_eq!(
            Library::open(&dir).unwrap().history("m", None, 0).unwrap()[0]["status"],
            "interrupted"
        );
        {
            let recovered = Library::open(&dir).unwrap();
            assert!(recovered.paused().unwrap());
            assert_eq!(recovered.diagnostic().unwrap()["warning"], true);
            recovered.set_paused(false).unwrap();
            assert_eq!(recovered.diagnostic().unwrap()["warning"], false);
        }
        let restored = Library::open(&dir).unwrap().load().unwrap();
        assert_eq!(restored.revision, 1);
        assert_eq!(restored.document, draft);
        std::fs::remove_file(dir.join("library.sqlite3")).unwrap();
        std::fs::remove_file(dir.join("library.lock")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
