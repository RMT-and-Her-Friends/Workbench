//! The start dialog authorizes exactly these read-only sources for this
//! session. The registry rechecks permissions on every call. No samples are
//! passed to the model or to event providers.
use super::{Entry, Snapshot, State, draft};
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
    (tool.invoke)(args, &state.stop).map_err(Into::into)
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

// A source is polled with just its own opaque cursor. Establish a baseline
// again on focus changes or resume, so no background backlog can be imported.
pub(super) fn poll(state: &State, source: &Entry) {
    let active = || {
        if state.desktop {
            !state.stop.load(Ordering::Acquire) && !state.paused.load(Ordering::Acquire)
        } else {
            state.active()
        }
    };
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
        if !active() {
            generation = None;
            continue;
        }
        let epoch = state.data().generation;
        if generation != Some(epoch) {
            cursor.clear();
            generation = Some(epoch);
        } else if Instant::now() < next {
            continue;
        }
        next = Instant::now() + interval;
        let args = serde_json::Map::from_iter([("cursor".into(), json!(cursor))]);
        let result = (source.invoke)(args, &state.stop);
        if !active() || epoch != state.data().generation {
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
            if !active() {
                generation = None;
                break;
            }
            let mut d = state.data();
            if d.generation != epoch {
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
