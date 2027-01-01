//! A narrow, opt-in effect: append exactly one identified JSON line to
//! the installation's own records.jsonl. No provider-selected path, no
//! status tool call, and no inference from a matching value alone.
use super::{Arguments, CallError, Server};
use crate::domain::OperationAttempt;
use serde::Serialize;
use serde_json::Value;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

pub(super) const META: &str = "local.rmt/append";
pub(super) const FORMAT: &str = "jsonl-v1";
const LIMIT: u64 = 4 * 1024 * 1024;

// All callers of an opted-in tool need this tag on the wire. Only callers
// with a history grant have the file observed and a verdict retained.
#[derive(Serialize)]
pub(super) struct Tag {
    id: String,
    number: u32,
    nonce: String,
}

impl Tag {
    pub(super) fn for_write(
        spec: &Value,
        attempt: &OperationAttempt,
    ) -> Result<Option<Self>, CallError> {
        if spec["append"] != FORMAT {
            return Ok(None);
        }
        Ok(Some(Self {
            id: attempt.id.clone(),
            number: attempt.number,
            nonce: rmt_workbench::token().map_err(|_| {
                CallError::Refused("无法创建本次追加标识。".into()).before_dispatch()
            })?,
        }))
    }
}

// Field order and UTF-8 encoding are part of this effect's contract.
#[derive(Serialize)]
struct Line<'a> {
    #[serde(flatten)]
    tag: &'a Tag,
    text: &'a str,
}

struct Baseline {
    _parents: Vec<File>,
    file: Option<File>,
    len: usize,
    digest: String,
}

fn read(path: &Path) -> Option<(File, Vec<u8>)> {
    let file = rmt_local_path::open_path(path, false, &AtomicBool::new(false))
        .ok()?
        .pop()?;
    rmt_local_path::identity(&file).ok()?;
    let mut data = vec![];
    (&file).take(LIMIT + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= LIMIT).then_some((file, data))
}

impl Baseline {
    fn capture(path: &Path, id: &str) -> Option<Self> {
        let parents =
            rmt_local_path::open_path(path.parent()?, true, &AtomicBool::new(false)).ok()?;
        let (file, data) = match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, vec![]),
            Ok(_) => {
                let (file, data) = read(path)?;
                (Some(file), data)
            }
            _ => return None,
        };
        if !data.is_empty() && !data.ends_with(b"\n") {
            return None;
        }
        for line in data.split_inclusive(|&b| b == b'\n') {
            let old = serde_json::from_slice::<Value>(line).ok()?;
            if old["id"].as_str()? == id {
                return None;
            }
        }
        Some(Self {
            _parents: parents,
            file,
            len: data.len(),
            digest: crate::plugins::digest(&data),
        })
    }
}

pub(super) struct Witness {
    path: PathBuf,
    before: Option<Baseline>,
    expected: Vec<u8>,
    header: usize,
}

impl Witness {
    pub(super) fn prepare(server: &Server, args: &Arguments, tag: &Tag) -> Option<Self> {
        if args.len() != 1 {
            return None;
        }
        let dir = Path::new(server.launch.env.get("PLUGIN_DATA")?);
        Self::new(dir.join("records.jsonl"), args.get("text")?.as_str()?, tag)
    }

    fn new(path: PathBuf, text: &str, tag: &Tag) -> Option<Self> {
        let line = Line { tag, text };
        let mut expected = serde_json::to_vec(&line).ok()?;
        let header = expected.len() - serde_json::to_vec(text).ok()?.len();
        expected.push(b'\n');
        Some(Self {
            before: Baseline::capture(&path, &tag.id),
            path,
            expected,
            header,
        })
    }

    // The host observes the exact delta at settlement. Retain only the
    // verdict in the original receipt, never the nonce, text or file.
    pub(super) fn verify(&self) -> Option<&'static str> {
        let before = self.before.as_ref()?;
        let (file, data) = read(&self.path)?;
        if let Some(prior) = &before.file
            && rmt_local_path::identity(prior).ok()? != rmt_local_path::identity(&file).ok()?
        {
            return None;
        }
        let (prefix, added) = data.split_at_checked(before.len)?;
        if crate::plugins::digest(prefix) != before.digest {
            return None;
        }
        if added == self.expected {
            Some("applied")
        } else if added.len() > self.header && self.expected.starts_with(added) {
            Some("partial")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn append_requires_one_new_line_bound_to_this_dispatch_and_an_intact_prefix() {
        let dir = dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(rmt_workbench::storage::unique());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("records.jsonl");
        let attempt = OperationAttempt {
            id: rmt_workbench::token().unwrap(),
            number: 1,
        };
        let witness = || {
            let tag = Tag::for_write(&json!({"append":FORMAT}), &attempt)
                .unwrap()
                .unwrap();
            Witness::new(path.clone(), "一条记录", &tag).unwrap()
        };
        let first = witness();
        assert_eq!(first.verify(), None);
        let prior = b"{\"id\":\"different\",\"text\":\"same\"}\n";
        fs::write(&path, prior).unwrap();
        assert_eq!(first.verify(), None);
        let next = witness();
        let row = &next.expected;
        let write = |a: &[u8], b: &[u8]| fs::write(&path, [a, b].concat()).unwrap();
        write(prior, &row[..next.header]);
        assert_eq!(next.verify(), None);
        write(prior, &row[..row.len() - 4]);
        assert_eq!(next.verify(), Some("partial"));
        write(prior, &first.expected);
        assert_eq!(next.verify(), None);
        write(prior, &row.repeat(2));
        assert_eq!(next.verify(), None);
        write(prior, row);
        assert_eq!(next.verify(), Some("applied"));
        assert!(witness().before.is_none());
        write(&vec![b' '; prior.len()], row);
        assert_eq!(next.verify(), None);
        drop((first, next));
        fs::remove_dir_all(dir).unwrap();
    }
}
