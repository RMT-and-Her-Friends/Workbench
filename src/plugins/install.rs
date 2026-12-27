//! Local packages only. Registry serializes these operations with catalog changes.
//! Inspection never writes files or starts a service. The caller verifies the
//! signature over the exact ZIP bytes before passing signed=true.
mod archive;
mod switch;
#[cfg(test)]
mod tests;

use super::*;
use archive::{Package, component, tree};
pub(crate) use switch::recover;
pub(super) use switch::revision;
use switch::{Area, Receipt};

const IO: &str = "无法读写插件目录，请检查磁盘空间、占用和写入权限。";
const CONFLICT: &str = "已有同名插件或安装目录冲突，请先检查插件目录。";
const DISABLE: &str = "请先停用该插件，再更新或回退。";
const CORRUPT: &str = "插件或备份的文件已变更，无法安全回退。";
const TRUST: &str = "无法读写插件启用记录，已取消安装。";

fn exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(m) if rmt_local_path::ordinary(&m) => Ok(true),
        Ok(_) => Err(UNSAFE.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(IO.into()),
    }
}

fn bundled_name(name: &str) -> bool {
    BUNDLED.iter().any(|item| item.name == name)
}

fn prefs(home: &Path) -> Result<BTreeMap<String, String>, String> {
    let path = home.join("plugins.enabled.json");
    if !exists(&path)? {
        return Ok(BTreeMap::new());
    }
    serde_json::from_slice(&read(&path).map_err(|_| TRUST)?).map_err(|_| TRUST.into())
}

struct Target {
    area: Area,
    root: PathBuf,
    plugin: Option<Plugin>,
    fingerprint: Option<String>,
    enabled: bool,
}

impl Target {
    fn find(home: &Path, bundled: &Path, name: &str) -> Result<Self, String> {
        if !component(name) {
            return Err(UNSAFE.into());
        }
        let area = Area::new(home, bundled, bundled_name(name))?;
        let mut root = area.dir.join(name);
        let mut plugin = None;
        if exists(&area.dir)? {
            // Manual installs may use an arbitrary folder name. Never replace a
            // different package, an invalid manifest or a duplicate by accident.
            for path in folders(&area.dir)? {
                if area.bundled && path != root {
                    continue;
                }
                if let Ok(candidate) = Plugin::discover(path.clone(), area.bundled, home)
                    && candidate.name == name
                {
                    if plugin.is_some() {
                        return Err(CONFLICT.into());
                    }
                    root = path;
                    plugin = Some(candidate);
                }
            }
        }
        if plugin.is_none() && exists(&root)? {
            return Err(CONFLICT.into());
        }
        let settings = prefs(home)?;
        let enabled = plugin
            .as_ref()
            .is_some_and(|p| p.compatibility_error.is_none() && p.trusted(settings.get(name)));
        let fingerprint = plugin.as_ref().map(|_| tree(&root)).transpose()?;
        Ok(Self {
            area,
            root,
            plugin,
            fingerprint,
            enabled,
        })
    }

    fn publish(
        &self,
        home: &Path,
        incoming: &Path,
        name: &str,
        expected_digest: Option<&str>,
    ) -> Result<Value, String> {
        if self.enabled {
            return Err(DISABLE.into());
        }
        let new_hash = tree(incoming)?;
        if expected_digest.is_some_and(|s| s != new_hash) {
            return Err(CORRUPT.into());
        }
        let new = Plugin::discover(incoming.to_owned(), self.area.bundled, home)?;
        if new.name != name {
            return Err(CORRUPT.into());
        }
        if let Some(error) = new.compatibility_error {
            return Err(error);
        }
        if (self.area.bundled || incoming.join("mcp.json").exists()) && new.launches.is_empty() {
            return Err("插件的 MCP 服务配置或可执行程序不可用。".into());
        }
        if self.fingerprint.as_ref() == Some(&new_hash) {
            return Err("已安装完全相同的插件。".into());
        }
        let folder = self
            .root
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(UNSAFE)?;
        let receipt = Receipt {
            name: name.to_owned(),
            folder: folder.into(),
            revision: storage::unique(),
            current: new_hash,
            backup: self.fingerprint.clone(),
            version: self.plugin.as_ref().map(|p| p.version.clone()),
        };
        self.area.publish(home, incoming, &receipt)?;
        Ok(json!({"name":name,"version":new.version,"bundled":self.area.bundled,"enabled":false}))
    }
}

fn plan(
    home: &Path,
    bundled: &Path,
    bytes: &[u8],
    signed: bool,
    package: &Package<'_>,
) -> Result<(Target, Value), String> {
    let doc = &package.doc;
    let field = |k: &str| {
        doc.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
    };
    let name = field("name");
    let version = field("version");
    if version.is_empty() || version.len() > 128 || version.chars().any(char::is_control) {
        return Err("请在 plugin.json 中填写有效版本。".into());
    }
    if bundled_name(name) && !signed {
        return Err("预装插件只接受通过官方签名验证的插件包。".into());
    }
    if let Some(requires) = doc
        .get("extensions")
        .and_then(|v| v.get("local.rmt.workbench"))
        .and_then(|v| v.get("requires"))
    {
        compat::check(requires)?;
    }
    let target = Target::find(home, bundled, name)?;
    let installed = target.plugin.as_ref();
    if let Some(p) = installed
        && let (Ok(new), Ok(old)) = (
            semver::Version::parse(version),
            semver::Version::parse(&p.version),
        )
        && new.cmp_precedence(&old).is_lt()
    {
        return Err("插件包版本低于已安装版本，请使用回退。".into());
    }
    let preview = json!({"name":name,"version":version,
        "displayName":if field("displayName").is_empty(){name}else{field("displayName")},
        "bundled":target.area.bundled,"signed":signed,"enabled":target.enabled,
        "installedVersion":installed.map(|p| &p.version),"installedStamp":installed.map(|p|&p.stamp),
        "installedDigest":target.fingerprint,"sha256":digest(bytes),"size":package.size,"files":package.files});
    Ok((target, preview))
}

pub(crate) fn inspect(
    home: &Path,
    bundled: &Path,
    bytes: &[u8],
    signed: bool,
) -> Result<Value, String> {
    let mut package = Package::open(bytes)?;
    let (_, preview) = plan(home, bundled, bytes, signed, &package)?;
    package.unpack(None)?;
    Ok(preview)
}

pub(crate) fn install(
    home: &Path,
    bundled: &Path,
    bytes: &[u8],
    signed: bool,
    expected: &Value,
) -> Result<Value, String> {
    let mut package = Package::open(bytes)?;
    let (target, preview) = plan(home, bundled, bytes, signed, &package)?;
    if preview != *expected {
        return Err(STALE.into());
    }
    if target.enabled {
        return Err(DISABLE.into());
    }
    let name = preview["name"].as_str().unwrap();
    let _lock = target.area.lock()?;
    let stage = target
        .area
        .state
        .join(format!("stage-{}", storage::unique()));
    fs::create_dir(&stage).map_err(|_| IO)?;
    let incoming = stage.join(name);
    let result = (|| {
        fs::create_dir(&incoming).map_err(|_| IO)?;
        package.unpack(Some(&incoming))?;
        let (current, check) = plan(home, bundled, bytes, signed, &package)?;
        if check != preview {
            return Err(STALE.into());
        }
        current.publish(home, &incoming, name, None)
    })();
    let _ = fs::remove_dir_all(stage);
    result
}

pub(crate) fn rollback(
    home: &Path,
    bundled: &Path,
    name: &str,
    stamp: &str,
) -> Result<Value, String> {
    if !component(name) {
        return Err(UNSAFE.into());
    }
    let area = Area::new(home, bundled, bundled_name(name))?;
    let _lock = area.lock()?;
    let target = Target::find(home, bundled, name)?;
    let plugin = target.plugin.as_ref().ok_or(STALE)?;
    if plugin.stamp != stamp {
        return Err(STALE.into());
    }
    if target.enabled {
        return Err(DISABLE.into());
    }
    let receipt = area.receipt(name)?.ok_or(CORRUPT)?;
    if target.fingerprint.as_ref() != Some(&receipt.current) {
        return Err(
            "当前插件目录内容已变化。请备份自行修改的文件，移出新增文件并恢复原内容后再回退。"
                .into(),
        );
    }
    if area.dir.join(&receipt.folder) != target.root {
        return Err(CORRUPT.into());
    }
    let backup = area.backup(&receipt)?.ok_or(CORRUPT)?;
    target.publish(home, &backup, name, receipt.backup.as_deref())
}

pub(crate) fn previous(home: &Path, bundled: &Path, name: &str) -> Option<String> {
    if !component(name) {
        return None;
    }
    let area = Area::new(home, bundled, bundled_name(name)).ok()?;
    let receipt = area.receipt(name).ok()??;
    area.backup(&receipt).ok()??;
    receipt.version.map(|s| {
        if s.is_empty() {
            "未知版本".into()
        } else {
            s
        }
    })
}
