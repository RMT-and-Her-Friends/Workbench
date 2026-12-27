//! Windows OCR runs on the local bitmap. No image file is created or returned.
use regex::{Regex, RegexBuilder};
use rmt_vision_source::{Frame, Region};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::{OcrEngine, OcrLine, OcrResult},
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, Result as WinResult},
};
use windows_future::AsyncStatus;

const BAD: &str = "请检查 OCR 参数，window_id、path 和 desktop=true 必须且只能指定一项。";
const UNAVAILABLE: &str = "无法启动 Windows OCR，请检查系统 OCR 语言组件。";
const LANGUAGE: &str = "此 OCR 语言不可用，请先用 list_ocr_languages 查看已安装的语言标记。";
const FAILED: &str = "Windows OCR 识别失败，请检查图像和语言组件。";
const MAX_TEXT: usize = 16 * 1024;
const MAX_LINES: usize = 128;
const MAX_MATCHES: usize = 100;
const MAX_QUERY: usize = 256;

pub(super) fn catalog() -> Vec<Value> {
    let source = json!({
        "window_id":{"type":"string","minLength":1,"description":"list_windows 返回的编号，与 path 二选一"},
        "path":{"type":"string","minLength":1,"description":"PNG 或 JPEG 本机绝对路径，与 window_id 二选一"},
        "desktop":rmt_vision_source::desktop_schema(),
        "region":rmt_vision_source::region_schema(),
        "language":{"type":"string","minLength":1,"maxLength":64,"description":"已安装的 OCR 语言标记，省略时使用系统偏好"}
    });
    let mut search = source.clone();
    search["text"] = json!({"type":"string","minLength":1,"maxLength":MAX_QUERY});
    search["case_sensitive"] = json!({"type":"boolean","default":false});
    search["regex"] =
        json!({"type":"boolean","default":false,"description":"开启后按 Rust 正则表达式匹配"});
    let tool = |name: &str,
                title: &str,
                description: &str,
                properties: Value,
                required: &[&str]| {
        json!({"name":name,"title":title,"description":description,
            "parameters":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
    };
    vec![
        rmt_vision_source::list_spec(),
        tool(
            "list_ocr_languages",
            "列出 OCR 语言",
            "查看本机已安装的 Windows OCR 语言和默认语言。",
            json!({}),
            &[],
        ),
        tool(
            "read_text",
            "识别文字",
            "本机识别窗口或图片中的文字。返回原图或客户区坐标的行框与文字，最多 128 行、16 KiB 正文，不发送图片。",
            source,
            &[],
        ),
        tool(
            "find_text",
            "查找文字",
            "逐行查找 OCR 文字，默认按字面忽略大小写。返回匹配文字、原图或客户区的估计边框和中心点，最多 100 处。未找到返回 found=false。",
            search,
            &["text"],
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    window_id: Option<String>,
    path: Option<String>,
    #[serde(default)]
    desktop: bool,
    region: Option<Region>,
    language: Option<String>,
    text: Option<String>,
    case_sensitive: Option<bool>,
    regex: Option<bool>,
}

impl Args {
    fn query(&self, name: &str) -> Result<Option<Regex>, String> {
        match (
            self.window_id.as_deref(),
            self.path.as_deref(),
            self.desktop,
        ) {
            (None, None, true) => {}
            (Some(s), None, false) | (None, Some(s), false) if !s.trim().is_empty() => {}
            _ => return Err(BAD.into()),
        }
        match name {
            "read_text"
                if self.text.is_none() && self.case_sensitive.is_none() && self.regex.is_none() =>
            {
                Ok(None)
            }
            "find_text" => {
                let text = self
                    .text
                    .as_deref()
                    .filter(|t| !t.trim().is_empty() && t.chars().count() <= MAX_QUERY)
                    .ok_or("查找文字长度须为 1 至 256 个字符。")?;
                let pattern = if self.regex.unwrap_or(false) {
                    text.to_owned()
                } else {
                    regex::escape(text)
                };
                let re = RegexBuilder::new(&pattern)
                    .case_insensitive(!self.case_sensitive.unwrap_or(false))
                    .size_limit(1024 * 1024)
                    .dfa_size_limit(1024 * 1024)
                    .build()
                    .map_err(|_| "正则表达式无效或过于复杂。")?;
                Ok(Some(re))
            }
            _ => Err(BAD.into()),
        }
    }
}

pub(super) struct Apartment;
impl Apartment {
    pub(super) fn enter() -> Result<Self, String> {
        // Each MCP invocation runs on a blocking worker thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| UNAVAILABLE)?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

fn engine(tag: Option<&str>) -> Result<OcrEngine, String> {
    if let Some(tag) = tag {
        if tag.is_empty()
            || tag.len() > 64
            || !tag.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err(LANGUAGE.into());
        }
        let language = Language::CreateLanguage(&HSTRING::from(tag)).map_err(|_| LANGUAGE)?;
        return OcrEngine::TryCreateFromLanguage(&language).map_err(|_| LANGUAGE.into());
    }
    OcrEngine::TryCreateFromUserProfileLanguages()
        .or_else(|_| {
            OcrEngine::TryCreateFromLanguage(&OcrEngine::AvailableRecognizerLanguages()?.GetAt(0)?)
        })
        .map_err(|_| UNAVAILABLE.into())
}

fn tag_of(engine: &OcrEngine) -> WinResult<String> {
    Ok(engine
        .RecognizerLanguage()?
        .LanguageTag()?
        .to_string_lossy())
}

fn languages() -> WinResult<Value> {
    let installed = OcrEngine::AvailableRecognizerLanguages()?;
    let mut languages = vec![];
    for i in 0..installed.Size()? {
        let lang = installed.GetAt(i)?;
        languages.push(json!({"tag":lang.LanguageTag()?.to_string_lossy(),"name":lang.DisplayName()?.to_string_lossy()}));
    }
    let default_language = engine(None).ok().and_then(|e| tag_of(&e).ok());
    Ok(json!({"languages":languages,"default_language":default_language}))
}

fn bitmap(frame: &mut Frame) -> WinResult<SoftwareBitmap> {
    // Windows OCR expects BGRA8. Resolve transparent pixels over white.
    for pixel in frame.rgba.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u16;
        pixel.swap(0, 2);
        if alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = (((*channel as u16 * alpha) + 255 * (255 - alpha) + 127) / 255) as u8;
            }
            pixel[3] = 255;
        }
    }
    let writer = DataWriter::new()?;
    writer.WriteBytes(&frame.rgba)?;
    SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        frame.width as i32,
        frame.height as i32,
        BitmapAlphaMode::Ignore,
    )
}

fn recognize(
    engine: &OcrEngine,
    frame: &mut Frame,
    cancelled: &AtomicBool,
    started: Instant,
) -> Result<OcrResult, String> {
    let image = bitmap(frame).map_err(|_| FAILED)?;
    let action = engine.RecognizeAsync(&image).map_err(|_| FAILED)?;
    while action.Status().map_err(|_| FAILED)? == AsyncStatus::Started {
        if cancelled.load(Ordering::Acquire) || started.elapsed() >= Duration::from_secs(25) {
            let _ = action.Cancel();
            return Err(if cancelled.load(Ordering::Acquire) {
                "已取消"
            } else {
                "Windows OCR 识别超时。"
            }
            .into());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    action.GetResults().map_err(|_| FAILED.into())
}

pub(super) fn execute(
    name: &str,
    arguments: &str,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if name == "list_windows" {
        return rmt_vision_source::list_windows(arguments, cancelled);
    }
    if arguments.len() > 16 * 1024 || !arguments.trim_start().starts_with('{') {
        return Err(BAD.into());
    }
    if name == "list_ocr_languages" {
        if serde_json::from_str::<Value>(arguments).ok() != Some(json!({})) {
            return Err("列出 OCR 语言不需要参数。".into());
        }
        let _com = Apartment::enter()?;
        return languages().map_err(|_| UNAVAILABLE.into());
    }
    let args: Args = serde_json::from_str(arguments).map_err(|_| BAD)?;
    let query = args.query(name)?;
    let _com = Apartment::enter()?;
    let engine = engine(args.language.as_deref())?;
    let language = tag_of(&engine).map_err(|_| LANGUAGE)?;
    let mut frame = rmt_vision_source::load(
        args.window_id.as_deref(),
        args.path.as_deref(),
        args.desktop,
        args.region,
        cancelled,
    )?;
    let max = OcrEngine::MaxImageDimension().map_err(|_| UNAVAILABLE)?;
    let started = Instant::now();
    let mut output = Output::default();
    let mut read = |frame: &mut Frame| -> Result<bool, String> {
        let result = recognize(&engine, frame, cancelled, started)?;
        let lines = result.Lines().map_err(|_| FAILED)?;
        for i in 0..lines.Size().map_err(|_| FAILED)? {
            if cancelled.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            let line = lines.GetAt(i).map_err(|_| FAILED)?;
            let row = Row::read(&line, frame).map_err(|_| FAILED)?;
            output.append(&row, query.as_ref());
            if output.truncated {
                break;
            }
        }
        Ok(output.truncated)
    };
    if frame.width.max(frame.height) <= max {
        read(&mut frame)?;
    } else if args.desktop && max > 0 {
        // Multi-monitor desktops may exceed the OCR engine's single-bitmap
        // limit. Keep native pixels and one time/output budget for all tiles.
        let w = frame.width.div_ceil(frame.width.div_ceil(max));
        let h = frame.height.div_ceil(frame.height.div_ceil(max));
        'tiles: for y in (0..frame.height).step_by(h as usize) {
            for x in (0..frame.width).step_by(w as usize) {
                let region = Region {
                    x,
                    y,
                    width: w.min(frame.width - x),
                    height: h.min(frame.height - y),
                };
                if read(&mut frame.tile(region, cancelled)?)? {
                    break 'tiles;
                }
            }
        }
    } else {
        return Err(format!("Windows OCR 单边最多 {max} 像素，请缩小识别区域。"));
    }
    Ok(output.finish(language, query.is_some()))
}

#[derive(Clone, Copy)]
struct Bounds {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
impl Bounds {
    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn item(&self, text: &str, center: bool) -> Value {
        let width = self.right - self.left;
        let height = self.bottom - self.top;
        let mut item =
            json!({"text":text,"x":self.left,"y":self.top,"width":width,"height":height});
        if center {
            item["center_x"] = json!(self.left + width / 2);
            item["center_y"] = json!(self.top + height / 2);
        }
        item
    }
}

struct Word {
    start: usize,
    end: usize,
    bounds: Bounds,
}

#[derive(Default)]
struct Row {
    text: String,
    words: Vec<Word>,
}

fn ideograph(c: char) -> bool {
    matches!(c,'\u{3400}'..='\u{9fff}'|'\u{f900}'..='\u{faff}'|'\u{20000}'..='\u{323af}')
}

impl Row {
    fn read(line: &OcrLine, frame: &Frame) -> WinResult<Self> {
        let mut row = Self::default();
        let original = line.Text()?.to_string_lossy();
        let words = line.Words()?;
        let mut remaining = original.as_str();
        for i in 0..words.Size()? {
            let word = words.GetAt(i)?;
            let text = word.Text()?.to_string_lossy();
            if text.trim().is_empty() {
                continue;
            }
            let rect = word.BoundingRect()?;
            let bounds = Bounds {
                left: frame.x + (rect.X.floor() as u32).min(frame.width - 1) as i32,
                top: frame.y + (rect.Y.floor() as u32).min(frame.height - 1) as i32,
                right: frame.x + ((rect.X + rect.Width).ceil() as u32).min(frame.width) as i32,
                bottom: frame.y + ((rect.Y + rect.Height).ceil() as u32).min(frame.height) as i32,
            };
            if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
                continue;
            }
            let spaced = match remaining.split_once(&text) {
                Some((before, tail)) => {
                    remaining = tail;
                    !before.is_empty()
                }
                None => true,
            };
            row.push(&text, spaced, bounds);
        }
        Ok(row)
    }

    fn push(&mut self, text: &str, spaced: bool, bounds: Bounds) {
        // Windows may insert a separator between each pair of Chinese characters.
        let adjacent_han = self.text.chars().next_back().is_some_and(ideograph)
            && text.chars().next().is_some_and(ideograph);
        if !self.text.is_empty() && spaced && !adjacent_han {
            self.text.push(' ');
        }
        let start = self.text.len();
        self.text.push_str(text);
        self.words.push(Word {
            start,
            end: self.text.len(),
            bounds,
        });
    }

    fn bounds(&self, start: usize, end: usize) -> Option<Bounds> {
        // Only estimate the positions inside partially matched words. Never
        // distribute an entire line uniformly across whitespace or columns.
        let first = self.words.partition_point(|word| word.end <= start);
        self.words[first..]
            .iter()
            .take_while(|word| word.start < end)
            .map(|word| {
                let mut b = word.bounds;
                if start > word.start || end < word.end {
                    let len = self.text[word.start..word.end].chars().count() as u32;
                    let left = self.text[word.start..start.max(word.start)].chars().count() as u32;
                    let right = self.text[word.start..end.min(word.end)].chars().count() as u32;
                    let width = (b.right - b.left) as u32;
                    b.right = b.left + (width * right).div_ceil(len) as i32;
                    b.left += (width * left / len) as i32;
                }
                b
            })
            .reduce(Bounds::union)
    }
}

#[derive(Default)]
struct Output {
    items: Vec<Value>,
    bytes: usize,
    truncated: bool,
}

impl Output {
    fn append(&mut self, row: &Row, query: Option<&Regex>) {
        if let Some(re) = query {
            for hit in re.find_iter(&row.text).filter(|hit| !hit.is_empty()) {
                if let Some(bounds) = row.bounds(hit.start(), hit.end()) {
                    self.add(bounds, hit.as_str(), true);
                    if self.truncated {
                        break;
                    }
                }
            }
        } else if let Some(bounds) = row.bounds(0, row.text.len()) {
            self.add(bounds, &row.text, false);
        }
    }

    fn add(&mut self, bounds: Bounds, text: &str, search: bool) {
        self.bytes += text.len() + usize::from(!search && !self.items.is_empty());
        if self.bytes > MAX_TEXT || self.items.len() >= if search { MAX_MATCHES } else { MAX_LINES }
        {
            self.truncated = true;
            return;
        }
        self.items.push(bounds.item(text, search));
    }

    fn finish(self, language: String, search: bool) -> Value {
        if search {
            json!({"language":language,"found":!self.items.is_empty() || self.truncated,
                "matches":self.items,"truncated":self.truncated})
        } else {
            let text = self
                .items
                .iter()
                .filter_map(|line| line["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            json!({"language":language,"text":text,"lines":self.items,"truncated":self.truncated})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(row: &Row, args: Value) -> Result<Value, String> {
        let args: Args = serde_json::from_value(args).unwrap();
        let re = args.query("find_text")?;
        let mut output = Output::default();
        output.append(row, re.as_ref());
        Ok(output.finish("zh-CN".into(), true))
    }
    fn bounds(x: i32) -> Bounds {
        Bounds {
            left: x,
            right: x + 40,
            top: 10,
            bottom: 30,
        }
    }

    #[test]
    fn desktop_read_and_find_preserve_negative_coordinates() {
        let mut row = Row::default();
        row.push("ABCD", false, bounds(-100));
        let result = search(&row, json!({"desktop":true,"text":"bc"})).unwrap();
        assert_eq!(result["matches"][0]["x"], -90);
        assert_eq!(result["matches"][0]["center_x"], -80);
        let mut output = Output::default();
        output.append(&row, None);
        assert_eq!(output.finish("en-US".into(), false)["lines"][0]["x"], -100);
        assert!(search(&row, json!({"desktop":true,"path":"p","text":"bc"})).is_err());
        assert!(search(&row, json!({"desktop":true,"window_id":"w","text":"bc"})).is_err());
    }

    #[test]
    fn match_rectangles_are_relative_to_the_matched_words() {
        let mut row = Row::default();
        row.push("若", false, bounds(100));
        row.push("梦", true, bounds(140));
        row.push("兔", true, bounds(180));
        row.push("ABCD", true, bounds(500));
        assert_eq!(row.text, "若梦兔 ABCD");
        let zh = search(&row, json!({"window_id":"id","text":"梦兔"})).unwrap();
        assert_eq!(zh["matches"][0]["center_x"], 180);
        let latin = search(&row, json!({"path":"p","text":"bc"})).unwrap();
        assert_eq!(
            latin["matches"][0],
            json!({"text":"BC","x":510,"y":10,"width":20,"height":20,"center_x":520,"center_y":20})
        );
        let miss = search(&row, json!({"path":"p","text":"bc","case_sensitive":true})).unwrap();
        assert_eq!(miss["found"], false);
    }

    #[test]
    fn rejects_ambiguous_sources_and_invalid_patterns() {
        let row = Row::default();
        assert!(search(&row, json!({"path":"p","window_id":"w","text":"兔"})).is_err());
        assert!(search(&row, json!({"path":"p","text":"[","regex":true})).is_err());
        assert!(search(&row, json!({"path":"p","text":"["})).is_ok());
        assert!(search(&row, json!({"text":"a"})).is_err());
    }

    #[test]
    fn match_count_is_bounded() {
        let mut row = Row::default();
        for x in 0..101 {
            row.push("42", true, bounds(x * 40));
        }
        let result = search(&row, json!({"path":"p","text":"[0-9]+","regex":true})).unwrap();
        assert_eq!(result["matches"].as_array().unwrap().len(), MAX_MATCHES);
        assert_eq!(result["truncated"], true);
    }
}
