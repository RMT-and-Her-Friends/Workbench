use crate::{Data, storage::Library, variables::Vars};
use base64::prelude::*;
use rmt_vision_source::{Frame, Region};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Write},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const DEFAULT_SIMILARITY: u64 = 95;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub(crate) fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut id = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        write!(id, "{b:02x}").unwrap()
    }
    id
}
pub(crate) fn decode(data: &[u8]) -> Result<Frame, String> {
    let mut reader = png::Decoder::new(Cursor::new(data))
        .read_info()
        .map_err(err)?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    if u64::from(width) * u64::from(height) > 16_000_000
        || !matches!(info.color_type, png::ColorType::Rgba | png::ColorType::Rgb)
        || info.bit_depth != png::BitDepth::Eight
    {
        return Err("需要不超过 1600 万像素的 RGBA 图片".into());
    }
    let mut rgba = vec![0; (width * height * 4) as usize];
    let out = reader.next_frame(&mut rgba).map_err(err)?;
    if out.color_type == png::ColorType::Rgb {
        for i in (0..(width * height) as usize).rev() {
            rgba.copy_within(i * 3..i * 3 + 3, i * 4);
            rgba[i * 4 + 3] = 255;
        }
    }
    Ok(Frame {
        width,
        height,
        x: 0,
        y: 0,
        rgba,
    })
}
impl Library {
    pub fn image_bytes(&self, id: &str) -> Result<Vec<u8>, String> {
        if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("图片标识无效".into());
        }
        let path = self.2.join(format!("{id}.png"));
        let info = fs::metadata(&path).map_err(|_| format!("找不到图片 {id}"))?;
        if info.len() > 70_000_000 {
            return Err("图片过大".into());
        }
        let bytes = fs::read(path).map_err(err)?;
        if digest(&bytes) != id {
            return Err("图片已损坏".into());
        }
        Ok(bytes)
    }
    fn frame(&self, id: &str) -> Result<Frame, String> {
        decode(&self.image_bytes(id)?)
    }
    pub(crate) fn store(&self, frame: &Frame) -> Result<String, String> {
        self.install(&Self::encode(frame)?)
    }
    pub(crate) fn encode(frame: &Frame) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, frame.width, frame.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().map_err(err)?;
            writer.write_image_data(&frame.rgba).map_err(err)?;
            writer.finish().map_err(err)?;
        }
        Ok(bytes)
    }
    pub fn install(&self, bytes: &[u8]) -> Result<String, String> {
        self.install_with(bytes, |file, data| file.write_all(data))
    }
    pub(crate) fn install_with(
        &self,
        bytes: &[u8],
        write: impl FnOnce(&mut fs::File, &[u8]) -> std::io::Result<()>,
    ) -> Result<String, String> {
        if bytes.len() > 70_000_000 {
            return Err("图片过大".into());
        }
        decode(bytes)?;
        fs::create_dir_all(&self.2).map_err(err)?;
        let id = digest(bytes);
        let dest = self.2.join(format!("{id}.png"));
        // 同名但校验失败的损坏图片可以用原始数据修复。
        if self.image_bytes(&id).is_err() {
            let tmp = self.2.join(format!("{}.tmp", uuid::Uuid::new_v4()));
            let mut f = fs::File::create_new(&tmp).map_err(err)?;
            write(&mut f, bytes).map_err(err)?;
            f.sync_all().map_err(err)?;
            drop(f);
            if digest(&fs::read(&tmp).map_err(err)?) != id {
                return Err("资源写入校验失败".into());
            }
            if let Err(e) = fs::rename(&tmp, &dest)
                && self.image_bytes(&id).is_err()
            {
                return Err(err(e));
            }
            if tmp.exists() {
                fs::remove_file(tmp).map_err(err)?;
            }
        }
        self.image_bytes(&id)?;
        Ok(id)
    }
}

#[tauri::command]
pub fn import_image(state: tauri::State<Data>, data: String) -> Result<String, String> {
    if data.len() > 90_000_000 {
        return Err("图片过大".into());
    }
    state
        .library()?
        .install(&BASE64_STANDARD.decode(data).map_err(err)?)
}
#[tauri::command]
pub fn preview_image(state: tauri::State<Data>, id: String) -> Result<String, String> {
    Ok(format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(state.library()?.image_bytes(&id)?)
    ))
}
#[tauri::command]
pub async fn capture_image(
    app: tauri::AppHandle,
    target: Value,
    preview: Option<bool>,
) -> Result<String, String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || {
        let id = crate::runtime::bind(
            &target,
            crate::runtime::windows_list()?
                .as_array()
                .ok_or("未找到窗口")?,
        )?;
        let frame = rmt_vision_source::load(Some(&id), None, false, None, &AtomicBool::new(false))?;
        if preview == Some(true) {
            Ok(format!(
                "data:image/png;base64,{}",
                BASE64_STANDARD.encode(Library::encode(&frame)?)
            ))
        } else {
            app.state::<Data>().library()?.store(&frame)
        }
    })
    .await
    .map_err(err)?
}

pub fn resolve(s: &Value, vars: &Vars) -> Result<Value, String> {
    let name = s["variable"].as_str().ok_or("请选择输出变量")?;
    let t = vars.definition(name)?.kind.as_str();
    let v = s["value"].as_str().unwrap_or_default();
    let value = match (s["kind"].as_str(), t) {
        (Some("extension"), output) => {
            crate::instructions::validate(
                s["instruction"].as_str().ok_or("请选择插件指令")?,
                output,
            )?;
            Value::Null
        }
        (Some("capture"), "image") | (Some("ocr"), "text") => Value::Null,
        (Some("findImage"), "point" | "boolean") => vars.resolve("image", v)?,
        (Some("findColor"), "point" | "boolean") => vars.resolve("color", v)?,
        _ => return Err("输出变量类型不匹配".into()),
    };
    if s["kind"] == "findImage" && v.is_empty() {
        return Err("请选择模板图片".into());
    }
    let source = s["source"].as_str().unwrap_or_default();
    let region = s["region"].as_str().unwrap_or_default();
    let area = if region.is_empty() {
        Value::Null
    } else {
        vars.resolve("region", region)?
    };
    let threshold = s["similarity"].as_u64().unwrap_or(DEFAULT_SIMILARITY);
    if !(1..=100).contains(&threshold) {
        return Err("请输入 1 至 100 的相似度".into());
    }
    let tolerance = s["tolerance"].as_u64().unwrap_or(0);
    if tolerance > 255 {
        return Err("色差应在 0 到 255 之间".into());
    }
    Ok(
        json!({"instruction":s["instruction"],"target":s["target"],"source":vars.resolve("image",source)?,"region":area,"value":value,"kind":s["kind"],"type":t,"similarity":threshold,"tolerance":tolerance}),
    )
}
pub fn process(
    db: &Library,
    id: Option<&str>,
    args: &Value,
    stop: &AtomicBool,
) -> Result<Value, String> {
    let region: Option<Region> = serde_json::from_value(args["region"].clone()).map_err(err)?;
    let frame = if let Some(asset) = args["source"].as_str() {
        let frame = db.frame(asset)?;
        if let Some(r) = region {
            frame.tile(r, stop)?
        } else {
            frame
        }
    } else {
        rmt_vision_source::load(Some(id.ok_or("图片来源为空")?), None, false, region, stop)?
    };
    match args["kind"].as_str() {
        Some("capture") => Ok(json!(db.store(&frame)?)),
        Some("extension") => crate::instructions::execute(
            args["instruction"].as_str().ok_or("缺少插件指令")?,
            args["type"].as_str().ok_or("缺少插件输出类型")?,
            Library::encode(&frame)?,
            stop,
        ),
        Some("ocr") => {
            let reader = rmt_ocr_core::Reader::new(None)?;
            let mut results = reader.run(
                frame,
                false,
                vec![rmt_ocr_core::Query::read()],
                stop,
                Instant::now() + Duration::from_secs(15),
            )?;
            Ok(results[0]["text"].take())
        }
        _ => {
            let source = args["value"].as_str().ok_or("缺少模板图片")?;
            let pattern = if args["kind"] == "findColor" {
                let rgb = u32::from_str_radix(&source[1..], 16).map_err(err)?;
                Frame {
                    width: 1,
                    height: 1,
                    x: 0,
                    y: 0,
                    rgba: vec![(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255],
                }
            } else {
                db.frame(source)?
            };
            let hit = rmt_vision::match_frame(
                &frame,
                &pattern,
                args["tolerance"].as_u64().unwrap_or_default() as u8,
                args["similarity"]
                    .as_f64()
                    .unwrap_or(DEFAULT_SIMILARITY as f64)
                    / 100.,
                stop,
            )?;
            if args["type"] == "boolean" {
                return Ok(hit["found"].clone());
            }
            if hit["found"] != true {
                return Err("未匹配到目标".into());
            }
            Ok(json!({"x":hit["center_x"],"y":hit["center_y"]}))
        }
    }
}
#[test]
fn image_match_defaults_to_ninety_five_percent() {
    let db = Library::open(&std::env::temp_dir().join(uuid::Uuid::new_v4().to_string())).unwrap();
    let stop = AtomicBool::new(false);
    let mut frame = Frame {
        width: 5,
        height: 4,
        x: 0,
        y: 0,
        rgba: [0, 0, 0, 255].repeat(20),
    };
    let id = db.store(&frame).unwrap();
    frame.rgba[0] = 255;
    let mut args =
        json!({"kind":"findImage","source":id,"value":db.store(&frame).unwrap(),"type":"boolean"});
    assert_eq!(process(&db, None, &args, &stop).unwrap(), true);
    args["similarity"] = json!(100);
    assert_eq!(process(&db, None, &args, &stop).unwrap(), false);
    args["similarity"] = Value::Null;
    frame.rgba[4] = 255;
    args["value"] = json!(db.store(&frame).unwrap());
    assert_eq!(process(&db, None, &args, &stop).unwrap(), false);
}
#[test]
fn immutable_images_and_matching() {
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let db = Library::open(&root).unwrap();
    let stop = AtomicBool::new(false);
    let mut frame = Frame {
        width: 16,
        height: 16,
        x: 0,
        y: 0,
        rgba: [0, 0, 0, 255].repeat(256),
    };
    frame.rgba[(3 * 16 + 5) * 4] = 255;
    let id = db.store(&frame).unwrap();
    assert_eq!(db.store(&frame).unwrap(), id);
    let mut args = json!({"kind":"findColor","source":id,"value":"#FF0000","type":"point"});
    assert_eq!(
        process(&db, None, &args, &stop).unwrap(),
        json!({"x":5,"y":3})
    );
    args["kind"] = json!("capture");
    args["region"] = json!({"x":4,"y":2,"width":3,"height":3});
    let template = process(&db, None, &args, &stop).unwrap();
    drop(db);
    let db = Library::open(&root).unwrap();
    args = json!({"kind":"findImage","source":id,"value":template,"type":"boolean"});
    assert_eq!(process(&db, None, &args, &stop).unwrap(), true);
    args["region"] = json!({"x":8,"y":8,"width":8,"height":8});
    assert_eq!(process(&db, None, &args, &stop).unwrap(), false);
    assert!(db.image_bytes("../library.sqlite3").is_err());
    let path = db.2.join(format!("{id}.png"));
    fs::write(path, b"invalid").unwrap();
    assert!(db.frame(&id).is_err());
    assert_eq!(db.store(&frame).unwrap(), id);
    assert_eq!(db.frame(&id).unwrap().rgba, frame.rgba);
}
