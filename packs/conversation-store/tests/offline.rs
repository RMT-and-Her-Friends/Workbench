use rmt_conversation_store::{Edit, Store};
use rmt_service_sdk::receipts::Write;
use serde_json::json;
use std::{env, fs};

#[test]
fn browse_and_search_without_connection_settings() {
    let root = env::temp_dir().join(format!(
        "offline-history-{}",
        rmt_runtime::storage::unique()
    ));
    fs::create_dir(&root).unwrap();
    let store = Store::new(root.clone());
    let id = "742cebc2-b0d5-4fb1-933a-3d4edecbbe3a";
    let chat = json!({"id":id,"title":"离线查阅","created":1,"updated":2,"messages":[{"role":"user","content":"历史问题"}]});
    store
        .write_record(&mut Write::default(), &chat, None, None, Edit::Admission)
        .unwrap();
    assert!(!root.join("settings.json").exists());
    fs::create_dir(root.join("settings.json")).unwrap();
    let reopened = Store::new(root.clone());
    let (items, skipped) = reopened.list(true).unwrap();
    assert_eq!((items.len(), skipped), (1, 0));
    assert_eq!(items[0]["id"], id);
    assert_eq!(reopened.search("历史问题", || false).unwrap(), json!([id]));
    assert_eq!(reopened.read(id).unwrap()["messages"], chat["messages"]);
    fs::remove_dir_all(root).unwrap();
}
