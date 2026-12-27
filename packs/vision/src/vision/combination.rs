use super::*;
use rmt_ocr_core::{MAX_QUERY, Query, Reader};

const MAX_TARGETS: usize = 8;

pub(super) fn fields(mut image: Value, mut points: Value, mut tolerance: Value) -> Value {
    tolerance["title"] = json!("容差");
    image["type"] = json!({"type":"string","const":"image"});
    image["template_path"]["title"] = json!("模板");
    image["grayscale"]["title"] = json!("灰度匹配");
    image["similarity"]["title"] = json!("最低匹配比例");
    image["tolerance"] = tolerance.clone();
    points["title"] = json!("颜色点");
    points["default"] = json!([{"dx":0,"dy":0,"color":"#FF0000"}]);
    json!({
        "minimum":{"type":"integer","title":"最少命中目标数","minimum":1,"maximum":MAX_TARGETS,
            "description":"默认要求全部目标命中。填 1 表示任意一个目标命中即可。"},
        "language":{"type":"string","title":"OCR 语言","minLength":1,"maxLength":64,
            "description":"所有文字目标共用的 Windows OCR 语言标记，默认使用系统偏好。"},
        "targets":{"type":"array","title":"搜索目标","minItems":1,"maxItems":MAX_TARGETS,
            "items":{"oneOf":[
                {"type":"object","title":"图片","required":["type","template_path"],
                    "additionalProperties":false,"properties":image},
                {"type":"object","title":"颜色","required":["type","points"],
                    "additionalProperties":false,"properties":{
                        "type":{"type":"string","const":"color"},"points":points,"tolerance":tolerance}},
                {"type":"object","title":"文字","required":["type","text"],
                    "additionalProperties":false,"properties":{
                        "type":{"type":"string","const":"text"},
                        "text":{"type":"string","title":"查找文字","minLength":1,"maxLength":MAX_QUERY},
                        "case_sensitive":{"type":"boolean","title":"区分大小写","default":false},
                        "regex":{"type":"boolean","title":"正则匹配","default":false}}}
            ]}}
    })
}

pub(super) fn output_schema() -> Value {
    let mut matches = image_output_schema()["properties"]["matches"].take();
    matches["items"]["properties"]["text"] = json!({"type":"string"});
    matches["items"]["required"] = json!(["x", "y", "center_x", "center_y", "width", "height"]);
    json!({"type":"object","additionalProperties":false,"required":["found","count","targets"],
    "properties":{
        "found":{"type":"boolean","title":"达到最少命中目标数"},
        "count":{"type":"integer","title":"命中目标数","minimum":0,"maximum":MAX_TARGETS},
        "targets":{"type":"array","title":"各目标结果","minItems":1,"maxItems":MAX_TARGETS,
            "items":{"type":"object","additionalProperties":false,
                "required":["index","type","found","matches"],"properties":{
                    "index":{"type":"integer","minimum":0,"maximum":MAX_TARGETS-1},
                    "type":{"type":"string","enum":["image","color","text"]},
                    "found":{"type":"boolean"},"matches":matches,
                    "language":{"type":"string"},"truncated":{"type":"boolean"}}}}
    }})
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
    targets: Vec<Target>,
    minimum: Option<usize>,
    max_results: Option<usize>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Target {
    Image {
        template_path: String,
        tolerance: Option<u8>,
        similarity: Option<f64>,
        #[serde(default)]
        grayscale: bool,
    },
    Color {
        points: Vec<Point>,
        tolerance: Option<u8>,
    },
    Text {
        text: String,
        #[serde(default)]
        regex: bool,
        #[serde(default)]
        case_sensitive: bool,
    },
}

pub(super) fn execute(
    arguments: &str,
    cancelled: &AtomicBool,
    deadline: Instant,
) -> Result<Value, String> {
    let args: Args =
        serde_json::from_str(arguments).map_err(|_| "请检查组合搜索的来源和目标参数。")?;
    let minimum = args.minimum.unwrap_or(args.targets.len());
    if !(1..=MAX_TARGETS).contains(&args.targets.len())
        || !(1..=args.targets.len()).contains(&minimum)
    {
        return Err("组合搜索需要 1 至 8 个目标，最少命中数应在 1 和目标总数之间。".into());
    }
    let max_results = limit(args.max_results)?;
    let mut queries = Vec::new();
    for (index, target) in args.targets.iter().enumerate() {
        let invalid = |e| format!("第 {} 个搜索目标无效。{e}", index + 1);
        match target {
            Target::Image {
                template_path,
                similarity,
                ..
            } => {
                let similarity = similarity.unwrap_or(1.0);
                if template_path.trim().is_empty() || !(0.0 < similarity && similarity <= 1.0) {
                    return Err(invalid(
                        "请指定模板路径，匹配比例应大于 0 且不超过 1。".to_owned(),
                    ));
                }
            }
            Target::Color { points, .. } => {
                Pattern::points(points, 1).map_err(invalid)?;
            }
            Target::Text {
                text,
                regex,
                case_sensitive,
            } => {
                queries.push(
                    Query::find(text, *regex, *case_sensitive, max_results).map_err(invalid)?,
                );
            }
        }
    }
    let frame = load(
        args.window_id.as_deref(),
        args.path.as_deref(),
        args.desktop,
        args.region,
        cancelled,
    )?;
    let mut scan = Scan::new(&frame, cancelled, deadline);
    let mut results = Vec::with_capacity(args.targets.len());
    let mut text_indices = Vec::new();
    for (index, target) in args.targets.into_iter().enumerate() {
        scan.check()?;
        let (kind, result) = match target {
            Target::Image {
                template_path,
                tolerance,
                similarity,
                grayscale,
            } => (
                "image",
                scan.template(
                    &template_path,
                    grayscale,
                    tolerance.unwrap_or(DEFAULT_TOLERANCE),
                    similarity.unwrap_or(1.0),
                    max_results,
                ),
            ),
            Target::Color { points, tolerance } => (
                "color",
                Pattern::points(&points, frame.width)?.search(
                    &mut scan,
                    tolerance.unwrap_or(DEFAULT_TOLERANCE),
                    1.0,
                    max_results,
                ),
            ),
            Target::Text { .. } => {
                text_indices.push(index);
                results.push(Value::Null);
                continue;
            }
        };
        let mut result = result.map_err(|e| format!("第 {} 个目标搜索失败。{e}", index + 1))?;
        results.push(json!({"index":index,"type":kind,"found":result["found"],"matches":result["matches"].take()}));
    }
    scan.check()?;
    drop(scan);
    if !queries.is_empty() {
        let reader = Reader::new(args.language.as_deref())?;
        let matches = reader.run(frame, args.desktop, queries, cancelled, deadline)?;
        for (index, mut result) in text_indices.into_iter().zip(matches) {
            result["index"] = json!(index);
            result["type"] = json!("text");
            results[index] = result;
        }
    }
    let count = results.iter().filter(|r| r["found"] == true).count();
    Ok(json!({"found":count>=minimum,"count":count,"targets":results}))
}
