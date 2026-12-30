//! A managed batch commits installation choices only. Execution requires
//! the same platform confirmation as any individually installed package.
use super::*;
use serde::Serialize;
const CHANGED: &str = "升级期间插件、启用记录或安装回执已变动。已保留原文件，请检查后继续。";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Entry {
    previous: Option<String>,
    preview: Value,
    enable: bool,
    revision: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Batch {
    host: String,
    id: String,
    entries: BTreeMap<String, Entry>,
}

fn propose(
    home: &Path,
    bundled: &Path,
    name: &str,
    bytes: &[u8],
    revision: String,
) -> Result<Option<Entry>, String> {
    let package = Package::open(bytes)?;
    let (target, preview) = plan(home, bundled, bytes, false, &package)?;
    if preview["name"] != name || target.area.bundled {
        return Err(CORRUPT.into());
    }
    let version = preview["version"].as_str().ok_or(CORRUPT)?;
    semver::Version::parse(version).map_err(|_| "默认插件版本号无效。")?;
    let settings = prefs(home)?;
    let service = package
        .doc
        .get("extensions")
        .and_then(|m| m.get("local.rmt.workbench"))
        .and_then(|m| m.get("runtimeService"));
    let mut enable = match (&target.plugin, settings.get(name)) {
        (None, None) => true,
        (None, Some(setting))
            if service.is_some()
                && (setting == "off" || hash(setting))
                && can_migrate_service(home, bundled, name)? =>
        {
            setting != "off"
        }
        (Some(p), Some(setting))
            if p.managed_preference(setting)
                && newer_default(version, &p.version)
                && default_copy(&target, name)? =>
        {
            setting != "off"
        }
        _ => return Ok(None),
    };
    // Do not displace a provider already selected in this profile.
    if enable && let Some(spec) = service {
        // No implicit trust for a new shared process or a changed grant set.
        enable = spec.get("channels").is_none()
            && !service::has_other_provider(home, name, spec, &settings)?;
    }
    Ok(Some(Entry {
        previous: settings.get(name).cloned(),
        preview,
        enable,
        revision,
    }))
}

// Preserve the installer's receipt/cleanup identifier format across
// restarts without allocating a second revision for a repeated proposal.
fn revision(id: &str, name: &str) -> String {
    let digest = package_digest(format!("{id}/{name}").as_bytes());
    format!("{}-{}-{}", &digest[..24], &digest[24..40], &digest[40..])
}

impl Batch {
    pub fn new(id: String) -> Self {
        Self {
            host: env!("CARGO_PKG_VERSION").into(),
            id,
            entries: BTreeMap::new(),
        }
    }
    pub fn offer(
        &mut self,
        home: &Path,
        bundled: &Path,
        name: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        if let Some(entry) = propose(home, bundled, name, bytes, revision(&self.id, name))? {
            self.entries.insert(name.into(), entry);
        }
        Ok(())
    }

    pub fn digest(&self) -> String {
        package_digest(&serde_json::to_vec(self).unwrap())
    }

    // Stage only verified packages. Independent providers are inspected in
    // place, never copied, executed, granted or moved into a test profile.
    pub fn preview(
        &self,
        home: &Path,
        stage: &Path,
        bytes: impl Fn(&str) -> Result<Vec<u8>, String>,
    ) -> Result<Value, String> {
        fs::create_dir(stage).map_err(|_| IO)?;
        let mut proposed = vec![];
        let settings = prefs(home)?;
        let dir = home.join("plugins");
        if exists(&dir)? {
            for path in folders(&dir)? {
                let Ok(mut plugin) = Plugin::discover(path, false, home) else {
                    continue;
                };
                if self.entries.contains_key(&plugin.name) {
                    continue;
                }
                plugin.enabled = plugin.trusted(settings.get(&plugin.name));
                if plugin.enabled {
                    if let Some(grant) =
                        service::ChannelGrant::restore(&plugin, settings.get(&plugin.name))
                    {
                        plugin.apply_channel_grant(&grant);
                    }
                    if plugin.managed
                        && let Some(error) = &plugin.assessment.problem
                    {
                        return Err(format!("{} · {error}", plugin.name));
                    }
                    plugin.enabled &= plugin.assessment.problem.is_none();
                    proposed.push(plugin);
                }
            }
        }
        for (name, entry) in &self.entries {
            let data = bytes(name)?;
            if entry.preview["sha256"] != package_digest(&data) {
                return Err(CHANGED.into());
            }
            let folder = stage.join(name);
            fs::create_dir(&folder).map_err(|_| IO)?;
            Package::open(&data)?.unpack(Some(&folder))?;
            let mut plugin = Plugin::discover(folder, false, home)?;
            if plugin.name != *name || plugin.assessment.problem.is_some() {
                return Err(CHANGED.into());
            }
            plugin.enabled = entry.enable;
            proposed.push(plugin);
        }
        let mut warnings = vec![];
        service::selection::attach(home, &mut proposed, &mut warnings);
        service::resolve(&mut proposed, None, &mut settings.clone())?;
        for p in &proposed {
            if self.entries.get(&p.name).is_some_and(|e| e.enable) && !p.enabled {
                return Err(format!("{} 服务提供方选择冲突。", p.name));
            }
            if !p.enabled {
                continue;
            }
            let Some(frontend) = p.frontend.as_ref().map(|f| &f["manifest"]) else {
                continue;
            };
            for (id, version) in frontend["requiresServices"]
                .as_object()
                .into_iter()
                .flatten()
            {
                let provider = proposed.iter().filter(|p| p.enabled).find_map(|candidate| {
                    let entry = service::Declaration::get(candidate.runtime.as_ref()?, id)?;
                    p.routes_to(id, &candidate.name, &candidate.stamp, entry.contract())
                        .then_some(entry)
                });
                let Some(spec) = provider else { continue }; // user may have deliberately disabled this dependency
                if *version != spec.version
                    || service::Access::declared(
                        frontend,
                        id,
                        version.as_u64().ok_or(CHANGED)?,
                        spec.contract(),
                    )
                    .required()
                    .is_err()
                {
                    return Err(format!("{} 所需的 {id} 服务版本或方法不兼容。", p.name));
                }
            }
        }
        Ok(
            json!({"plugins":proposed.iter().map(|p|json!({"name":p.name,"enabled":p.enabled,"version":p.version})).collect::<Vec<_>>(),
            "warnings":warnings,"revision":self.digest()}),
        )
    }

    pub fn completed(home: &Path, bundled: &Path, expected: &str) -> Result<bool, String> {
        let area = Area::new(home, bundled, false)?;
        let path = area.state.join("activated");
        if !exists(&path)? {
            return Ok(false);
        }
        check_path(&area.state)?;
        Ok(read(&path)? == expected.as_bytes())
    }

    pub fn pending(home: &Path, bundled: &Path) -> Result<Option<Self>, String> {
        let area = Area::new(home, bundled, false)?;
        let path = area.state.join("defaults.json");
        if !exists(&path)? {
            return Ok(None);
        }
        check_path(&area.state)?;
        let pending: Self = serde_json::from_slice(&read(&path)?).map_err(|_| CORRUPT)?;
        if pending.host != env!("CARGO_PKG_VERSION")
            || !component(&pending.id)
            || pending.id.len() > 96
            || pending
                .entries
                .iter()
                .any(|(name, e)| !component(name) || e.revision != revision(&pending.id, name))
        {
            return Err(CHANGED.into());
        }
        Ok(Some(pending))
    }

    // A switch journal settles one directory. The batch outlives it until
    // every new publication can be attributed and all preferences are durable.
    pub fn commit(
        &self,
        home: &Path,
        bundled: &Path,
        bytes: impl Fn(&str) -> Result<Vec<u8>, String>,
    ) -> Result<(), String> {
        if self.entries.is_empty() {
            return Ok(());
        }
        let area = Area::new(home, bundled, false)?;
        let path = area.state.join("defaults.json");
        {
            let _lock = area.lock()?;
            match Self::pending(home, bundled)? {
                Some(previous) if previous.digest() != self.digest() => return Err(CHANGED.into()),
                Some(_) => (),
                None => {
                    storage::write(&path, &serde_json::to_vec(self).unwrap()).map_err(|_| IO)?
                }
            }
        }
        for (name, entry) in &self.entries {
            let data = bytes(name)?;
            if entry.preview["sha256"] != package_digest(&data) {
                return Err(CHANGED.into());
            }
            if area
                .receipt(name)?
                .is_some_and(|r| r.revision == entry.revision)
            {
                continue;
            }
            if propose(home, bundled, name, &data, entry.revision.clone())?.as_ref() != Some(entry)
            {
                return Err(CHANGED.into());
            }
            let package = Package::open(&data)?;
            let target = plan(home, bundled, &data, false, &package)?;
            if target.1 != entry.preview {
                return Err(CHANGED.into());
            }
            publish_zip(
                home,
                bundled,
                &data,
                package,
                target,
                Publication {
                    source: "default",
                    revision: Some(&entry.revision),
                    data: None,
                },
            )?;
            #[cfg(all(feature = "architecture-e2e", debug_assertions, windows))]
            if std::env::var("RMT_TEST_TRIAL_EXIT").as_deref() == Ok("managed-switch")
                && std::env::var_os("RMT_ARCHITECTURE_DESKTOP").is_some()
                && home.starts_with(std::env::temp_dir())
            {
                let _ = fs::write(home.join("test-managed-exit"), entry.revision.as_bytes());
                std::process::exit(79);
            }
        }
        let _lock = area.lock()?;
        let mut settings = prefs(home)?;
        for (name, entry) in &self.entries {
            let target = Target::find(home, bundled, name)?;
            let plugin = target.plugin.as_ref().ok_or(CHANGED)?;
            let receipt = area.receipt(name)?.ok_or(CHANGED)?;
            if receipt.revision != entry.revision
                || receipt.source != "default"
                || !default_copy(&target, name)?
                || entry.preview["version"] != plugin.version
                || plugin.assessment.problem.is_some()
            {
                return Err(CHANGED.into());
            }
            let next = if entry.enable {
                execution::pending(&plugin.stamp)
            } else if entry.previous.as_deref() == Some("off") {
                "off".into()
            } else {
                // A provider conflict or required channel selection is not
                // a user opt-out. Keep the package out of the group review.
                execution::individual(&plugin.stamp)
            };
            let actual = settings.get(name);
            // A previous installer could persist a plain digest and then
            // stop before publishing the batch marker. The verified receipt
            // above allows us to downgrade only that digest to pending.
            let legacy = entry.enable && actual == Some(&plugin.stamp);
            if actual != entry.previous.as_ref() && actual != Some(&next) && !legacy {
                return Err(CHANGED.into());
            }
            settings.insert(name.clone(), next);
        }
        save_prefs(home, &settings)?;
        storage::write(&area.state.join("activated"), self.digest().as_bytes()).map_err(|_| IO)?;
        fs::remove_file(path).map_err(|_| IO.into())
    }
}
