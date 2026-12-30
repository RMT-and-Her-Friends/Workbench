//! A durable refusal to remount comes first. Once the directory is
//! detached, no retry may read or rename a future store at the live path.
use super::*;
use std::io::Read;

pub(super) const PREFIX: &str = ".cleared-";
const LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum State {
    Committed,
    Detached,
    Complete,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    schema: u8,
    pub offer: Offer,
    pub state: State,
    keys: Keys,
}
impl Entry {
    pub fn new(offer: Offer, keys: Keys) -> Self {
        Self {
            schema: 1,
            offer,
            keys,
            state: State::Committed,
        }
    }
    pub fn view(&self) -> Value {
        let o = &self.offer;
        json!({"name":o.name,"owner":o.owner,"operation":o.operation,"state":self.state,"bytes":o.bytes,"files":o.files})
    }
}

pub(super) struct Ledger {
    target: Target,
    live: PathBuf,
    dir: PathBuf,
}
impl Ledger {
    pub fn at(location: &Path) -> Result<Self, String> {
        let name = location
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .and_then(|s| s.strip_prefix("v1-"))
            .ok_or(INVALID)?;
        let owner = location
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(INVALID)?;
        let target = Target::new(name, owner)?;
        let dir = location.with_file_name(format!("{PREFIX}{owner}"));
        if metadata(&dir)?.is_some_and(|m| !m.is_dir()) {
            return Err(INVALID.into());
        }
        Ok(Self {
            target,
            live: location.into(),
            dir,
        })
    }
    fn read(&self, path: &Path) -> Result<Option<Entry>, String> {
        let Some(info) = metadata(path)? else {
            return Ok(None);
        };
        if !info.is_file() || info.len() > LIMIT {
            return Err(INVALID.into());
        }
        let mut bytes = vec![];
        file(path)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| IO)?;
        if bytes.len() as u64 > LIMIT {
            return Err(INVALID.into());
        }
        let entry: Entry = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if entry.schema != 1 || entry.offer.target()? != self.target {
            return Err(INVALID.into());
        }
        if entry.state == State::Complete {
            if !entry.keys.is_empty() {
                return Err(INVALID.into());
            }
        } else if entry.keys.is_empty()
            || entry.keys.len() > inventory::MAX
            || entry.keys.iter().any(|s| !key(s))
            || digest(&entry.keys)? != entry.offer.digest
        {
            return Err(INVALID.into());
        }
        Ok(Some(entry))
    }
    fn write(&self, path: &Path, entry: &Entry) -> Result<(), String> {
        if let Some(meta) = metadata(path)? {
            if !meta.is_file() {
                return Err(INVALID.into());
            }
            file(path)?;
        }
        let bytes = serde_json::to_vec(entry).map_err(|_| INVALID)?;
        if bytes.len() as u64 > LIMIT {
            return Err(INVALID.into());
        }
        storage::write(path, &bytes).map_err(|_| IO.into())
    }
    fn head(&self) -> PathBuf {
        self.dir.join("state.json")
    }
    fn record(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }
    pub fn current(&self) -> Result<Option<Entry>, String> {
        if metadata(&self.dir)?.is_none() {
            return Ok(None);
        }
        let head = self.read(&self.head())?;
        if head.is_none() && fs::read_dir(&self.dir).map_err(|_| IO)?.next().is_some() {
            return Err(INVALID.into());
        }
        Ok(head)
    }
    pub fn last(&self) -> Result<Option<String>, String> {
        match self.current()? {
            Some(entry) if entry.state != State::Complete => Err(BUSY.into()),
            Some(entry) => Ok(Some(entry.offer.operation)),
            None => Ok(None),
        }
    }
    pub fn receipt(&self, id: &str) -> Result<Option<Value>, String> {
        if !key(id) {
            return Err(INVALID.into());
        }
        if let Some(head) = self.current()?
            && head.offer.operation == id
        {
            return Ok(Some(head.view()));
        }
        match self.read(&self.record(id))? {
            None => Ok(None),
            Some(entry) if entry.state == State::Complete && entry.offer.operation == id => {
                Ok(Some(entry.view()))
            }
            _ => Err(INVALID.into()),
        }
    }
    pub fn commit(&self, entry: &Entry) -> Result<(), String> {
        if self.last()? != entry.offer.previous {
            return Err(CHANGED.into());
        }
        ensure_dir(&self.dir)?;
        self.write(&self.head(), entry)
    }
    pub fn finish(
        &self,
        mut entry: Entry,
        check: impl Fn(Checkpoint) -> Result<(), String>,
    ) -> Result<Value, String> {
        if self.current()?.as_ref() != Some(&entry) {
            return Err(CHANGED.into());
        }
        let retired = self.dir.join(format!("retired-{}", entry.offer.operation));
        if entry.state == State::Committed {
            if metadata(&retired)?.is_none() {
                if Inventory::scan(&self.live)?.keys() != entry.keys {
                    return Err(CHANGED.into());
                }
                fs::rename(&self.live, &retired).map_err(|_| IO)?;
                check(Checkpoint::Renamed)?;
            }
            if Inventory::scan(&retired)?.keys() != entry.keys {
                return Err(CHANGED.into());
            }
            entry.state = State::Detached;
            self.write(&self.head(), &entry)?;
            check(Checkpoint::Detached)?;
        }
        if entry.state != State::Detached {
            return Err(INVALID.into());
        }
        if metadata(&retired)?.is_some() {
            Inventory::scan(&retired)?
                .remove(&retired, &entry.keys, &|| check(Checkpoint::Removed))?;
        }
        // The permanent receipt contains no user filenames, entry hashes,
        // values or executable package files.
        entry.keys.clear();
        entry.state = State::Complete;
        let record = self.record(&entry.offer.operation);
        if let Some(existing) = self.read(&record)? {
            if existing != entry {
                return Err(INVALID.into());
            }
        } else {
            self.write(&record, &entry)?;
        }
        check(Checkpoint::Receipt)?;
        self.write(&self.head(), &entry)?;
        Ok(entry.view())
    }
}
