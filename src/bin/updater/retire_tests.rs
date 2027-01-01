//! 用一次性测试公钥、真实 ZIP 和两份相邻的升级作业复验归属。
use super::*;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::prelude::*;
use serde_json::json;
use std::path::PathBuf;

const PLUGINS: [&str; 4] = [
    "plugins/retired/plugin.json",
    "plugins/retired/mcp.json",
    "plugins/retired/bin/retired.exe",
    "plugins/shell.zip",
];

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn stage(
    root: &Path,
    token: char,
    version: &str,
    key: &Ed25519KeyPair,
    plugins: bool,
) -> (Job, Moves) {
    let id = token.to_string().repeat(32);
    fs::create_dir(root.join(format!(".rmt-update-{id}"))).unwrap();
    let job = Job::at(root, &id).unwrap();
    fs::write(job.dir.join("lease"), "").unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut files = vec![];
    let options = zip::write::SimpleFileOptions::default();
    for path in CORE
        .into_iter()
        .filter(|n| *n != "rmt-version.json")
        .chain(PLUGINS.into_iter().filter(|_| plugins))
    {
        let owner = if path == "plugins/shell.zip" {
            "plugin/shell"
        } else if path.starts_with("plugins/") {
            "plugin/retired"
        } else {
            "host"
        };
        let data = format!("{version} {path}");
        zip.start_file(path, options).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
        files.push(json!({"path":path,"owner":owner,"sha256":hex(aws_lc_rs::digest::digest(&SHA256,data.as_bytes()).as_ref())}));
    }
    zip.start_file("rmt-version.json", options).unwrap();
    let arch = rmt_workbench::platform::Platform::current().arch;
    serde_json::to_writer(
        &mut zip,
        &json!({"version":version,"arch":arch,"test":true,
        "distribution":{"schema":1,"shell":plugins.then_some("shell"),"files":files}}),
    )
    .unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    let payload=json!({"schema":2,"test":true,"channel":"beta","scope":"workbench","platform":"variants","items":[{
        "kind":"workbench","name":"rmt-workbench","displayName":"宿主","version":version,
        "origin":"official","notes":"","path":"workbench/test.zip","size":bytes.len(),
        "requires":{"platform":{"os":std::env::consts::OS,"arch":arch}},
        "sha256":hex(aws_lc_rs::digest::digest(&SHA256,&bytes).as_ref())
    }]}).to_string();
    let sig = key.sign(format!("RMTINDEX1\n{payload}").as_bytes());
    fs::write(
        job.dir.join("index.json"),
        json!({"payload":payload,"signature":BASE64_STANDARD.encode(sig)}).to_string(),
    )
    .unwrap();
    fs::write(job.dir.join("package.zip"), &bytes).unwrap();
    let (_, verified_bytes) = verified(&job, None).unwrap();
    let selected = inventory(Some(&job.dir.join("stage")), &verified_bytes, version).unwrap();
    let plan = Moves::prepare(&job, version.into(), selected).unwrap();
    plan.apply(&job).unwrap();
    (job, plan)
}

fn upgrade(edit: impl FnOnce(&Job), rollback: bool) -> (Fixture, Job) {
    let root = std::env::temp_dir().join(format!("rmt-retire-{}", storage::unique()));
    fs::create_dir(&root).unwrap();
    let f = Fixture(dunce::canonicalize(root).unwrap());
    let key = Ed25519KeyPair::generate().unwrap();
    fs::write(
        f.0.join("rmt-test.pub"),
        BASE64_STANDARD.encode(key.public_key()),
    )
    .unwrap();
    let (old, plan) = stage(&f.0, 'a', dist::HOST, &key, true);
    commit(&old, &plan).unwrap();
    old.finish().unwrap();
    edit(&old);
    let (job, plan) = stage(&f.0, 'b', "2.0.0", &key, false);
    if rollback {
        plan.restore(&job).unwrap()
    } else {
        commit(&job, &plan).unwrap()
    }
    (f, job)
}

#[test]
fn only_a_committed_upgrade_moves_retired_plugins_to_its_backup() {
    for rollback in [true, false] {
        let (_f, job) = upgrade(|_| {}, rollback);
        // 独立恢复应核对该次已签名的整包和日志，不能反转提交或重新归档。
        for inspect in [true, false] {
            let result = recover(&job, inspect).unwrap();
            assert!(result.contains(if rollback { dist::HOST } else { "2.0.0" }));
        }
        assert_eq!(
            job.decision("2.0.0").unwrap(),
            Some(if rollback {
                Decision::Rollback
            } else {
                Decision::Commit
            })
        );
        for path in PLUGINS {
            assert_eq!(job.root.join(path).exists(), rollback, "{path}");
            if !rollback {
                assert_eq!(
                    fs::read_to_string(job.dir.join("backup").join(path)).unwrap(),
                    format!("{} {path}", dist::HOST)
                );
            }
        }
    }
}

#[test]
fn an_independent_receipt_or_changed_tree_protects_the_entire_plugin() {
    for edit in ["receipt", "extra", "changed", "replaced"] {
        let (_f, job) = upgrade(
            |old| {
                let file = old.root.join(PLUGINS[0]);
                match edit {
                    "receipt" => {
                        let state = old.root.join(".rmt-bundled-install");
                        fs::create_dir(&state).unwrap();
                        fs::write(state.join("lock"), "").unwrap();
                        fs::write(state.join("retired.json"), "{}").unwrap()
                    }
                    "extra" => fs::write(file.with_file_name("note"), "本地文件").unwrap(),
                    "changed" => fs::write(file, "本地版本").unwrap(),
                    _ => {
                        let keep = old.root.join("original");
                        fs::rename(&file, &keep).unwrap();
                        fs::copy(keep, file).unwrap();
                    }
                }
            },
            false,
        );
        for path in &PLUGINS[..3] {
            assert!(job.root.join(path).exists(), "{edit} {path}")
        }
        assert!(!job.root.join(PLUGINS[3]).exists());
    }
}

#[test]
fn unverifiable_prior_installation_cannot_authorize_moves() {
    for edit in [
        "index",
        "decision",
        "core",
        "marker",
        "lease",
        "stage",
        "missing_source",
        "empty_state",
        "linked_log",
    ] {
        let (_f, job) = upgrade(
            |old| match edit {
                "lease" => fs::remove_file(old.dir.join("lease")).unwrap(),
                "stage" => fs::write(old.dir.join("stage").join(EXE), "外部副本").unwrap(),
                "missing_source" => {
                    let path = old.dir.join(PLAN);
                    let mut value: serde_json::Value =
                        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    for entry in value["files"].as_object_mut().unwrap().values_mut() {
                        entry.as_object_mut().unwrap().remove("source");
                    }
                    fs::write(path, value.to_string()).unwrap();
                }
                "empty_state" => fs::create_dir(old.root.join(".rmt-bundled-install")).unwrap(),
                "linked_log" => fs::hard_link(old.dir.join(PLAN), old.dir.join("other")).unwrap(),
                "index" => fs::write(old.dir.join("index.json"), "{}").unwrap(),
                "decision" => fs::remove_file(old.dir.join("decision.json")).unwrap(),
                "core" => fs::write(old.root.join(EXE), "another host").unwrap(),
                _ => {
                    let file = old.root.join("rmt-version.json");
                    let keep = old.root.join("marker");
                    fs::rename(&file, &keep).unwrap();
                    fs::copy(keep, file).unwrap();
                }
            },
            false,
        );
        for path in PLUGINS {
            assert!(job.root.join(path).exists(), "{edit} {path}")
        }
    }
}
