//! 只在提交后、释放作业租约前处理退出发行的插件。每组一次移动到本次备份。
//! 任何缺失证据都只会保留旧文件，不会改变已提交的升级决定。
use super::{
    BAD, CORE, Decision, Job, Moves, PLAN, Result, dist, inventory, moves, storage, verified,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

const SOURCE: &str = ".rmt-installed-job";
const STATE: &str = ".rmt-bundled-install";

fn absent(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(false),
    }
}

// 租约、收据和已验签输入均应是本地普通文件。硬链接意味着归属不再唯一。
fn ordinary(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || !rmt_local_path::ordinary(&meta) || dunce::canonicalize(path)? != path {
        return Err(BAD.into());
    }
    rmt_local_path::identity(&fs::File::open(path)?)?;
    Ok(())
}

fn lock_installs(root: &Path) -> Result<Option<fs::File>> {
    let state = root.join(STATE);
    if absent(&state)? {
        return Ok(None);
    }
    moves::directory(&state)?;
    let path = state.join("lock");
    ordinary(&path)?;
    let lock = fs::File::options().read(true).write(true).open(path)?;
    lock.try_lock()?;
    if !absent(&state.join("pending"))? {
        return Err("插件安装尚未完成".into());
    }
    Ok(Some(lock))
}

fn previous(job: &Job, token: &str) -> Result<(Moves, fs::File)> {
    let source = Job::at(&job.root, token)?;
    let lease = source.lease()?;
    lease.try_lock()?;
    for name in ["decision.json", PLAN, "index.json", "package.zip"] {
        ordinary(&source.dir.join(name))?;
    }
    if source.token == job.token || source.decision(dist::HOST)? != Some(Decision::Commit) {
        return Err(BAD.into());
    }
    let (spec, bytes) = verified(&source, None)?;
    if spec.version != dist::HOST {
        return Err(BAD.into());
    }
    let signed = inventory(None, &bytes, Some(dist::HOST))?;
    let prior = Moves::read(&source, dist::HOST, &signed)?;
    prior.check_log(&source)?;
    // 原核心已移入本次备份。每项都须来自该作业的暂存文件，包括版本标记。
    let backup = job.dir.join("backup");
    moves::directory(&backup)?;
    for path in CORE {
        prior.check_origin(&backup, path)?;
    }
    Ok((prior, lease))
}

// 只接受清单中已核验的 ZIP 或固定两级目录。目录内包含其他文件时保留整组。
fn group(path: &str) -> Option<&str> {
    let path = path.strip_prefix("plugins/")?;
    path.strip_suffix(".zip")
        .or_else(|| path.split_once('/').map(|(name, _)| name))
}

fn exact_tree(base: &Path, prefix: &str, expected: &mut BTreeSet<&str>) -> Result<()> {
    let dir = base.join(prefix);
    moves::directory(&dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| BAD)?;
        let child = format!("{prefix}/{name}");
        if !expected.remove(child.as_str()) {
            return Err(BAD.into());
        }
        if name == "bin" {
            exact_tree(base, &child, expected)?;
        }
    }
    Ok(())
}

fn move_group(job: &Job, prior: &Moves, id: &str, paths: Vec<&str>) -> Result<()> {
    let state = job.root.join(STATE);
    if !absent(&state.join(format!("{id}.json")))? {
        return Err("存在独立安装记录".into());
    }
    let zip = paths[0].ends_with(".zip");
    let member = if zip {
        format!("{id}.zip")
    } else {
        id.to_owned()
    };
    let plugins = job.root.join("plugins");
    moves::directory(&plugins)?;
    let source = plugins.join(&member);
    // Windows 忽略大小写的路径查询不能证明原文件名仍一致。
    if !fs::read_dir(&plugins)?
        .any(|item| item.is_ok_and(|entry| entry.file_name() == member.as_str()))
        || dunce::canonicalize(&source)? != source
    {
        return Err(BAD.into());
    }
    for path in &paths {
        prior.check_origin(&job.root, path)?;
    }
    if !zip {
        let bin = format!("plugins/{id}/bin");
        let mut expected = BTreeSet::from_iter(paths);
        expected.insert(&bin);
        exact_tree(&job.root, &format!("plugins/{id}"), &mut expected)?;
        if !expected.is_empty() {
            return Err(BAD.into());
        }
    }
    let dest = job.dir.join("backup/plugins").join(member);
    if !absent(&dest)? {
        return Err(BAD.into());
    }
    moves::relocate(&source, &dest)
}

fn archive(job: &Job, plan: &Moves, prior: &Moves) -> BTreeMap<String, String> {
    let retained: BTreeSet<_> = plan
        .paths()
        .filter_map(group)
        .map(str::to_ascii_lowercase)
        .collect();
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for path in prior.paths() {
        if let Some(id) = group(path)
            && !retained.contains(&id.to_ascii_lowercase())
        {
            groups.entry(id).or_default().push(path);
        }
    }
    groups
        .into_iter()
        .map(|(id, paths)| {
            let status = match move_group(job, prior, id, paths) {
                Ok(()) => "已移至本次升级备份".to_owned(),
                Err(e) => format!("保留原件，无法确认整组归属或移动。{e}"),
            };
            (id.to_owned(), status)
        })
        .collect()
}

fn run(job: &Job, plan: &Moves) -> Result<serde_json::Value> {
    let path = job.root.join(SOURCE);
    let result = if absent(&path)? {
        serde_json::json!({"preserved":"缺少直接安装作业记录，保留全部旧组件"})
    } else {
        ordinary(&path)?;
        let raw = storage::read(&path, 32).map_err(|_| BAD)?;
        let token = std::str::from_utf8(&raw)?;
        // 不覆盖同名的无关文件。
        if token.len() != 32
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(BAD.into());
        }
        match lock_installs(&job.root).and_then(|lock| Ok((lock, previous(job, token)?))) {
            Ok((_lock, (prior, _lease))) => {
                serde_json::json!({"source":token,"plugins":archive(job,plan,&prior)})
            }
            Err(e) => {
                serde_json::json!({"preserved":format!("无法核实上次安装，保留全部旧组件。{e}")})
            }
        }
    };
    storage::write(&path, job.token.as_bytes()).map_err(|_| BAD)?;
    Ok(result)
}

pub(super) fn complete(job: &Job, plan: &Moves) {
    let report = run(job, plan)
        .unwrap_or_else(|e| serde_json::json!({"warning":format!("未完成旧文件归属记录。{e}")}));
    let _ = storage::write(
        &job.dir.join("retirement.json"),
        report.to_string().as_bytes(),
    );
}
