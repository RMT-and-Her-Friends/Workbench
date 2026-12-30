//! Copy missing keys only. Origin and destination revisions, the target
//! installation and the exact counts shown by the native dialog must all
//! agree when the single writer commits. The receipt lives in that commit.
use super::*;

const BROWSER: &str = "browser";
const DISABLED: &str = "请先停用目标工作区，再查看可迁入的资料。";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Offer {
    source: String,
    fingerprint: String,
    writer: Option<String>,
    destination: String,
    storage: usize,
    configuration: usize,
    unreadable: usize,
    operation: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    pub(super) browser: bool,
    operation: String,
    storage: usize,
    configuration: usize,
}
impl Receipt {
    pub(super) fn valid(&self, key: &str) -> bool {
        hash(key) && self.operation == key
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    storage: Vec<(String, Value)>,
    configuration: Vec<(String, Value)>,
    unreadable: usize,
}

struct Source {
    id: String,
    writer: Option<String>,
    revision: String,
    storage: Entries,
    configuration: Entries,
    unreadable: usize,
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
        if !hash(id) || id == p.workspace_owner() {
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
            writer: Some(doc.stamp),
            revision,
            storage: doc.storage,
            configuration: doc.configuration,
            unreadable: 0,
        }))
    }
    fn browser(raw: &Value) -> Result<Self, String> {
        let legacy: Legacy = serde_json::from_value(raw.clone()).map_err(|_| INVALID)?;
        let bytes = serde_json::to_vec(&legacy).map_err(|_| INVALID)?;
        if bytes.len() > LIMIT {
            return Err(TOO_LARGE.into());
        }
        let entries = |pairs: Vec<(String, Value)>| {
            let len = pairs.len();
            let map: Entries = pairs.into_iter().collect();
            if map.len() != len {
                return Err(INVALID.to_owned());
            }
            Ok(map)
        };
        Ok(Self {
            id: BROWSER.into(),
            writer: None,
            revision: package_digest(&bytes),
            storage: entries(legacy.storage)?,
            configuration: entries(legacy.configuration)?,
            unreadable: legacy.unreadable,
        })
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
            unreadable: self.unreadable,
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
    if method == "plugins.storage.history" {
        let permissions: Vec<_> = KINDS
            .into_iter()
            .filter(|kind| p.storage_permission(kind))
            .collect();
        let rules = p.frontend.as_ref().and_then(|m| m.get("storageMigration"));
        return Ok(json!({"permissions":permissions,"rules":rules}));
    }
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
            .filter(|id| hash(id) && id != p.workspace_owner())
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
    let mut unreadable = 0;
    if let Some(raw) = params.get("legacy") {
        let mut browser = Source::browser(raw)?;
        unreadable = browser.unreadable;
        offers.extend(browser.prepare(p, &dest));
    }
    Ok(json!({"offers":offers,"unavailable":unavailable,"unreadable":unreadable}))
}

#[derive(Debug)]
pub(crate) struct Transfer {
    name: String,
    stamp: String,
    offer: Offer,
    legacy: Option<Value>,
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
            || !match &o.writer {
                Some(w) => {
                    hash(w)
                        && hash(&o.source)
                        && o.source != p.workspace_owner()
                        && o.unreadable == 0
                }
                None => o.source == BROWSER && params["legacy"].is_object(),
            }
        {
            return Err(INVALID.into());
        }
        Ok(Box::new(Self {
            name: p.name.clone(),
            stamp: p.stamp.clone(),
            legacy: (o.source == BROWSER).then(|| params["legacy"].clone()),
            offer: o,
        }))
    }

    pub(crate) fn text(&self) -> String {
        let o = &self.offer;
        let origin = match &o.writer {
            Some(w) => format!(
                "其他安装的留存资料\n存储编号　{}\n原写入方指纹　{w}",
                o.source
            ),
            None => "早期浏览器资料，无法核实原写入方".to_string(),
        };
        format!(
            "允许将留存资料复制给此插件？\n目标插件　{}\n目标内容指纹　{}\n来源　{origin}\n资料指纹　{}\n\n工作区存储 {} 项，配置 {} 项，跳过不可读记录 {} 项。\n\n可能包含未发送的草稿和个人设置。仅补充缺少的项目，原件保留。下次启用后目标插件能读取这些内容。不会一并授予执行权限。",
            self.name, self.stamp, o.fingerprint, o.storage, o.configuration, o.unreadable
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
        let mut source = if let Some(raw) = &self.legacy {
            Source::browser(raw)?
        } else {
            Source::previous(p, &offer.source)?.ok_or(CHANGED)?
        };
        if source.prepare(p, &dest).as_ref() != Some(offer) {
            return Err(CHANGED.into());
        }
        dest.document.storage.extend(source.storage);
        dest.document.configuration.extend(source.configuration);
        let receipt = Receipt {
            browser: offer.source == BROWSER,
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
