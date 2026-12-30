use super::*;

pub(crate) const ID: &str = "723ab9cf-0e6d-4ced-92e6-b028024370a2";
const OP1: &str = "5c5ed752-0e6d-4ced-92e6-b028024370a2";
const OP2: &str = "ec2fd275-0e6d-4ced-92e6-b028024370a2";
const OP3: &str = "848ec275-0e6d-4ced-92e6-b028024370a2";
struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        let root = std::env::temp_dir().join(storage::unique());
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn store(&self) -> Store {
        Store::new(self.0.clone(), "one".into())
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sample() -> Value {
    json!({"operationId":OP1,"revision":"","profile":{"id":ID,"label":"测试","base":"http://127.0.0.1:8123/v1",
    "models":[{"name":"small","images":false,"tools":false},{"name":"large","images":true,"tools":true}],
    "defaultModel":"small","enabled":true},"credential":{"mode":"none"},"primary":true})
}
fn save(store: &Store, p: Value) -> Result<Value, String> {
    store.change("save", p, |_, _| Ok(()))
}
fn first(store: &Store) -> Target {
    serde_json::from_value(store.targets().unwrap()["targets"][0]["target"].clone()).unwrap()
}

#[test]
fn connections_have_pinned_targets_and_separate_personal_preferences() {
    let home = Home::new();
    let store = home.store();
    assert!(
        store.targets().unwrap()["targets"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let mut edit = sample();
    let before = save(&store, edit.clone()).unwrap();
    let target = first(&store);
    assert_eq!(target.model, "small");
    assert!(!target.images);
    assert!(store.resolve(&target).is_ok());
    assert_eq!(first(&home.store()), target);
    assert!(save(&store, edit.clone()).is_err());
    edit["operationId"] = json!(OP2);
    edit["credential"] = json!({"mode":"keep"});
    edit["profile"]["label"] = json!("只改显示");
    edit["profile"]["defaultModel"] = json!("large");
    assert!(save(&store, edit.clone()).is_err());
    edit["operationId"] = json!(OP3);
    edit["revision"] = before["revision"].clone();
    save(&store, edit).unwrap();
    assert!(store.resolve(&target).is_ok());
    let selected = store.targets().unwrap();
    assert_eq!(selected["targets"][1]["primary"], true);
    assert_eq!(selected["targets"][1]["label"], "只改显示");
    let receipt = store.status(&json!({"operationId":OP1})).unwrap();
    assert_eq!(receipt["state"], "committed");
    assert_eq!(receipt["current"], false);
    assert_eq!(
        store.status(&json!({"operationId":OP2})).unwrap()["state"],
        "failed"
    );
    assert!(
        Store::new(home.0.clone(), "new-home".into())
            .resolve(&target)
            .is_err()
    );
}

#[test]
fn an_endpoint_edit_needs_a_fresh_key_decision_and_cannot_use_an_old_preview() {
    let home = Home::new();
    let store = home.store();
    let mut edit = sample();
    let saved = save(&store, edit.clone()).unwrap();
    let target = first(&store);
    edit["profile"]["base"] = json!("http://localhost:8123/v1");
    edit["credential"] = json!({"mode":"keep"});
    edit["revision"] = saved["revision"].clone();
    edit["operationId"] = json!(OP2);
    assert!(save(&store, edit.clone()).is_err());
    edit["operationId"] = json!(OP3);
    edit["credential"] = json!({"mode":"none"});
    save(&store, edit).unwrap();
    assert!(store.resolve(&target).is_err());
    assert_ne!(first(&store).recipient, target.recipient);
}

#[cfg(windows)]
#[test]
fn same_endpoint_and_model_with_a_different_account_invalidates_the_recipient_and_old_selection() {
    let home = Home::new();
    let store = home.store();
    let mut edit = sample();
    edit["credential"] = json!({"mode":"replace","value":"synthetic-first"});
    let saved = save(&store, edit.clone()).unwrap();
    let first_account = first(&store);
    assert_eq!(store.resolve(&first_account).unwrap(), "synthetic-first");
    edit["revision"] = saved["revision"].clone();
    edit["operationId"] = json!(OP2);
    edit["credential"] = json!({"mode":"replace","value":"synthetic-second"});
    let saved = save(&store, edit).unwrap();
    let other = first(&store);
    assert_ne!(first_account.recipient, other.recipient);
    assert_eq!(first_account.base, other.base);
    assert_eq!(first_account.model, other.model);
    assert!(store.resolve(&first_account).is_err());
    assert_eq!(store.resolve(&other).unwrap(), "synthetic-second");
    for doc in [
        store.catalog().unwrap(),
        store.targets().unwrap(),
        saved,
        store.status(&json!({"operationId":OP2})).unwrap(),
    ] {
        assert!(!doc.to_string().contains("synthetic"));
        assert!(!doc.to_string().contains("protectedKey"));
    }
    for entry in fs::read_dir(&home.0)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_file())
    {
        let bytes = fs::read(entry.path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("synthetic"));
    }
}

#[test]
fn removal_reviews_the_actual_change_and_damaged_data_is_never_overwritten() {
    let home = Home::new();
    let store = home.store();
    let doc = save(&store, sample()).unwrap();
    let old = first(&store);
    let remove = |op| json!({"operationId":op,"revision":doc["revision"],"id":ID});
    let refusal = store.change("remove", remove(OP2), |targets, _| {
        assert!(targets.is_empty());
        Err("尚有请求".into())
    });
    assert_eq!(refusal.unwrap_err(), "尚有请求");
    assert!(store.resolve(&old).is_ok());
    store.change("remove", remove(OP3), |_, _| Ok(())).unwrap();
    assert!(store.resolve(&old).is_err());
    let path = store.document(BOOK).unwrap();
    let raw = b"{bad connection";
    fs::write(&path, raw).unwrap();
    assert!(store.catalog().is_err());
    assert!(save(&store, sample()).is_err());
    assert_eq!(fs::read(path).unwrap(), raw);
}

#[test]
fn editing_one_model_only_invalidates_its_selection_even_if_undone() {
    let home = Home::new();
    let store = home.store();
    let mut edit = sample();
    let saved = save(&store, edit.clone()).unwrap();
    let original = first(&store);
    let other: Target =
        serde_json::from_value(store.targets().unwrap()["targets"][1]["target"].clone()).unwrap();
    edit["profile"]["models"][1]["tools"] = json!(false);
    edit["credential"] = json!({"mode":"keep"});
    edit["operationId"] = json!(OP2);
    edit["revision"] = saved["revision"].clone();
    let updated = save(&store, edit.clone()).unwrap();
    assert!(store.resolve(&original).is_ok());
    assert!(store.resolve(&other).is_err());
    edit["profile"]["models"][1]["tools"] = json!(true);
    edit["operationId"] = json!(OP3);
    edit["revision"] = updated["revision"].clone();
    save(&store, edit).unwrap();
    assert!(store.resolve(&original).is_ok());
    assert!(store.resolve(&other).is_err());
}

#[test]
fn profile_and_generation_cannot_both_accept_the_same_write_id() {
    let home = Home::new();
    let store = home.store();
    save(&store, sample()).unwrap();
    let requests = crate::submissions::Submissions(&store);
    assert!(requests.reserve(OP1).is_err());
    requests.reserve(OP2).unwrap();
    let mut edit = sample();
    edit["operationId"] = json!(OP2);
    edit["revision"] = store.catalog().unwrap()["revision"].clone();
    assert!(save(&store, edit).is_err());
}
