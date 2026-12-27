use super::*;

const WHITE: [u8; 4] = [255; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const MASK: [u8; 4] = [0; 4];
static LIVE: AtomicBool = AtomicBool::new(false);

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
