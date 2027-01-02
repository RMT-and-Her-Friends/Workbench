use crate::Library;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
};

static PLUGINS: OnceLock<PathBuf> = OnceLock::new();
pub(crate) fn plugins() -> Option<&'static Path> {
    PLUGINS.get().map(PathBuf::as_path)
}

pub(crate) fn default_root(home: &Path, local: &Path) -> Result<PathBuf, String> {
    let root = home.join(".rmt");
    let legacy = local.join("com.rmtfriends.workbench.desktop");
    migrate(&legacy, &root).map_err(|e| {
        format!(
            "迁移自动化库失败（{} → {}） {e}",
            legacy.display(),
            root.display()
        )
    })?;
    Ok(root)
}

type MigrationResult = Result<(), Box<dyn std::error::Error>>;

// 仅迁移应用数据，不复制 WebView 缓存。已有文件内容不同时停止，不替换。
fn copy_tree(from: &Path, to: &Path) -> MigrationResult {
    if !from.try_exists()? {
        return Ok(());
    }
    if from.symlink_metadata()?.is_symlink() || to.is_symlink() {
        return Err("迁移目录中存在链接".into());
    }
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for file in fs::read_dir(from)? {
            let entry = file?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else if !to.try_exists()? {
        let tmp = to.with_extension(format!("{}.partial", uuid::Uuid::new_v4()));
        fs::copy(from, &tmp)?;
        fs::rename(tmp, to)?;
    } else if fs::read(from)? != fs::read(to)? {
        return Err(format!("文件已存在且内容不同 {}", to.display()).into());
    }
    Ok(())
}

fn migrate(old: &Path, root: &Path) -> MigrationResult {
    let db = root.join("library.sqlite3");
    let source = old.join("library.sqlite3");
    if db.try_exists()? || !source.try_exists()? {
        return Ok(());
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(old.join("library.lock"))?;
    lock.try_lock()
        .map_err(|_| "请关闭正在使用旧库的工作台后重试")?;
    if db.try_exists()? {
        return Ok(());
    }
    fs::create_dir_all(root)?;
    let target_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("library.lock"))?;
    target_lock
        .try_lock()
        .map_err(|_| "目标库正在使用，未迁移")?;
    if db.try_exists()? {
        return Ok(());
    }
    let tmp = root.join(format!("{}.partial", uuid::Uuid::new_v4()));
    let input = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    input.backup("main", &tmp, None)?;
    {
        let copy = Connection::open_with_flags(&tmp, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let check: String = copy.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        let raw: String =
            copy.query_row("SELECT document FROM library WHERE id=1", [], |r| r.get(0))?;
        crate::storage::validate_container(&serde_json::from_str(&raw)?)?;
        if check != "ok" {
            return Err("数据库副本校验失败".into());
        }
    }
    copy_tree(&old.join("resources"), &root.join("resources"))?;
    copy_tree(
        &old.join("recovery"),
        &root.join("backups").join("recovery"),
    )?;
    // 最后发布数据库，迁移中断可从仍然完整的原库重试。
    fs::rename(tmp, db)?;
    Ok(())
}

fn error(e: impl ToString) -> String {
    e.to_string()
}

pub(crate) fn open(root: &Path) -> Result<Library, String> {
    for dir in ["resources", "plugins", "backups", "logs"] {
        fs::create_dir_all(root.join(dir)).map_err(error)?;
    }
    let library = Library::open(root)?;
    let _ = PLUGINS.set(root.join("plugins"));
    if !root.join("config.json").try_exists().map_err(error)? {
        library.save_preferences(&json!({}))?;
    }
    if let Ok(mut log) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("logs/workbench.log"))
    {
        let _ = writeln!(
            log,
            "{:?} 工作台已打开自动化库",
            std::time::SystemTime::now()
        );
    }
    Ok(library)
}

impl Library {
    fn config_path(&self) -> PathBuf {
        self.2.with_file_name("config.json")
    }
    pub fn preferences(&self) -> Result<Value, String> {
        let path = self.config_path();
        if !path.try_exists().map_err(error)? {
            return Ok(json!({}));
        }
        let data: Value = serde_json::from_slice(&fs::read(path).map_err(error)?)
            .map_err(|e| format!("config.json 格式错误 {e}"))?;
        if !data.is_object() {
            return Err("config.json 需要 JSON 对象".into());
        }
        Ok(data)
    }
    pub fn save_preferences(&self, values: &Value) -> Result<(), String> {
        let mut config = self.preferences()?;
        for key in ["navigation", "lineNumbers"] {
            if let Some(value) = values.get(key) {
                config[key] = value.clone()
            }
        }
        let file = self.config_path();
        let tmp = file.with_extension(format!("{}.partial", uuid::Uuid::new_v4()));
        fs::write(&tmp, serde_json::to_vec_pretty(&config).map_err(error)?).map_err(error)?;
        fs::rename(tmp, file).map_err(error)
    }
}
