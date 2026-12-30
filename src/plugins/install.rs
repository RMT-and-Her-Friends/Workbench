//! Local and verified online packages. Registry serializes these operations with catalog changes.
//! Inspection never writes files or starts a service. The caller verifies the
//! signature over the exact ZIP bytes before passing signed=true.
use std::sync::LazyLock;
mod archive;
mod cleanup;
pub(super) mod data;
pub(crate) mod defaults;
mod switch;
#[cfg(test)]
mod tests;

use super::*;
pub(crate) use archive::Package;
pub(super) use archive::component;
use archive::tree;
pub(crate) use switch::recover;
pub(super) use switch::revision;
use switch::{Area, Receipt};

pub(super) fn contents(root: &Path) -> Result<String, String> {
    archive::fingerprint(root, None, false)
}

const IO: &str = "无法读写插件目录，请检查磁盘空间、占用和写入权限。";
const CONFLICT: &str = "已有同名插件或安装目录冲突，请先检查插件目录。";
const DISABLE: &str = "请先停用该插件，再更新或回退。";
const CORRUPT: &str = "插件或备份的文件已变更，无法安全回退。";

fn exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(m) if rmt_local_path::ordinary(&m) => Ok(true),
        Ok(_) => Err(UNSAFE.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(IO.into()),
    }
}

pub(crate) fn bundled_name(name: &str) -> bool {
    BUNDLED.iter().any(|item| item.name == name)
}

#[derive(Clone, Copy)]
struct Publication<'a> {
    source: &'a str,
    revision: Option<&'a str>,
    data: Option<&'a data::Lineage>,
}
impl<'a> Publication<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            revision: None,
            data: None,
        }
    }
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
                if let Ok(candidate) =
                    Plugin::discover_named(path.clone(), area.bundled, home, Some(name))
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
            .is_some_and(|p| p.assessment.problem.is_none() && p.trusted(settings.get(name)));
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
        publication: Publication<'_>,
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
        if let Some(error) = new.assessment.problem {
            return Err(error);
        }
        if (self.area.bundled || incoming.join("mcp.json").exists())
            && new.runtime.is_none()
            && new.launches.is_empty()
        {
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
        let old = self.area.receipt(name)?;
        let receipt = Receipt {
            data: publication.data.cloned(),
            previous_data: self.plugin.as_ref().map(|p| p.owner.lineage.clone()),
            source: publication.source.to_owned(),
            previous_source: old
                .filter(|r| {
                    self.fingerprint
                        .as_ref()
                        .is_some_and(|t| r.matches_tree(&self.root, t))
                })
                .map(|r| r.source)
                .unwrap_or_default(),
            name: name.to_owned(),
            folder: folder.into(),
            revision: publication
                .revision
                .map_or_else(storage::unique, str::to_owned),
            current: new_hash,
            backup: self.fingerprint.clone(),
            version: self.plugin.as_ref().map(|p| p.version.clone()),
        };
        self.area.publish(home, incoming, &receipt)?;
        let mut result =
            json!({"name":name,"version":new.version,"bundled":self.area.bundled,"enabled":false});
        // The optional combined trust action must name this exact publication,
        // never a same-name directory from a subsequent refresh.
        if let Ok(installed) = Plugin::discover(self.root.clone(), self.area.bundled, home)
            && tree(&self.root).as_ref() == Ok(&receipt.current)
            && installed.name == name
        {
            result["stamp"] = json!(installed.stamp);
        }
        Ok(result)
    }
}

// Package payloads can include large executables. Keep the same SHA-256
// receipts for both unpacked directories and archives.
pub(super) fn package_digest(bytes: &[u8]) -> String {
    hex(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, bytes).as_ref())
}

fn plan(
    home: &Path,
    bundled: &Path,
    bytes: &[u8],
    signed: bool,
    package: &Package<'_>,
) -> Result<(Target, Value), String> {
    let doc = &package.doc;
    let field = |k: &str| doc.get(k).and_then(Value::as_str).unwrap_or_default();
    let name = field("name");
    let display_name = field("displayName").trim();
    let version = field("version");
    if version.is_empty() || version.len() > 128 || version.chars().any(char::is_control) {
        return Err("请在 plugin.json 中填写有效版本。".into());
    }
    if bundled_name(name) && !signed {
        return Err("预装插件只接受通过官方签名验证的插件包。".into());
    }
    let settings = doc
        .get("extensions")
        .and_then(|v| v.get("local.rmt.workbench"));
    if let Some(settings) = settings {
        declarations(settings)?;
    }
    if let Some(spec) = settings.and_then(|m| m.get("runtimeService")) {
        let entry = service::validate(spec)?;
        if bundled_name(name) || !matches!(package.layout.get(Path::new(entry)), Some(Some(_))) {
            return Err("服务入口缺失或不是独立服务插件。".into());
        }
    }
    let requires = settings.and_then(|v| v.get("requires"));
    let assessment = Environment::default().assess(requires.unwrap_or(&json!({})));
    assessment.compatible()?;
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
        "requires":requires,"platform":assessment.view(),
        "runtimeRequirement":requires.and_then(|v|v.get("runtime")),
        "displayName":if display_name.is_empty(){name}else{display_name},
        "bundled":target.area.bundled,"signed":signed,"enabled":target.enabled,
        "installedVersion":installed.map(|p| &p.version),"installedStamp":installed.map(|p|&p.stamp),
        "installedDigest":target.fingerprint,"sha256":package_digest(bytes),"size":package.size,"files":package.files});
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
    install_from(home, bundled, bytes, signed, expected, false)
}
pub(crate) fn install_from(
    home: &Path,
    bundled: &Path,
    bytes: &[u8],
    signed: bool,
    expected: &Value,
    community: bool,
) -> Result<Value, String> {
    let source = if signed {
        "optional"
    } else if community {
        "community"
    } else {
        "local"
    };
    let package = Package::open(bytes)?;
    let (target, preview) = plan(home, bundled, bytes, signed, &package)?;
    if preview != *expected {
        return Err(STALE.into());
    }
    if target.enabled {
        return Err(DISABLE.into());
    }
    publish_zip(
        home,
        bundled,
        bytes,
        package,
        (target, preview),
        Publication::new(source),
    )
}

// The original 0.9.2 builds recorded seeded UI packages as local ZIPs.
// Migrate only exact shipped trees, never arbitrary same-name installations.
fn default_copy(target: &Target, name: &str) -> Result<bool, String> {
    let Some(r) = target.area.receipt(name)? else {
        return Ok(false);
    };
    if r.folder != name
        || r.name != name
        || target.root != target.area.dir.join(name)
        || target.fingerprint.as_ref() != Some(&r.current)
    {
        return Ok(false);
    }
    Ok(r.source == "default" || r.legacy_default())
}

impl Receipt {
    fn legacy_default(&self) -> bool {
        static LEGACY: LazyLock<BTreeMap<String, Vec<String>>> = LazyLock::new(|| {
            serde_json::from_str(include_str!("../../migrations/default-trees.json"))
                .expect("default UI digests")
        });
        self.source == "local"
            && self.backup.is_none()
            && LEGACY
                .get(&self.name)
                .is_some_and(|trees| trees.contains(&self.current))
    }

    // Only an unchanged managed publication can claim pre-namespace keys.
    // Use the same receipt and tree digest that participate in the stamp.
    pub(super) fn storage_migration(&self, root: &Path, content: &str) -> Option<Value> {
        static RULES: LazyLock<BTreeMap<String, BTreeMap<String, Vec<String>>>> =
            LazyLock::new(|| {
                serde_json::from_str(include_str!("../../migrations/workspace-storage.json"))
                    .expect("frozen workspace storage rules")
            });
        let fields = RULES.get(&self.name)?;
        if !self.matches_tree(root, content)
            || !(matches!(self.source.as_str(), "default" | "optional" | "rollback")
                || self.legacy_default())
            || !fields.iter().all(|(kind, keys)| {
                matches!(kind.as_str(), "keys" | "prefixes")
                    && keys
                        .iter()
                        .all(|key| !key.is_empty() && !key.starts_with("workbench."))
            })
        {
            return None;
        }
        Some(json!(fields))
    }
}

// Build metadata is not a release. An unparseable local version must never
// turn an unknown installation into an automatic update candidate.
pub(super) fn newer_default(incoming: &str, installed: &str) -> bool {
    match (
        semver::Version::parse(incoming),
        semver::Version::parse(installed),
    ) {
        (Ok(new), Ok(old)) => new.cmp_precedence(&old).is_gt(),
        _ => false,
    }
}

// Old releases stored service choices against the application directory.
// A disabled service used to have no profile copy. Preserve that choice
// during migration, but never recreate a service the user removed here.
pub(super) fn can_migrate_service(home: &Path, bundled: &Path, name: &str) -> Result<bool, String> {
    let area = Area::new(home, bundled, false)?;
    Ok(!exists(&area.dir.join(name))?
        && !exists(&area.state.join(format!("{name}.removed")))?
        && area.receipt(name)?.is_none())
}

#[cfg(test)]
fn sync_default(home: &Path, bundled: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let mut batch = defaults::Batch::new(storage::unique());
    batch.offer(home, bundled, name, bytes)?;
    batch.commit(home, bundled, |_| Ok(bytes.to_vec()))
}

fn publish_zip(
    home: &Path,
    bundled: &Path,
    bytes: &[u8],
    mut package: Package<'_>,
    (target, preview): (Target, Value),
    publication: Publication<'_>,
) -> Result<Value, String> {
    let source = publication.source;
    let signed = source == "optional";
    let name = preview["name"].as_str().unwrap();
    let mut publication = publication;
    if source == "local" && frontend::Defaults::new(bundled, None).identifies_frontend(name, bytes)
    {
        publication.data = Some(&data::Lineage::Distribution);
    }
    let _lock = target.area.lock()?;
    let stage = target.area.stage(name, &package.layout)?;
    let incoming = stage.join(name);
    let result = (|| {
        fs::create_dir(&incoming).map_err(|_| IO)?;
        package.unpack(Some(&incoming))?;
        let (mut current, check) = plan(home, bundled, bytes, signed, &package)?;
        if check != preview {
            return Err(STALE.into());
        }
        if source == "default" && current.plugin.is_some() {
            if !default_copy(&current, name)? {
                return Err(STALE.into());
            }
            // No active instances during startup. The new receipt invalidates
            // the old stamp until the whole batch publishes its preferences.
            current.enabled = false;
        }
        current.publish(home, &incoming, name, None, publication)
    })();
    if fs::remove_dir(&stage).is_ok() {
        let _ = fs::remove_file(stage.with_extension("owner"));
    } else {
        let _ = target.area.cleanup(&stage.with_extension("owner"));
    }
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
    target.publish(
        home,
        &backup,
        name,
        receipt.backup.as_deref(),
        Publication {
            data: receipt.previous_data.as_ref(),
            ..Publication::new(if receipt.previous_source == "default" {
                "rollback"
            } else {
                &receipt.previous_source
            })
        },
    )
}

pub(crate) fn previous(home: &Path, bundled: &Path, name: &str) -> Option<String> {
    if !component(name) {
        return None;
    }
    let area = Area::new(home, bundled, bundled_name(name)).ok()?;
    let receipt = area.receipt(name).ok()??;
    area.backup(&receipt).ok()??;
    receipt.version.map(|s| match s.trim() {
        "" => "未知版本".into(),
        version => version.to_owned(),
    })
}

// The receipt describes provenance only. Never derive enablement or grants from it.
pub(crate) fn origin(home: &Path, bundled: &Path, name: &str) -> &'static str {
    let receipt = || -> Option<String> {
        if !component(name) {
            return None;
        }
        let area = Area::new(home, bundled, false).ok()?;
        let r = area.receipt(name).ok()??;
        if tree(&area.dir.join(r.folder)).ok()? != r.current {
            return None;
        }
        Some(r.source)
    };
    match receipt().as_deref() {
        Some("default" | "rollback") => "default",
        Some("optional") => "optional",
        Some("community") => "community",
        _ => "local",
    }
}

// Move out of the scan tree. A manually installed directory may contain user files.
pub(crate) fn uninstall(
    home: &Path,
    bundled: &Path,
    name: &str,
    stamp: &str,
) -> Result<Value, String> {
    if !component(name) || bundled_name(name) {
        return Err("预装插件可停用，不能卸载。".into());
    }
    let area = Area::new(home, bundled, false)?;
    let _lock = area.lock()?;
    let target = Target::find(home, bundled, name)?;
    if target.plugin.as_ref().is_none_or(|p| p.stamp != stamp) {
        return Err(STALE.into());
    }
    if target.enabled {
        return Err(DISABLE.into());
    }
    let mut settings = prefs(home)?;
    settings.insert(name.into(), "off".into());
    save_prefs(home, &settings)?;
    let removal = storage::unique();
    let slot = area.state.join(format!("removed-{removal}"));
    fs::create_dir(&slot).map_err(|_| IO)?;
    let dest = slot.join(name);
    let receipt = area.state.join(format!("{name}.json"));
    let managed = area.receipt(name)?.is_some();
    // Retire this installation before moving any files. This also covers
    // manual installs, which have no receipt to retire. If the move fails,
    // leave the disabled package on the safe side of the trust boundary.
    let generation = package_digest(format!("{name}/{stamp}/{removal}").as_bytes());
    storage::write(
        &area.state.join(format!("{name}.removed")),
        generation.as_bytes(),
    )
    .map_err(|_| IO)?;
    fs::rename(&target.root, &dest).map_err(|_| IO)?;
    if managed && fs::rename(receipt, slot.join("receipt.json")).is_err() {
        fs::rename(&dest, &target.root).map_err(|_| CORRUPT)?;
        return Err(IO.into());
    }
    Ok(json!({"name":name,"removed":true,"backup":dest}))
}
