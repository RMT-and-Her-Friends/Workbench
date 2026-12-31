//! The library sets a limit per macro, independent of the caller, gesture,
//! argument values and device. Leases survive cancellation until cleanup.
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub(super) const FULL: &str = "同一宏已达并发上限";
const INVALID: &str = "同宏并发上限应为 1 至 32 的整数。";

pub(super) fn validate(lib: &Value) -> Result<(), String> {
    if lib.get("settings").is_some_and(|s| !s.is_object()) {
        return Err("宏设置格式无效。".into());
    }
    for scope in
        std::iter::once(&lib["settings"]).chain(lib["items"].as_array().into_iter().flatten())
    {
        if let Some(limit) = scope.get("maxInstances")
            && !limit.as_u64().is_some_and(|n| (1..=32).contains(&n))
        {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

// Work with a validated, acyclic tree. Memoize folder lookups so a deep
// folder tree shared by many macros is visited only once.
fn limits(lib: &Value) -> HashMap<String, usize> {
    let mut limits = HashMap::new();
    let default = lib["settings"]["maxInstances"].as_u64().unwrap_or(1) as usize;
    let items: HashMap<_, _> = lib["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|it| Some((it["id"].as_str()?, it)))
        .collect();
    for &id in items.keys() {
        let mut chain = Vec::new();
        let mut cursor = Some(id);
        let mut limit = default;
        while let Some(key) = cursor {
            if let Some(found) = limits.get(key) {
                limit = *found;
                break;
            }
            let Some(item) = items.get(key) else { break };
            chain.push(key);
            if let Some(n) = item["maxInstances"].as_u64() {
                limit = n as usize;
                break;
            }
            cursor = item["parent"].as_str();
        }
        for key in chain {
            limits.insert(key.to_owned(), limit);
        }
    }
    limits
}

#[derive(Default)]
struct Counts {
    limits: HashMap<String, usize>,
    occupied: HashMap<String, usize>,
}

impl Counts {
    fn available(&self, owner: &str) -> usize {
        let limit = self.limits.get(owner).copied().unwrap_or(1);
        limit.saturating_sub(self.occupied.get(owner).copied().unwrap_or(0))
    }
}

#[derive(Clone, Default)]
pub(super) struct Instances(Arc<Mutex<Counts>>);
pub(super) struct Slot(Instances, String);

impl Instances {
    pub(super) fn configure(&self, lib: &Value) {
        let next = limits(lib);
        self.lock().limits = next;
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Counts> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn available(&self, owner: &str) -> usize {
        self.lock().available(owner)
    }
    pub(super) fn acquire(&self, owner: &str) -> Result<Slot, String> {
        let mut counts = self.lock();
        if counts.available(owner) == 0 {
            return Err(FULL.into());
        }
        *counts.occupied.entry(owner.to_owned()).or_default() += 1;
        Ok(Slot(self.clone(), owner.to_owned()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut counts = self.0.lock();
        if let Some(n) = counts.occupied.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                counts.occupied.remove(&self.1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn existing_leases_survive_configuration_changes_and_input_cleanup() {
        let slots = Instances::default();
        let first = slots.acquire("a").unwrap();
        assert!(slots.acquire("a").is_err());
        let mut lib = json!({"settings":{"maxInstances":4},"items":[
            {"id":"a","parent":"f"},{"id":"f","maxInstances":2},{"id":"g","parent":"f"},
            {"id":"b","parent":"g","maxInstances":3},{"id":"c"},{"id":"d","parent":"g"}
        ]});
        slots.configure(&lib);
        let second = slots.acquire("a").unwrap();
        assert_eq!(slots.available("a"), 0);
        assert_eq!(slots.available("b"), 3);
        assert_eq!(slots.available("c"), 4);
        assert_eq!(slots.available("d"), 2);
        lib["items"][0]["maxInstances"] = json!(1);
        slots.configure(&lib);
        drop(first);
        assert!(slots.acquire("a").is_err());
        drop(second);
        assert_eq!(slots.available("a"), 1);
        for n in [json!(0), json!(-1), json!(33), json!(1.5), json!(null)] {
            lib["items"][1]["maxInstances"] = n;
            assert!(validate(&lib).is_err());
        }
    }

    #[test]
    fn concurrent_callers_cannot_share_the_last_free_slot() {
        let slots = Instances::default();
        let barrier = Arc::new(std::sync::Barrier::new(16));
        let workers: Vec<_> = (0..16)
            .map(|_| {
                let slots = slots.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let lease = slots.acquire("one");
                    barrier.wait();
                    lease.is_ok()
                })
            })
            .collect();
        assert_eq!(
            workers
                .into_iter()
                .filter_map(|w| w.join().ok())
                .filter(|&ok| ok)
                .count(),
            1
        );
        assert_eq!(slots.available("one"), 1);
    }
}
