use super::*;
use crate::plugins::{
    Publication as Published,
    erasure::{self, Erasure},
};
use std::sync::Arc;

fn publish(f: &Fixture, publisher: &Publisher) -> Arc<Published> {
    publisher
        .commit(
            Catalog::load(&f.home, &f.bundled, None).unwrap(),
            true,
            |_| Ok(()),
        )
        .unwrap()
}

fn install(f: &Fixture, version: &str) -> Plugin {
    let zip = service_zip(service_doc("forecast", "weather", version, "local"));
    f.install(&zip, false).unwrap();
    let p = f.plugin();
    p.owner.prepare_tools().unwrap();
    fs::write(p.owner.tools().join("private"), b"private weather data").unwrap();
    p
}

fn subject(p: &Plugin) -> Value {
    json!({"name":p.name,"owner":p.owner.location().file_name().unwrap().to_str().unwrap()})
}
fn plan(c: &Published, params: &Value) -> Value {
    c.storage_request("plugins.storage.erasePreview", params)
        .unwrap()
}

#[test]
fn recovering_an_interrupted_update_never_undoes_a_completed_clear() {
    let f = Fixture::new();
    let (_, writer) = Directory::open(&f.home);
    let old = install(&f, "1.0.0");
    let catalog = publish(&f, &writer);
    let offer = plan(&catalog, &subject(&old));
    Erasure::review(&catalog, &offer)
        .unwrap()
        .apply(&catalog)
        .unwrap();
    assert!(!old.owner.location().exists());
    let _ = interrupted_update(&f, &old, false);
    recover(&f.home, &f.bundled).unwrap();
    let restored = f.plugin();
    assert!(!restored.enabled);
    assert_eq!(restored.owner, old.owner);
    assert!(!old.owner.location().exists());
    assert_eq!(
        erasure::last_clear(old.owner.location()).unwrap().unwrap(),
        offer["operation"]
    );
}

#[test]
fn confirmation_is_separate_from_ordinary_workspace_calls_and_cannot_retire_live_data() {
    let f = Fixture::new();
    let (_, writer) = Directory::open(&f.home);
    let p = install(&f, "1.0.0");
    let c = publish(&f, &writer);
    let item = subject(&p);
    let offer = plan(&c, &item);
    let approval = Erasure::review(&c, &offer).unwrap();
    assert!(!approval.text().contains("private weather data"));
    assert!(approval.text().contains("forecast"));
    assert!(approval.text().contains("资料来源　当前安装"));
    assert!(c.workspace("plugins.storage.erasePreview", &item).is_err());
    assert!(c.storage_request("plugins.storage.erase", &offer).is_err());
    let interrupted = approval.apply_guarded(&c, || Err::<(), _>("closed".to_owned()));
    assert_eq!(interrupted.unwrap_err(), "closed");
    assert!(erasure::last_clear(p.owner.location()).unwrap().is_none());
    for field in ["name", "owner", "operation", "digest", "stamp"] {
        let mut forged = offer.clone();
        forged[field] = json!("../other");
        assert!(Erasure::review(&c, &forged).is_err(), "{field}");
    }
    f.toggle(true);
    let live = publish(&f, &writer);
    assert!(
        live.storage_request("plugins.storage.erasePreview", &item)
            .is_err()
    );
    assert!(approval.apply(&live).is_err());
    assert!(approval.apply(&c).is_err());
    assert!(p.owner.tools().join("private").exists());
}

#[test]
fn changing_a_file_after_review_refuses_the_entire_clear_even_if_size_matches() {
    let f = Fixture::new();
    let (_, writer) = Directory::open(&f.home);
    let p = install(&f, "1.0.0");
    let c = publish(&f, &writer);
    let item = subject(&p);
    let approval = Erasure::review(&c, &plan(&c, &item)).unwrap();
    let path = p.owner.tools().join("private");
    fs::write(&path, b"private weather DATA").unwrap();
    assert!(approval.apply(&c).is_err());
    assert_eq!(fs::read(path).unwrap(), b"private weather DATA");
    assert!(erasure::last_clear(p.owner.location()).unwrap().is_none());
}

#[test]
fn removing_an_installation_retains_an_independently_clearable_owner() {
    let f = Fixture::new();
    let (_, writer) = Directory::open(&f.home);
    let p = install(&f, "1.0.0");
    let item = subject(&p);
    let original = publish(&f, &writer);
    let old = Erasure::review(&original, &plan(&original, &item)).unwrap();
    uninstall(&f.home, &f.bundled, &p.name, &p.stamp).unwrap();
    let c = publish(&f, &writer);
    assert!(old.apply(&c).is_err());
    let list = c
        .storage_request("plugins.storage.retained", &json!({}))
        .unwrap();
    assert_eq!(list["items"][0]["owner"], item["owner"]);
    let offer = plan(&c, &item);
    let approved = Erasure::review(&c, &offer).unwrap();
    assert!(approved.text().contains("资料来源　已卸载"));
    let receipt = approved.apply(&c).unwrap();
    assert_eq!(receipt["state"], "complete");
    assert!(!p.owner.location().exists());
    assert_eq!(
        erasure::last_clear(p.owner.location()).unwrap().unwrap(),
        offer["operation"]
    );
    let replacement = install(&f, "2.0.0");
    assert_ne!(replacement.owner.location(), p.owner.location());
    let current = publish(&f, &writer);
    let query = json!({"name":p.name,"owner":item["owner"],"operation":offer["operation"]});
    assert_eq!(
        current
            .storage_request("plugins.storage.eraseReceipt", &query)
            .unwrap(),
        receipt
    );
    assert_eq!(approved.apply(&current).unwrap(), receipt);
    assert!(replacement.owner.tools().join("private").exists());
    assert_eq!(prefs(&f.home).unwrap()["forecast"], "off");
}

#[test]
fn interrupted_retirement_blocks_reactivation_until_the_same_operation_finishes() {
    let f = Fixture::new();
    let (_, writer) = Directory::open(&f.home);
    let p = install(&f, "1.0.0");
    let c = publish(&f, &writer);
    let item = subject(&p);
    let offer = plan(&c, &item);
    Erasure::review(&c, &offer).unwrap().stop_after_commit(&c);
    let cold = publish(&f, &writer);
    assert!(cold.plugins[0].assessment.problem.is_some());
    assert!(p.owner.prepare_tools().is_err());
    let enable = Change {
        name: p.name.clone(),
        stamp: p.stamp.clone(),
        enabled: true,
        allow_frontend: None,
        allow_services: None,
        wait_id: None,
    };
    assert!(Catalog::load(&f.home, &f.bundled, Some(enable)).is_err());
    assert_eq!(prefs(&f.home).unwrap()["forecast"], "off");
    let mut query = item;
    query["operation"] = json!("a".repeat(64));
    assert!(
        cold.storage_request("plugins.storage.resumeErase", &query)
            .is_err()
    );
    assert!(p.owner.tools().join("private").exists());
    query["operation"] = offer["operation"].clone();
    let result = cold
        .storage_request("plugins.storage.resumeErase", &query)
        .unwrap();
    assert_eq!(result["state"], "complete");
    let current = publish(&f, &writer);
    assert!(current.plugins[0].assessment.problem.is_none());
    assert!(!current.plugins[0].enabled);
    assert!(!p.owner.location().exists());
    f.toggle(true);
    assert!(f.plugin().enabled);
    assert!(!p.owner.tools().join("private").exists());
}

#[test]
fn a_second_installation_cannot_present_an_old_store_as_current() {
    let f = Fixture::new();
    let (_, writer) = Directory::open(&f.home);
    let old = install(&f, "1.0.0");
    uninstall(&f.home, &f.bundled, &old.name, &old.stamp).unwrap();
    let current = install(&f, "2.0.0");
    let c = publish(&f, &writer);
    let offer = plan(&c, &subject(&old));
    let approval = Erasure::review(&c, &offer).unwrap();
    assert!(approval.text().contains("资料来源　其他安装"));
    assert!(approval.text().contains(&current.stamp));
    approval.apply(&c).unwrap();
    assert!(!old.owner.location().exists());
    assert!(current.owner.tools().join("private").exists());
}
