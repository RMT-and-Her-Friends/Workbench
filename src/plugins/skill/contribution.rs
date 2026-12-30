//! A guide is inert package content. Its revision covers the header,
//! instructions and every declared resource, including those not requested.
use super::{Header, parse};
use crate::plugins::{STALE, UNSAFE, check_path, digest, hex, private_files};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
};

const BAD: &str = "技能正文或资源不可读取、不是 UTF-8 文本或超过大小限制。";
const MAX: u64 = 1024 * 1024;

#[derive(PartialEq, Debug)]
pub(crate) struct Skill {
    pub(crate) command: String,
    info: Header,
    directory: PathBuf,
    body: String,
    files: BTreeMap<String, String>,
    pub(crate) revision: String,
}

fn text(path: &Path) -> Result<String, String> {
    check_path(path)?;
    let mut data = String::new();
    private_files::file(path)?
        .take(MAX + 1)
        .read_to_string(&mut data)
        .map_err(|_| BAD)?;
    if data.len() as u64 > MAX || data.contains('\0') {
        return Err(BAD.into());
    }
    Ok(data)
}

impl Skill {
    pub(in crate::plugins) fn discover(
        dir: &Path,
        plugin: &str,
        stamp: &mut Sha256,
    ) -> Result<Self, String> {
        check_path(dir)?;
        let folder = dir.file_name().and_then(|s| s.to_str()).ok_or(UNSAFE)?;
        let raw = text(&dir.join("SKILL.md"))?;
        let body = digest(raw.as_bytes());
        stamp.update(body.as_bytes());
        let (info, _) = parse(folder, &raw)?;
        let mut hash = Sha256::new();
        hash.update(body.as_bytes());
        let mut files = BTreeMap::new();
        let mut total = raw.len();
        for resource in &info.spec.resources {
            let content = text(&dir.join(&resource.path))?;
            total += content.len();
            if total > 4 * 1024 * 1024 {
                return Err(BAD.into());
            }
            let fingerprint = digest(content.as_bytes());
            hash.update(fingerprint.as_bytes());
            files.insert(resource.id.clone(), fingerprint);
        }
        Ok(Self {
            command: format!("/{plugin}:{}", info.name),
            info,
            directory: dir.into(),
            body,
            files,
            revision: hex(&hash.finalize()),
        })
    }
    pub(crate) fn instructions(&self) -> Result<String, String> {
        let raw = text(&self.directory.join("SKILL.md"))?;
        if digest(raw.as_bytes()) != self.body {
            return Err(STALE.into());
        }
        parse(&self.info.name, &raw).map(|(_, body)| body)
    }
    pub(crate) fn view(&self) -> Value {
        let spec = &self.info.spec;
        let resources = spec
            .resources
            .iter()
            .map(|r| {
                let mut value = json!(r);
                value["revision"] = json!(self.files[&r.id]);
                value
            })
            .collect::<Vec<_>>();
        json!({"command":self.command,"description":self.info.description,
            "manual":self.info.manual,"automatic":self.info.automatic,
            "requires":spec.requires,"optional":spec.optional,
            "version":spec.version,"revision":self.revision,"resources":resources})
    }
    pub(crate) fn manual(&self) -> bool {
        self.info.manual
    }
    pub(crate) fn automatic(&self) -> bool {
        self.info.automatic
    }
    pub(crate) fn needs(&self) -> (&super::Needs, &super::Needs) {
        (&self.info.spec.requires, &self.info.spec.optional)
    }
    pub(crate) fn has_resource(&self, id: &str) -> bool {
        self.files.contains_key(id)
    }
    pub(crate) fn load(&self, requested: &[String]) -> Result<Value, String> {
        let mut selected = HashSet::new();
        if requested
            .iter()
            .any(|id| !self.files.contains_key(id) || !selected.insert(id))
        {
            return Err("未声明此技能资源或选择重复。".into());
        }
        let instructions = self.instructions()?;
        let mut resources = vec![];
        for r in &self.info.spec.resources {
            let content = text(&self.directory.join(&r.path))?;
            let revision = &self.files[&r.id];
            if digest(content.as_bytes()) != *revision {
                return Err(STALE.into());
            }
            if selected.contains(&r.id) {
                let mut data = json!(r);
                data["revision"] = json!(revision);
                data["text"] = Value::String(content);
                resources.push(data);
            }
        }
        Ok(json!({"instructions":instructions,"resources":resources}))
    }
}
