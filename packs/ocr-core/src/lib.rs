//! Windows OCR runs on the local bitmap. No image file is created or returned.
#![cfg(windows)]
use regex::{Regex, RegexBuilder};
use rmt_vision_source::{Frame, Region};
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

const UNAVAILABLE: &str = "无法启动 Windows OCR，请检查系统 OCR 语言组件。";
const LANGUAGE: &str = "此 OCR 语言不可用，请先用 list_ocr_languages 查看已安装的语言标记。";
const INSTALL: &str = "联网后，在 Windows 设置 → 时间和语言中添加所需语言，或打开「语言选项」下载语言功能。若仍缺少 OCR 或本机无法联网，请查看插件说明 README.md 中的「下载和离线安装 OCR」，可用另一台电脑下载微软安装文件。";
const FAILED: &str = "Windows OCR 识别失败，请检查图像和语言组件。";
const MAX_TEXT: usize = 16 * 1024;
const MAX_LINES: usize = 128;
pub const MAX_MATCHES: usize = 100;
pub const MAX_QUERY: usize = 256;

// WinRT must be uninitialized on the thread that initialized it.
pub struct Apartment(std::marker::PhantomData<*mut ()>);
impl Apartment {
    pub fn enter() -> Result<Self, String> {
        // Each MCP invocation runs on a blocking worker thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| UNAVAILABLE)?;
        Ok(Self(std::marker::PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

fn missing_language(tag: Option<&str>) -> String {
    match tag {
        Some(tag) => format!("本机 Windows OCR 无法使用「{tag}」。{INSTALL}"),
        None => format!("本机没有可用的 Windows OCR 语言。{INSTALL}"),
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
        if !OcrEngine::IsLanguageSupported(&language).map_err(|_| UNAVAILABLE)? {
            return Err(missing_language(Some(tag)));
        }
        return OcrEngine::TryCreateFromLanguage(&language).map_err(|_| UNAVAILABLE.into());
    }
    if let Ok(preferred) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(preferred);
    }
    let installed = OcrEngine::AvailableRecognizerLanguages().map_err(|_| UNAVAILABLE)?;
    if installed.Size().map_err(|_| UNAVAILABLE)? == 0 {
        return Err(missing_language(None));
    }
    OcrEngine::TryCreateFromLanguage(&installed.GetAt(0).map_err(|_| UNAVAILABLE)?)
        .map_err(|_| UNAVAILABLE.into())
}

fn tag_of(engine: &OcrEngine) -> WinResult<String> {
    Ok(engine
        .RecognizerLanguage()?
        .LanguageTag()?
        .to_string_lossy())
}

pub fn languages() -> Result<Value, String> {
    let _apartment = Apartment::enter()?;
    installed_languages().map_err(|_| UNAVAILABLE.into())
}

fn installed_languages() -> WinResult<Value> {
    let installed = OcrEngine::AvailableRecognizerLanguages()?;
    let mut languages = vec![];
    for i in 0..installed.Size()? {
        let lang = installed.GetAt(i)?;
        languages.push(json!({"tag":lang.LanguageTag()?.to_string_lossy(),"name":lang.DisplayName()?.to_string_lossy()}));
    }
    let default_language = engine(None).ok().and_then(|e| tag_of(&e).ok());
    Ok(language_report(languages, default_language))
}

fn language_report(languages: Vec<Value>, default_language: Option<String>) -> Value {
    let mut report = json!({"languages":languages,"default_language":default_language});
    if languages.is_empty() {
        report["text"] = missing_language(None).into();
    }
    report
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
    deadline: Instant,
) -> Result<OcrResult, String> {
    let image = bitmap(frame).map_err(|_| FAILED)?;
    let action = engine.RecognizeAsync(&image).map_err(|_| FAILED)?;
    while action.Status().map_err(|_| FAILED)? == AsyncStatus::Started {
        if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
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

pub struct Reader {
    engine: OcrEngine,
    language: String,
    _apartment: Apartment,
}

impl Reader {
    pub fn new(tag: Option<&str>) -> Result<Self, String> {
        let apartment = Apartment::enter()?;
        let engine = engine(tag)?;
        let language = tag_of(&engine).map_err(|_| LANGUAGE)?;
        Ok(Self {
            engine,
            language,
            _apartment: apartment,
        })
    }

    /// Each OCR row is shared by all searches. Bitmap conversion consumes
    /// the RGBA frame, so callers must finish any pixel comparisons first.
    pub fn run(
        &self,
        mut frame: Frame,
        desktop: bool,
        mut queries: Vec<Query>,
        cancelled: &AtomicBool,
        deadline: Instant,
    ) -> Result<Vec<Value>, String> {
        let check = || {
            if cancelled.load(Ordering::Acquire) {
                Err("已取消")
            } else if Instant::now() >= deadline {
                Err("Windows OCR 识别超时。")
            } else {
                Ok(())
            }
        };
        let max = OcrEngine::MaxImageDimension().map_err(|_| UNAVAILABLE)?;
        let mut read = |frame: &mut Frame| -> Result<bool, String> {
            check()?;
            let result = recognize(&self.engine, frame, cancelled, deadline)?;
            let lines = result.Lines().map_err(|_| FAILED)?;
            for i in 0..lines.Size().map_err(|_| FAILED)? {
                check()?;
                let line = lines.GetAt(i).map_err(|_| FAILED)?;
                let row = Row::read(&line, frame).map_err(|_| FAILED)?;
                for query in &mut queries {
                    if !query.output.truncated {
                        check()?;
                        query.append(&row);
                    }
                }
                if queries.iter().all(|q| q.output.truncated) {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        if frame.width.max(frame.height) <= max {
            read(&mut frame)?;
        } else if desktop && max > 0 {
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

        check()?;
        Ok(queries
            .into_iter()
            .map(|q| q.finish(&self.language))
            .collect())
    }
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

pub struct Query {
    pattern: Option<Regex>,
    limit: usize,
    output: Output,
}

impl Query {
    pub fn read() -> Self {
        Self {
            pattern: None,
            limit: MAX_LINES,
            output: Output::default(),
        }
    }

    pub fn find(
        text: &str,
        regex: bool,
        case_sensitive: bool,
        limit: usize,
    ) -> Result<Self, String> {
        if text.trim().is_empty() || text.chars().count() > MAX_QUERY {
            return Err("查找文字长度须为 1 至 256 个字符。".into());
        }
        if !(1..=MAX_MATCHES).contains(&limit) {
            return Err("文字匹配数量应为 1 至 100。".into());
        }
        let pattern = if regex {
            text.to_owned()
        } else {
            regex::escape(text)
        };
        let pattern = RegexBuilder::new(&pattern)
            .case_insensitive(!case_sensitive)
            .size_limit(1024 * 1024)
            .dfa_size_limit(1024 * 1024)
            .build()
            .map_err(|_| "正则表达式无效或过于复杂。")?;
        Ok(Self {
            pattern: Some(pattern),
            limit,
            ..Self::read()
        })
    }

    fn append(&mut self, row: &Row) {
        self.output.append(row, self.pattern.as_ref(), self.limit);
    }

    fn finish(self, language: &str) -> Value {
        self.output.finish(language, self.pattern.is_some())
    }
}

#[derive(Default)]
struct Output {
    items: Vec<Value>,
    bytes: usize,
    truncated: bool,
}

impl Output {
    fn append(&mut self, row: &Row, query: Option<&Regex>, limit: usize) {
        if let Some(re) = query {
            for hit in re.find_iter(&row.text).filter(|hit| !hit.is_empty()) {
                if let Some(bounds) = row.bounds(hit.start(), hit.end()) {
                    self.add(bounds, hit.as_str(), true, limit);
                    if self.truncated {
                        break;
                    }
                }
            }
        } else if let Some(bounds) = row.bounds(0, row.text.len()) {
            self.add(bounds, &row.text, false, limit);
        }
    }

    fn add(&mut self, bounds: Bounds, text: &str, search: bool, limit: usize) {
        self.bytes += text.len() + usize::from(!search && !self.items.is_empty());
        if self.bytes > MAX_TEXT || self.items.len() >= limit {
            self.truncated = true;
            return;
        }
        self.items.push(bounds.item(text, search));
    }

    fn finish(self, language: &str, search: bool) -> Value {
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

    #[test]
    fn missing_languages_explain_download_and_offline_setup() {
        let empty = language_report(vec![], None);
        assert_eq!(empty["languages"], json!([]));
        assert!(empty["default_language"].is_null());
        let requested = missing_language(Some("zh-CN"));
        assert!(requested.contains("zh-CN"));
        for message in [empty["text"].as_str().unwrap(), &requested] {
            assert!(message.contains("语言选项"));
            assert!(message.contains("离线安装 OCR"));
        }
        let installed = language_report(vec![json!({"tag":"en-US"})], Some("en-US".into()));
        assert!(installed.get("text").is_none());
        assert_eq!(installed["default_language"], "en-US");
    }

    fn search(row: &Row, text: &str, regex: bool, case: bool) -> Value {
        let mut query = Query::find(text, regex, case, MAX_MATCHES).unwrap();
        query.append(row);
        query.finish("zh-CN")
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
        let result = search(&row, "bc", false, false);
        assert_eq!(result["matches"][0]["x"], -90);
        assert_eq!(result["matches"][0]["center_x"], -80);
        let mut output = Query::read();
        output.append(&row);
        assert_eq!(output.finish("en-US")["lines"][0]["x"], -100);
    }

    #[test]
    fn match_rectangles_are_relative_to_the_matched_words() {
        let mut row = Row::default();
        row.push("若", false, bounds(100));
        row.push("梦", true, bounds(140));
        row.push("兔", true, bounds(180));
        row.push("ABCD", true, bounds(500));
        assert_eq!(row.text, "若梦兔 ABCD");
        let zh = search(&row, "梦兔", false, false);
        assert_eq!(zh["matches"][0]["center_x"], 180);
        let latin = search(&row, "bc", false, false);
        assert_eq!(
            latin["matches"][0],
            json!({"text":"BC","x":510,"y":10,"width":20,"height":20,"center_x":520,"center_y":20})
        );
        let miss = search(&row, "bc", false, true);
        assert_eq!(miss["found"], false);
    }

    #[test]
    fn text_queries_have_independent_limits_and_case_options() {
        let mut row = Row::default();
        row.push("OK", false, bounds(-100));
        row.push("OK", true, bounds(0));
        row.push("ok", true, bounds(50));
        let mut lower = Query::find("ok", false, true, 1).unwrap();
        let mut any = Query::find("o.", true, false, 2).unwrap();
        lower.append(&row);
        any.append(&row);
        let lower = lower.finish("en-US");
        let any = any.finish("en-US");
        assert_eq!(lower["matches"][0]["center_x"], 70);
        assert_eq!(lower["truncated"], false);
        assert_eq!(any["matches"][0]["center_x"], -80);
        assert_eq!(any["matches"].as_array().unwrap().len(), 2);
        assert_eq!(any["truncated"], true);
    }

    #[test]
    fn match_count_is_bounded() {
        let mut row = Row::default();
        for x in 0..101 {
            row.push("42", true, bounds(x * 40));
        }
        let result = search(&row, "[0-9]+", true, false);
        assert_eq!(result["matches"].as_array().unwrap().len(), MAX_MATCHES);
        assert_eq!(result["truncated"], true);
    }
}
