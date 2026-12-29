//! A fixed interval anchored to an absolute instant. Calendar rules use
//! local civil times; an unanchored interval still uses the monotonic clock.
use super::{INVALID, OFFER_TTL};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(PartialEq)]
pub(super) struct Period {
    start: u64,
    end: u64,
    every: u64,
}

pub(super) fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Period {
    pub(super) fn parse(t: &Value, seconds: u64) -> Result<Self, String> {
        let instant = |v: &Value| {
            v.as_u64()
                .filter(|ms| *ms <= 253_402_300_799_000 && ms % 1000 == 0)
                .ok_or(INVALID)
        };
        let start = instant(&t["startAt"])?;
        let end = t.get("endAt").map_or(Ok(u64::MAX), instant)?;
        if end < start {
            return Err("结束时间不能早于周期起点。".into());
        }
        Ok(Self {
            start,
            end,
            every: seconds * 1000,
        })
    }

    // Reopening, enabling and resuming always skip missed instants.
    pub(super) fn after(&self, now: u64) -> Option<u64> {
        let next = if now < self.start {
            self.start
        } else {
            now.checked_add(self.every - (now - self.start) % self.every)?
        };
        (next <= self.end).then_some(next)
    }

    pub(super) fn advance(&self, next: &mut Option<u64>, now: u64) -> bool {
        let Some(at) = *next else { return false };
        if now < at {
            return false;
        }
        *next = self.after(now);
        now - at < self.every.min(OFFER_TTL.as_millis() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn phase_survives_restart_clock_changes_and_missed_intervals() {
        let p = Period::parse(&json!({"startAt":10000,"endAt":26000}), 4).unwrap();
        let mut next = p.after(123);
        assert_eq!(next, Some(10000));
        assert!(!p.advance(&mut next, 9999));
        assert!(p.advance(&mut next, 10047));
        assert_eq!(next, Some(14000));
        assert_eq!(p.after(14000), Some(18000));
        assert!(!p.advance(&mut next, 12000));
        assert!(!p.advance(&mut next, 21800));
        assert_eq!(next, Some(22000));
        assert!(p.advance(&mut next, 22001));
        assert!(p.advance(&mut next, 26001));
        assert!(next.is_none());
        assert!(!p.advance(&mut next, 26002));
        assert!(Period::parse(&json!({"startAt":2000,"endAt":1000}), 5).is_err());
    }
}
