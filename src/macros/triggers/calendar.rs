//! Calendar alarms follow the local wall clock. Intervals still use Instant.
use jiff::civil::Date;
use serde_json::Value;

pub(super) type LocalMinute = (Date, u16);

pub(super) fn local_minute() -> Option<LocalMinute> {
    #[cfg(windows)]
    let (y, m, d, h, min) = {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
    };
    #[cfg(unix)]
    let (y, m, d, h, min) = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut t = std::mem::MaybeUninit::<libc::tm>::uninit();
        if libc::localtime_r(&now, t.as_mut_ptr()).is_null() {
            return None;
        }
        let t = t.assume_init();
        (
            t.tm_year + 1900,
            t.tm_mon + 1,
            t.tm_mday,
            t.tm_hour as u16,
            t.tm_min as u16,
        )
    };
    let day = Date::new(y.try_into().ok()?, m.try_into().ok()?, d.try_into().ok()?).ok()?;
    Some((day, h * 60 + min))
}

fn minute(s: &str) -> Option<u16> {
    let [a, b, b':', c, d] = *s.as_bytes() else {
        return None;
    };
    if ![a, b, c, d].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let hour = (a - b'0') * 10 + b - b'0';
    let min = (c - b'0') * 10 + d - b'0';
    (hour < 24 && min < 60).then_some(hour as u16 * 60 + min as u16)
}

fn date(v: &Value) -> Option<Date> {
    let s = v.as_str()?;
    if s.len() != 10 {
        return None;
    }
    let day = s.parse::<Date>().ok()?;
    (day.year() > 0 && day.to_string() == s).then_some(day)
}

#[derive(PartialEq)]
enum Pattern {
    Daily,
    Weekly(u8),
    Monthly(i8),
    LastDay,
}

#[derive(PartialEq)]
pub(super) struct Calendar {
    start: Date,
    end: Date,
    time: u16,
    pattern: Pattern,
    last: Option<Date>,
}

impl Calendar {
    pub(super) fn parse(t: &Value) -> Option<Self> {
        let time = minute(t["time"].as_str()?)?;
        let repeat = if t["kind"] == "daily" {
            // Pre-calendar libraries have just a time and no recurrence fields.
            if t.get("repeat").is_some() {
                return None;
            }
            "daily"
        } else {
            t["repeat"].as_str()?
        };
        if (repeat == "once") != t.get("date").is_some()
            || (repeat == "weekly") != t.get("weekdays").is_some()
            || (repeat == "monthly") != t.get("day").is_some()
        {
            return None;
        }
        let (start, end) = if repeat == "once" {
            if t.get("startDate").is_some() || t.get("endDate").is_some() {
                return None;
            }
            let day = date(&t["date"])?;
            (day, day)
        } else {
            let start = t.get("startDate").map_or(Some(Date::MIN), date)?;
            let end = t.get("endDate").map_or(Some(Date::MAX), date)?;
            (start, end)
        };
        if start > end {
            return None;
        }
        let pattern = match repeat {
            "once" | "daily" => Pattern::Daily,
            "weekly" => {
                let days = t["weekdays"].as_array()?;
                if !(1..=7).contains(&days.len()) {
                    return None;
                }
                let mut mask = 0u8;
                for day in days {
                    let n = day.as_u64().filter(|n| (1..=7).contains(n))?;
                    let bit = 1 << n;
                    if mask & bit != 0 {
                        return None;
                    }
                    mask |= bit;
                }
                Pattern::Weekly(mask)
            }
            "monthly" if t["day"] == "last" => Pattern::LastDay,
            "monthly" => {
                Pattern::Monthly(t["day"].as_u64().filter(|n| (1..=31).contains(n))? as i8)
            }
            _ => return None,
        };
        let mut plan = Self {
            start,
            end,
            time,
            pattern,
            last: None,
        };
        // Find the actual last slot once. The scheduler checks expiry on every tick.
        let mut day = end;
        while day >= start {
            if plan.matches(day) {
                plan.last = Some(day);
                break;
            }
            let Ok(previous) = day.yesterday() else { break };
            day = previous;
        }
        Some(plan)
    }

    pub(super) fn expired(&self, observed: Option<LocalMinute>) -> bool {
        self.last
            .is_none_or(|last| observed.is_some_and(|now| now >= (last, self.time)))
    }

    pub(super) fn empty(&self) -> bool {
        self.last.is_none()
    }

    pub(super) fn next(&self, observed: Option<LocalMinute>) -> Option<String> {
        let (today, minute) = observed?;
        let mut day = self.start.max(today);
        let last = self.last?;
        while day <= last {
            if (day > today || self.time > minute) && self.matches(day) {
                return Some(format!("{day} {:02}:{:02}", self.time / 60, self.time % 60));
            }
            day = day.tomorrow().ok()?;
        }
        None
    }

    // Consume the minute before checking whether the macro is busy. A clock
    // rollback (including a repeated DST hour) must not replay a consumed slot.
    pub(super) fn advance(
        &self,
        observed: &mut Option<LocalMinute>,
        now: Option<LocalMinute>,
    ) -> bool {
        let Some((date, minute)) = now else {
            return false;
        };
        if now <= *observed {
            return false;
        }
        let armed = observed.is_some();
        *observed = now;
        if !armed || minute != self.time || date < self.start || date > self.end {
            return false;
        }
        self.matches(date)
    }

    fn matches(&self, date: Date) -> bool {
        match self.pattern {
            Pattern::Daily => true,
            Pattern::Weekly(mask) => mask & (1 << date.weekday().to_monday_one_offset()) != 0,
            Pattern::Monthly(day) => day == date.day(),
            Pattern::LastDay => date.day() == date.days_in_month(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(date: &str, minute: u16) -> Option<LocalMinute> {
        Some((date.parse().unwrap(), minute))
    }

    fn plan(mut fields: Value) -> Calendar {
        fields["kind"] = json!("schedule");
        fields["time"] = json!("00:07");
        Calendar::parse(&fields).unwrap()
    }

    #[test]
    fn reject_invalid_dates_ranges_and_conflicting_or_incomplete_rules() {
        assert_eq!(minute("23:59"), Some(1439));
        assert_eq!(minute("00:00"), Some(0));
        for bad in ["9:30", "24:00", "11:60", "11:0x", "23:10:00"] {
            assert_eq!(minute(bad), None);
        }
        for mut fields in [
            json!({}),
            json!({"repeat":"yearly"}),
            json!({"repeat":"once","date":"2027-02-29"}),
            json!({"repeat":"once","date":"0000-01-01"}),
            json!({"repeat":"once","date":"2028-01-01","endDate":"2028-01-02"}),
            json!({"repeat":"daily","startDate":"2028-10-01","endDate":"2028-09-30"}),
            json!({"repeat":"daily","startDate":null}),
            json!({"repeat":"daily","day":1}),
            json!({"repeat":"weekly","weekdays":[]}),
            json!({"repeat":"weekly","weekdays":[0,1]}),
            json!({"repeat":"weekly","weekdays":[1,1]}),
            json!({"repeat":"weekly","weekdays":[8]}),
            json!({"repeat":"monthly","day":"31"}),
            json!({"repeat":"monthly","day":0}),
            json!({"repeat":"monthly","day":32}),
        ] {
            fields["kind"] = json!("schedule");
            fields["time"] = json!("00:07");
            assert!(Calendar::parse(&fields).is_none(), "{fields}");
        }
    }

    #[test]
    fn old_daily_format_skips_missed_ticks_and_repeated_local_hours() {
        let alarm = Calendar::parse(&json!({"kind":"daily","time":"00:07"})).unwrap();
        let mut seen = None;
        assert!(!alarm.advance(&mut seen, at("2027-01-01", 6)));
        assert!(alarm.advance(&mut seen, at("2027-01-01", 7)));
        assert!(!alarm.advance(&mut seen, at("2027-01-01", 7)));
        assert!(!alarm.advance(&mut seen, at("2027-01-02", 8)));
        assert!(!alarm.advance(&mut seen, at("2027-01-02", 6)));
        assert!(!alarm.advance(&mut seen, at("2027-01-02", 7)));
        assert!(alarm.advance(&mut seen, at("2027-01-03", 7)));
    }

    #[test]
    fn one_shot_expires_on_the_target_minute_including_restart() {
        let alarm = plan(json!({"repeat":"once","date":"2028-02-29"}));
        let mut seen = at("2028-02-28", 0);
        assert!(!alarm.advance(&mut seen, at("2028-02-28", 7)));
        assert!(!alarm.expired(seen));
        assert!(alarm.advance(&mut seen, at("2028-02-29", 7)));
        assert!(alarm.expired(seen));
        for start in [7, 8] {
            let mut restarted = at("2028-02-29", start);
            assert!(alarm.expired(restarted));
            assert!(!alarm.advance(&mut restarted, at("2028-02-29", 7)));
            assert!(!alarm.advance(&mut restarted, at("2028-03-01", 7)));
        }
    }

    #[test]
    fn weekly_uses_iso_weekdays_and_includes_both_bounds() {
        let alarm = plan(json!({"repeat":"weekly","weekdays":[1,7],
            "startDate":"2027-01-04","endDate":"2027-01-10"}));
        let mut seen = at("2027-01-01", 0);
        for (day, expected) in [
            ("03", false),
            ("04", true),
            ("05", false),
            ("10", true),
            ("11", false),
        ] {
            assert_eq!(
                alarm.advance(&mut seen, at(&format!("2027-01-{day}"), 7)),
                expected
            );
        }
    }

    #[test]
    fn preview_respects_weekdays_current_minute_and_month_lengths() {
        let today = at("2027-01-03", 7);
        let weekly = plan(json!({"repeat":"weekly","weekdays":[1,7],"endDate":"2027-01-04"}));
        assert_eq!(weekly.next(today).as_deref(), Some("2027-01-04 00:07"));
        assert_eq!(
            weekly.next(at("2027-01-03", 6)).as_deref(),
            Some("2027-01-03 00:07")
        );
        assert_eq!(weekly.next(at("2027-01-04", 7)), None);
        let march = at("2027-03-31", 9);
        let monthly = plan(json!({"repeat":"monthly","day":31}));
        assert_eq!(monthly.next(march).as_deref(), Some("2027-05-31 00:07"));
        let last = plan(json!({"repeat":"monthly","day":"last"}));
        assert_eq!(last.next(march).as_deref(), Some("2027-04-30 00:07"));
    }

    #[test]
    fn empty_range_last_real_slot_and_consumed_minute() {
        let mut fields =
            json!({"repeat":"monthly","day":31,"startDate":"2028-02-01","endDate":"2028-02-28"});
        let now = at("2028-02-01", 0);
        assert!(plan(fields.clone()).empty());
        fields["endDate"] = json!("2028-04-20");
        let alarm = plan(fields);
        assert_eq!(alarm.next(now).as_deref(), Some("2028-03-31 00:07"));
        let mut seen = now;
        assert!(alarm.advance(&mut seen, at("2028-03-31", 7)));
        assert!(alarm.expired(seen));
        assert!(!alarm.advance(&mut seen, now));
        assert!(alarm.next(seen).is_none());
        let leap = plan(json!({"repeat":"monthly","day":"last"}));
        assert_eq!(leap.next(now).as_deref(), Some("2028-02-29 00:07"));
    }

    #[test]
    fn monthly_skips_missing_days_and_supports_explicit_month_end() {
        let last = plan(json!({"repeat":"monthly","day":"last"}));
        let fixed = plan(json!({"repeat":"monthly","day":31}));
        let mut a = at("2027-01-01", 0);
        let mut b = a;
        for (date, end, thirty_first) in [
            ("2027-02-28", true, false),
            ("2028-02-28", false, false),
            ("2028-02-29", true, false),
            ("2028-03-31", true, true),
            ("2028-04-30", true, false),
        ] {
            assert_eq!(last.advance(&mut a, at(date, 7)), end);
            assert_eq!(fixed.advance(&mut b, at(date, 7)), thirty_first);
        }
    }
}
