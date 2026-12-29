//! The keyboard reports on release, UIA reports on a value change. Keep
//! only timing and row indexes here, never field values or printable keys.
use serde_json::{Value, json};

#[derive(Default)]
pub(in crate::macros::recorder) struct Edits {
    keys: Vec<(usize, u64, u64, u64)>,
    changes: Vec<Change>,
}

pub(super) struct Change {
    pub generation: u64,
    pub focused_since: u64,
    pub from: u64,
    pub until: u64,
}

impl Edits {
    pub(super) fn changed(&mut self, change: Change) {
        // Adjacent changes in an uninterrupted run need only one interval.
        // An unchanged sample leaves a real gap even for a coalesced row.
        if let Some(last) = self.changes.last_mut()
            && last.generation == change.generation
            && last.focused_since == change.focused_since
            && last.until >= change.from
        {
            last.until = change.until;
            return;
        }
        self.changes.push(change);
    }

    pub fn key(&mut self, index: usize, generation: u64, event: &Value, start: u64, end: u64) {
        let choice = &event["variants"][0];
        if event["selected"] == true
            && choice["source"] == "input"
            && let Some((down, up)) = editing_press(&choice["step"], start, end)
        {
            self.keys.push((index, generation, down, up));
        }
    }

    pub fn resolve(&self, events: &mut [Value]) {
        for &(index, generation, down, up) in &self.keys {
            let i = self
                .changes
                .partition_point(|c| (c.generation, c.until) < (generation, down));
            if let Some(c) = self.changes.get(i)
                && c.generation == generation
                && down >= c.focused_since
                && up >= c.from
                && !events[index].is_null()
            {
                events[index]["selected"] = json!(false);
                events[index]["note"] =
                    json!("输入框变化已录为填写步骤。若要改用按键，请先取消勾选对应的填写步骤。");
            }
        }
    }
}

fn edits(key: &str, ctrl: bool, shift: bool) -> bool {
    match key {
        "Backspace" | "Delete" => true,
        "V" | "X" | "Y" | "Z" => ctrl,
        "Insert" => shift && !ctrl,
        _ => false,
    }
}

// A track is indivisible. Limit matching to a single editing press, using
// its actual interval rather than time spent holding a modifier alone.
fn editing_press(step: &Value, start: u64, end: u64) -> Option<(u64, u64)> {
    let args = &step["args"];
    match step["rawName"].as_str()? {
        "press_key" | "key_chord" => {
            let has = |m: &str| {
                args["modifiers"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == m))
            };
            (!has("Alt") && edits(args["key"].as_str()?, has("Ctrl"), has("Shift")))
                .then_some((start, end))
        }
        "input_track" => {
            let (mut ctrl, mut shift) = (false, false);
            let (mut down, mut up) = (None, None);
            for e in args["events"].as_array()? {
                let pressed = e["action"] == "key_down";
                match e["key"].as_str()? {
                    "Ctrl" => ctrl = pressed,
                    "Shift" => shift = pressed,
                    key if pressed && down.is_none() && edits(key, ctrl, shift) => {
                        down = Some(start + e["at_ms"].as_u64()?)
                    }
                    _ if !pressed && up.is_none() => up = Some(start + e["at_ms"].as_u64()?),
                    _ => return None,
                }
            }
            Some((down?, up?))
        }
        _ => None,
    }
}
