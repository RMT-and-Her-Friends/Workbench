//! The start dialog authorizes exactly these read-only sources for this
//! session. The registry rechecks permissions on every call. No samples are
//! passed to the model or to event providers.
use super::{Data, Entry, Snapshot, State, draft};
use crate::domain::CallError;
use base64::prelude::*;
use serde_json::{Value, json};
use std::{
    io::Cursor,
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

fn provider(spec: &Value) -> bool {
    spec["group"] == "external"
        && spec["readOnly"] == true
        && spec["localOnly"] == true
        && spec["macro"]["recording"]["mode"] == "events"
        && spec["parameters"]["properties"]["cursor"]["type"] == "string"
        && spec.get("flow").is_none()
        && spec["blocked"] != true
}

pub(super) fn options(tools: &[Entry]) -> Value {
    let sources: Vec<_> = tools
        .iter()
        .filter(|e| provider(&e.spec))
        .map(|e| {
            let s = &e.spec;
            json!({"title":s["title"],"plugin":s["plugin"],"id":s["grantId"]})
        })
        .collect();
    let readable =
        |group, name| draft::find(tools, group, name).is_some_and(|e| e.spec["readOnly"] == true);
    json!({"controls":readable("uia","list_controls") && draft::find(tools,"uia","invoke_control").is_some(),
        "switch":draft::find(tools,"desktop","focus_window").is_some(),
        "text":draft::find(tools,"uia","set_control_value").is_some(),
        "frames":readable("desktop","capture_window"),"sources":sources})
}

pub(super) fn sources(tools: &[Entry], ids: &Value) -> Result<Vec<Entry>, String> {
    let mut result = vec![];
    let ids = ids.as_array().ok_or("录制来源无效。")?;
    for (i, id) in ids.iter().enumerate() {
        if !id.is_string() || ids[..i].contains(id) {
            return Err("重复或无效的录制来源。".into());
        }
        let tool = tools
            .iter()
            .find(|e| provider(&e.spec) && e.spec["grantId"] == *id)
            .ok_or("录制来源已变化。")?;
        result.push(tool.clone());
    }
    Ok(result)
}

fn thumbnail(value: &Value) -> Option<Arc<str>> {
    let url = value["image"]
        .as_str()?
        .strip_prefix("data:image/png;base64,")?;
    let bytes = BASE64_STANDARD.decode(url).ok()?;
    let mut image = png::Decoder::new(Cursor::new(bytes)).read_info().ok()?;
    let size = image.output_buffer_size()?;
    if size > 64 * 1024 * 1024 {
        return None;
    }
    let mut rgb = vec![0; size];
    let info = image.next_frame(&mut rgb).ok()?;
    if info.color_type != png::ColorType::Rgb || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let (w, h) = (info.width as usize, info.height as usize);
    let scale = w.div_ceil(240).max(h.div_ceil(150));
    let mut data = Vec::new();
    for row in rgb.chunks_exact(w * 3).step_by(scale) {
        for pixel in row.as_chunks::<3>().0.iter().step_by(scale) {
            data.extend_from_slice(pixel)
        }
    }
    let mut bytes = Vec::new();
    let mut png = png::Encoder::new(
        &mut bytes,
        w.div_ceil(scale) as u32,
        h.div_ceil(scale) as u32,
    );
    png.set_color(png::ColorType::Rgb);
    png.set_depth(png::BitDepth::Eight);
    png.set_compression(png::Compression::Fast);
    let mut writer = png.write_header().ok()?;
    writer.write_image_data(&data).ok()?;
    writer.finish().ok()?;
    Some(format!("data:image/png;base64,{}", BASE64_STANDARD.encode(bytes)).into())
}

fn observe(state: &State, tool: &Entry) -> Result<Value, String> {
    if !state.active() {
        return Err("窗口不在前台。".into());
    }
    let window = state.data().window.clone().ok_or("窗口已切换。")?;
    let args = serde_json::Map::from_iter([("window_id".into(), json!(window.window_id))]);
    tool.call(args, &state.stop).map_err(Into::into)
}

pub(super) fn sample(state: &State) {
    let controls = draft::find(&state.tools, "uia", "list_controls").filter(|_| state.controls);
    let frames = draft::find(&state.tools, "desktop", "capture_window").filter(|_| state.frames);
    let mut next = Instant::now();
    let mut previous = None;
    while !state.stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(55));
        if !state.active() {
            if previous.take().is_some() {
                state.data().snapshot = Snapshot::default();
            }
            continue;
        }
        let stamp = {
            let d = state.data();
            // Moving the mouse must not cause a new UIA scan and screenshot
            // for every waypoint, or invalidate an in-flight sample.
            (d.generation, d.surface_revision)
        };
        let changed = previous != Some(stamp);
        if !changed && (controls.is_none() || Instant::now() < next) {
            continue;
        }
        previous = Some(stamp);
        let sampled = Instant::now();
        next = sampled + Duration::from_millis(600);
        if let Some(tool) = controls {
            let tree = observe(state, tool);
            if !state.active() {
                continue;
            }
            let mut d = state.data();
            if (d.generation, d.surface_revision) != stamp {
                continue;
            }
            if tree.is_err() {
                d.warn("有控件树未能读取，请检查未勾选的点击。");
            }
            d.snapshot.tree = tree.ok().map(Arc::new);
            d.snapshot.sampled = Some(sampled);
        }
        if let Some(tool) = frames
            && changed
        {
            let frame = observe(state, tool).ok().and_then(|v| thumbnail(&v));
            if !state.active() {
                continue;
            }
            let mut d = state.data();
            if (d.generation, d.surface_revision) != stamp {
                continue;
            }
            if frame.is_none() {
                d.warn("部分关键帧不可用。");
            }
            d.snapshot.frame = frame;
        }
    }
}

// Read eligibility and the corresponding cursor lifetime under the same
// lock, including when accepting an event after a slow provider call.
fn source_epoch(state: &State, data: &Data) -> Option<u64> {
    if !state.running() || data.paused_at.is_some() {
        return None;
    }
    if state.desktop {
        Some(data.pause_generation)
    } else {
        data.foreground().then_some(data.generation)
    }
}

// A source is polled with just its own opaque cursor. Only window-scoped
// recordings rebaseline on refocus. All sources rebaseline on resume.
pub(super) fn poll(state: &State, source: &Entry) {
    let interval = Duration::from_millis(
        source.spec["macro"]["recording"]["interval"]
            .as_u64()
            .unwrap_or(500)
            .clamp(200, 60_000),
    );
    let mut next = Instant::now();
    let mut cursor = String::new();
    let mut generation = None;
    while !state.stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(40));
        let Some(epoch) = source_epoch(state, &state.data()) else {
            generation = None;
            continue;
        };
        if generation != Some(epoch) {
            cursor.clear();
            generation = Some(epoch);
        } else if Instant::now() < next {
            continue;
        }
        next = Instant::now() + interval;
        let args = serde_json::Map::from_iter([("cursor".into(), json!(cursor))]);
        let result = source.call(args, &state.stop);
        if matches!(result, Err(CallError::Changed)) {
            // The recording entry pins the issuing connection. A new focus
            // or pause epoch cannot restore that binding.
            state
                .data()
                .warn("插件事件源连接或权限已变化，已停止使用该来源。请重新开始录制。");
            break;
        }
        if source_epoch(state, &state.data()) != Some(epoch) {
            generation = None;
            continue;
        }
        let Ok(reply) = result else {
            state.data().warn("插件事件读取失败，已停止使用该来源。");
            break;
        };
        let Some(new) = reply["cursor"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 512)
        else {
            state.data().warn("插件事件游标无效，已停止使用该来源。");
            break;
        };
        if cursor.is_empty() || new == cursor {
            cursor = new.to_owned();
            continue;
        }
        cursor = new.to_owned();
        let Some(events) = reply["events"].as_array().filter(|a| a.len() <= 64) else {
            state.data().warn("插件事件格式无效，已停止使用该来源。");
            break;
        };
        for event in events {
            let proposal = draft::plugin_event(&state.tools, source, event);
            let mut d = state.data();
            if source_epoch(state, &d) != Some(epoch) {
                generation = None;
                break;
            }
            if let Some(proposal) = proposal {
                let at = d.elapsed();
                if !d.push(proposal, at, at, None) {
                    state.stop.store(true, Ordering::Release);
                    return;
                }
            } else {
                d.warn("已忽略插件提供的无效动作。");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, atomic::AtomicUsize};

    fn recorder(desktop: bool, tools: Vec<Entry>) -> State {
        State {
            desktop,
            precise: false,
            precision: Default::default(),
            content: Default::default(),
            stop: Arc::default(),
            paused: false.into(),
            data: Mutex::new(Data::new()),
            fixed: None,
            session: "test",
            tools,
            controls: false,
            frames: false,
        }
    }

    #[test]
    fn grouped_moves_keep_all_points_in_the_original_even_without_a_converter() {
        let tool = Entry {
            spec: json!({"group":"input","rawName":"screen_track","definition":"test"}),
            invoke: Arc::new(|_, _| panic!("预览不能调用工具")),
            remember: None,
        };
        for tools in [vec![tool], vec![]] {
            let state = recorder(true, tools);
            let mut capture = state.capture();
            for x in [7, 8, 9] {
                assert!(capture("track_move", json!({"x":x,"y":16,"time":x*10})));
            }
            let draft = state.data().draft();
            assert_eq!(draft["events"].as_array().unwrap().len(), 1);
            let row = &draft["events"][0];
            let points = &row["event"]["args"]["events"];
            assert_eq!(points[2]["at_ms"], 20);
            assert_eq!(points[2]["x"], 9);
            if !state.tools.is_empty() {
                assert_eq!(points, &row["variants"][0]["step"]["args"]["events"]);
            }
        }
    }

    #[test]
    fn desktop_capture_keeps_a_cross_window_gesture_but_not_a_paused_one() {
        let tools = ["screen_mouse", "screen_track"].map(|name| Entry {
            spec: json!({"group":"input","rawName":name,"definition":"test"}),
            invoke: Arc::new(|_, _| panic!("recording must not execute actions")),
            remember: None,
        });
        for (name, args) in [
            (
                "drag_mouse",
                json!({"from_x":-1,"from_y":10,"to_x":100,"to_y":12,"button":"left","duration_ms":100}),
            ),
            (
                "screen_track",
                json!({"events":[
                {"action":"button_down","at_ms":0,"button":"left","x":-1,"y":10},
                {"action":"move","at_ms":50,"x":40,"y":2},
                {"action":"button_up","at_ms":100,"button":"left","x":100,"y":12}]}),
            ),
        ] {
            let state = recorder(true, tools.to_vec());
            let mut capture = state.capture();
            assert!(capture("pointer_down", Value::Null));
            state.lost_focus();
            state.data().push(
                json!({"variants":[{"source":"window"}],"selected":true}),
                0,
                0,
                None,
            );
            assert!(capture(name, args.clone()));
            assert!(capture("pointer_down", Value::Null));
            state.pause(true);
            state.pause(false);
            assert!(capture(name, args.clone()));
            let draft = state.data().draft();
            let events = draft["events"].as_array().unwrap();
            assert_eq!(events.len(), 2);
            assert_eq!(events[0]["variants"][0]["source"], "screen");
            assert_eq!(events[0]["selected"], false);
            assert_eq!(events[1]["variants"][0]["source"], "window");
            if name == "screen_track" {
                assert_eq!(events[0]["variants"][0]["step"]["args"], args);
            }
        }
    }

    #[test]
    fn window_sources_require_a_foreground_binding() {
        let state = recorder(false, vec![]);
        assert_eq!(source_epoch(&state, &state.data()), None);
        state.lost_focus();
        assert_eq!(state.data().generation, 1);
        assert_eq!(source_epoch(&state, &state.data()), None);
    }

    #[test]
    fn a_changed_event_source_stops_even_across_a_pause() {
        let state = Arc::new(recorder(true, vec![]));
        let source = Entry {
            spec: json!({"macro":{"recording":{"interval":200}}}),
            invoke: Arc::new({
                let state = state.clone();
                let calls = AtomicUsize::new(0);
                move |args, _| match calls.fetch_add(1, Ordering::Relaxed) {
                    0 => {
                        assert_eq!(args["cursor"], "");
                        Ok(json!({"cursor":"first-connection"}))
                    }
                    1 => {
                        assert_eq!(args["cursor"], "first-connection");
                        state.pause(true);
                        state.pause(false);
                        Err(CallError::Changed)
                    }
                    _ => panic!("a stale source must not be retried"),
                }
            }),
            remember: None,
        };
        poll(&state, &source);
        assert!(state.running());
        let data = state.data();
        assert!(data.events.is_empty());
        assert_eq!(data.warnings.len(), 1);
        assert!(data.warnings[0].contains("连接或权限已变化"));
    }

    #[test]
    fn desktop_source_survives_focus_changes_but_rebaselines_after_pause() {
        let action = Entry {
            spec: json!({"group":"external","plugin":"test","server":"test/demo","rawName":"apply",
                "title":"Apply","definition":"a","macro":{"macro":true},"parameters":{"type":"object",
                "properties":{"id":{"type":"string"}},"additionalProperties":false}}),
            invoke: Arc::new(|_, _| panic!("recording must not execute actions")),
            remember: None,
        };
        let state = Arc::new(recorder(true, vec![action]));
        let source = Entry {
            spec: json!({"group":"external","plugin":"test","server":"test/demo","rawName":"observe",
                "macro":{"recording":{"interval":200,"mode":"events"}}}),
            invoke: Arc::new({
                let state = state.clone();
                let calls = AtomicUsize::new(0);
                move |args, _| {
                    let n = calls.fetch_add(1, Ordering::Relaxed);
                    assert_eq!(args.len(), 1);
                    assert_eq!(args["cursor"], ["", "0", "1", "", "3", "4"][n]);
                    match n {
                        // Switch during both baseline and event requests.
                        0 | 1 => state.lost_focus(),
                        // A complete pause can fit inside one slow call.
                        2 => {
                            state.pause(true);
                            assert_eq!(source_epoch(&state, &state.data()), None);
                            state.pause(false);
                        }
                        5 => state.stop(None),
                        _ => {}
                    }
                    Ok(json!({"cursor":n.to_string(),
                        "events":[{"action":"apply","args":{"id":n.to_string()}}]}))
                }
            }),
            remember: None,
        };
        poll(&state, &source);
        let data = state.data();
        assert!(data.warnings.is_empty(), "{:?}", data.warnings);
        assert_eq!(data.events.len(), 2);
        for (event, id) in data.events.iter().zip(["1", "4"]) {
            assert_eq!(event["selected"], false);
            assert_eq!(event["variants"][0]["step"]["args"]["id"], id);
        }
    }
}
