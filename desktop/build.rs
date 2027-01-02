#[path = "layout/build.rs"]
mod layout;

fn main() {
    layout::compile();
    tauri_build::build()
}
