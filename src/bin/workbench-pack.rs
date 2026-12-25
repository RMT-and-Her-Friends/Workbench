//! Validate a release directory and optionally export the canonical `.rmtpkg`
//! (a deterministic ZIP container with `extension.json` at its root).
use rmt_workbench::{config::*, packages, storage};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs, io,
    path::Path,
};

type FileMap = BTreeMap<String, Vec<u8>>;

fn visit(
    root: &Path,
    folder: &Path,
    files: &mut FileMap,
    manifest: &mut Option<Value>,
    size: &mut usize,
    depth: usize,
) -> io::Result<()> {
    if depth >= MAX_DEPTH_LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_symlink() || dunce::canonicalize(&path)? != path {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if kind.is_dir() {
            visit(root, &path, files, manifest, size, depth + 1)?;
            continue;
        }
        if !kind.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let key = path
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .ok_or(io::ErrorKind::InvalidInput)?
            .replace('\\', "/");
        let n = entry.metadata()?.len() as usize;
        if key == "extension.json" {
            if manifest.is_some() || n > MANIFEST_LIMIT {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let bytes = storage::read(&path, n).map_err(|e| io::Error::other(e.code))?;
            *manifest = Some(serde_json::from_slice(&bytes)?);
            continue;
        }
        *size = size.checked_add(n).ok_or(io::ErrorKind::InvalidInput)?;
        // The manifest will be added as one more entry by `finish_package`.
        if *size > SOURCE_LIMIT || files.len() + 2 > PACKAGE_FILES {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let bytes = storage::read(&path, n).map_err(|e| io::Error::other(e.code))?;
        files.insert(key, bytes);
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let root = dunce::canonicalize(args.next().ok_or(io::ErrorKind::InvalidInput)?)?;
    let mut files = FileMap::new();
    let mut manifest = None;
    visit(&root, &root, &mut files, &mut manifest, &mut 0, 0)?;
    let (m, files) = packages::finish_package(
        manifest.ok_or(io::ErrorKind::InvalidInput)?,
        files,
    )
    .map_err(|e| io::Error::other(e.code))?;
    if let Some(path) = args.next() {
        let path = Path::new(&path);
        if !path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("rmtpkg"))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut file = fs::File::create_new(path)?;
        packages::write_package(&mut file, &files).map_err(|e| io::Error::other(e.code))?;
        file.sync_all()?;
        drop(file);
        // Fail loudly rather than leave a truncated archive if a later write failed.
        let mut check = fs::File::open(path)?;
        packages::check_package(&mut check).map_err(|e| io::Error::other(e.code))?;
    }
    println!("{} {}", m["id"], m["version"]);
    Ok(())
}
