use super::*;

const WHITE: [u8; 4] = [255; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const MASK: [u8; 4] = [0; 4];
static LIVE: AtomicBool = AtomicBool::new(false);

#[test]
fn combination_validates_targets_before_capture() {
    let text = json!({"type":"text","text":"a"});
    for (targets, minimum) in [
        (json!([]), 1),
        (json!(vec![&text; 9]), 1),
        (json!([text]), 0),
        (json!([text]), 2),
        (
            json!([{"type":"image","template_path":"a","similarity":1.1}]),
            1,
        ),
        (json!([{"type":"color","points":[]}]), 1),
        (json!([{"type":"text","text":"[","regex":true}]), 1),
        (json!([{"type":"text","text":"a","template_path":"b"}]), 1),
    ] {
        let args = json!({"targets":targets,"minimum":minimum,"path":"invalid"}).to_string();
        let err = execute("find_combination", &args, &LIVE).unwrap_err();
        assert!(err.contains("目标") || err == INVALID, "{err}");
    }
}

struct Png(std::path::PathBuf);
impl Drop for Png {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn save(pixels: &[[u8; 4]]) -> Png {
    // Windows may return an 8.3 alias for TEMP, which the path policy rejects.
    let dir = dunce::canonicalize(std::env::temp_dir()).unwrap();
    let path = dir.join(format!("{}.png", rmt_mcp_server::token().unwrap()));
    let file = std::fs::File::create_new(&path).unwrap();
    let mut encoder = png::Encoder::new(file, pixels.len() as u32, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&pixels.concat())
        .unwrap();
    Png(path)
}

#[test]
fn scaled_search_validates_sizes_and_keeps_original_tools_strict() {
    let spec = catalog()
        .into_iter()
        .find(|t| t["name"] == "find_scaled_image")
        .unwrap();
    assert_eq!(spec["risk"], "localRead");
    assert_eq!(
        spec["parameters"]["required"],
        json!(["template_path", "scales"])
    );
    assert_eq!(
        spec["outputSchema"]["properties"]["matches"]["items"]["properties"]["scale"]["type"],
        "number"
    );
    for scales in [
        Value::Null,
        json!([]),
        json!([0]),
        json!([4.001]),
        json!([-1]),
        json!(["1"]),
        json!([1, 1, 1, 1, 1, 1, 1, 1, 1]),
    ] {
        let args = json!({"template_path":"invalid","scales":scales}).to_string();
        assert!(
            execute("find_scaled_image", &args, &LIVE)
                .unwrap_err()
                .contains("倍率")
        );
        assert_eq!(execute("find_image", &args, &LIVE).unwrap_err(), INVALID);
    }
    assert!(
        execute("find_scaled_image", r#"{"template_path":"invalid"}"#, &LIVE)
            .unwrap_err()
            .contains("倍率")
    );
}

#[test]
fn scaled_png_uses_template_pixels_and_region_coordinates() {
    let source = save(&[WHITE, BLACK, BLACK, WHITE, WHITE, BLACK]);
    let template = save(&[BLACK, WHITE, BLACK]);
    let mut args = json!({"path":source.0,"template_path":template.0,"tolerance":0,
        "region":{"x":1,"y":0,"width":4,"height":1},"max_results":2});
    assert_eq!(
        execute("find_image", &args.to_string(), &LIVE).unwrap()["found"],
        false
    );
    // Shrink two repeated black and white pixel pairs into one pair.
    let pairs = save(&[BLACK, BLACK, WHITE, WHITE]);
    args["template_path"] = json!(pairs.0);
    args["scales"] = json!([0.5]);
    let result = execute("find_scaled_image", &args.to_string(), &LIVE).unwrap();
    assert_eq!(result["scale"], 0.5);
    assert_eq!(result["x"], 2);
    assert_eq!(result["width"], 2);
    assert_eq!(result["center_x"], 3);
    assert_eq!(result["matches"][0]["scale"], 0.5);
}

#[test]
fn scaled_search_retains_distinct_hits_but_merges_repeated_sizes_and_overlap() {
    let template = frame(4, &[WHITE; 4]);
    let mut source = frame(
        11,
        &[
            WHITE, WHITE, WHITE, WHITE, WHITE, BLACK, WHITE, WHITE, WHITE, WHITE, WHITE,
        ],
    );
    source.x = -11;
    let hits = scan(&source)
        .scaled(&template, &[1.25, 1.24, 1.0], false, 0, 1.0, 32)
        .unwrap();
    assert_eq!(hits["matches"].as_array().unwrap().len(), 2);
    assert_eq!(hits["scale"], 1.25);
    assert_eq!(hits["center_x"], -9);
    assert_eq!(hits["matches"][1]["x"], -5);
    let single = frame(5, &[WHITE; 5]);
    let hit = scan(&single)
        .scaled(&template, &[1.25, 1.0], false, 0, 1.0, 2)
        .unwrap();
    assert_eq!(hit["matches"].as_array().unwrap().len(), 1);
    // A single wider rectangle must not hide two non-overlapping matches.
    let smaller = scan(&template)
        .scaled(&template, &[1.0, 0.5], false, 0, 1.0, 2)
        .unwrap();
    assert_eq!(smaller["matches"].as_array().unwrap().len(), 2);
}

#[test]
fn scaled_images_respect_mask_cancellation_deadline_and_two_dimensional_scaling() {
    let source = frame(4, &[BLACK, BLACK, WHITE, WHITE, BLACK, BLACK, WHITE, WHITE]);
    let template = frame(2, &[BLACK, WHITE]);
    let result = scan(&source)
        .scaled(&template, &[2.0], false, 0, 1.0, 2)
        .unwrap();
    assert_eq!(result["width"], 4);
    assert_eq!(result["height"], 2);
    assert_eq!(result["center_y"], 121);
    let masked = frame(2, &[BLACK, MASK]);
    let result = scan(&source)
        .scaled(&masked, &[0.5, 1.0], false, 0, 1.0, 1)
        .unwrap();
    assert_eq!(result["scale"], 1.0);
    let mut context = scan(&source);
    context.deadline = Instant::now();
    assert!(
        context
            .scaled(&template, &[1.0], false, 0, 1.0, 2)
            .unwrap_err()
            .contains("超时")
    );
    assert!(
        Scan::new(&source, &AtomicBool::new(true), Instant::now() + BUDGET)
            .scaled(&template, &[1.0], false, 0, 1.0, 2)
            .unwrap_err()
            .contains("取消")
    );
}

#[test]
fn combination_counts_targets_and_preserves_original_pixels_and_coordinates() {
    let red = [255, 0, 0, 255];
    let source = save(&[BLACK, red, red, BLACK]);
    let template = save(&[[77, 77, 77, 255]]);
    let mut args = json!({
        "path":source.0,"region":{"x":1,"y":0,"width":2,"height":1},"max_results":2,
        "targets":[
            {"type":"image","template_path":template.0,"grayscale":true,"tolerance":0},
            {"type":"color","points":[{"dx":0,"dy":0,"color":"#FF0000"}]},
            {"type":"image","template_path":template.0},
            {"type":"color","points":[{"dx":0,"dy":0,"color":"#000000"}]}
        ]
    });
    let result = execute("find_combination", &args.to_string(), &LIVE).unwrap();
    assert_eq!(result["count"], 2);
    assert_eq!(result["found"], false);
    for (i, target) in result["targets"].as_array().unwrap().iter().enumerate() {
        assert_eq!(target["index"], i);
        assert_eq!(target["type"], if i % 2 == 0 { "image" } else { "color" });
        assert_eq!(target["found"], i < 2);
        if i < 2 {
            assert_eq!(target["matches"][0]["center_x"], 1);
            assert_eq!(target["matches"][1]["center_x"], 2);
        } else {
            assert_eq!(target["matches"], json!([]));
        }
    }
    args["minimum"] = json!(2);
    args["max_results"] = json!(1);
    let args = args.to_string();
    let result = execute("find_combination", &args, &LIVE).unwrap();
    assert_eq!(result["found"], true);
    assert_eq!(result["targets"][1]["matches"].as_array().unwrap().len(), 1);
    assert_eq!(
        execute("find_combination", &args, &AtomicBool::new(true)).unwrap_err(),
        "已取消"
    );
    assert!(
        combination::execute(&args, &LIVE, Instant::now())
            .unwrap_err()
            .contains("超时")
    );
}

#[test]
fn desktop_matches_use_signed_coordinates_and_skip_monitor_gaps() {
    let mut source = frame(4, &[MASK, BLACK, WHITE, BLACK]);
    source.x = -4;
    source.y = -20;
    let template = frame(2, &[BLACK, WHITE]);
    let hit = Pattern::image(&template, source.width, &LIVE)
        .unwrap()
        .search(&mut scan(&source), 0, 1.0, 1)
        .unwrap();
    assert_eq!(hit["x"], -3);
    assert_eq!(hit["center_x"], -2);
    assert_eq!(hit["center_y"], -20);
    let points = [Point {
        dx: 0,
        dy: 0,
        color: "#000000".to_owned(),
    }];
    let colors = Pattern::points(&points, source.width)
        .unwrap()
        .search(&mut scan(&source), 0, 1.0, 2)
        .unwrap();
    assert_eq!(colors["x"], -3);
    assert_eq!(colors["matches"][1]["x"], -1);
    assert_eq!(colors["matches"][1]["center_y"], -20);
}

#[test]
fn rectangle_sum_is_exact_across_a_prefix_overflow() {
    let source = frame(1, &[WHITE]);
    let mut scan = scan(&source);
    scan.sums = vec![0, 0, u32::MAX - 99, 155];
    assert_eq!(scan.sum(0, 0, 1, 1), 255);
}

#[test]
fn batch_uses_same_source_preserves_misses_and_stops_at_deadline() {
    let source = frame(4, &[BLACK, WHITE, BLACK, WHITE]);
    let paths = ["red".to_owned(), "white".to_owned(), "black".to_owned()];
    let mut context = scan(&source);
    let result = search_batch(&paths, |path| {
        let pixel = match path {
            "red" => [255, 0, 0, 255],
            "white" => WHITE,
            "black" => BLACK,
            _ => unreachable!(),
        };
        let template = frame(1, &[pixel]);
        Pattern::image(&template, source.width, &LIVE)?.search(&mut context, 0, 1.0, 2)
    })
    .unwrap();
    assert_eq!(result["found"], true);
    assert_eq!(
        result["targets"][0],
        json!({"index":0,"found":false,"matches":[]})
    );
    assert_eq!(result["targets"][1]["matches"][1]["x"], 103);
    assert_eq!(result["targets"][2]["matches"][1]["x"], 102);
    assert_eq!(result["targets"][2]["index"], 2);
    context.deadline = Instant::now();
    assert!(
        Pattern::image(&source, source.width, &LIVE)
            .unwrap()
            .search(&mut context, 0, 1.0, 1)
            .is_err()
    );
}

#[test]
fn approximate_filter_retains_matches_at_threshold_and_reuses_sums() {
    let mut samples = [BLACK; 16 * 32];
    for row in samples.as_chunks_mut::<32>().0 {
        row[17..].fill([247, 247, 247, 255]);
    }
    let source = frame(32, &samples);
    let template = frame(16, &[WHITE; 16 * 16]);
    let pattern = Pattern::image(&template, source.width, &LIVE).unwrap();
    let mut context = scan(&source);
    let hit = pattern.search(&mut context, 8, 15.0 / 16.0, 1).unwrap();
    assert_eq!(hit["x"], 116);
    assert_eq!(hit["score"], 15.0 / 16.0);
    assert!(!context.sums.is_empty());
    let sums = context.sums.as_ptr();
    let miss = pattern.search(&mut context, 7, 15.0 / 16.0, 1).unwrap();
    assert_eq!(miss["found"], false);
    assert_eq!(sums, context.sums.as_ptr());
}

#[test]
fn batch_requires_one_to_eight_paths() {
    for paths in [Vec::<String>::new(), vec!["x".to_owned(); 9]] {
        let args = json!({"template_paths":paths,"path":"source"}).to_string();
        assert_eq!(execute("find_images", &args, &LIVE).unwrap_err(), INVALID);
    }
    let args = json!({"template_path":"x", "template_paths":["x"],"path":"source"}).to_string();
    assert_eq!(execute("find_image", &args, &LIVE).unwrap_err(), INVALID);
    assert_eq!(execute("find_images", &args, &LIVE).unwrap_err(), INVALID);
}

fn scan(source: &Frame) -> Scan<'_> {
    Scan::new(source, &LIVE, Instant::now() + BUDGET)
}

fn frame(width: u32, pixels: &[[u8; 4]]) -> Frame {
    Frame {
        width,
        height: pixels.len() as u32 / width,
        x: 100,
        y: 120,
        rgba: pixels.concat(),
    }
}

#[test]
fn mask_search_with_stride_region_origin_and_limit() {
    let source = frame(
        6,
        &[
            WHITE, BLACK, BLACK, WHITE, BLACK, BLACK, BLACK, WHITE, BLACK, BLACK, WHITE, BLACK,
        ],
    );
    let template = frame(2, &[MASK, BLACK, WHITE, BLACK]);
    let pattern = Pattern::image(&template, source.width, &LIVE).unwrap();
    let result = pattern.search(&mut scan(&source), 0, 1.0, 2).unwrap();
    assert_eq!(result["x"], 101);
    assert_eq!(result["center_x"], 102);
    assert_eq!(result["center_y"], 121);
    assert_eq!(result["matches"][1]["x"], 104);
    assert_eq!(result["score"], 1.0);
    let first = pattern.search(&mut scan(&source), 0, 1.0, 1).unwrap();
    assert_eq!(first["matches"].as_array().unwrap().len(), 1);
}

#[test]
fn tolerance_and_similarity_boundary() {
    let template = frame(10, &[WHITE; 10]);
    let source = frame(
        10,
        &[
            WHITE,
            WHITE,
            WHITE,
            WHITE,
            WHITE,
            WHITE,
            WHITE,
            WHITE,
            [247, 255, 255, 255],
            BLACK,
        ],
    );
    let pattern = Pattern::image(&template, source.width, &LIVE).unwrap();
    assert_eq!(
        pattern.search(&mut scan(&source), 8, 0.9, 1).unwrap()["score"],
        0.9
    );
    for (tolerance, similarity) in [(7, 0.9), (8, 0.91)] {
        assert_eq!(
            pattern
                .search(&mut scan(&source), tolerance, similarity, 1)
                .unwrap(),
            json!({"found":false,"matches":[]})
        );
    }
}

#[test]
fn no_overlapping_templates_or_outside_reads() {
    let source = frame(4, &[WHITE; 4]);
    let pattern = Pattern::image(&frame(2, &[WHITE; 2]), source.width, &LIVE).unwrap();
    let hits = pattern.search(&mut scan(&source), 0, 1.0, 32).unwrap();
    assert_eq!(hits["matches"].as_array().unwrap().len(), 2);
    assert_eq!(hits["matches"][1]["x"], 102);
    let large = Pattern::image(&frame(5, &[WHITE; 5]), source.width, &LIVE).unwrap();
    assert_eq!(
        large.search(&mut scan(&source), 0, 1.0, 1).unwrap()["found"],
        false
    );
    assert!(Pattern::image(&frame(1, &[MASK]), source.width, &LIVE).is_err());
    assert!(
        pattern
            .search(
                &mut Scan::new(&source, &AtomicBool::new(true), Instant::now() + BUDGET),
                0,
                1.0,
                32
            )
            .is_err()
    );
}

#[test]
fn negative_point_offset_uses_anchor_and_never_wraps_rows() {
    let points = [
        Point {
            dx: -1,
            dy: 0,
            color: "#000000".to_owned(),
        },
        Point {
            dx: 0,
            dy: 0,
            color: "#FfFfFf".to_owned(),
        },
    ];
    let source = frame(3, &[BLACK, BLACK, BLACK, WHITE, BLACK, WHITE]);
    let pattern = Pattern::points(&points, source.width).unwrap();
    let hits = pattern.search(&mut scan(&source), 0, 1.0, 32).unwrap();
    assert_eq!(hits["matches"].as_array().unwrap().len(), 1);
    assert_eq!(hits["x"], 102);
    assert_eq!(hits["y"], 121);
}

#[test]
fn grayscale_is_opt_in() {
    let mut source = frame(1, &[[255, 0, 0, 255]]);
    let mut template = frame(1, &[[77, 77, 77, 255]]);
    for expected in [false, true] {
        let pattern = Pattern::image(&template, source.width, &LIVE).unwrap();
        assert_eq!(
            pattern.search(&mut scan(&source), 0, 1.0, 1).unwrap()["found"],
            expected
        );
        grayscale(&mut source);
        grayscale(&mut template);
    }
}
