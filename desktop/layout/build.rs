use std::{fs, path::Path};

// 共享原型的样式、视图和模拟交互。两个窗口各自提供入口和生命周期。
fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let from = text
        .find(start)
        .unwrap_or_else(|| panic!("缺少原型片段 {start}"));
    let tail = &text[from..];
    &tail[..tail
        .find(end)
        .unwrap_or_else(|| panic!("缺少原型片段 {end}"))]
}

pub fn compile() {
    println!("cargo:rerun-if-changed=layout");
    println!("cargo:rerun-if-changed=../docs/prototype/index.html");
    let source = include_str!("../../docs/prototype/index.html");
    let out = Path::new("target/layout");
    fs::create_dir_all(out).unwrap();
    for file in [
        "index.html",
        "island.html",
        "main.js",
        "workspace.js",
        "island.js",
        "island.css",
    ] {
        fs::copy(Path::new("layout").join(file), out.join(file)).unwrap();
    }
    let css = between(source, "<style>", "</style>").trim_start_matches("<style>");
    fs::write(out.join("theme.css"), css).unwrap();
    let js = between(source, "<script>", "</script>").trim_start_matches("<script>");
    let mut main = js.to_owned();
    for (start, end) in [
        ("function controls(){", "function render(){"),
        (
            "function oldIsland()",
            "document.addEventListener('keydown'",
        ),
        (
            "function v1_diDock()",
            "document.addEventListener('pointerdown',e=>{if(openRun",
        ),
        (
            "function v1_island()",
            "setInterval(()=>{for(let i of diIds()",
        ),
        ("function tideInit()", "function tideThin()"),
        ("const tideBox=", "function diDock()"),
        ("function diGrab(e)", "function tideIn()"),
        ("function island(){", "const gsTabs="),
        (
            "document.body.insertAdjacentHTML('beforeend','<canvas id=\"sky\"",
            "dbSeed();tideSky();tideControls();",
        ),
    ] {
        let part = between(&main, start, end);
        main = main.replacen(part, "", 1);
    }
    main = main
        .replace("dbSeed();tideSky();tideControls();", "dbSeed();")
        .replace("tideControls();tidePrefs()", "island()")
        .replace("tide.ratio=.5;island();island()", "tide.ratio=.5;island()")
        .replace("+(compactWindow?' windowed':'')", "")
        .replace(
            "let compactWindow=false,downPoint=null",
            "let compactWindow=true",
        )
        .replace("模拟最小化", "最小化到托盘")
        .replace("在模拟桌面预览", "在桌面预览")
        .replace("在模拟全屏下", "在全屏下")
        .replace(
            "setInterval(()=>{for(let i of diIds()",
            "setInterval(()=>{if(openRun||diRec())island();for(let i of diIds()",
        );
    fs::write(out.join("workbench.js"), main).unwrap();
    let patch = between(js, "function diPatch(", "function v1_island()");
    let spring = between(js, "function tideTick(", "function diPlace(){");
    fs::write(out.join("motion.js"), format!("{patch}\n{spring}")).unwrap();
}
