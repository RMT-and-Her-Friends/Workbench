use super::*;
use crate::plugins::workspace_data::Transfer;
use std::sync::Arc;

fn page(version: &str, permissions: Value) -> Vec<u8> {
    zip(
        json!({"$schema":SCHEMA,"name":"demo","version":version,
      "extensions":{"local.rmt.workbench":{"frontend":{"api":1,"permissions":permissions}}}}),
        &[("main.js", "export function activate(){}")],
    )
}

fn publish(f: &Fixture, publisher: &Publisher) -> Arc<crate::plugins::Publication> {
    publisher
        .commit(
            Catalog::load(&f.home, &f.bundled, None).unwrap(),
            true,
            |_| Ok(()),
        )
        .unwrap()
}

fn caller(publication: &crate::plugins::Publication) -> Value {
    let p = &publication.plugins[0];
    let a = publication.activation(&p.name, &p.stamp).unwrap();
    json!({"caller":p.name,"stamp":p.stamp,"callerActivation":a.id()})
}

fn setup() -> (Fixture, Publisher, Arc<crate::plugins::Publication>) {
    let f = Fixture::new();
    f.install(&page("1.0.0", json!(["storage", "configuration"])), false)
        .unwrap();
    f.toggle(true);
    let (_, publisher) = Directory::open(&f.home);
    let live = publish(&f, &publisher);
    (f, publisher, live)
}

fn save(live: &crate::plugins::Publication, kind: &str, key: &str, value: Value) -> Value {
    let mut caller = caller(live);
    let snapshot = live.workspace("plugins.storage", &caller).unwrap();
    caller["change"] =
        json!({"op":"set","kind":kind,"key":key,"value":value,"expected":snapshot["revision"]});
    live.workspace("plugins.storage.write", &caller).unwrap();
    caller
}

fn target(live: &crate::plugins::Publication) -> Value {
    json!({"name":"demo","stamp":live.plugins[0].stamp})
}

#[test]
fn workspace_storage_rejects_stale_pages_scopes_and_old_activations() {
    let (f, publisher, live) = setup();
    let mut bad = caller(&live);
    bad.as_object_mut().unwrap().remove("callerActivation");
    assert!(live.workspace("plugins.storage", &bad).is_err());
    let mut stale = save(&live, "storage", "draft", json!(["original"]));
    save(&live, "configuration", "size", json!(2));
    stale["change"]["value"] = json!("obsolete");
    assert!(live.workspace("plugins.storage.write", &stale).is_err());
    assert_eq!(
        live.workspace("plugins.storage", &stale).unwrap()["storage"],
        json!([["draft", ["original"]]])
    );
    f.toggle(false);
    publish(&f, &publisher);
    assert!(live.workspace("plugins.storage", &stale).is_err());
    f.toggle(true);
    let current = publish(&f, &publisher);
    assert!(current.workspace("plugins.storage", &stale).is_err());
    assert_eq!(
        current
            .workspace("plugins.storage", &caller(&current))
            .unwrap()["configuration"],
        json!([["size", 2]])
    );
}

#[test]
fn workspace_transfer_requires_a_disabled_exact_target_and_skips_current_values_and_ungranted_categories()
 {
    let (f, publisher, live) = setup();
    save(&live, "storage", "draft", json!("private"));
    save(&live, "storage", "theme", json!("old"));
    save(&live, "configuration", "hidden", json!(true));
    let original = live.plugins[0].owner.location().join("workspace.json");
    let bytes = fs::read(&original).unwrap();
    f.toggle(false);
    f.install(&page("1.1.0", json!(["storage"])), false)
        .unwrap();
    f.toggle(true);
    let new = publish(&f, &publisher);
    let mut req = caller(&new);
    let snapshot = new.workspace("plugins.storage", &req).unwrap();
    assert_eq!(snapshot["storage"], json!([]));
    assert!(snapshot.get("configuration").is_none());
    req["change"] = json!({"op":"set","kind":"configuration","key":"private","value":true,"expected":snapshot["revision"]});
    assert!(new.workspace("plugins.storage.write", &req).is_err());
    assert!(
        new.workspace("plugins.storage.sources", &target(&new))
            .is_err()
    );
    save(&new, "storage", "theme", json!("new"));
    f.toggle(false);
    let disabled = publish(&f, &publisher);
    let mut transfer = target(&disabled);
    let sources = disabled
        .workspace("plugins.storage.sources", &transfer)
        .unwrap();
    assert!(!sources.to_string().contains("private"));
    assert_eq!(sources["offers"][0]["storage"], 1);
    assert_eq!(sources["offers"][0]["configuration"], 0);
    transfer["offer"] = sources["offers"][0].clone();
    let proposal = Transfer::review(&disabled, &transfer).unwrap();
    fs::write(&original, b"{}").unwrap();
    assert!(proposal.apply(&disabled).is_err());
    fs::write(&original, &bytes).unwrap();
    let result = proposal.apply(&disabled).unwrap();
    assert_eq!(proposal.apply(&disabled).unwrap(), result);
    assert_eq!(fs::read(&original).unwrap(), bytes);
    f.toggle(true);
    let current = publish(&f, &publisher);
    assert!(proposal.apply(&current).is_err());
    let got = current
        .workspace("plugins.storage", &caller(&current))
        .unwrap();
    assert_eq!(
        got["storage"],
        json!([["draft", "private"], ["theme", "new"]])
    );
    assert!(got.get("configuration").is_none());
}

#[test]
fn importing_a_browser_snapshot_binds_its_exact_contents_and_does_not_revive_a_deleted_draft() {
    let (f, publisher, _) = setup();
    f.toggle(false);
    let disabled = publish(&f, &publisher);
    let mut request = target(&disabled);
    request["legacy"] = json!({"storage":[["draft","first"]],"configuration":[],"unreadable":1});
    let preview = disabled
        .workspace("plugins.storage.sources", &request)
        .unwrap();
    assert_eq!(preview["offers"][0]["unreadable"], 1);
    request["offer"] = preview["offers"][0].clone();
    let original = Transfer::review(&disabled, &request).unwrap();
    request["legacy"]["storage"][0][1] = json!("swapped");
    assert!(
        Transfer::review(&disabled, &request)
            .and_then(|p| p.apply(&disabled))
            .is_err()
    );
    let result = original.apply(&disabled).unwrap();
    f.toggle(true);
    let live = publish(&f, &publisher);
    let mut delete = caller(&live);
    let snapshot = live.workspace("plugins.storage", &delete).unwrap();
    delete["change"] =
        json!({"op":"delete","kind":"storage","key":"draft","expected":snapshot["revision"]});
    live.workspace("plugins.storage.write", &delete).unwrap();
    f.toggle(false);
    let again = publish(&f, &publisher);
    assert_eq!(original.apply(&again).unwrap(), result);
    request["operation"] = result["operation"].clone();
    assert_eq!(
        again
            .workspace("plugins.storage.receipt", &request)
            .unwrap(),
        result
    );
    request["legacy"]["storage"][0][1] = json!("first");
    assert_eq!(
        again
            .workspace("plugins.storage.sources", &request)
            .unwrap()["offers"],
        json!([])
    );
    f.toggle(true);
    let live = publish(&f, &publisher);
    assert_eq!(
        live.workspace("plugins.storage", &caller(&live)).unwrap()["storage"],
        json!([])
    );
}

#[test]
fn a_cleared_workspace_cannot_replay_an_earlier_transfer_or_its_receipt() {
    use crate::plugins::erasure::Erasure;
    let (f, publisher, _) = setup();
    f.toggle(false);
    let c = publish(&f, &publisher);
    let mut request = target(&c);
    request["legacy"] = json!({"storage":[["draft","old note"]],"configuration":[],"unreadable":0});
    let offers = c
        .storage_request("plugins.storage.sources", &request)
        .unwrap();
    request["offer"] = offers["offers"][0].clone();
    let historic = Transfer::review(&c, &request).unwrap();
    let first = historic.apply(&c).unwrap();
    let p = &c.plugins[0];
    let item =
        json!({"name":p.name,"owner":p.owner.location().file_name().unwrap().to_str().unwrap()});
    let offer = c
        .storage_request("plugins.storage.erasePreview", &item)
        .unwrap();
    Erasure::review(&c, &offer).unwrap().apply(&c).unwrap();
    assert!(
        historic.apply(&c).is_err(),
        "an old import must not repopulate the store"
    );
    assert!(!p.owner.location().join("workspace.json").exists());
    let fresh = c
        .storage_request("plugins.storage.sources", &request)
        .unwrap();
    assert_ne!(
        fresh["offers"][0]["destination"],
        request["offer"]["destination"]
    );
    request["offer"] = fresh["offers"][0].clone();
    let second = Transfer::review(&c, &request).unwrap().apply(&c).unwrap();
    assert_ne!(first["operation"], second["operation"]);
    request["operation"] = first["operation"].clone();
    assert!(
        c.storage_request("plugins.storage.receipt", &request)
            .unwrap()
            .is_null()
    );
    assert!(historic.apply(&c).is_err());
}

#[test]
fn damaged_and_future_records_are_never_treated_as_empty() {
    let (_f, _publisher, live) = setup();
    let request = save(&live, "storage", "draft", json!("original"));
    let path = live.plugins[0].owner.location().join("workspace.json");
    let mut future: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    future["schema"] = json!(99);
    for damage in ["{".to_string(), future.to_string()] {
        fs::write(&path, &damage).unwrap();
        assert!(live.workspace("plugins.storage", &request).is_err());
        assert!(live.workspace("plugins.storage.write", &request).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), damage);
    }
}

#[test]
fn transfer_cannot_overwrite_an_edit_made_after_preview_or_reuse_a_stale_catalog() {
    let (f, publisher, _) = setup();
    f.toggle(false);
    let before = publish(&f, &publisher);
    let mut request = target(&before);
    request["legacy"] = json!({"storage":[["key","history"]],"configuration":[],"unreadable":0});
    let offers = before
        .workspace("plugins.storage.sources", &request)
        .unwrap();
    request["offer"] = offers["offers"][0].clone();
    let transfer = Transfer::review(&before, &request).unwrap();
    assert!(
        before
            .workspace("plugins.storage.transfer", &request)
            .is_err()
    );
    f.toggle(true);
    let edit = publish(&f, &publisher);
    assert!(transfer.apply(&before).is_err());
    assert!(
        !edit.plugins[0]
            .owner
            .location()
            .join("workspace.json")
            .exists()
    );
    save(&edit, "storage", "key", json!("new"));
    f.toggle(false);
    let later = publish(&f, &publisher);
    assert!(transfer.apply(&later).is_err());
    request["operation"] = request["offer"]["operation"].clone();
    assert!(
        later
            .workspace("plugins.storage.receipt", &request)
            .unwrap()
            .is_null()
    );
    assert_eq!(
        later
            .workspace("plugins.storage.sources", &request)
            .unwrap()["offers"],
        json!([])
    );
}

#[test]
fn linked_workspaces_are_never_overwritten_or_copied_into_a_new_install() {
    let (f, publisher, live) = setup();
    let request = save(&live, "storage", "draft", json!("retained"));
    let path = live.plugins[0].owner.location().join("workspace.json");
    let outside = f.root.join("other");
    fs::hard_link(&path, &outside).unwrap();
    let bytes = fs::read(&outside).unwrap();
    assert!(live.workspace("plugins.storage", &request).is_err());
    f.toggle(false);
    f.install(&page("2.0.0", json!(["storage"])), false)
        .unwrap();
    let other = publish(&f, &publisher);
    let sources = other
        .workspace("plugins.storage.sources", &target(&other))
        .unwrap();
    assert_eq!(sources["unavailable"], 1);
    assert_eq!(sources["offers"], json!([]));
    assert_eq!(fs::read(&outside).unwrap(), bytes);
}

#[test]
fn independent_draft_keys_survive_concurrent_workspace_writes() {
    let f = Fixture::new();
    let package = zip(
        json!({"$schema":SCHEMA,"name":"demo","version":"1.0.0",
      "extensions":{"local.rmt.workbench":{"frontend":{"api":1,"permissions":["storage"],"independentStorageKeys":true}}}}),
        &[("main.js", "export function activate(){}")],
    );
    f.install(&package, false).unwrap();
    f.toggle(true);
    let (_, publisher) = Directory::open(&f.home);
    let live = publish(&f, &publisher);
    let mut req = caller(&live);
    let snapshot = live.workspace("plugins.storage", &req).unwrap();
    for key in ["a", "b"] {
        req["change"] = json!({"op":"set","kind":"storage","key":key,"value":"同文","expected":snapshot["revision"],
            "entry":{"scope":snapshot["entryScope"],"before":[]}});
        live.workspace("plugins.storage.write", &req).unwrap();
    }
    assert_eq!(
        live.workspace("plugins.storage", &req).unwrap()["storage"],
        json!([["a", "同文"], ["b", "同文"]])
    );
}
