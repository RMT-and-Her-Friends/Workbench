//! The per-package index is the commit point. Only immutable version directories
//! are written before it. Readers never execute legacy payloads.
use crate::{
    Fault, Result, capabilities, config::*, manifest::*, platform, session::exclusive, storage,
};
use base64::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
};
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Release {
    pub manifest: Value,
    pub folder: String,
    pub hashes: BTreeMap<String, String>,
    pub source: String,
}
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Package {
    pub format: usize,
    pub current: Release,
    pub previous: Option<Release>,
    pub enabled: bool,
    pub grants: Vec<String>,
    pub revision: String,
    #[serde(skip)]
    pub blocked: Option<Fault>,
}
pub type Registry = BTreeMap<String, Package>;
pub fn token() -> Result<String> {
    let mut b = [0; 24];
    getrandom::fill(&mut b).map_err(|_| "ioError")?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(b))
}
fn dir(root: &Path, name: &str) -> Result<PathBuf> {
    let d = root.join(name);
    fs::create_dir_all(&d)?;
    if !fs::symlink_metadata(&d)?.is_dir() || dunce::canonicalize(&d)? != d {
        return Err("denied".into());
    }
    Ok(d)
}
fn index(root: &Path, id: &str) -> Result<PathBuf> {
    Ok(dir(root, "extensions")?.join(format!("{}.json", storage::revision(id.as_bytes()))))
}
fn index_limit() -> usize {
    MANIFEST_LIMIT * 4
}
impl Release {
    pub fn location(&self, root: &Path) -> Result<PathBuf> {
        if !path_ok(&self.folder) || self.folder.contains('/') || !self.folder.starts_with("v2-") {
            return Err("packageDamaged".into());
        }
        let d = dir(root, "extension-versions")?.join(&self.folder);
        if dunce::canonicalize(&d)? != d {
            return Err("packageDamaged".into());
        }
        Ok(d)
    }
    pub fn read(&self, root: &Path, name: &str) -> Result<Vec<u8>> {
        let hash = self
            .hashes
            .get(name)
            .filter(|_| path_ok(name))
            .ok_or("packageDamaged")?;
        let path = self.location(root)?.join(name);
        if dunce::canonicalize(&path)? != path {
            return Err("packageDamaged".into());
        }
        let bytes = storage::read(&path, SOURCE_LIMIT)?;
        if &storage::revision(&bytes) != hash {
            return Err("packageDamaged".into());
        }
        Ok(bytes)
    }
    pub fn verify(&self, root: &Path) -> Result<()> {
        let mut files = Files::new();
        let mut total = 0;
        for name in self.hashes.keys() {
            let bytes = self.read(root, name)?;
            total += bytes.len();
            if total > SOURCE_LIMIT + MANIFEST_LIMIT {
                return Err("packageTooLarge".into());
            }
            files.insert(name.clone(), bytes);
        }
        let manifest = serde_json::from_slice(files.get("extension.json").ok_or("packageDamaged")?)
            .map_err(|_| "packageDamaged")?;
        if validate(manifest, &files)? != self.manifest {
            return Err("packageDamaged".into());
        }
        Ok(())
    }
}
impl Package {
    pub fn m(&self) -> &Value {
        &self.current.manifest
    }
    pub fn live(&self) -> bool {
        self.enabled && self.blocked.is_none()
    }
    pub fn allows(&self, k: &str) -> bool {
        self.grants.iter().any(|s| s == k)
    }
    fn load(root: &Path, path: &Path) -> Result<Self> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err("packageInvalid".into());
        }
        let mut bytes = vec![];
        BufReader::new(fs::File::open(path)?)
            .take(index_limit() as u64 + 1)
            .read_until(b'\n', &mut bytes)?;
        if bytes.len() > index_limit() {
            return Err("packageTooLarge".into());
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| "packageDamaged")?;
        let mut p: Self = if v["format"] == EXTENSION_PROTOCOL {
            serde_json::from_value(v).map_err(|_| "packageDamaged")?
        } else if v["format"] == 1 {
            Self {
                format: 1,
                current: Release {
                    manifest: json!({"id":v["manifest"]["id"],"version":v["manifest"]["version"]}),
                    ..Default::default()
                },
                revision: storage::revision(&bytes),
                ..Default::default()
            }
        } else {
            return Err("packageProtocol".into());
        };
        let id = string(p.m(), "id")?;
        if !id_ok(id) || index(root, id)? != path {
            return Err("packageDamaged".into());
        }
        p.check_platform()?;
        Ok(p)
    }
    fn check_platform(&mut self) -> Result<()> {
        let p = self;
        p.blocked = None;
        if p.format != EXTENSION_PROTOCOL
            || p.m()["protocol"] != EXTENSION_PROTOCOL
            || !compatible(&json!(workbench_sdk::HOST_API), &p.m()["hostApi"])
        {
            p.blocked = Some("packageProtocol".into())
        } else if (p.m().get("runtime").is_some()
            && p.m()["runtime"]["entries"][target()].is_null())
            || platform::surface_base().is_none()
                && items(p.m(), "views")
                    .iter()
                    .chain(items(p.m(), "pages"))
                    .any(|d| d.get("ui").is_some() && d["optional"] != true)
        {
            p.blocked = Some("packagePlatform".into())
        } else {
            capabilities::validate(p.m(), &p.grants)?
        }
        Ok(())
    }
}
pub fn discover(root: &Path) -> Result<(Registry, Vec<Fault>)> {
    let mut reg = Registry::new();
    let mut errors = vec![];
    for e in fs::read_dir(dir(root, "extensions")?)? {
        let path = e?.path();
        if !path.extension().is_some_and(|e| e == "json") {
            continue;
        }
        if reg.len() + errors.len() >= PACKAGE_COUNT {
            return Err("packageLimit".into());
        }
        match Package::load(root, &path) {
            Ok(p) => {
                reg.insert(string(p.m(), "id")?.to_owned(), p);
            }
            Err(mut e) => {
                e.detail = Some(path.display().to_string());
                errors.push(e)
            }
        }
    }
    resolve(&mut reg);
    Ok((reg, errors))
}
fn block(code: &'static str, detail: String) -> Fault {
    Fault {
        code,
        detail: Some(detail),
    }
}
fn resolve(reg: &mut Registry) {
    for p in reg.values_mut() {
        if p.blocked.as_ref().is_some_and(|f| {
            matches!(
                f.code,
                "packageDependency" | "activationCycle" | "packageConflict"
            )
        }) {
            p.blocked = None;
        }
    }
    let mut owners = BTreeMap::new();
    let mut collisions = BTreeMap::new();
    for (id, p) in reg.iter().filter(|(_, p)| p.live()) {
        for k in [
            "commands",
            "pages",
            "views",
            "settings",
            "extensionPoints",
            "provides",
        ] {
            for v in items(p.m(), k) {
                if let Some(key) = v["id"].as_str()
                    && let Some(other) = owners.insert(key, id)
                {
                    collisions.insert(id.clone(), key.to_owned());
                    collisions.insert(other.clone(), key.to_owned());
                }
            }
        }
    }
    for (id, key) in collisions {
        reg.get_mut(&id).unwrap().blocked = Some(block("packageConflict", key))
    }
    fn visit(
        reg: &Registry,
        id: &str,
        path: &mut Vec<String>,
        done: &mut BTreeMap<String, Option<Fault>>,
    ) -> Option<Fault> {
        if let Some(f) = done.get(id) {
            return f.clone();
        }
        if path.iter().any(|s| s == id) {
            return Some(block(
                "activationCycle",
                format!("{} → {id}", path.join(" → ")),
            ));
        }
        let p = &reg[id];
        if let Some(f) = &p.blocked {
            return Some(f.clone());
        }
        path.push(id.into());
        let err = items(p.m(), "requires").iter().find_map(|r| {
            let name = r["id"].as_str().unwrap_or("");
            if !reg
                .get(name)
                .is_some_and(|dep| dep.enabled && compatible(&dep.m()["version"], &r["range"]))
            {
                return Some(block("packageDependency", format!("{name} {}", r["range"])));
            }
            visit(reg, name, path, done).map(|f| {
                if f.code == "activationCycle" {
                    f
                } else {
                    block("packageDependency", name.into())
                }
            })
        });
        path.pop();
        done.insert(id.into(), err.clone());
        err
    }
    let mut done = BTreeMap::new();
    for id in reg.keys() {
        visit(reg, id, &mut vec![], &mut done);
    }
    for (id, reason) in done {
        reg.get_mut(&id).unwrap().blocked = reason
    }
}
pub fn snapshot(root: &Path) -> Result<Value> {
    let (reg, errors) = discover(root)?;
    Ok(describe(&reg, &errors))
}

pub fn describe(reg: &Registry, errors: &[Fault]) -> Value {
    let rows:Vec<_>=reg.values().map(|p|{
    let mut manifest=p.m().clone();
    if platform::surface_base().is_none(){
        for kind in ["views","pages"] {
            if let Some(views)=manifest[kind].as_array_mut(){views.retain(|d|d.get("ui").is_none()||d["optional"]!=true)}
        }
    }
    json!({"manifest":manifest,"source":p.current.source,"revision":p.revision,"enabled":p.enabled,"grants":p.grants,"blocked":p.blocked,"previous":p.previous.as_ref().map(|r|&r.manifest["version"]),"legacy":p.format!=EXTENSION_PROTOCOL})}).collect();
    json!({"items":rows,"warnings":errors})
}
/// Validate a release made of a parsed manifest and payload files. The manifest
/// is normalized into the canonical `extension.json` entry. This is shared by
/// the packer and the ZIP archive reader so both validate exactly the same way.
pub fn finish_package(manifest: Value, mut files: Files) -> Result<(Value, Files)> {
    let raw = serde_json::to_vec(&manifest).map_err(|_| "packageInvalid")?;
    if raw.len() > MANIFEST_LIMIT || files.len() + 1 > PACKAGE_FILES {
        return Err("packageTooLarge".into());
    }
    let mut size = 0usize;
    let mut seen = BTreeSet::new();
    for (name, data) in &files {
        if !path_ok(name)
            || name.eq_ignore_ascii_case("extension.json")
            || !seen.insert(name.to_ascii_lowercase())
        {
            return Err("packageInvalid".into());
        }
        size = size
            .checked_add(data.len())
            .ok_or("packageTooLarge")?;
        if size > SOURCE_LIMIT {
            return Err("packageTooLarge".into());
        }
    }
    files.insert("extension.json".into(), raw);
    Ok((validate(manifest, &files)?, files))
}

/// The single formal extension distribution format: a ZIP container whose
/// entries are the release directory (`extension.json` plus relative files).
/// Official and third-party packages both pass through this reader.
pub fn check_package<R: Read + Seek>(input: &mut R) -> Result<(Value, Files)> {
    let mut archive = ZipArchive::new(input).map_err(|_| "packageInvalid")?;
    if archive.is_empty() || archive.len() > PACKAGE_FILES {
        return Err("packageTooLarge".into());
    }
    let mut manifest = None;
    let mut files = Files::new();
    let mut seen = BTreeSet::new();
    let mut total = 0usize;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|_| "packageInvalid")?;
        if !entry.is_file() || entry.is_dir() || entry.encrypted() {
            return Err("packageInvalid".into());
        }
        if !matches!(
            entry.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        ) {
            return Err("packageInvalid".into());
        }
        let name = entry.name().map_err(|_| "packageInvalid")?.into_owned();
        // `enclosed_name` rejects traversal and absolute paths. Backslashes are
        // never part of the canonical format, even on Windows.
        if name.contains('\\')
            || entry.enclosed_name().is_none()
            || !path_ok(&name)
            || !seen.insert(name.to_ascii_lowercase())
        {
            return Err("packageInvalid".into());
        }
        let manifest_entry = name == "extension.json";
        let limit = if manifest_entry {
            MANIFEST_LIMIT
        } else {
            SOURCE_LIMIT
        };
        if entry.size() > limit as u64 {
            return Err("packageTooLarge".into());
        }
        let mut data = Vec::new();
        // Bound decompression independently of the declared size. Reading to
        // EOF also lets the ZIP reader verify the entry CRC.
        entry
            .by_ref()
            .take(limit as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| "packageInvalid")?;
        if data.len() > limit {
            return Err("packageTooLarge".into());
        }
        if manifest_entry {
            manifest = Some(serde_json::from_slice(&data).map_err(|_| "packageInvalid")?);
        } else {
            total = total.checked_add(data.len()).ok_or("packageTooLarge")?;
            if total > SOURCE_LIMIT {
                return Err("packageTooLarge".into());
            }
            files.insert(name, data);
        }
    }
    finish_package(manifest.ok_or("packageInvalid")?, files)
}

/// Write the canonical `.rmtpkg` container deterministically: sorted entries,
/// fixed timestamps, stored or deflated data, no directory entries.
pub fn write_package<W: Write + Seek>(out: W, files: &Files) -> Result<W> {
    let mut zip = ZipWriter::new(out);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default())
        .unix_permissions(0o644);
    for (name, data) in files {
        zip.start_file(name.as_str(), options)
            .map_err(|_| "ioError")?;
        zip.write_all(data).map_err(|_| "ioError")?;
    }
    zip.finish().map_err(|_| Fault::from("ioError"))
}
pub(crate) fn lookup(root: &Path, id: &str) -> Result<Package> {
    Package::load(root, &index(root, id)?)
}
pub(crate) fn stage(root: &Path, request: &mut Value, archive: (Value, Files)) -> Result<fs::File> {
    let (manifest, files) = archive;
    if manifest["id"] != request["id"] {
        return Err("packageMismatch".into());
    }
    let folder = format!("v2-{}", token()?);
    let d = dir(root, "extension-versions")?.join(&folder);
    let marker = d.with_extension("pending");
    let hold = fs::File::create_new(&marker)?;
    hold.lock()?;
    let journal =
        json!({"id":manifest["id"],"folder":folder,"names":files.keys().collect::<Vec<_>>()});
    std::io::Write::write_all(&mut &hold, &serde_json::to_vec(&journal).unwrap())?;
    hold.sync_all()?;
    fs::create_dir(&d)?;
    let mut hashes = BTreeMap::new();
    for (name, data) in files {
        let path = d.join(&name);
        fs::create_dir_all(path.parent().ok_or("packageInvalid")?)?;
        storage::write(&path, &data)?;

        #[cfg(unix)]
        if name.starts_with("bin/") {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?
        }
        hashes.insert(name, storage::revision(&data));
    }
    let source = string(request, "source")?.to_owned();
    request["release"] = json!(Release {
        manifest,
        folder,
        hashes,
        source
    });
    request["files"] = Value::Null;
    request["manifest"] = Value::Null;
    Ok(hold)
}
pub fn affect(reg: &Registry, id: &str) -> BTreeSet<String> {
    let mut set = BTreeSet::from([id.to_owned()]);
    loop {
        let n = set.len();
        for (k, p) in reg {
            if p.live()
                && items(p.m(), "requires")
                    .iter()
                    .any(|r| set.contains(r["id"].as_str().unwrap_or("")))
            {
                set.insert(k.clone());
            }
        }
        if n == set.len() {
            return set;
        }
    }
}
fn check_revision(root: &Path, path: &Path, params: &Value) -> Result<()> {
    let revision = if path.try_exists()? {
        Some(Package::load(root, path)?.revision)
    } else {
        None
    };
    if revision.as_deref() != params["revision"].as_str() {
        return Err("packageChanged".into());
    }
    Ok(())
}
pub(crate) fn change(root: &Path, params: &Value) -> Result<(Registry, Value)> {
    let id = string(params, "id")?;
    if !id_ok(id) {
        return Err("packageInvalid".into());
    }
    let path = index(root, id)?;
    let previous = if path.try_exists()? {
        Some(Package::load(root, &path)?)
    } else {
        None
    };
    if previous.as_ref().map(|p| p.revision.as_str()) != params["revision"].as_str() {
        return Err("packageChanged".into());
    }
    let (mut reg, mut warnings) = discover(root)?;
    let mut p = previous.clone().unwrap_or_default();
    let action = string(params, "action")?;
    if action != "install" && previous.is_none() {
        return Err("extensionMissing".into());
    }
    if action == "permissions" && !p.enabled {
        return Err("packageDisabled".into());
    }
    if p.format == 1 && action != "remove" {
        return Err("packageProtocol".into());
    }
    match action {
        "install" => {
            if previous.is_none() && reg.len() + warnings.len() >= PACKAGE_COUNT {
                return Err("packageLimit".into());
            }
            let new: Release =
                serde_json::from_value(params["release"].clone()).map_err(|_| "packageInvalid")?;
            if new.manifest["id"] != id {
                return Err("packageMismatch".into());
            }
            // Either the local stager or the shared supervisor validated this immutable release.
            p = Package {
                format: EXTENSION_PROTOCOL,
                current: new,
                previous: previous.as_ref().map(|p| p.current.clone()),
                ..Default::default()
            };
        }
        "rollback" => {
            let old = p.previous.take().ok_or("packageInvalid")?;
            old.verify(root)?;
            p.previous = Some(std::mem::replace(&mut p.current, old));
            p.enabled = false;
            p.grants.clear();
        }
        "enable" | "permissions" | "disable" => {
            p.enabled = action != "disable";
            p.grants.clear();
            if p.enabled {
                if let Some(e) = p.blocked {
                    return Err(e);
                }
                let mut others = reg.clone();
                let mut candidate = p.clone();
                candidate.enabled = true;
                others.insert(id.to_owned(), candidate);
                resolve(&mut others);
                if let Some(reason) = &others[id].blocked
                    && reason.code == "packageConflict"
                {
                    return Err(reason.clone());
                }
                p.current.verify(root)?;
                p.grants = serde_json::from_value(params["grants"].clone())
                    .map_err(|_| "permissionInvalid")?;
                capabilities::validate(p.m(), &p.grants)?;
            }
        }
        "remove" => {
            let _lock = exclusive(root)?;
            check_revision(root, &path, params)?;
            if params["clearStorage"] == true {
                storage::write(&path.with_extension("purge"), id.as_bytes())?;
            }
            fs::remove_file(&path)?;
            reg.remove(id);
        }
        _ => return Err("invalid".into()),
    }
    if action == "install" && previous.is_some() {
        // Snapshot only host-managed data. Rollback never overwrites newer user data.
        let folder = dir(root, "extension-data")?;
        let hash = storage::revision(id.as_bytes());
        let data = folder.join(format!("{hash}.json"));
        if data.try_exists()? {
            storage::write(
                &folder.join(format!("{hash}.before-update.json")),
                &storage::read(&data, EXT_STORAGE_LIMIT)?,
            )?
        }
    }
    if action == "remove" && params["clearStorage"] == true && purge(root, id).is_err() {
        warnings.push(block("cleanupPending", id.to_owned()));
    }
    if action != "remove" {
        p.check_platform()?;
        p.revision = token()?;
        let data = serde_json::to_vec(&p).unwrap();
        if data.len() > index_limit() {
            return Err("packageTooLarge".into());
        }
        let _lock = exclusive(root)?;
        check_revision(root, &path, params)?;
        storage::write(&path, &data)?;
        reg.insert(id.to_owned(), p.clone());
    }
    if let Some(old) = previous.filter(|p| p.format == EXTENSION_PROTOCOL) {
        for r in [Some(old.current), old.previous].into_iter().flatten() {
            if (action == "remove"
                || (p.current.folder != r.folder
                    && p.previous.as_ref().is_none_or(|q| q.folder != r.folder)))
                && !discard(root, &r)
            {
                warnings.push(block("cleanupPending", id.to_owned()))
            }
        }
    }
    resolve(&mut reg);
    let mut value = describe(&reg, &warnings);
    value["committed"] = json!(true);
    Ok((reg, value))
}
// A failed or cancelled transaction may leave a staged folder. Only
// reclaim an unpublished generation after checking both live pointers.
pub fn discard_staged(root: &Path, r: &Release) {
    let Ok(_lock) = exclusive(root) else { return };
    let Ok(id) = string(&r.manifest, "id") else {
        return;
    };
    let Ok(path) = index(root, id) else { return };
    if path.exists() {
        let Ok(p) = Package::load(root, &path) else {
            return;
        };
        if p.current.folder == r.folder || p.previous.is_some_and(|old| old.folder == r.folder) {
            return;
        }
    }
    discard(root, r);
}
fn discard(root: &Path, r: &Release) -> bool {
    if let Ok(folder) = r.location(root) {
        for name in r.hashes.keys().filter(|s| path_ok(s)) {
            let path = folder.join(name);
            if dunce::canonicalize(&path).ok().as_ref() == Some(&path) {
                let _ = fs::remove_file(&path);
                for d in path.ancestors().skip(1).take_while(|d| *d != folder) {
                    let _ = fs::remove_dir(d);
                }
            }
        }
        if fs::remove_dir(&folder).is_ok() {
            let _ = fs::remove_file(folder.with_extension("pending"));
            return true;
        }
    }
    false
}

fn purge(root: &Path, id: &str) -> Result<()> {
    let path = index(root, id)?;
    if !path.try_exists()? {
        let folder = dir(root, "extension-data")?;
        let hash = storage::revision(id.as_bytes());
        for suffix in ["json", "before-update.json"] {
            let file = folder.join(format!("{hash}.{suffix}"));
            if file.try_exists()? && fs::symlink_metadata(&file)?.is_file() {
                fs::remove_file(file)?
            }
        }
    }
    fs::remove_file(path.with_extension("purge"))?;
    Ok(())
}

pub fn defer_disable(root: &Path, params: &Value) -> Result<()> {
    let id = string(params, "id")?;
    if !id_ok(id) {
        return Err("packageInvalid".into());
    }
    let path = index(root, id)?;
    let p = Package::load(root, &path)?;
    if p.revision != params["revision"] {
        return Err("packageChanged".into());
    }
    storage::write(
        &path.with_extension("disable"),
        &serde_json::to_vec(&json!({"id":id,"revision":p.revision})).unwrap(),
    )
}

// Only the exclusive supervisor owner runs recovery. Retain journal records for
// active installs and any ambiguous reference. Never sweep arbitrary folders.
pub fn recover(root: &Path) -> Result<()> {
    let _lock = exclusive(root)?;
    for entry in fs::read_dir(dir(root, "extensions")?)? {
        let path = entry?.path();
        match path.extension().and_then(|s| s.to_str()) {
            Some("disable") => {
                let data = storage::read(&path, MANIFEST_LIMIT)?;
                let intent: Value = serde_json::from_slice(&data).map_err(|_| "invalidState")?;
                let id = string(&intent, "id")?;
                let file = index(root, id)?;
                if file.with_extension("disable") != path {
                    continue;
                }
                if file.try_exists()? {
                    let mut p = Package::load(root, &file)?;
                    if p.revision == intent["revision"] && p.enabled {
                        p.enabled = false;
                        p.grants.clear();
                        p.revision = token()?;
                        storage::write(&file, &serde_json::to_vec(&p).unwrap())?;
                    }
                }
                fs::remove_file(path)?;
            }
            Some("purge") => {
                if let Ok(bytes) = storage::read(&path, MANIFEST_LIMIT)
                    && let Ok(id) = std::str::from_utf8(&bytes)
                    && id_ok(id)
                    && index(root, id)?.with_extension("purge") == path
                {
                    let _ = purge(root, id);
                }
            }
            _ => {}
        }
    }
    let (reg, warnings) = discover(root)?;
    if !warnings.is_empty() {
        return Ok(());
    }
    for entry in fs::read_dir(dir(root, "extension-versions")?)? {
        let file = entry?.path();
        if !file.extension().is_some_and(|s| s == "pending") {
            continue;
        }
        let Ok(mut handle) = fs::OpenOptions::new().read(true).write(true).open(&file) else {
            continue;
        };
        if handle.try_lock().is_err() {
            continue;
        }
        let mut data = vec![];
        (&mut handle)
            .take(index_limit() as u64)
            .read_to_end(&mut data)?;
        let Ok(journal) = serde_json::from_slice::<Value>(&data) else {
            continue;
        };
        let Some(name) = journal["folder"].as_str() else {
            continue;
        };
        if file.file_stem() != Some(std::ffi::OsStr::new(name))
            || !name.starts_with("v2-")
            || !path_ok(name)
        {
            continue;
        }
        if reg.values().any(|p| {
            p.current.folder == name || p.previous.as_ref().is_some_and(|r| r.folder == name)
        }) {
            continue;
        }
        let r = Release {
            folder: name.into(),
            hashes: items(&journal, "names")
                .iter()
                .filter_map(|v| v.as_str().map(|s| (s.to_owned(), String::new())))
                .collect(),
            ..Default::default()
        };
        drop(handle);
        discard(root, &r);
        if !file.with_extension("").try_exists()? {
            let _ = fs::remove_file(file);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sample() -> (Value, Files) {
        let manifest = json!({
            "protocol": EXTENSION_PROTOCOL,
            "hostApi": "^1.0.0",
            "id": "test.sample",
            "version": "1.0.0",
            "titleKey": "title"
        });
        let mut files = Files::new();
        files.insert(
            "i18n/zh-CN.json".into(),
            r#"{"title":"测试"}"#.as_bytes().to_vec(),
        );
        files.insert(
            "i18n/en.json".into(),
            r#"{"title":"Sample"}"#.as_bytes().to_vec(),
        );
        finish_package(manifest, files).unwrap()
    }

    #[test]
    fn rmtpkg_round_trip_is_deterministic() {
        let (manifest, files) = sample();
        assert_eq!(manifest["id"], "test.sample");
        let first = write_package(Cursor::new(Vec::new()), &files)
            .unwrap()
            .into_inner();
        let second = write_package(Cursor::new(Vec::new()), &files)
            .unwrap()
            .into_inner();
        assert_eq!(first, second, "same release must produce identical bytes");
        let (read, decoded) = check_package(&mut Cursor::new(first)).unwrap();
        assert_eq!(read, manifest);
        assert_eq!(decoded, files);
    }

    #[test]
    fn rmtpkg_rejects_duplicate_case_and_missing_manifest() {
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored);
        let duplicate = {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            zip.start_file("A.txt", options).unwrap();
            zip.write_all(b"one").unwrap();
            zip.start_file("a.txt", options).unwrap();
            zip.write_all(b"two").unwrap();
            zip.finish().unwrap().into_inner()
        };
        assert_eq!(
            check_package(&mut Cursor::new(duplicate)).unwrap_err().code,
            "packageInvalid"
        );
        let missing = {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            zip.start_file("i18n/en.json", options).unwrap();
            zip.write_all(b"{}").unwrap();
            zip.finish().unwrap().into_inner()
        };
        assert_eq!(
            check_package(&mut Cursor::new(missing)).unwrap_err().code,
            "packageInvalid"
        );
    }

    #[test]
    fn release_manifest_is_not_duplicated_as_payload() {
        let (manifest, mut files) = sample();
        files.insert("extension.json".into(), b"{}".to_vec());
        assert_eq!(
            finish_package(manifest, files).unwrap_err().code,
            "packageInvalid"
        );
    }
}
