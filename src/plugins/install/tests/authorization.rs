use super::*;

const NAME: &str = "independent-weather";

fn weather(version: &str) -> Vec<u8> {
    service_zip(service_doc(NAME, "forecast", version, "weather"))
}

fn seed(f: &Fixture, version: &str) {
    sync_default(&f.home, &f.bundled, NAME, &weather(version)).unwrap();
}

#[test]
fn storage_and_input_declarations_require_the_underlying_protocol() {
    for missing in ["services.inputs.v1", "services.storage.v1"] {
        let f = Fixture::new();
        let mut doc = service_doc(NAME, "forecast", "1.0.0", "weather");
        doc["extensions"]["local.rmt.workbench"]["requires"]["capabilities"] = json!(
            [
                "services.capabilities.v1",
                "services.inputs.v1",
                "services.storage.v1"
            ]
            .into_iter()
            .filter(|v| *v != missing)
            .collect::<Vec<_>>()
        );
        let zip = service_zip(doc);
        assert!(f.inspect(&zip, false).unwrap_err().contains(missing));
        let path = f.home.join("plugins").join(NAME);
        fs::create_dir_all(&path).unwrap();
        Package::open(&zip).unwrap().unpack(Some(&path)).unwrap();
        let p = f.plugin();
        assert!(!p.enabled);
        assert!(p.assessment.problem.unwrap().contains(missing));
    }
}

#[test]
fn a_review_lists_actual_declarations_and_the_revision_before_activation() {
    let f = Fixture::new();
    seed(&f, "1.0.0");
    let pending = f.plugin();
    let plan = crate::review::Plan::execution(&[&pending]).unwrap();
    assert!(plan.text.starts_with("允许以下 1 个插件在本机运行？"));
    for field in [
        "independent-weather 1.0.0",
        &pending.stamp[..12],
        "服务 forecast",
        "后台启动",
        "全局快捷键",
        "服务私有资料",
        "REGION",
    ] {
        assert!(
            plan.text.contains(field),
            "{field} missing in {}",
            plan.text
        );
    }
    assert!(!f.plugin().enabled);
}

#[test]
fn installing_a_default_does_not_start_background_work_or_release_inputs() {
    let f = Fixture::new();
    seed(&f, "1.0.0");
    let pending = f.plugin();
    assert!(!pending.enabled);
    assert!(validate_runtime_entry(&pending.root, NAME, &pending.stamp, &f.home).is_err());
    f.toggle(true);
    assert!(f.plugin().enabled);
    assert!(validate_runtime_entry(&pending.root, NAME, &pending.stamp, &f.home).is_ok());
}

#[test]
fn a_managed_update_preserves_the_choice_but_cannot_grant_itself_execution() {
    let f = Fixture::new();
    seed(&f, "1.0.0");
    f.toggle(true);
    let first = f.plugin();
    assert!(first.enabled);
    seed(&f, "2.0.0");
    let current = f.plugin();
    assert_ne!(current.stamp, first.stamp);
    assert_eq!(current.version, "2.0.0");
    assert!(!current.enabled);
    assert!(validate_runtime_entry(&current.root, NAME, &first.stamp, &f.home).is_err());
    assert!(validate_runtime_entry(&current.root, NAME, &current.stamp, &f.home).is_err());
}

#[test]
fn the_old_unscoped_stamp_is_never_enough_to_resume_execution() {
    let f = Fixture::new();
    f.install(&weather("1.0.0"), false).unwrap();
    let current = f.plugin();
    let old = BTreeMap::from([(NAME.to_string(), current.stamp.clone())]);
    save_prefs(&f.home, &old).unwrap();
    assert!(!f.plugin().enabled);
    assert_eq!(prefs(&f.home).unwrap(), old);
    assert!(validate_runtime_entry(&current.root, NAME, &current.stamp, &f.home).is_err());
}

fn proposal(catalog: &Catalog) -> Value {
    json!({"items":catalog.plugins.iter().map(|p|json!({"name":p.name,"stamp":p.stamp})).collect::<Vec<_>>()})
}

#[test]
fn an_interrupted_legacy_preferences_commit_can_only_recover_to_pending() {
    let f = Fixture::new();
    let zip = weather("1.0.0");
    let mut batch = defaults::Batch::new(storage::unique());
    batch.offer(&f.home, &f.bundled, NAME, &zip).unwrap();
    let commit = || batch.commit(&f.home, &f.bundled, |_| Ok(zip.clone()));
    commit().unwrap();
    let stamp = f.plugin().stamp;
    let area = Area::new(&f.home, &f.bundled, false).unwrap();
    let interrupted = || {
        storage::write(
            &area.state.join("defaults.json"),
            &serde_json::to_vec(&batch).unwrap(),
        )
        .unwrap();
        fs::remove_file(area.state.join("activated")).unwrap();
    };
    interrupted();
    save_prefs(&f.home, &BTreeMap::from([(NAME.into(), stamp.clone())])).unwrap();
    commit().unwrap();
    assert!(!f.plugin().enabled);
    assert_eq!(prefs(&f.home).unwrap()[NAME], execution::pending(&stamp));
    interrupted();
    f.toggle(false);
    assert!(commit().is_err());
    assert_eq!(prefs(&f.home).unwrap()[NAME], "off");
}

#[test]
fn staying_disabled_cannot_retire_a_newly_activated_installation() {
    let f = Fixture::new();
    seed(&f, "1.0.0");
    let catalog = Catalog::load(&f.home, &f.bundled, None).unwrap();
    let item = &proposal(&catalog)["items"][0];
    let decline = execution::Proposal::decline(&catalog, item).unwrap();
    f.toggle(true);
    assert!(decline.apply(&catalog, &f.home, &f.bundled).is_err());
    assert!(f.plugin().enabled);
    seed(&f, "2.0.0");
    let next = Catalog::load(&f.home, &f.bundled, None).unwrap();
    assert!(execution::Proposal::decline(&next, item).is_err());
    let updated = &proposal(&next)["items"][0];
    execution::Proposal::decline(&next, updated)
        .unwrap()
        .apply(&next, &f.home, &f.bundled)
        .unwrap();
    assert_eq!(prefs(&f.home).unwrap()[NAME], "off");
    seed(&f, "3.0.0");
    assert!(!f.plugin().enabled);
    assert!(f.plugin().pending_review.is_none());
}

#[test]
fn review_only_accepts_declared_revisions_and_commits_the_entire_selection_once() {
    let f = Fixture::new();
    seed(&f, "1.0.0");
    sync_default(
        &f.home,
        &f.bundled,
        "rmt-macro",
        &default_ui("1.0.0", "example"),
    )
    .unwrap();
    let load = || Catalog::load(&f.home, &f.bundled, None).unwrap();
    let current = load();
    assert_eq!(current.plugins.len(), 2);
    let selection = proposal(&current);
    let before = prefs(&f.home).unwrap();
    let item = &selection["items"][0];
    for bad in [
        json!({"items":[]}),
        json!({"items":[item,item]}),
        json!({"items":[{"name":NAME,"stamp":"a".repeat(64)}]}),
        json!({"items":[item],"approved":true}),
        json!({"items":[{"name":item["name"],"stamp":item["stamp"],"background":false}]}),
    ] {
        assert!(execution::Proposal::review(&current, &bad).is_err());
    }
    let select = || execution::Proposal::review(&current, &selection).unwrap();
    drop(select());
    assert_eq!(prefs(&f.home).unwrap(), before);
    let approval = select();
    let replay = select();
    approval.apply(&current, &f.home, &f.bundled).unwrap();
    let allowed = load();
    assert!(
        allowed
            .plugins
            .iter()
            .all(|p| p.enabled && p.pending_review.is_none())
    );
    let after = prefs(&f.home).unwrap();
    for p in allowed.plugins {
        assert_eq!(after[&p.name], p.execution_receipt());
        assert_ne!(after[&p.name], p.stamp);
    }
    assert!(replay.apply(&current, &f.home, &f.bundled).is_err());
    assert_eq!(after, prefs(&f.home).unwrap());
}

#[test]
fn editing_one_package_or_changing_one_preference_cancels_the_entire_review() {
    for edit in [true, false] {
        let f = Fixture::new();
        seed(&f, "1.0.0");
        sync_default(
            &f.home,
            &f.bundled,
            "rmt-macro",
            &default_ui("1.0.0", "initial"),
        )
        .unwrap();
        let load = || Catalog::load(&f.home, &f.bundled, None).unwrap();
        let catalog = load();
        let selection = proposal(&catalog);
        let approval = execution::Proposal::review(&catalog, &selection).unwrap();
        if edit {
            fs::write(f.home.join("plugins/rmt-macro/main.js"), "changed").unwrap();
        } else {
            let mut settings = prefs(&f.home).unwrap();
            settings.insert("rmt-macro".into(), "off".into());
            save_prefs(&f.home, &settings).unwrap();
        }
        let expected = prefs(&f.home).unwrap();
        assert!(approval.apply(&catalog, &f.home, &f.bundled).is_err());
        assert_eq!(prefs(&f.home).unwrap(), expected);
        let latest = load();
        assert!(latest.plugins.iter().all(|p| !p.enabled));
        assert!(execution::Proposal::review(&latest, &proposal(&latest)).is_err());
    }
}

#[test]
fn a_foreground_receipt_cannot_cover_background_startup_or_process_inputs() {
    let f = Fixture::new();
    seed(&f, "1.0.0");
    let p = f.plugin();
    assert_eq!(p.pending_review, Some(execution::Review::Proposed));
    save_prefs(
        &f.home,
        &BTreeMap::from([(NAME.into(), format!("run.v1/{}", p.stamp))]),
    )
    .unwrap();
    assert!(!f.plugin().enabled);
    assert!(validate_runtime_entry(&p.root, NAME, &p.stamp, &f.home).is_err());
    f.toggle(true);
    assert!(f.plugin().enabled);
    assert!(validate_runtime_entry(&p.root, NAME, &p.stamp, &f.home).is_ok());
}
