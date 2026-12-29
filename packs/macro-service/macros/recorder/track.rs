//! A bounded recording fragment never crosses a window or contains an orphan
//! release. Physical input and recovery belong to the input plugin.
use super::Content;
use serde_json::{Value, json};

#[derive(Clone, Copy, Default, PartialEq, serde::Deserialize)]
pub(super) enum Precision {
    #[default]
    #[serde(rename = "smart")]
    Smart,
    #[serde(rename = "fine")]
    Fine,
    #[serde(rename = "raw")]
    Raw,
}

const LIMIT: usize = 512;
const DRAG_THRESHOLD_PX: u32 = 4;
const DROPPED: &str = "有未完成、超过 10 秒或同时按住超过 4 个键的轨迹，已跳过整段。";
const THINNED: &str = "有轨迹超过 512 个事件，已减少中间移动点，保留按下和松开。";

struct Button {
    name: &'static str,
    origin: (i32, i32),
    dragged: bool,
}

#[derive(Default)]
pub(super) struct Track {
    start: u32,
    // The flag protects the first point that makes a click into a drag.
    events: Vec<(Value, bool)>,
    keys: Vec<String>,
    buttons: Vec<Button>,
    last: Option<((i32, i32), u32)>,
    rejected: bool,
    ops: usize,
    warning: Option<&'static str>,
}

impl Track {
    pub fn active(&self) -> bool {
        !self.keys.is_empty() || !self.buttons.is_empty()
    }
    pub fn keyboard(&self) -> bool {
        !self.keys.is_empty()
    }
    pub fn dragging(&self) -> bool {
        !self.buttons.is_empty()
    }
    pub fn warning(&mut self) -> Option<&'static str> {
        self.warning.take()
    }

    pub fn interrupt(&mut self) {
        if self.active() {
            self.warning = Some("暂停、切换目标或离开录制范围时，未完成的输入轨迹已丢弃。");
        }
        *self = Self {
            warning: self.warning,
            ..Self::default()
        };
    }

    fn push(&mut self, now: u32, mut event: Value) {
        if self.rejected {
            return;
        }
        if self.events.is_empty() {
            self.start = now;
        }
        // Mouse packets carry the original Windows timestamp and may have
        // been queued just before the last keyboard sample.
        let elapsed = (now.wrapping_sub(self.start) as i32).max(0) as u64;
        if self.events.len() >= LIMIT {
            let mut keep = false;
            self.events.retain(|(e, anchor)| {
                *anchor || e["action"] != "move" || {
                    keep = !keep;
                    keep
                }
            });
            if self.events.len() >= LIMIT {
                self.warning = Some("输入事件过密，已跳过整段轨迹。");
                self.rejected = true;
                return;
            }
            self.warning = Some(THINNED);
            self.ops = self.events.iter().map(|(event, _)| weight(event)).sum();
        }
        self.ops += weight(&event);
        if self.keys.len() + self.buttons.len() > 4 || elapsed > 10000 || self.ops > 1024 {
            self.rejected = true;
            self.warning = Some(DROPPED);
            return;
        }
        let previous = self
            .events
            .last()
            .and_then(|(e, _)| e["at_ms"].as_u64())
            .unwrap_or(0);
        event["at_ms"] = json!(elapsed.max(previous));
        self.events.push((event, false));
    }
    fn finish(&mut self) -> Option<Value> {
        if self.active() {
            return None;
        }
        let segment = std::mem::take(&mut self.events);
        self.last = None;
        self.ops = 0;
        (!std::mem::take(&mut self.rejected) && !segment.is_empty()).then(|| {
            let values = segment.into_iter().map(|(e, _)| e).collect();
            Value::Object(serde_json::Map::from_iter([(
                "events".into(),
                Value::Array(values),
            )]))
        })
    }

    pub fn update_keys(&mut self, now: u32, current: Vec<String>) -> Option<Value> {
        if self.keys == current {
            return None;
        }
        // Release before starting unrelated keys in the same sample.
        for key in self.keys.clone().into_iter().rev() {
            if !current.contains(&key) {
                self.keys.retain(|k| *k != key);
                self.push(now, json!({"action":"key_up","key":key}));
            }
        }
        for key in current {
            if !self.keys.contains(&key) {
                self.keys.push(key.clone());
                self.push(now, json!({"action":"key_down","key":key}));
            }
        }
        self.finish()
    }
    pub fn pointer(
        &mut self,
        now: u32,
        p: (i32, i32),
        button: &'static str,
        down: bool,
        content: Content,
    ) -> Option<Value> {
        let (x, y) = p;
        let index = self.buttons.iter().position(|b| b.name == button);
        if down {
            if index.is_some() {
                return None;
            }
            self.buttons.push(Button {
                name: button,
                origin: p,
                dragged: false,
            });
        } else {
            let b = self.buttons.remove(index?);
            let drag = b.dragged || reached_drag_threshold(b.origin, p);
            if (drag && !content.drag) || (!drag && !content.click) {
                self.rejected = true
            }
        }
        self.last = Some((p, now));
        let action = if down { "button_down" } else { "button_up" };
        self.push(now, json!({"action":action,"button":button,"x":x,"y":y}));
        self.finish()
    }

    pub fn check_drag(&mut self, point: (i32, i32)) -> bool {
        let mut crossed = false;
        for b in &mut self.buttons {
            if !b.dragged && reached_drag_threshold(b.origin, point) {
                b.dragged = true;
                crossed = true
            }
        }
        crossed
    }
    pub fn movement(&mut self, now: u32, point: (i32, i32), raw: bool) {
        let crossed = self.check_drag(point);
        if !self.active()
            || !crossed
                && self
                    .last
                    .is_some_and(|(p, t)| p == point || !raw && now.wrapping_sub(t) < 16)
        {
            return;
        }
        self.last = Some((point, now));
        self.push(now, json!({"action":"move","x":point.0,"y":point.1}));
        if crossed && let Some((_, anchor)) = self.events.last_mut() {
            *anchor = true
        }
    }
    pub fn scroll(&mut self, now: u32, mut args: Value) {
        args["action"] = json!("scroll");
        self.push(now, args);
    }
}
fn weight(event: &Value) -> usize {
    event["steps"].as_i64().unwrap_or(1).unsigned_abs() as usize
}

pub(super) fn reached_drag_threshold(origin: (i32, i32), point: (i32, i32)) -> bool {
    origin.0.abs_diff(point.0) >= DRAG_THRESHOLD_PX
        || origin.1.abs_diff(point.1) >= DRAG_THRESHOLD_PX
}

#[cfg(test)]
mod tests {
    use super::*;
    fn content() -> Content {
        Content {
            click: true,
            drag: true,
            ..Default::default()
        }
    }

    #[test]
    fn recording_and_background_playback_agree_on_two_point_gestures() {
        #[derive(serde::Deserialize)]
        struct Gesture {
            dx: i32,
            dy: i32,
            drag: bool,
        }
        let cases = include_str!("../../../../conformance/fixtures/pointer-gestures.json");
        for Gesture { dx, dy, drag } in serde_json::from_str::<Vec<Gesture>>(cases).unwrap() {
            let selected = Content {
                click: !drag,
                drag,
                ..Default::default()
            };
            let mut track = Track::default();
            track.pointer(0, (20, 10), "left", true, selected);
            let args = track
                .pointer(45, (20 + dx, 10 + dy), "left", false, selected)
                .unwrap();
            let click = super::super::draft::simple_click(&args);
            assert_eq!(
                click,
                (!drag).then(|| json!({"button":"left","x":20,"y":10,"hold_ms":45})),
                "dx={dx}, dy={dy}"
            );
        }
    }

    #[test]
    fn mixed_overlap_preserves_order_and_a_curved_drag() {
        let mut t = Track::default();
        let keys = |names: &[&str]| names.iter().map(|s| s.to_string()).collect();
        t.update_keys(50, keys(&["A"]));
        t.pointer(53, (0, 0), "left", true, content());
        t.movement(54, (5, 7), true);
        t.update_keys(62, keys(&["A", "B"]));
        t.update_keys(64, keys(&["B"]));
        t.movement(75, (2, 8), true);
        assert!(t.pointer(90, (0, 0), "left", false, content()).is_none());
        let result = t.update_keys(93, vec![]).unwrap();
        let events = result["events"].as_array().unwrap();
        assert_eq!(
            events
                .iter()
                .map(|e| e["at_ms"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            [0, 3, 4, 12, 14, 25, 40, 43]
        );
        assert_eq!(events[2]["y"], 7);
        assert_eq!(events[4]["key"], "A");
        assert_eq!(events[7]["key"], "B");
    }
    #[test]
    fn raw_track_limits_do_not_drop_edges_or_make_partial_gestures() {
        let mut t = Track::default();
        t.pointer(0, (0, 0), "left", true, content());
        for x in 1..1300 {
            t.movement(x, (x as i32, 4), true);
        }
        let a = t.pointer(1400, (14, 0), "left", false, content()).unwrap();
        let events = a["events"].as_array().unwrap();
        assert!(events.len() <= LIMIT);
        assert_eq!(events[0]["action"], "button_down");
        assert_eq!(events.last().unwrap()["action"], "button_up");
        assert_eq!(t.warning(), Some(THINNED));
        t.pointer(1, (0, 0), "right", true, content());
        t.interrupt();
        assert!(t.pointer(2, (1, 1), "right", false, content()).is_none());
        t.update_keys(8, vec!["F3".into()]);
        assert!(t.update_keys(10009, vec![]).is_none());
        assert_eq!(t.warning(), Some(DROPPED));
        t.update_keys(u32::MAX - 20, vec!["F3".into()]);
        assert_eq!(t.update_keys(10, vec![]).unwrap()["events"][1]["at_ms"], 31);
    }
    #[test]
    fn quick_drag_returning_to_origin_must_not_become_a_click() {
        let mut t = Track::default();
        t.pointer(0, (1, 1), "left", true, content());
        t.movement(4, (2, 1), false);
        t.movement(8, (9, 1), false);
        t.movement(12, (1, 1), false);
        let args = t.pointer(25, (1, 1), "left", false, content()).unwrap();
        assert_eq!(args["events"][1]["x"], 9);
        assert!(super::super::draft::simple_click(&args).is_none());
    }

    #[test]
    fn click_filter_excludes_drags_even_when_the_cursor_returns_to_origin() {
        let mut t = Track::default();
        let c = Content {
            click: true,
            ..Default::default()
        };
        t.pointer(2, (10, 10), "left", true, c);
        t.movement(3, (40, 0), false);
        assert!(t.pointer(30, (10, 10), "left", false, c).is_none());
        assert!(!t.active());
    }
}
