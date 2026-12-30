//! A durable local intent prevents a missing network response from becoming
//! permission to resend. Only operation IDs and completion bits are stored.
use crate::profiles::Store;
use rmt_protocol::domain::valid_id;
use rmt_runtime::storage;
use rmt_service_sdk::receipts::{self, Documents, Write};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};

pub(super) const FILE: &str = "outbound";
const IO: &str = "无法核对模型发送记录，请检查资料目录。";
const KEEP: usize = 256;
pub(crate) struct Submissions<'a>(pub &'a Store);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: String,
    confirmed: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Book {
    schema: u8,
    recent: VecDeque<Record>,
}

impl Submissions<'_> {
    fn read(&self) -> Result<(Book, String), String> {
        let bytes = match storage::read(&self.0.document(FILE)?, 64 * 1024) {
            Ok(bytes) => bytes,
            Err(e) if e.code == "notFound" => {
                return Ok((
                    Book {
                        schema: 1,
                        recent: VecDeque::new(),
                    },
                    String::new(),
                ));
            }
            Err(_) => return Err(IO.into()),
        };
        let book: Book = serde_json::from_slice(&bytes).map_err(|_| IO)?;
        let mut ids = HashSet::new();
        if book.schema != 1
            || book.recent.len() > KEEP
            || !book
                .recent
                .iter()
                .all(|r| valid_id(&r.id) && ids.insert(&r.id))
        {
            return Err(IO.into());
        }
        Ok((book, self.0.revision(&bytes)))
    }
    pub(super) fn check(&self, id: &str) -> Result<(), String> {
        if self.read()?.0.recent.iter().any(|r| r.id == id) {
            return Err(receipts::USED.into());
        }
        Ok(())
    }
    pub(super) fn reserve(&self, id: &str) -> Result<(), String> {
        let (mut book, revision) = self.read()?;
        if book.recent.iter().any(|r| r.id == id) {
            return Err(receipts::USED.into());
        }
        let request = json!({"operationId":id,"revision":revision});
        let write = Write::begin(self.0, "generate", FILE, &request)?;
        write.run(self.0, crate::error_code, |tx| {
            book.recent.push_front(Record {
                id: id.to_owned(),
                confirmed: false,
            });
            book.recent.truncate(KEEP);
            let bytes = serde_json::to_vec(&book).map_err(|_| IO)?;
            tx.publish(self.0, FILE, &revision, &bytes, "", IO)?;
            Ok(Value::Null)
        })?;
        Ok(())
    }

    pub(super) fn confirm(&self, id: &str) -> Result<(), String> {
        let (mut book, revision) = self.read()?;
        let record = book.recent.iter_mut().find(|r| r.id == id).ok_or(IO)?;
        record.confirmed = true;
        let bytes = serde_json::to_vec(&book).map_err(|_| IO)?;
        Write::default().publish(self.0, FILE, &revision, &bytes, "", IO)?;
        Ok(())
    }

    pub(super) fn status(&self, params: &Value) -> Result<Value, String> {
        // The generic receipt proves only publication of the local intent.
        // Do not project it as success for an external service.
        let intent = receipts::status(self.0, params, |_| Ok(Value::Null))?;
        if intent["state"] == "failed" {
            return Ok(json!({"state":"failed"}));
        }
        if intent["state"] == "committed"
            && intent["object"] == FILE
            && self
                .read()?
                .0
                .recent
                .iter()
                .any(|r| r.id == params["operationId"] && r.confirmed)
        {
            return Ok(json!({"state":"committed"}));
        }
        Ok(json!({"state":"unknown"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const A: &str = "c900c34e-d43d-4a1c-b462-d8489f3a1397";
    const B: &str = "edbe294e-e31d-4f8a-a6df-bb48cf915123";
    #[test]
    fn isolated_intents_block_replay_after_restart_without_claiming_a_result() {
        let home = std::env::temp_dir().join(storage::unique());
        fs::create_dir(&home).unwrap();
        let store = Store::new(home.clone(), "desk".into());
        let query = |id: &str| json!({"operationId":id});
        Submissions(&store).reserve(A).unwrap();
        let next = Store::new(home.clone(), "desk".into());
        let log = Submissions(&next);
        assert_eq!(log.status(&query(A)).unwrap()["state"], "unknown");
        assert!(log.reserve(A).is_err());
        log.reserve(B).unwrap();
        log.confirm(B).unwrap();
        assert_eq!(log.status(&query(B)).unwrap()["state"], "committed");
        assert!(log.reserve(B).is_err());
        assert_eq!(log.status(&query(A)).unwrap()["state"], "unknown");
        assert_eq!(next.status(&query(B)).unwrap()["state"], "unknown");
        fs::write(log.0.document(FILE).unwrap(), b"{broken").unwrap();
        assert!(log.reserve(A).is_err());
        assert!(log.status(&query(B)).is_err());
        fs::remove_dir_all(home).unwrap();
    }
}
