//! Keep full-text scans off the chat writer and the host. Requests are
//! debounced by the UI, and a superseded scan stops at its next file.
use super::{Proxy, Request, Store, reply};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    thread,
};

struct Query {
    epoch: String,
    id: u64,
    serial: u64,
    text: String,
    report_skipped: bool,
}

pub(super) struct Search {
    tx: Option<SyncSender<Query>>,
    latest: Arc<AtomicU64>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Search {
    pub fn new(store: Store, proxy: Proxy) -> Self {
        let (tx, rx) = sync_channel::<Query>(4);
        let latest = Arc::new(AtomicU64::new(0));
        let current = latest.clone();
        let worker = thread::Builder::new()
            .name("history-search".into())
            .spawn(move || {
                for q in rx {
                    let mut result = store
                        .conversations
                        .search(&q.text, || current.load(Ordering::Acquire) != q.serial);
                    // Older interfaces only accept an array of matching IDs.
                    if !q.report_skipped
                        && let Ok(value) = &mut result
                        && value.is_object()
                    {
                        *value = value["ids"].take();
                    }
                    reply(&proxy, &q.epoch, q.id, result);
                }
            })
            .ok();
        Self {
            tx: Some(tx),
            latest,
            worker,
        }
    }

    pub fn submit(&self, request: &Request) -> Result<(), String> {
        let text = request.params["query"].as_str().ok_or("搜索内容无效。")?;
        let query = Query {
            epoch: request.epoch.clone(),
            id: request.id,
            text: text.to_owned(),
            report_skipped: request.params["reportSkipped"] == true,
            serial: self.latest.fetch_add(1, Ordering::AcqRel) + 1,
        };
        self.tx
            .as_ref()
            .unwrap()
            .try_send(query)
            .map_err(|_| "正在搜索对话，请稍后重试。".into())
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.latest.fetch_add(1, Ordering::AcqRel);
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
