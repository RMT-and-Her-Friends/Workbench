//! Every successful acquire is paired with one release by its invocation.
//! Only the first down and final up reach the same backend/device.
use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard},
};

pub(crate) struct Holds<K>(Mutex<BTreeMap<K, usize>>);
impl<K: Ord + Copy> Holds<K> {
    pub const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }
    fn lock(&self) -> MutexGuard<'_, BTreeMap<K, usize>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn held(&self, key: K) -> bool {
        self.lock().contains_key(&key)
    }
    // SendInput returns the length of the accepted prefix. Keep an
    // uncontended chord indivisible and publish just its outstanding downs.
    pub fn batch(&self, keys: &[Option<K>], send: impl FnOnce() -> usize) -> Option<usize> {
        let mut state = self.lock();
        if keys.iter().flatten().any(|k| state.contains_key(k)) {
            return None;
        }
        let pending = send();
        for key in keys[..pending].iter().flatten() {
            *state.entry(*key).or_default() += 1;
        }
        Some(pending)
    }
    pub fn down(&self, key: K, send: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let mut state = self.lock();
        if !state.contains_key(&key) {
            send()?;
        }
        *state.entry(key).or_default() += 1;
        Ok(())
    }
    pub fn up(&self, key: K, send: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let mut state = self.lock();
        let count = state.get_mut(&key).ok_or("没有对应的输入持有记录。")?;
        if *count == 1 {
            send()?;
            state.remove(&key);
        } else {
            *count -= 1;
        }
        Ok(())
    }
    // A final unconfirmed release must not suppress future downs forever.
    pub fn abandon(&self, key: K) {
        let mut state = self.lock();
        if let Some(n) = state.get_mut(&key) {
            *n -= 1;
            if *n == 0 {
                state.remove(&key);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_batch_keeps_only_the_accepted_prefix_and_never_replays() {
        let keys = Holds::new();
        assert_eq!(keys.batch(&[Some(1), Some(2)], || 1), Some(1));
        assert!(keys.held(1) && !keys.held(2));
        assert_eq!(keys.batch(&[Some(1)], || panic!()), None);
        keys.up(1, || Ok(())).unwrap();
        assert_eq!(keys.batch(&[Some(1)], || 0), Some(0));
        assert!(!keys.held(1));
    }
    #[test]
    fn overlapping_invocations_release_only_the_last_holder() {
        let keys = Holds::new();
        let k = ("virtual", 1, 65);
        let mut events = vec![];
        keys.down(k, || {
            events.push("down");
            Ok(())
        })
        .unwrap();
        keys.down(k, || panic!("duplicate down")).unwrap();
        keys.up(k, || panic!("early release")).unwrap();
        assert!(keys.held(k));
        for other in [("virtual", 2, 65), ("system", 1, 65)] {
            keys.down(other, || Ok(())).unwrap();
            keys.up(other, || Ok(())).unwrap();
            assert!(keys.held(k));
        }
        keys.up(k, || {
            events.push("up");
            Ok(())
        })
        .unwrap();
        assert_eq!(events, ["down", "up"]);
        assert!(keys.up(k, || panic!("unsolicited release")).is_err());
    }
    #[test]
    fn failed_down_has_no_release_and_failed_up_does_not_cancel_a_new_holder() {
        let keys = Holds::new();
        assert!(keys.down(1, || Err("rejected".into())).is_err());
        assert!(!keys.held(1));
        keys.down(1, || Ok(())).unwrap();
        assert!(keys.up(1, || Err("unknown".into())).is_err());
        keys.down(1, || panic!()).unwrap();
        keys.abandon(1);
        assert!(keys.held(1));
        keys.up(1, || Ok(())).unwrap();
        assert!(!keys.held(1));
    }
}
