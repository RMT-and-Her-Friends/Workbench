//! Copy missing keys only. Origin and destination revisions, the target
//! installation and the exact counts shown by the native dialog must all
//! agree when the single writer commits. The receipt lives in that commit.
use super::*;

const DISABLED: &str = "请先停用目标工作区，再查看可迁入的资料。";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Offer {
    source: String,
    fingerprint: String,
    writer: String,
    destination: String,
    storage: usize,
    configuration: usize,
    operation: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    // 保留已落盘回执的序列化形式，避免改变现有草稿的 entryScope。
    browser: bool,
    operation: String,
    storage: usize,
    configuration: usize,
}
impl Receipt {
    pub(super) fn valid(&self, key: &str) -> bool {
        hash(key) && self.operation == key
    }
}

struct Source {
    id: String,
    writer: String,
    revision: String,
    storage: Entries,
    configuration: Entries,
}

fn target<'a>(catalog: &'a Publication, params: &Value) -> Result<&'a Plugin, String> {
    catalog
        .plugins
        .iter()
        .find(|p| {
            params["name"] == p.name
                && params["stamp"] == p.stamp
                && !p.enabled
                && p.workspace_storage()
        })
        .ok_or_else(|| DISABLED.into())
}

impl Source {
    fn previous(p: &Plugin, id: &str) -> Result<Option<Self>, String> {
        if !hash(id) || id == p.source_id() {
            return Err(DENIED.into());
        }
        let path = p.owner.location().with_file_name(id);
        crate::plugins::erasure::last_clear(&path)?;
        if !rmt_local_path::ordinary(&fs::symlink_metadata(&path).map_err(|_| INVALID)?) {
            return Err(INVALID.into());
        }
        let Some((doc, revision)) = Store::read(&path, &p.name, id)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            id: id.into(),
            writer: doc.stamp,
            revision,
            storage: doc.storage,
            configuration: doc.configuration,
        }))
    }
    fn prepare(&mut self, p: &Plugin, dest: &Store) -> Option<Offer> {
        let access = KINDS.map(|kind| p.storage_permission(kind));
        let operation = package_digest(
            &serde_json::to_vec(&(
                "workspace-copy/v1",
                &p.name,
                &dest.namespace,
                &self.id,
                &self.revision,
                access,
            ))
            .unwrap(),
        );
        if dest.document.imports.contains_key(&operation) {
            return None;
        }
        self.storage
            .retain(|k, _| access[0] && !dest.document.storage.contains_key(k));
        self.configuration
            .retain(|k, _| access[1] && !dest.document.configuration.contains_key(k));
        if self.storage.is_empty() && self.configuration.is_empty() {
            return None;
        }
        Some(Offer {
            source: self.id.clone(),
            fingerprint: self.revision.clone(),
            writer: self.writer.clone(),
            destination: dest.revision.clone(),
            storage: self.storage.len(),
            configuration: self.configuration.len(),
            operation,
        })
    }
}

pub(super) fn inspect(
    catalog: &Publication,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    let p = target(catalog, params)?;
    let dest = Store::open(p)?;
    if method == "plugins.storage.receipt" {
        let id = params["operation"]
            .as_str()
            .filter(|v| hash(v))
            .ok_or(INVALID)?;
        return Ok(json!(dest.document.imports.get(id)));
    }
    let mut offers = vec![];
    let mut unavailable = 0;
    let bucket = p.owner.location().parent().unwrap();
    for item in fs::read_dir(bucket).map_err(|_| INVALID)? {
        let item = item.map_err(|_| INVALID)?;
        let Some(id) = item
            .file_name()
            .to_str()
            .map(str::to_owned)
            .filter(|id| hash(id) && id != p.source_id())
        else {
            continue;
        };
        match Source::previous(p, &id) {
            Ok(Some(mut source)) => offers.extend(source.prepare(p, &dest)),
            Ok(None) => {}
            Err(_) => unavailable += 1,
        }
    }
    offers.sort_by(|a, b| a.source.cmp(&b.source));
    Ok(json!({"offers":offers,"unavailable":unavailable}))
}

#[derive(Debug)]
pub(crate) struct Transfer {
    name: String,
    stamp: String,
    offer: Offer,
}

impl Transfer {
    // The UI thread only checks the review structure and identity. The storage
    // worker must independently reproduce the exact offer before any write.
    pub(crate) fn review(catalog: &Publication, params: &Value) -> Result<Box<Self>, String> {
        let p = target(catalog, params)?;
        let o: Offer = serde_json::from_value(params["offer"].clone()).map_err(|_| INVALID)?;
        if !hash(&o.operation)
            || !hash(&o.destination)
            || !hash(&o.fingerprint)
            || (o.storage == 0 && o.configuration == 0)
            || (o.storage > 0 && !p.storage_permission("storage"))
            || (o.configuration > 0 && !p.storage_permission("configuration"))
            || !hash(&o.writer)
            || !hash(&o.source)
            || o.source == p.source_id()
        {
            return Err(INVALID.into());
        }
        Ok(Box::new(Self {
            name: p.name.clone(),
            stamp: p.stamp.clone(),
            offer: o,
        }))
    }

    pub(crate) fn text(&self) -> String {
        let o = &self.offer;
        format!(
            "允许将留存资料复制给此插件？\n目标插件　{}\n目标内容指纹　{}\n来源　其他安装的留存资料\n存储编号　{}\n原写入方指纹　{}\n资料指纹　{}\n\n工作区存储 {} 项，配置 {} 项。\n\n可能包含未发送的草稿和个人设置。仅补充缺少的项目，原件保留。下次启用后目标插件能读取这些内容。不会一并授予执行权限。",
            self.name, self.stamp, o.source, o.writer, o.fingerprint, o.storage, o.configuration
        )
    }

    pub(crate) fn apply(&self, catalog: &Publication) -> Result<Value, String> {
        let p = target(catalog, &json!({"name":self.name,"stamp":self.stamp}))?;
        let mut dest = Store::open(p)?;
        let offer = &self.offer;
        if let Some(done) = dest.document.imports.get(&offer.operation) {
            return Ok(json!(done));
        }
        if dest.revision != offer.destination {
            return Err(CHANGED.into());
        }
        let mut source = Source::previous(p, &offer.source)?.ok_or(CHANGED)?;
        if source.prepare(p, &dest).as_ref() != Some(offer) {
            return Err(CHANGED.into());
        }
        dest.document.storage.extend(source.storage);
        dest.document.configuration.extend(source.configuration);
        let receipt = Receipt {
            browser: false,
            operation: offer.operation.clone(),
            storage: offer.storage,
            configuration: offer.configuration,
        };
        let response = json!(receipt);
        dest.document
            .imports
            .insert(offer.operation.clone(), receipt);
        dest.commit(catalog, p)?;
        Ok(response)
    }
}
