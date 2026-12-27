//! Reuse one source frame, template decode and search deadline for all sizes.
use super::*;

const MIN_SCALE: f64 = 0.25;
const MAX_SCALE: f64 = 4.0;
const MAX_SCALES: usize = 8;
const INVALID_SCALES: &str = "请填写 1 至 8 个缩放倍率，每个倍率应在 0.25 至 4 之间。";

pub(super) fn spec(mut tool: Value) -> Value {
    let scale = json!({"type":"number","minimum":MIN_SCALE,"maximum":MAX_SCALE});
    tool["parameters"]["required"] = json!(["template_path", "scales"]);
    tool["parameters"]["properties"]["scales"] = json!({
        "type":"array","title":"缩放倍率","items":scale,"minItems":1,"maxItems":MAX_SCALES,
        "default":[0.75,1,1.25],"description":"依次尝试 1 至 8 个倍率，每个倍率在 0.25 至 4 之间。1 表示原始尺寸，相同像素尺寸仅查找一次。"
    });
    let mut output = image_output_schema();
    let fields = &mut output["properties"];
    fields["scale"] = scale.clone();
    fields["matches"]["items"]["properties"]["scale"] = scale;
    fields["matches"]["items"]["required"]
        .as_array_mut()
        .unwrap()
        .push(json!("scale"));
    tool["outputSchema"] = output;
    tool
}

pub(super) fn args(raw: &str) -> Result<(ImageArgs, Vec<f64>), String> {
    let mut values: serde_json::Map<String, Value> =
        serde_json::from_str(raw).map_err(|_| INVALID)?;
    if values.contains_key("template_paths") {
        return Err(INVALID.into());
    }
    let scales: Vec<f64> = serde_json::from_value(values.remove("scales").ok_or(INVALID_SCALES)?)
        .map_err(|_| INVALID_SCALES)?;
    if !(1..=MAX_SCALES).contains(&scales.len())
        || scales.iter().any(|s| !(MIN_SCALE..=MAX_SCALE).contains(s))
    {
        return Err(INVALID_SCALES.into());
    }
    Ok((
        serde_json::from_value(Value::Object(values)).map_err(|_| INVALID)?,
        scales,
    ))
}

// Keep masked pixels discrete. Sample the nearest source pixel at each
// destination pixel's centre, using the rounded dimensions on both axes.
fn resize(source: &Frame, width: u32, height: u32, scan: &Scan<'_>) -> Result<Frame, String> {
    // Preserve the image decoder's bounds, also required by the u32 sum filter.
    if width > 4096 || height > 4096 || width * height > 9_000_000 {
        return Err("缩放后模板过大，单边最多 4096 像素，总计最多 900 万像素。".into());
    }
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        scan.check()?;
        let row = (2 * y + 1) * source.height / (2 * height) * source.width;
        for x in 0..width {
            let col = (2 * x + 1) * source.width / (2 * width);
            let offset = ((row + col) * 4) as usize;
            rgba.extend_from_slice(&source.rgba[offset..offset + 4]);
        }
    }
    Ok(Frame {
        width,
        height,
        rgba,
        x: 0,
        y: 0,
    })
}

// Intersection over union >= 1/2. Restrict suppression to one hit per scale
// for a given prior rectangle so two distinct buttons never collapse into one.
fn duplicate(a: &Hit, b: &Hit) -> bool {
    let overlap = |x: i32, w: u32, y: i32, h: u32| {
        let end = (i64::from(x) + i64::from(w)).min(i64::from(y) + i64::from(h));
        (end - i64::from(x.max(y))).max(0)
    };
    let intersection = overlap(a.x, a.width, b.x, b.width) * overlap(a.y, a.height, b.y, b.height);
    3 * intersection >= i64::from(a.width * a.height + b.width * b.height)
}

impl Scan<'_> {
    pub(super) fn scaled(
        &mut self,
        template: &Frame,
        scales: &[f64],
        use_gray: bool,
        tolerance: u8,
        similarity: f64,
        max_results: usize,
    ) -> Result<Value, String> {
        self.check()?;
        if !template.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 0) {
            return Err("模板完全透明，无法匹配。".into());
        }
        let mut matches = Vec::new();
        let mut sizes = Vec::new();
        for &scale in scales {
            self.check()?;
            let side = |n: u32| ((f64::from(n) * scale).round() as u32).max(1);
            let size = (side(template.width), side(template.height));
            if sizes.contains(&size) || size.0 > self.frame.width || size.1 > self.frame.height {
                continue;
            }
            sizes.push(size);
            let mut pattern = if size == (template.width, template.height) {
                Pattern::image(template, self.frame.width, self.cancelled)?
            } else {
                let scaled = resize(template, size.0, size.1, self)?;
                // A small opaque feature can vanish when downsampling a mask.
                if !scaled.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 0) {
                    continue;
                }
                Pattern::image(&scaled, self.frame.width, self.cancelled)?
            };
            pattern.use_gray = use_gray;
            let previous = matches.len();
            let mut used = [false; MAX_RESULTS];
            for mut hit in pattern.hits(self, tolerance, similarity, max_results)? {
                if let Some(i) = (0..previous).find(|&i| !used[i] && duplicate(&matches[i], &hit)) {
                    used[i] = true;
                    continue;
                }
                hit.scale = Some(scale);
                matches.push(hit);
                if matches.len() == max_results {
                    return Ok(result(&matches));
                }
            }
        }
        self.check()?;
        Ok(result(&matches))
    }
}
