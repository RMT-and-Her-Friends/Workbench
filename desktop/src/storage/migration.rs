use super::*;
use rusqlite::OpenFlags;

pub(super) fn prepare(db: &Connection, root: &Path, existing: bool) -> Result<i64, String> {
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(error)?;
    if version == 0 && existing {
        return Err("已有数据库为空或缺少版本信息，请检查备份后恢复".into());
    }
    if matches!(version, 1 | 2) {
        snapshot(db, root, version).map_err(|e| format!("无法生成升级前备份，已取消升级。{e}"))?;
    }
    Ok(version)
}

fn snapshot(db: &Connection, root: &Path, version: i64) -> Result<(), String> {
    let dir = if root.file_name().is_some_and(|name| name == ".rmt") {
        root.join("backups").join("recovery")
    } else {
        root.join("recovery")
    };
    std::fs::create_dir_all(&dir).map_err(error)?;
    let path = dir.join(format!("v{version}-{}.sqlite3", uuid::Uuid::new_v4()));
    let tmp = path.with_extension("partial");
    db.backup("main", &tmp, None).map_err(error)?;
    {
        let copy =
            Connection::open_with_flags(&tmp, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(error)?;
        let result: String = copy
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(error)?;
        let read = |conn: &Connection| {
            conn.query_row(
                "SELECT revision,document FROM library WHERE id=1",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .map_err(error)
        };
        if result != "ok" || read(&copy)? != read(db)? {
            return Err("数据库副本校验失败".into());
        }
    }
    std::fs::rename(tmp, path).map_err(error)
}
