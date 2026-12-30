//! Only the model provider can open a credential. An inference selection
//! pins account, endpoint, model and capabilities, independently of labels
//! and defaults. Settings writes use the SDK's single-writer receipt log.
use base64::prelude::*;
use rmt_model_transport::{
    secrets::{dpapi, valid_key},
    validate_base,
};
use rmt_protocol::domain::valid_id;
use rmt_runtime::storage;
use rmt_service_sdk::receipts::{self, Documents, Write};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::PathBuf,
};

mod credentials;
#[cfg(test)]
mod tests;

const BOOK: &str = "connections";
const BAD: &str = "模型连接资料格式无效或不可读，原件已保留。";
const INVALID: &str = "请核对连接名称、服务地址、模型和凭据设置。";
const KEY: &str = "无法核对当前账户，请重新输入或明确移除凭据。";
pub(crate) const STALE: &str = "模型提供方、连接或配置已变化，请重新选择并确认。";
const LIMIT: usize = 4 * 1024 * 1024;

pub(crate) fn digest(bytes: &[u8]) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}
fn valid_label(value: &str, limit: usize) -> bool {
    value.trim() == value
        && !value.is_empty()
        && value.len() <= limit
        && !value.chars().any(char::is_control)
}
#[derive(Clone, Serialize, Deserialize, Debug, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Model {
    name: String,
    images: bool,
    tools: bool,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Profile {
    id: String,
    label: String,
    base: String,
    enabled: bool,
    models: Vec<Model>,
    default_model: String,
}
impl Profile {
    fn valid(&self) -> bool {
        let mut seen = HashSet::new();
        valid_id(&self.id)
            && valid_label(&self.label, 128)
            && validate_base(&self.base).as_deref() == Ok(self.base.as_str())
            && (1..=64).contains(&self.models.len())
            && self
                .models
                .iter()
                .all(|m| valid_label(&m.name, 256) && seen.insert(&m.name))
            && seen.contains(&self.default_model)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    profile: Profile,
    protected_key: String,
    generations: BTreeMap<String, String>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Book {
    schema: u32,
    primary: Option<String>,
    entries: Vec<Record>,
}
impl Book {
    fn valid(&self) -> bool {
        let mut seen = HashSet::new();
        self.schema == 1
            && self.entries.len() <= 32
            && self.entries.iter().all(|r| {
                r.profile.valid()
                    && seen.insert(&r.profile.id)
                    && r.generations.len() == r.profile.models.len()
                    && r.profile
                        .models
                        .iter()
                        .all(|m| r.generations.get(&m.name).is_some_and(|s| s.len() == 32))
                    && r.protected_key.len() <= 64 * 1024
            })
            && self.primary.as_ref().is_none_or(|id| {
                self.entries
                    .iter()
                    .any(|e| e.profile.enabled && e.profile.id == *id)
            })
    }
    fn entry(&self, id: &str) -> Option<&Record> {
        self.entries.iter().find(|record| record.profile.id == id)
    }
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    pub connection: String,
    pub recipient: String,
    pub revision: String,
    pub base: String,
    pub model: String,
    pub images: bool,
    pub tools: bool,
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
enum Credential {
    Keep,
    None,
    Replace { value: String },
}

pub(crate) struct Store {
    root: PathBuf,
    identity: String,
}

impl Store {
    pub fn new(root: PathBuf, identity: String) -> Self {
        Self { root, identity }
    }
    fn load(&self) -> Result<(Book, String), String> {
        let path = self.document(BOOK)?;
        let bytes = match storage::read(&path, self.limit()) {
            Ok(bytes) => bytes,
            Err(e) if e.code == "notFound" => {
                return Ok((
                    Book {
                        schema: 1,
                        entries: vec![],
                        primary: None,
                    },
                    String::new(),
                ));
            }
            Err(_) => return Err(BAD.into()),
        };
        let book: Book = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
        if !book.valid() {
            return Err(BAD.into());
        }
        Ok((book, self.revision(&bytes)))
    }

    fn selected(&self, r: &Record, model: &Model, recipient: &str) -> Target {
        let revision = digest(
            &serde_json::to_vec(&(
                &self.identity,
                &r.profile.id,
                &r.generations[&model.name],
                &r.profile.base,
                recipient,
                model,
            ))
            .expect("selection"),
        );
        Target {
            connection: r.profile.id.clone(),
            base: r.profile.base.clone(),
            model: model.name.clone(),
            recipient: recipient.into(),
            revision,
            images: model.images,
            tools: model.tools,
        }
    }
    fn enabled(&self, book: &Book) -> Vec<Target> {
        let mut targets = vec![];
        for record in book.entries.iter().filter(|r| r.profile.enabled) {
            let Ok((_, recipient)) = self.open(record) else {
                continue;
            };
            for model in &record.profile.models {
                targets.push(self.selected(record, model, &recipient));
            }
        }
        targets
    }
    pub fn resolve(&self, wanted: &Target) -> Result<String, String> {
        let (book, _) = self.load()?;
        let record = book
            .entry(&wanted.connection)
            .filter(|e| e.profile.enabled)
            .ok_or(STALE)?;
        let model = record
            .profile
            .models
            .iter()
            .find(|m| m.name == wanted.model)
            .ok_or(STALE)?;
        let (key, recipient) = self.open(record)?;
        if &self.selected(record, model, &recipient) != wanted {
            return Err(STALE.into());
        }
        Ok(key)
    }
    pub fn catalog(&self) -> Result<Value, String> {
        let (book, revision) = self.load()?;
        let entries: Vec<_> = book
            .entries
            .iter()
            .map(|r| {
                json!({"profile":r.profile,
            "hasKey":!r.protected_key.is_empty(),"available":self.open(r).is_ok()})
            })
            .collect();
        let store = digest(format!("management/v1/{}", self.identity).as_bytes());
        Ok(json!({"store":store,"connections":entries,"primary":book.primary,"revision":revision}))
    }
    pub fn targets(&self) -> Result<Value, String> {
        let (book, _) = self.load()?;
        let targets: Vec<_> = self
            .enabled(&book)
            .into_iter()
            .filter_map(|target| {
                let p = &book.entry(&target.connection)?.profile;
                let primary =
                    book.primary.as_deref() == Some(&p.id) && target.model == p.default_model;
                Some(json!({"target":target,"label":p.label,"primary":primary}))
            })
            .collect();
        Ok(json!({"targets":targets}))
    }

    pub fn status(&self, params: &Value) -> Result<Value, String> {
        let status = receipts::status(self, params, |commit| {
            Ok(json!({"revision":commit.revision}))
        })?;
        if status["object"] == crate::submissions::FILE {
            return Ok(json!({"state":"unknown"}));
        }
        Ok(status)
    }

    fn update(&self, book: &mut Book, params: &Value) -> Result<(), String> {
        let mut p: Profile =
            serde_json::from_value(params["profile"].clone()).map_err(|_| INVALID)?;
        p.base = validate_base(&p.base)?;
        if !p.valid() {
            return Err(INVALID.into());
        }
        let previous = book.entry(&p.id);
        let choice: Credential =
            serde_json::from_value(params["credential"].clone()).map_err(|_| INVALID)?;
        let protected_key = match choice {
            Credential::Keep => {
                let current = previous.filter(|r| r.profile.base == p.base).ok_or(KEY)?;
                self.open(current)?;
                current.protected_key.clone()
            }
            Credential::None => String::new(),
            Credential::Replace { value } => self.seal(&p, &value)?,
        };
        let same = previous.filter(|r| {
            r.profile.enabled == p.enabled
                && r.profile.base == p.base
                && r.protected_key == protected_key
        });
        let mut generations = BTreeMap::new();
        for model in &p.models {
            let generation = match same.filter(|r| r.profile.models.contains(model)) {
                Some(r) => r.generations[&model.name].clone(),
                None => rmt_runtime::token().map_err(|_| BAD)?,
            };
            generations.insert(model.name.clone(), generation);
        }
        let primary = params["primary"].as_bool().ok_or(INVALID)?;
        if primary {
            if !p.enabled {
                return Err(INVALID.into());
            }
            book.primary = Some(p.id.clone());
        } else if book.primary.as_ref() == Some(&p.id) {
            book.primary = None;
        }
        let record = Record {
            profile: p,
            protected_key,
            generations,
        };
        self.open(&record)?;
        if let Some(slot) = book
            .entries
            .iter_mut()
            .find(|r| r.profile.id == record.profile.id)
        {
            *slot = record;
        } else {
            book.entries.push(record);
        }
        Ok(())
    }

    pub fn change(
        &self,
        method: &str,
        params: Value,
        review: impl FnOnce(&[Target], &Value) -> Result<(), String>,
    ) -> Result<Value, String> {
        if params.get("operationId").is_none() {
            return Err(INVALID.into());
        }
        let safe = self.intent(&params)?;
        let tx = Write::begin(self, method, BOOK, &safe)?;
        tx.run(self, crate::error_code, |tx| {
            let (mut book, revision) = self.load()?;
            if params["revision"] != revision {
                return Err(STALE.into());
            }
            match method {
                "save" => self.update(&mut book, &params)?,
                "remove" => {
                    let id = params["id"].as_str().ok_or(INVALID)?;
                    if book.entry(id).is_none() {
                        return Err(STALE.into());
                    }
                    book.entries.retain(|r| r.profile.id != id);
                    if book.primary.as_deref() == Some(id) {
                        book.primary = None;
                    }
                }
                _ => return Err(INVALID.into()),
            }
            if !book.valid() {
                return Err(INVALID.into());
            }
            let bytes = serde_json::to_vec_pretty(&book).map_err(|_| BAD)?;
            if bytes.len() > self.limit() {
                return Err(INVALID.into());
            }
            review(&self.enabled(&book), &params["stop"])?;
            let next = tx.publish(self, BOOK, &revision, &bytes, "", STALE)?;
            Ok(json!({"revision":next}))
        })
    }
}

impl Documents for Store {
    fn area(&self) -> Result<PathBuf, String> {
        if let Err(e) = fs::create_dir(&self.root)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(BAD.into());
        }
        let meta = fs::symlink_metadata(&self.root).map_err(|_| BAD)?;
        if !meta.is_dir() || !rmt_local_path::ordinary(&meta) {
            return Err(BAD.into());
        }
        Ok(self.root.clone())
    }
    fn document(&self, object: &str) -> Result<PathBuf, String> {
        match object {
            BOOK => self.file("connections.json"),
            crate::submissions::FILE => self.file("outbound.json"),
            _ => Err(BAD.into()),
        }
    }
    fn revision(&self, bytes: &[u8]) -> String {
        digest(bytes)
    }
    fn limit(&self) -> usize {
        LIMIT
    }
}
