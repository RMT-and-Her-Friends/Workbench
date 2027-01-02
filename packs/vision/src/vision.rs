//! Pixel-space template and offset-color searches. Pixels stay in this process.
mod combination;
mod scaled;

use rmt_vision_source::{Frame, Region, load};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const INVALID: &str = "图像搜索参数无效，请选择窗口、图片或整个桌面中的一项。";
const MAX_RESULTS: usize = 32;
const MAX_TEMPLATES: usize = 8;
const BUDGET: Duration = Duration::from_secs(25);
const MAX_POINTS: usize = 128;
const MAX_OFFSET: i32 = 4095;
const DEFAULT_TOLERANCE: u8 = 8;

fn image_output_schema() -> Value {
    // A miss still returns an empty matches array. Only hits expose the first
    // match's coordinates directly on the result object.
    let integer = json!({"type":"integer"});
    let hit = json!({
        "x":integer, "y":integer, "center_x":integer, "center_y":integer,
        "width":integer, "height":integer, "score":{"type":"number","minimum":0,"maximum":1}
    });
    let mut fields = hit.clone();
    fields["found"] = json!({"type":"boolean","title":"找到图片"});
    fields["matches"] = json!({
        "type":"array","maxItems":MAX_RESULTS,
        "items":{"type":"object","properties":hit,"additionalProperties":false,
            "required":["x","y","center_x","center_y","width","height","score"]}
    });
    json!({"type":"object","properties":fields,"additionalProperties":false,"required":["found","matches"]})
}

pub fn catalog() -> Vec<Value> {
    let offset = json!({"type":"integer","minimum":-MAX_OFFSET,"maximum":MAX_OFFSET});
    let points = json!({"type":"array","minItems":1,"maxItems":MAX_POINTS,
        "description":"相对于锚点的像素偏移和颜色。匹配锚点自身的颜色时请提供 dx=0、dy=0 的点。",
        "items":{"type":"object","additionalProperties":false,"required":["dx","dy","color"],
            "properties":{"dx":offset,"dy":offset,"color":{"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"}}}});
    let tolerance = json!({"type":"integer","minimum":0,"maximum":255,"default":DEFAULT_TOLERANCE,
        "description":"每个颜色分量允许的最大差值。设为 0 可精确匹配。"});
    let spec = |name: &str, title: &str, description: &str, required: &str, extra: Value| {
        let mut fields = json!({
            "window_id":{"type":"string","description":"list_windows 返回的编号。与 path 二选一。"},
            "path":{"type":"string","description":"待搜索的本机 PNG 或 JPEG 绝对路径。与 window_id 二选一。"},
            "desktop":rmt_vision_source::desktop_schema(),
            "region":rmt_vision_source::region_schema(),
            "max_results":{"type":"integer","minimum":1,"maximum":MAX_RESULTS,"default":1}
        });
        if name != "find_combination" {
            fields["tolerance"] = tolerance.clone();
        }
        fields
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mut tool = json!({"name":name,"risk":"localRead","title":title,"description":description,"parameters":{
            "type":"object","additionalProperties":false,"required":[required],"properties":fields
        }});
        if name == "find_image" {
            tool["outputSchema"] = image_output_schema();
        } else if name == "find_combination" {
            tool["outputSchema"] = combination::output_schema();
        }
        tool
    };
    let image_fields = |batch: bool| {
        let mut fields = json!({
            "similarity":{"type":"number","exclusiveMinimum":0,"maximum":1,"default":1,
                "description":"满足容差的非透明模板像素比例下限，1 表示所有像素都要匹配。"},
            "grayscale":{"type":"boolean","default":false,"description":"只比较灰度，忽略色相。"}
        });
        let template = json!({"type":"string","description":"模板的本机 PNG 或 JPEG 绝对路径。"});
        if batch {
            fields["template_paths"] =
                json!({"type":"array","minItems":1,"maxItems":MAX_TEMPLATES,"items":template});
        } else {
            fields["template_path"] = template;
        }
        fields
    };
    vec![
        rmt_vision_source::list_spec(),
        spec(
            "find_image",
            "查找图片",
            "按原始像素大小从上到下、从左到右查找不重叠的模板，忽略完全透明的模板像素。返回相对于原图或窗口客户区的左上角 x、y、中心 center_x、center_y 和匹配比例 score。未命中时 found=false。",
            "template_path",
            image_fields(false),
        ),
        scaled::spec(spec(
            "find_scaled_image",
            "多尺度找图",
            "在同一帧按倍率顺序缩放模板并查找，使用最近邻采样，忽略完全透明的模板像素。不同倍率高度重合的结果只保留先命中的一项。返回原图、窗口客户区或桌面坐标、实际宽高、命中倍率 scale 和匹配比例 score。",
            "template_path",
            image_fields(false),
        )),
        spec(
            "find_images",
            "批量查找图片",
            "在同一张图片或一次窗口截图上依次查找多个原尺寸模板。max_results 对每个模板分别生效。targets 按输入顺序返回，index 从 0 开始，坐标相对原图或窗口客户区。任一模板命中时 found=true。",
            "template_paths",
            image_fields(true),
        ),
        spec(
            "find_color_pattern",
            "多点找色",
            "按行搜索满足所有相对颜色点的锚点，所有点和锚点都必须在搜索区内。返回原图或窗口客户区中的锚点 x、y。未命中时 found=false。",
            "points",
            json!({"points":points}),
        ),
        spec(
            "find_combination",
            "组合搜索",
            "在同一帧中查找图片、颜色和文字。每个目标至多计一次，命中数 count 达到 minimum 时 found=true。targets 按输入顺序返回，index 从 0 开始。matches 中的 center_x、center_y 为原图、窗口客户区或实际桌面坐标，颜色返回锚点。max_results 对每个目标分别生效。",
            "targets",
            combination::fields(image_fields(false), points, tolerance.clone()),
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageArgs {
    window_id: Option<String>,
    path: Option<String>,
    #[serde(default)]
    desktop: bool,
    region: Option<Region>,
    template_path: Option<String>,
    template_paths: Option<Vec<String>>,
    tolerance: Option<u8>,
    similarity: Option<f64>,
    #[serde(default)]
    grayscale: bool,
    max_results: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatternArgs {
    window_id: Option<String>,
    path: Option<String>,
    #[serde(default)]
    desktop: bool,
    region: Option<Region>,
    points: Vec<Point>,
    tolerance: Option<u8>,
    max_results: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    dx: i32,
    dy: i32,
    color: String,
}

fn limit(count: Option<usize>) -> Result<usize, String> {
    match count.unwrap_or(1) {
        n @ 1..=MAX_RESULTS => Ok(n),
        _ => Err("返回数量应为 1 至 32。".into()),
    }
}

pub fn execute(name: &str, arguments: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    if arguments.len() > 16 * 1024 || !arguments.trim_start().starts_with('{') {
        return Err(INVALID.into());
    }
    let deadline = Instant::now() + BUDGET;
    match name {
        "list_windows" => rmt_vision_source::list_windows(arguments, cancelled),
        "find_combination" => combination::execute(arguments, cancelled, deadline),
        "find_image" | "find_images" | "find_scaled_image" => {
            let (a, scales) = if name == "find_scaled_image" {
                let (a, scales) = scaled::args(arguments)?;
                (a, Some(scales))
            } else {
                (
                    serde_json::from_str::<ImageArgs>(arguments).map_err(|_| INVALID)?,
                    None,
                )
            };
            let paths = match (name, a.template_path, a.template_paths) {
                ("find_image" | "find_scaled_image", Some(path), None) => vec![path],
                ("find_images", None, Some(paths))
                    if (1..=MAX_TEMPLATES).contains(&paths.len()) =>
                {
                    paths
                }
                _ => return Err(INVALID.into()),
            };
            let similarity = a.similarity.unwrap_or(1.0);
            if !(0.0 < similarity && similarity <= 1.0) {
                return Err(INVALID.into());
            }
            let max_results = limit(a.max_results)?;
            let frame = load(
                a.window_id.as_deref(),
                a.path.as_deref(),
                a.desktop,
                a.region,
                cancelled,
            )?;
            let mut scan = Scan::new(&frame, cancelled, deadline);
            let tolerance = a.tolerance.unwrap_or(DEFAULT_TOLERANCE);
            if let Some(scales) = scales {
                let template = scan.load_template(&paths[0], a.grayscale)?;
                return scan.scaled(
                    &template,
                    &scales,
                    a.grayscale,
                    tolerance,
                    similarity,
                    max_results,
                );
            }
            let mut search =
                |path: &str| scan.template(path, a.grayscale, tolerance, similarity, max_results);
            if name == "find_image" {
                search(&paths[0])
            } else {
                search_batch(&paths, search)
            }
        }
        "find_color_pattern" => {
            let a: PatternArgs = serde_json::from_str(arguments).map_err(|_| INVALID)?;
            let max_results = limit(a.max_results)?;
            let frame = load(
                a.window_id.as_deref(),
                a.path.as_deref(),
                a.desktop,
                a.region,
                cancelled,
            )?;
            let pattern = Pattern::points(&a.points, frame.width)?;
            pattern.search(
                &mut Scan::new(&frame, cancelled, deadline),
                a.tolerance.unwrap_or(DEFAULT_TOLERANCE),
                1.0,
                max_results,
            )
        }
        _ => Err(INVALID.into()),
    }
}

fn search_batch(
    paths: &[String],
    mut search: impl FnMut(&str) -> Result<Value, String>,
) -> Result<Value, String> {
    let mut targets = Vec::with_capacity(paths.len());
    let mut found = false;
    for (index, path) in paths.iter().enumerate() {
        let mut target =
            search(path).map_err(|e| format!("第 {} 个模板搜索失败。{e}", index + 1))?;
        target["index"] = json!(index);
        found |= target["found"] == true;
        targets.push(target);
    }
    Ok(json!({"found":found,"targets":targets}))
}

fn gray(p: &[u8]) -> u32 {
    (77 * u32::from(p[0]) + 150 * u32::from(p[1]) + 29 * u32::from(p[2]) + 128) >> 8
}

fn grayscale(frame: &mut Frame) {
    for p in frame.rgba.as_chunks_mut::<4>().0 {
        let value = gray(p) as u8;
        p[..3].fill(value);
    }
}

// A batch captures once. Reuse a summed-area table across approximate
// searches on that frame, but keep the exact-match fast path allocation-free.
/// Search existing frames without reading a path or capturing another window.
pub fn match_frame(
    frame: &Frame,
    template: &Frame,
    tolerance: u8,
    similarity: f64,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    for image in [frame, template] {
        if image.width == 0
            || image.height == 0
            || u64::from(image.width) * u64::from(image.height) > 32_000_000
            || image.rgba.len() != image.width as usize * image.height as usize * 4
        {
            return Err(INVALID.into());
        }
    }
    if !(0.0 < similarity && similarity <= 1.0) {
        return Err(INVALID.into());
    }
    let mut scan = Scan::new(frame, cancelled, Instant::now() + BUDGET);
    Pattern::image(template, frame.width, cancelled)?.search(&mut scan, tolerance, similarity, 1)
}

struct Scan<'a> {
    frame: &'a Frame,
    cancelled: &'a AtomicBool,
    deadline: Instant,
    sums: Vec<u32>,
    gray_pixels: Vec<u8>,
}

impl<'a> Scan<'a> {
    fn new(frame: &'a Frame, cancelled: &'a AtomicBool, deadline: Instant) -> Self {
        Self {
            frame,
            cancelled,
            deadline,
            sums: Vec::new(),
            gray_pixels: Vec::new(),
        }
    }

    fn check(&self) -> Result<(), String> {
        if self.cancelled.load(Ordering::Acquire) {
            Err("已取消".into())
        } else if Instant::now() >= self.deadline {
            Err("图像搜索超时，请缩小搜索区域或提高相似度。".into())
        } else {
            Ok(())
        }
    }

    fn load_template(&mut self, path: &str, use_gray: bool) -> Result<Frame, String> {
        self.check()?;
        let mut template = load(None, Some(path), false, None, self.cancelled)?;
        self.check()?;
        if use_gray {
            // Keep source RGB intact for colour targets and Windows OCR.
            if self.gray_pixels.is_empty() {
                self.gray_pixels.reserve(self.frame.rgba.len() / 4);
                for row in self.frame.rgba.chunks_exact(self.frame.width as usize * 4) {
                    self.check()?;
                    self.gray_pixels
                        .extend(row.as_chunks::<4>().0.iter().map(|p| gray(p) as u8));
                }
            }
            grayscale(&mut template);
        }
        Ok(template)
    }

    fn template(
        &mut self,
        path: &str,
        use_gray: bool,
        tolerance: u8,
        similarity: f64,
        max_results: usize,
    ) -> Result<Value, String> {
        let template = self.load_template(path, use_gray)?;
        let mut pattern = Pattern::image(&template, self.frame.width, self.cancelled)?;
        drop(template);
        pattern.use_gray = use_gray;
        pattern.search(self, tolerance, similarity, max_results)
    }

    fn build_sums(&mut self) -> Result<(), String> {
        if !self.sums.is_empty() {
            return Ok(());
        }
        // A desktop prefix may overflow u32. Rectangle differences modulo
        // 2^32 are exact because templates are limited to 9 million pixels.
        let stride = self.frame.width as usize + 1;
        let mut sums = vec![0u32; stride * (self.frame.height as usize + 1)];
        for (y, row) in self.frame.rgba.chunks_exact((stride - 1) * 4).enumerate() {
            self.check()?;
            let mut sum = 0;
            for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
                sum += gray(p);
                let i = y * stride + x + 1;
                sums[i + stride] = sums[i].wrapping_add(sum);
            }
        }
        self.sums = sums;
        Ok(())
    }

    fn sum(&self, x: u32, y: u32, width: u32, height: u32) -> u32 {
        let stride = self.frame.width + 1;
        let top = (y * stride + x) as usize;
        let bottom = top + (height * stride) as usize;
        let width = width as usize;
        self.sums[bottom + width]
            .wrapping_sub(self.sums[bottom])
            .wrapping_sub(self.sums[top + width].wrapping_sub(self.sums[top]))
    }
}

struct Probe {
    // Precompute the byte offset from the candidate's top-left pixel.
    offset: u32,
    rgb: [u8; 3],
}

#[derive(Serialize)]
struct Hit {
    x: i32,
    y: i32,
    center_x: i32,
    center_y: i32,
    width: u32,
    height: u32,
    score: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    scale: Option<f64>,
}

fn result(matches: &[Hit]) -> Value {
    let mut result = matches
        .first()
        .map(|hit| json!(hit))
        .unwrap_or_else(|| json!({}));
    result["found"] = Value::Bool(!matches.is_empty());
    result["matches"] = json!(matches);
    result
}

struct Pattern {
    width: u32,
    height: u32,
    anchor: Option<(u32, u32)>,
    probes: Vec<Probe>,
    use_gray: bool,
}

impl Pattern {
    fn points(points: &[Point], stride: u32) -> Result<Self, String> {
        if !(1..=MAX_POINTS).contains(&points.len()) {
            return Err(INVALID.into());
        }
        // Include the anchor when computing the bounding box, even if no
        // point at offset (0,0) was explicitly requested.
        let (mut left, mut top, mut right, mut bottom) = (0, 0, 0, 0);
        for point in points {
            if !(-MAX_OFFSET..=MAX_OFFSET).contains(&point.dx)
                || !(-MAX_OFFSET..=MAX_OFFSET).contains(&point.dy)
            {
                return Err(INVALID.into());
            }
            left = left.min(point.dx);
            top = top.min(point.dy);
            right = right.max(point.dx);
            bottom = bottom.max(point.dy);
        }
        let mut probes = Vec::with_capacity(points.len());
        for point in points {
            let hex = point
                .color
                .strip_prefix('#')
                .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or("颜色应为 #RRGGBB 格式。")?;
            let [_, r, g, b] = u32::from_str_radix(hex, 16)
                .map_err(|_| INVALID)?
                .to_be_bytes();
            let offset = ((point.dy - top) as u32 * stride + (point.dx - left) as u32) * 4;
            probes.push(Probe {
                offset,
                rgb: [r, g, b],
            });
        }
        Ok(Self {
            width: (right - left + 1) as u32,
            height: (bottom - top + 1) as u32,
            anchor: Some(((-left) as u32, (-top) as u32)),
            probes,
            use_gray: false,
        })
    }

    fn image(template: &Frame, stride: u32, cancelled: &AtomicBool) -> Result<Self, String> {
        let mut probes = Vec::with_capacity(template.rgba.len() / 4);
        let mut contrast = 0;
        let mut contrast_index = 0;
        for (y, row) in template
            .rgba
            .chunks_exact(template.width as usize * 4)
            .enumerate()
        {
            if cancelled.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
                if px[3] != 0 {
                    let color = [px[0], px[1], px[2]];
                    probes.push(Probe {
                        offset: (y as u32 * stride + x as u32) * 4,
                        rgb: color,
                    });
                    let first = probes[0].rgb;
                    let delta = u16::from(first[0].abs_diff(color[0]))
                        + u16::from(first[1].abs_diff(color[1]))
                        + u16::from(first[2].abs_diff(color[2]));
                    if delta > contrast {
                        contrast = delta;
                        contrast_index = probes.len() - 1;
                    }
                }
            }
        }
        if probes.is_empty() {
            return Err("模板完全透明，无法匹配。".into());
        }
        // Fail quickly on uniform UI backgrounds by putting a contrasting
        // pixel before a potentially long run of identical border pixels.
        if contrast_index > 1 {
            probes.swap(1, contrast_index);
        }
        Ok(Self {
            width: template.width,
            height: template.height,
            anchor: None,
            probes,
            use_gray: false,
        })
    }

    fn search(
        &self,
        scan: &mut Scan<'_>,
        tolerance: u8,
        similarity: f64,
        max_results: usize,
    ) -> Result<Value, String> {
        Ok(result(&self.hits(
            scan,
            tolerance,
            similarity,
            max_results,
        )?))
    }

    fn hits(
        &self,
        scan: &mut Scan<'_>,
        tolerance: u8,
        similarity: f64,
        max_results: usize,
    ) -> Result<Vec<Hit>, String> {
        scan.check()?;
        let frame = scan.frame;
        let mut matches = Vec::new();
        let mut hits = Vec::<(u32, u32)>::new();
        let total = self.probes.len();
        let floor = (total as f64 * similarity) as usize;
        // Compare the actual ratio to handle thresholds such as 0.9 exactly.
        let required = floor + usize::from((floor as f64 / total as f64) < similarity);
        let allowed = total - required;
        // Each matching pixel can change luminance by at most tolerance.
        // Unmatched and masked pixels may differ by 255. Only reject a
        // rectangle when its total is provably outside that interval.
        let filter = if allowed >= 16 && self.width <= frame.width && self.height <= frame.height {
            scan.build_sums()?;
            let expected: u32 = self.probes.iter().map(|p| gray(&p.rgb)).sum();
            let slack = (self.width * self.height - required as u32) * 255
                + required as u32 * u32::from(tolerance);
            Some((expected, slack))
        } else {
            None
        };
        let mut work = 0usize;
        // A template larger than the region is a clean miss. Width/height
        // are non-zero, so every probe here stays inside the frame.
        'rows: for y in 0..(frame.height + 1).saturating_sub(self.height) {
            scan.check()?;
            'columns: for x in 0..(frame.width + 1).saturating_sub(self.width) {
                if let Some((expected, slack)) = filter
                    && scan.sum(x, y, self.width, self.height).abs_diff(expected) > slack
                {
                    continue;
                }
                if self.anchor.is_none()
                    && hits
                        .iter()
                        .any(|&(hx, hy)| x.abs_diff(hx) < self.width && y - hy < self.height)
                {
                    continue;
                }
                let base = ((y * frame.width + x) * 4) as usize;
                let mut misses = 0;
                for probe in &self.probes {
                    work += 1;
                    if work & 0xffff == 0 {
                        scan.check()?;
                    }
                    let pos = base + probe.offset as usize;
                    let p = &frame.rgba[pos..pos + 4];
                    let mismatch = if self.use_gray {
                        scan.gray_pixels[pos / 4].abs_diff(probe.rgb[0]) > tolerance
                    } else {
                        p[0].abs_diff(probe.rgb[0]) > tolerance
                            || p[1].abs_diff(probe.rgb[1]) > tolerance
                            || p[2].abs_diff(probe.rgb[2]) > tolerance
                    };
                    if p[3] == 0 || mismatch {
                        misses += 1;
                        if misses > allowed {
                            continue 'columns;
                        }
                    }
                }
                let (dx, dy) = self.anchor.unwrap_or_default();
                let (cx, cy) = self.anchor.unwrap_or((self.width / 2, self.height / 2));
                matches.push(Hit {
                    x: frame.x + (x + dx) as i32,
                    y: frame.y + (y + dy) as i32,
                    center_x: frame.x + (x + cx) as i32,
                    center_y: frame.y + (y + cy) as i32,
                    width: self.width,
                    height: self.height,
                    score: (total - misses) as f64 / total as f64,
                    scale: None,
                });
                hits.push((x, y));
                if matches.len() == max_results {
                    break 'rows;
                }
            }
        }
        scan.check()?;
        Ok(matches)
    }
}

#[cfg(test)]
mod tests;
