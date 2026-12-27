//! Each process writes only new files. Indexing needs the names and sizes
//! plus the tail of the newest segment for the monotonic cursor.
use super::{Entry, Settings, now};
use rmt_workbench::storage;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};

const DAY: u64 = 86_400_000;
const SEGMENT: usize = 256 * 1024;
const JS_MAX: u64 = (1 << 53) - 1;

fn directory(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::Error::other("invalid directory"));
        }
    }
    if !meta.is_dir() {
        return Err(io::Error::other("invalid directory"));
    }
    Ok(())
}

fn create(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

struct Segment {
    first: u64,
    day: u64,
    size: u64,
    path: PathBuf,
}

impl Segment {
    fn name(day: u64, first: u64) -> String {
        format!("rmt-log-{day}-{first}.jsonl")
    }

    fn inspect(item: fs::DirEntry) -> io::Result<Option<Self>> {
        let name = item.file_name();
        let Some((day, first)) = name
            .to_str()
            .and_then(|s| s.strip_prefix("rmt-log-"))
            .and_then(|s| s.strip_suffix(".jsonl"))
            .and_then(|s| s.split_once('-'))
            .and_then(|(day, first)| Some((day.parse::<u64>().ok()?, first.parse::<u64>().ok()?)))
        else {
            return Ok(None);
        };
        if first == 0 || first >= JS_MAX || name != Self::name(day, first).as_str() {
            return Ok(None);
        }
        let meta = fs::symlink_metadata(item.path())?;
        Ok(meta.is_file().then(|| Self {
            first,
            day,
            size: meta.len(),
            path: item.path(),
        }))
    }

    fn read(&self) -> io::Result<Vec<u8>> {
        storage::read(&self.path, SEGMENT).map_err(|e| io::Error::other(e.code))
    }
}

pub(super) struct Archive {
    dir: PathBuf,
    files: VecDeque<Segment>,
    writer: Option<File>,
    size: u64,
    pub(super) removed_through: u64,
    pub(super) cutoff: u64,
}

impl Archive {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            dir: root.join("logs"),
            files: VecDeque::new(),
            writer: None,
            size: 0,
            removed_through: 0,
            cutoff: 0,
        }
    }

    pub(super) fn settings(&self) -> io::Result<Settings> {
        // Archive::load reports an unavailable directory. Use the normal
        // in-memory thresholds while that condition prevents all disk writes.
        if directory(&self.dir).is_err() {
            return Ok(Settings::default());
        }
        let path = self.dir.join("settings.json");
        if !path.try_exists()? {
            return Ok(Settings::default());
        }
        let data = storage::read(&path, 8192).map_err(|e| io::Error::other(e.code))?;
        Settings::default()
            .update(&serde_json::from_slice(&data)?)
            .map_err(io::Error::other)
    }

    pub(super) fn save(&self, settings: &Settings) -> io::Result<()> {
        directory(&self.dir)?;
        storage::write(
            &self.dir.join("settings.json"),
            &serde_json::to_vec_pretty(settings)?,
        )
        .map_err(|e| io::Error::other(e.code))
    }

    pub(super) fn load(&mut self, settings: Option<&Settings>) -> io::Result<u64> {
        directory(&self.dir)?;
        for item in fs::read_dir(&self.dir)? {
            if let Some(file) = Segment::inspect(item?)? {
                self.size += file.size;
                self.files.push_back(file);
            }
        }
        self.files.make_contiguous().sort_by_key(|file| file.first);
        if let Some(settings) = settings {
            self.prune(settings)?;
        }
        let Some(last) = self.files.back() else {
            return Ok(0);
        };
        Ok(last
            .read()?
            .rsplit(|b| *b == b'\n')
            .filter_map(|line| serde_json::from_slice::<Entry>(line).ok())
            .map(|e| e.id)
            .find(|id| (last.first..JS_MAX).contains(id))
            .unwrap_or(last.first))
    }

    pub(super) fn prune(&mut self, settings: &Settings) -> io::Result<()> {
        let cutoff = (now() / DAY + 1).saturating_sub(settings.days);
        self.cutoff = cutoff * DAY;
        let max = settings.max_mb * 1024 * 1024;
        while self
            .files
            .front()
            .is_some_and(|file| file.day < cutoff || self.size > max)
        {
            self.remove_oldest()?;
        }
        Ok(())
    }

    fn remove_oldest(&mut self) -> io::Result<()> {
        let file = self.files.front().unwrap();
        if self.files.len() == 1 {
            self.writer = None;
        }
        directory(&self.dir)?;
        match fs::symlink_metadata(&file.path) {
            Ok(meta) if meta.is_file() => fs::remove_file(&file.path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(io::Error::other("invalid file")),
        }
        self.size -= file.size;
        self.removed_through = self.files.get(1).map_or(file.first, |next| next.first - 1);
        self.files.pop_front();
        Ok(())
    }

    pub(super) fn clear(&mut self) -> io::Result<()> {
        while !self.files.is_empty() {
            self.remove_oldest()?;
        }
        Ok(())
    }

    pub(super) fn append(&mut self, entry: &Entry, settings: &Settings) -> io::Result<()> {
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        let day = entry.time / DAY;
        let len = line.len() as u64;
        if self.writer.is_none()
            || self
                .files
                .back()
                .is_none_or(|f| f.day != day || f.size + len > SEGMENT as u64)
        {
            directory(&self.dir)?;
            let path = self.dir.join(Segment::name(day, entry.id));
            self.writer = Some(create(&path)?);
            self.files.push_back(Segment {
                first: entry.id,
                day,
                size: 0,
                path,
            });
        }
        if let Err(e) = self.writer.as_mut().unwrap().write_all(&line) {
            self.writer = None;
            return Err(e);
        }
        self.size += len;
        self.files.back_mut().unwrap().size += len;
        self.prune(settings)
    }

    // Stream only older shards, bounding read memory even for unrestricted export.
    pub(super) fn history(
        &self,
        before: u64,
        visit: &mut impl FnMut(&Entry) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let mut valid = true;
        if self.files.front().is_none_or(|f| f.first >= before) {
            return Ok(true);
        }
        if directory(&self.dir).is_err() {
            return Ok(false);
        }
        let mut upper = before;
        for file in self.files.iter().rev().filter(|f| f.first < before) {
            let Ok(bytes) = file.read() else {
                valid = false;
                continue;
            };
            for line in bytes
                .rsplit(|b| *b == b'\n')
                .filter(|line| !line.is_empty())
            {
                let Ok(mut entry) = serde_json::from_slice::<Entry>(line) else {
                    valid = false;
                    continue;
                };
                if (file.first..upper).contains(&entry.id) {
                    upper = entry.id;
                    // History written by older versions predates current
                    // credential filters. Apply them before search or export.
                    entry.trace = super::redact::text(&entry.trace, 192);
                    entry.message = super::redact::text(&entry.message, 1024);
                    entry.detail = super::redact::detail(&entry.detail);
                    if !visit(&entry)? {
                        return Ok(valid);
                    }
                }
            }
        }
        Ok(valid)
    }

    pub(super) fn export(&self) -> io::Result<Export> {
        let dir = self.dir.with_file_name("exports");
        directory(&dir)?;
        let path = dir.join(format!("rmt-logs-{}.jsonl", storage::unique()));
        let file = BufWriter::new(create(&path)?);
        Ok(Export {
            file,
            path,
            count: 0,
            complete: false,
        })
    }
}

pub(super) struct Export {
    file: BufWriter<File>,
    path: PathBuf,
    count: usize,
    complete: bool,
}

impl Export {
    pub(super) fn write(&mut self, entry: &Entry) -> io::Result<()> {
        serde_json::to_writer(&mut self.file, entry)?;
        self.file.write_all(b"\n")?;
        self.count += 1;
        Ok(())
    }

    pub(super) fn finish(mut self) -> io::Result<Value> {
        self.file.flush()?;
        self.complete = true;
        Ok(json!({"path":self.path.to_string_lossy(),"count":self.count}))
    }
}

impl Drop for Export {
    fn drop(&mut self) {
        if !self.complete {
            let _ = fs::remove_file(&self.path);
        }
    }
}
