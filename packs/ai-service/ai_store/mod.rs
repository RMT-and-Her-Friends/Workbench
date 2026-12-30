//! Private to the desktop process. Only the public settings and chat records
//! cross the webview boundary, never the connection credentials.
use crate::{
    ai_transport::validate_base,
    domain::{STEP_INPUT_LIMIT, valid_id},
};
mod history;
mod recipient;
mod records;
use base64::prelude::*;
use records::read_chat;
pub(crate) use records::{CONFLICT, Edit};
use rmt_runtime::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

const LOCAL: &str = "http://127.0.0.1:11434/v1";
const SETTINGS_LIMIT: usize = 128 * 1024;
const CHAT_LIMIT: usize = 32 * 1024 * 1024;
const NOTICE_LIMIT: usize = 4096;

// Bound host-generated summaries before they enter the WebView's chat copy.
// The approval subject and tool arguments must never be silently truncated.
pub(crate) fn bound_notice(notice: &mut Value) {
    if let Value::String(text) = notice
        && text.len() > NOTICE_LIMIT
    {
        text.truncate(text.floor_char_boundary(NOTICE_LIMIT - '…'.len_utf8()));
        text.push('…');
    }
}

const BAD_SETTINGS: &str =
    "无法读取模型设置，请备份并移走数据目录下的 ai/settings.json 后重新设置。";
const BAD_KEY: &str =
    "无法解密已保存的 API 密钥。请核对服务地址，重新输入密钥或明确清除密钥后保存。";
const BAD_CHAT: &str = "会话文件损坏或格式不受支持，原文件已保留。";

#[derive(Clone)]
pub struct Store(PathBuf, String);

pub enum SettingsUpdate {
    Unchanged(Value),
    Applied(Value),
    NeedsConfirmation,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SavedSettings {
    base: String,
    model: String,
    protected_key: String,
}

struct Profile {
    base: String,
    model: String,
    key: Result<String, String>,
}

impl SavedSettings {
    fn key(&self) -> Result<String, String> {
        if self.protected_key.is_empty() {
            return Ok(String::new());
        }
        let blob = BASE64_STANDARD
            .decode(&self.protected_key)
            .map_err(|_| BAD_KEY)?;
        let plain = dpapi(&blob, &self.base, false).map_err(|_| BAD_KEY)?;
        let key = String::from_utf8(plain).map_err(|_| BAD_KEY)?;
        if key.is_empty() || !valid_key(&key) {
            return Err(BAD_KEY.into());
        }
        Ok(key)
    }
}

fn public_settings(base: &str, model: &str, has_key: bool) -> Value {
    json!({"base": base, "model": model, "hasKey": has_key})
}

fn valid_model(model: &str) -> bool {
    model.len() <= 1024 && !model.contains(char::is_control)
}

fn valid_key(key: &str) -> bool {
    key.len() <= 16 * 1024 && key.bytes().all(|b| b.is_ascii_graphic())
}

// Require both endpoint and model. A standalone key must never be forwarded
// to the default endpoint. Local services often need no key.
fn defaults(get: impl Fn(&str) -> Option<String>) -> (String, String, String) {
    if let Some(base) = get("RMT_INPUT_BASE_URL")
        && let Ok(base) = validate_base(base.trim())
        && let Some(model) = get("RMT_INPUT_MODEL")
        && !model.trim().is_empty()
        && valid_model(&model)
    {
        let key = get("RMT_INPUT_API_KEY").unwrap_or_default();
        if valid_key(&key) {
            return (base, model.trim().to_owned(), key);
        }
    }
    (LOCAL.into(), String::new(), String::new())
}

impl Store {
    #[cfg(test)]
    pub fn new(root: &Path) -> Self {
        Self::bound(root, &"a".repeat(64))
    }

    pub(crate) fn bound(root: &Path, storage_id: &str) -> Self {
        Self(root.join("ai"), storage_id.to_owned())
    }

    fn chats(&self) -> Result<PathBuf, String> {
        directory(&self.0)?;
        let chats = self.0.join("chats");
        directory(&chats)?;
        Ok(chats)
    }

    pub fn load(&self) -> Result<Value, String> {
        self.list(false)
    }

    pub fn history(&self) -> Result<Value, String> {
        self.list(true)
    }

    fn list(&self, summaries: bool) -> Result<Value, String> {
        let mut warnings = Vec::new();
        let settings = match self.profile() {
            Ok(profile) => {
                let has_key = match profile.key {
                    Ok(key) => !key.is_empty(),
                    Err(error) => {
                        warnings.push(error);
                        false
                    }
                };
                public_settings(&profile.base, &profile.model, has_key)
            }
            Err(error) => {
                warnings.push(error);
                public_settings(LOCAL, "", false)
            }
        };
        let mut chats = Vec::new();
        let mut skipped = 0;
        for entry in fs::read_dir(self.chats()?).map_err(|_| "无法读取会话目录。")? {
            let Ok(entry) = entry else {
                skipped += 1;
                continue;
            };
            let path = entry.path();
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.extension().is_some_and(|ext| ext == "json") && valid_id(id) {
                match if summaries {
                    self.summary(&path, id)
                } else {
                    read_chat(&path, id)
                } {
                    Ok(Some(chat)) => chats.push(chat),
                    Ok(None) => {}
                    Err(_) => skipped += 1,
                }
            }
        }
        if skipped != 0 {
            warnings.push(format!("有 {skipped} 条会话无法读取，原文件已保留。"));
        }
        chats.sort_by_key(|chat| std::cmp::Reverse(chat["updated"].as_u64()));
        let mut data = json!({"settings": settings});
        data["chats"] = Value::Array(chats);
        if !warnings.is_empty() {
            data["warning"] = Value::String(warnings.join(" "));
        }
        Ok(data)
    }

    fn profile(&self) -> Result<Profile, String> {
        directory(&self.0)?;
        let path = self.0.join("settings.json");
        if !exists(&path, false)? {
            let (base, model, key) = defaults(|name| env::var(name).ok());
            return Ok(Profile {
                base,
                model,
                key: Ok(key),
            });
        }
        let bytes = storage::read(&path, SETTINGS_LIMIT).map_err(|_| BAD_SETTINGS)?;
        let saved: SavedSettings = serde_json::from_slice(&bytes).map_err(|_| BAD_SETTINGS)?;
        if !valid_model(&saved.model) || validate_base(&saved.base).as_ref() != Ok(&saved.base) {
            return Err(BAD_SETTINGS.into());
        }
        let key = saved.key();
        Ok(Profile {
            base: saved.base,
            model: saved.model,
            key,
        })
    }

    pub fn connection(&self) -> Result<(String, String, String), String> {
        let profile = self.profile()?;
        Ok((profile.base, profile.model, profile.key?))
    }

    #[cfg(test)]
    pub fn configure(&self, params: &Value) -> Result<Value, String> {
        match self.update_settings(params, true)? {
            SettingsUpdate::Applied(settings) | SettingsUpdate::Unchanged(settings) => Ok(settings),
            SettingsUpdate::NeedsConfirmation => unreachable!(),
        }
    }

    pub fn update_settings(
        &self,
        params: &Value,
        allow_change: bool,
    ) -> Result<SettingsUpdate, String> {
        let base = validate_base(
            params["base"]
                .as_str()
                .ok_or("请填写模型服务地址。")?
                .trim(),
        )?;
        let model = params["model"].as_str().ok_or("模型名称无效。")?.trim();
        if !valid_model(model) {
            return Err("模型名称无效。".into());
        }
        let old = self.profile()?;
        let key = match params.get("key") {
            Some(value) => value
                .as_str()
                .filter(|s| valid_key(s))
                .ok_or("API 密钥格式无效。")?,
            None => {
                let saved = old.key.as_deref().map_err(|_| BAD_KEY)?;
                if base == old.base { saved } else { "" }
            }
        };
        // Compare the resolved connection, not the encrypted bytes. Re-entering
        // a saved key or normalizing a URL must not cancel unrelated requests.
        let unchanged = base == old.base && model == old.model && old.key.as_deref() == Ok(key);
        let path = self.0.join("settings.json");
        let settings = public_settings(&base, model, !key.is_empty());
        if unchanged && exists(&path, false)? {
            return Ok(SettingsUpdate::Unchanged(settings));
        }
        if !unchanged && !allow_change {
            return Ok(SettingsUpdate::NeedsConfirmation);
        }
        let protected_key = if key.is_empty() {
            String::new()
        } else {
            BASE64_STANDARD.encode(dpapi(key.as_bytes(), &base, true)?)
        };
        let saved = SavedSettings {
            base,
            model: model.to_owned(),
            protected_key,
        };
        let bytes = serde_json::to_vec_pretty(&saved).map_err(|_| "无法编码模型设置。")?;
        if bytes.len() > SETTINGS_LIMIT {
            return Err("模型设置过大。".into());
        }
        if old.key.is_err() {
            // An explicit replacement may repair an unreadable key only after
            // preserving the original, e.g. when migrating Windows profiles.
            let previous = storage::read(&path, SETTINGS_LIMIT).map_err(|_| BAD_SETTINGS)?;
            let backup = self.0.join(format!("settings.{}.bak", storage::unique()));
            storage::write(&backup, &previous).map_err(|_| "无法备份原模型设置，未保存更改。")?;
        }
        storage::write(&path, &bytes).map_err(|_| "无法保存模型设置。")?;
        // Persist environment defaults on the first explicit save.
        Ok(if unchanged {
            SettingsUpdate::Unchanged(settings)
        } else {
            SettingsUpdate::Applied(settings)
        })
    }
}

fn valid_chat(chat: &Value, id: &str) -> bool {
    let millis = |v: &Value| v.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991);
    chat.as_object().is_some_and(|fields| fields.len() == 5)
        && chat["id"] == id
        && chat["title"]
            .as_str()
            .is_some_and(|s| s.chars().count() <= 80)
        && millis(&chat["created"])
        && millis(&chat["updated"])
        && chat["messages"]
            .as_array()
            .is_some_and(|messages| messages.iter().all(valid_message))
}

// Only presentation data survives a restart. Approval tickets, raw tool
// results and the model's original requests must never be replayed.
fn valid_steps(value: &Value) -> bool {
    let Some(steps) = value.as_array() else {
        return false;
    };
    let mut round = 0;
    steps.len() <= crate::ai_agent::MAX_CALLS
        && steps.iter().enumerate().all(|(i, step)| {
            let Some(current) = step["round"].as_u64() else {
                return false;
            };
            if current == 0
                || current > crate::ai_agent::MAX_ROUNDS as u64
                || current < round
                || current > round + 1
            {
                return false;
            }
            round = current;
            step.as_object().is_some_and(|fields| fields.len() == 6)
                && step["seq"].as_u64() == Some(i as u64 + 1)
                && step["name"].as_str().is_some_and(|n| {
                    !n.is_empty()
                        && n.len() <= 64
                        && n.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                })
                && step["input"]
                    .as_str()
                    .is_some_and(|s| s.len() <= STEP_INPUT_LIMIT)
                && step["output"]
                    .as_str()
                    .is_some_and(|s| s.len() <= NOTICE_LIMIT)
                && matches!(
                    step["state"].as_str(),
                    Some(
                        "queued"
                            | "approval"
                            | "running"
                            | "success"
                            | "error"
                            | "denied"
                            | "stopped"
                    )
                )
        })
}

fn valid_message(message: &Value) -> bool {
    let Some(fields) = message.as_object() else {
        return false;
    };
    let Some(text) = message["content"].as_str() else {
        return false;
    };
    match message["role"].as_str() {
        Some("user") => fields.len() == 2 && !text.trim().is_empty(),
        Some("assistant") => {
            fields.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "role" | "content" | "model" | "error" | "status" | "steps" | "interrupted"
                )
            }) && fields
                .get("model")
                .is_none_or(|m| m.as_str().is_some_and(valid_model))
                && fields
                    .get("error")
                    .is_none_or(|e| e.as_str().is_some_and(|s| s.len() <= NOTICE_LIMIT))
                && fields.get("interrupted").is_none_or(|old| {
                    message["status"] == "done"
                        && old["role"] == "assistant"
                        && old["status"] != "done"
                        && old.get("steps").is_none()
                        && old.get("interrupted").is_none()
                        && valid_message(old)
                })
                && fields.get("steps").is_none_or(valid_steps)
                && fields.get("status").is_none_or(|s| {
                    matches!(s.as_str(), Some("streaming" | "stopped" | "error" | "done"))
                })
        }
        _ => false,
    }
}

// Check each component below the session's canonical root before opening it.
fn exists(path: &Path, directory: bool) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err("无法访问本地 AI 数据。".into()),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err("本地 AI 数据路径不能使用重解析点。".into());
        }
    }
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err("本地 AI 数据路径无效。".into());
    }
    Ok(true)
}

fn directory(path: &Path) -> Result<(), String> {
    if !exists(path, true)? {
        if let Err(e) = fs::create_dir(path)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err("无法创建本地 AI 数据目录。".into());
        }
        if !exists(path, true)? {
            return Err("无法访问本地 AI 数据目录。".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn dpapi(input: &[u8], base: &str, protect: bool) -> Result<Vec<u8>, String> {
    use windows::Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let blob = |bytes: &[u8]| CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let data = blob(input);
    // Bind the key to the normalized endpoint, even if settings.json is edited
    // outside the app. Omitting CRYPTPROTECT_LOCAL_MACHINE scopes it to the user.
    let entropy = blob(base.as_bytes());
    let mut out = CRYPT_INTEGER_BLOB::default();
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: DPAPI only reads both bounded inputs. On success it allocates
    // the output with LocalAlloc, so copy it and release it with LocalFree.
    unsafe {
        if protect {
            CryptProtectData(&data, None, Some(&entropy), None, None, flags, &mut out)
                .map_err(|_| "无法使用 Windows 保护 API 密钥，设置未保存。")?;
        } else {
            CryptUnprotectData(&data, None, Some(&entropy), None, None, flags, &mut out)
                .map_err(|_| BAD_KEY)?;
        }
        if out.pbData.is_null() {
            return Err(BAD_SETTINGS.into());
        }
        let bytes = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let result = bytes.to_vec();
        for byte in bytes {
            std::ptr::write_volatile(byte, 0);
        }
        let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(result)
    }
}

#[cfg(not(windows))]
fn dpapi(_: &[u8], _: &str, _: bool) -> Result<Vec<u8>, String> {
    Err("当前系统不支持 Windows 用户密钥保护，无法保存或读取 API 密钥。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "723ab9cf-0e6d-4ced-92e6-b028024370a2";
    const B: &str = "5c5ed752-210c-4773-9865-472c7dd2d907";

    fn isolated(test: impl FnOnce(&Store)) {
        let root = env::temp_dir().join(format!("rmt-ai-{}", storage::unique()));
        fs::create_dir(&root).unwrap();
        test(&Store::new(&root));
        fs::remove_dir_all(root).unwrap();
    }

    fn chat(id: &str, updated: u64) -> Value {
        json!({"id": id, "created": 1, "updated": updated, "title": "本地对话",
        "messages": [
            {"role": "user", "content": "你好"},
            {"role": "assistant", "content": "", "status": "error", "model": "local", "error": "已离线"}
        ]})
    }

    #[test]
    fn recipient_tracks_normalized_service_and_credentials_but_not_model() {
        isolated(|store| {
            let key = "credential-only-in-memory";
            let a = store.recipient(LOCAL, key).unwrap();
            // Copied records retain their original audience. A new storage
            // instance must obtain consent before continuing that history.
            let other = Store::bound(store.0.parent().unwrap(), &"b".repeat(64));
            for credential in [key, ""] {
                assert_ne!(
                    store.recipient(LOCAL, credential).unwrap(),
                    other.recipient(LOCAL, credential).unwrap()
                );
            }
            assert_eq!(store.recipient(&format!(" {LOCAL}/ "), key).unwrap(), a);
            assert_ne!(store.recipient(LOCAL, "other").unwrap(), a);
            assert_ne!(store.recipient(LOCAL, "").unwrap(), a);
            assert_ne!(store.recipient(&format!("{LOCAL}/other"), key).unwrap(), a);
            assert_eq!(
                store
                    .recipient("https://EXAMPLE.invalid:443/v1/", "")
                    .unwrap(),
                store.recipient("https://example.invalid/v1", "").unwrap()
            );
            assert!(store.recipient("not-a-url", key).is_err());
            assert!(store.recipient(LOCAL, "invalid key").is_err());
            let revision = store.save(&chat(A, 2), None, Some(&a)).unwrap();
            let reopened = Store::new(store.0.parent().unwrap());
            assert_eq!(reopened.recipient(LOCAL, key).unwrap(), a);
            assert_eq!(
                reopened.snapshot(A).unwrap(),
                Some((chat(A, 2), revision, Some(a.clone())))
            );
            for data in [
                store.history().unwrap(),
                store.load().unwrap(),
                store.read(A).unwrap(),
            ] {
                let json = data.to_string();
                assert!(!json.contains("_host") && !json.contains(&a) && !json.contains(key));
            }
            let file = store.chats().unwrap().join(format!("{A}.json"));
            let raw = fs::read_to_string(file).unwrap();
            assert!(!raw.contains(key));
            assert!(!raw.contains(LOCAL));
        });
    }

    #[test]
    fn chat_upgrade_resumes_after_backup_and_deletion_removes_both_copies() {
        isolated(|store| {
            let file = store.chats().unwrap().join(format!("{A}.json"));
            let original = serde_json::to_vec_pretty(&chat(A, 1)).unwrap();
            fs::write(&file, &original).unwrap();
            let (_, rev, _) = store.snapshot(A).unwrap().unwrap();
            let dir = store.0.join("chat-upgrade");
            fs::create_dir(&dir).unwrap();
            let copy = dir.join(format!("{A}.json"));
            fs::write(&copy, b"unrelated").unwrap();
            assert!(store.save(&chat(A, 2), Some(&rev), None).is_err());
            assert_eq!(fs::read(&copy).unwrap(), b"unrelated");
            assert_eq!(fs::read(&file).unwrap(), original);
            // Simulate a stop between the two atomic publications.
            fs::write(&copy, &original).unwrap();
            let reopened = store.clone();
            let next = reopened.save(&chat(A, 2), Some(&rev), None).unwrap();
            reopened.save(&chat(A, 3), Some(&next), None).unwrap();
            assert_eq!(fs::read(&copy).unwrap(), original);
            assert_eq!(
                reopened.history().unwrap()["chats"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            reopened.delete(A).unwrap();
            assert!(!copy.exists() && !file.exists());
        })
    }

    #[test]
    fn old_chats_stay_unbound_until_an_explicit_versioned_host_write() {
        isolated(|store| {
            let file = store.chats().unwrap().join(format!("{A}.json"));
            let legacy = chat(A, 1);
            let raw = serde_json::to_vec(&legacy).unwrap();
            fs::write(&file, &raw).unwrap();
            let (plain, rev, recipient) = store.snapshot(A).unwrap().unwrap();
            assert_eq!(plain, legacy);
            assert_eq!(recipient, None);
            assert_eq!(store.read(A).unwrap()["revision"], rev);
            assert_eq!(store.load().unwrap()["chats"][0]["revision"], rev);
            assert_eq!(store.history().unwrap()["chats"][0]["revision"], rev);
            assert_eq!(store.search("你好", || false).unwrap(), json!([A]));
            assert_eq!(fs::read(&file).unwrap(), raw);
            let id = store.recipient(LOCAL, "").unwrap();
            assert!(store.save(&legacy, None, Some(&id)).is_err());
            let edited = chat(A, 2);
            let next = store.save(&edited, Some(&rev), None).unwrap();
            assert_eq!(store.snapshot(A).unwrap().unwrap().2, None);
            assert!(store.save(&edited, Some(&rev), Some(&id)).is_err());
            let bound = store.save(&edited, Some(&next), Some(&id)).unwrap();
            for field in ["_host", "recipient", "revision"] {
                let mut forged = edited.clone();
                forged[field] = json!(id);
                assert!(store.save(&forged, Some(&bound), None).is_err());
            }
            let saved = store.save(&edited, Some(&bound), None).unwrap();
            assert_ne!(saved, bound);
            assert_eq!(store.snapshot(A).unwrap().unwrap().2, Some(id));
            let cleared = store.save(&edited, Some(&saved), Some("")).unwrap();
            assert_eq!(store.snapshot(A).unwrap().unwrap().2, None);
            store.delete(A).unwrap();
            assert!(store.save(&edited, Some(&cleared), None).is_err());
            assert_eq!(store.snapshot(A).unwrap(), None);
        });
    }

    #[cfg(windows)]
    #[test]
    fn damaged_identity_secret_is_preserved_and_never_replaced_silently() {
        isolated(|store| {
            let recipient = store.recipient(LOCAL, "key").unwrap();
            let path = store.0.join("recipient.bin");
            let previous = fs::read(&path).unwrap();
            fs::write(&path, b"damaged").unwrap();
            assert!(store.recipient(LOCAL, "key").is_err());
            assert_eq!(fs::read(&path).unwrap(), b"damaged");
            assert!(store.recipient(LOCAL, "").is_ok());
            fs::write(&path, previous).unwrap();
            assert_eq!(store.recipient(LOCAL, "key").unwrap(), recipient);
        });
    }

    #[test]
    fn only_one_writer_can_publish_against_the_same_revision() {
        isolated(|store| {
            let rev = store.save(&chat(A, 1), None, None).unwrap();
            let other = Store::new(store.0.parent().unwrap());
            std::thread::scope(|scope| {
                let a = scope.spawn(|| store.save(&chat(A, 2), Some(&rev), None));
                let b = scope.spawn(|| other.save(&chat(A, 3), Some(&rev), None));
                let (a, b) = (a.join().unwrap(), b.join().unwrap());
                assert_ne!(a.is_ok(), b.is_ok());
                assert_eq!(store.snapshot(A).unwrap().unwrap().1, a.or(b).unwrap());
            });
        });
    }

    #[test]
    fn external_edits_invalidate_revisions_and_damaged_bindings_are_preserved() {
        isolated(|store| {
            let original = chat(A, 1);
            let rev = store.save(&original, None, None).unwrap();
            let path = store.chats().unwrap().join(format!("{A}.json"));
            let mut edited: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            edited["title"] = json!("外部修改");
            fs::write(&path, edited.to_string()).unwrap();
            assert!(store.save(&original, Some(&rev), None).is_err());
            let current = store.snapshot(A).unwrap().unwrap().1;
            assert_ne!(current, rev);
            edited["_host"]["recipient"] = json!("invalid");
            let damaged = edited.to_string();
            fs::write(&path, &damaged).unwrap();
            assert!(store.snapshot(A).is_err());
            assert!(store.save(&original, Some(&current), None).is_err());
            assert!(store.delete(A).is_err());
            assert_eq!(fs::read_to_string(path).unwrap(), damaged);
        });
    }

    #[test]
    fn bounded_notices_and_exact_approval_subject_fit_chat_history() {
        let mut notice = json!("字".repeat(2000));
        bound_notice(&mut notice);
        assert!(notice.as_str().unwrap().ends_with('…'));
        let mut chat = chat(A, 1);
        let reply = &mut chat["messages"][1];
        reply["error"] = notice.clone();
        reply["steps"] = json!([{"round":1,"seq":1,"name":"write_file","state":"error",
            "input":"x".repeat(STEP_INPUT_LIMIT),"output":notice}]);
        assert!(valid_chat(&chat, A));
        chat["messages"][1]["steps"][0]["input"] = json!("x".repeat(STEP_INPUT_LIMIT + 1));
        assert!(!valid_chat(&chat, A));
    }

    #[test]
    fn approval_tickets_and_tool_payloads_cannot_be_persisted() {
        let mut chat = chat(A, 1);
        chat["messages"][1]["steps"] = json!([{"round":1,"seq":1,"name":"read_file","state":"approval","input":"D:/sample.txt","output":""}]);
        assert!(valid_chat(&chat, A));
        for field in ["ticket", "content", "arguments", "result"] {
            let mut invalid = chat.clone();
            invalid["messages"][1]["steps"][0][field] = json!("do not store");
            assert!(!valid_chat(&invalid, A));
        }
        chat["messages"][1]["steps"][0]["seq"] = json!(3);
        assert!(!valid_chat(&chat, A));
    }

    #[test]
    fn sidebar_index_is_rebuildable_and_never_contains_messages() {
        isolated(|store| {
            let revision = store.save(&chat(A, 1), None, None).unwrap();
            store.save(&chat(B, 2), None, None).unwrap();
            let index = store.0.join("history").join(format!("{A}.json"));
            assert!(!fs::read_to_string(&index).unwrap().contains("你好"));
            let history = store.history().unwrap();
            assert_eq!(history["chats"][0]["id"], B);
            assert!(history["chats"][0].get("messages").is_none());
            let mut expected = chat(A, 1);
            expected["revision"] = json!(revision);
            assert_eq!(store.read(A).unwrap(), expected);
            assert_eq!(history["chats"][1]["revision"], revision);
            fs::write(&index, b"{").unwrap();
            assert_eq!(store.history().unwrap()["chats"], history["chats"]);
            let path = store.chats().unwrap().join(format!("{A}.json"));
            let mut changed = chat(A, 8);
            changed["title"] = json!("外部更改后的标题");
            fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
            assert_eq!(
                store.history().unwrap()["chats"][0]["title"],
                changed["title"]
            );
            store.delete(A).unwrap();
            assert!(!index.exists());
            assert!(store.read(A).is_err());
            assert!(store.read("../settings").is_err());
            assert_eq!(
                store.history().unwrap()["chats"].as_array().unwrap().len(),
                1
            );
        });
    }

    #[test]
    fn body_search_returns_only_matching_ids_and_can_be_cancelled() {
        isolated(|store| {
            let mut a = chat(A, 1);
            a["messages"][0]["content"] = json!("Keep My Message Local");
            store.save(&a, None, None).unwrap();
            store.save(&chat(B, 2), None, None).unwrap();
            assert_eq!(store.search("my message", || false).unwrap(), json!([A]));
            assert_eq!(store.search("你好", || false).unwrap(), json!([B]));
            assert_eq!(store.search("你好", || true).unwrap(), Value::Null);
            assert_eq!(store.search("本地对话", || false).unwrap(), json!([]));
            fs::write(store.chats().unwrap().join(format!("{B}.json")), b"{").unwrap();
            assert_eq!(
                store.search("my message", || false).unwrap(),
                json!({"ids":[A],"skipped":1})
            );
        });
    }

    #[test]
    fn chats_are_independent_and_sorted_by_last_update() {
        isolated(|store| {
            let mut a = chat(A, 2);
            let mut b = chat(B, 3);
            a["revision"] = json!(store.save(&a, None, None).unwrap());
            b["revision"] = json!(store.save(&b, None, None).unwrap());
            assert_eq!(store.load().unwrap()["chats"], json!([b, a]));
            let mut changed = chat(A, 4);
            changed["messages"][1] =
                json!({"role":"assistant", "content":"好", "status":"stopped"});
            changed["revision"] =
                json!(store.save(&changed, a["revision"].as_str(), None).unwrap());
            assert_eq!(store.load().unwrap()["chats"], json!([changed, b]));
            store.delete(B).unwrap();
            assert_eq!(store.load().unwrap()["chats"], json!([changed]));
        });
    }

    #[test]
    fn rejects_invalid_records_and_paths() {
        isolated(|store| {
            for id in ["../settings", "", "NUL", "123", "abc:def"] {
                assert!(store.save(&chat(id, 2), None, None).is_err());
                assert!(store.delete(id).is_err());
            }
            for (field, value) in [
                ("created", json!(-1)),
                ("updated", json!(0.1)),
                ("title", json!("字".repeat(81))),
                ("key", json!("unexpected")),
                ("messages", json!([{"role":"system","content":"无效"}])),
                (
                    "messages",
                    json!([{"role":"assistant","content":"", "status":"unknown"}]),
                ),
            ] {
                let mut invalid = chat(A, 2);
                invalid[field] = value;
                assert!(store.save(&invalid, None, None).is_err());
            }
            assert!(!store.0.exists());
        });
    }

    #[test]
    fn damaged_files_are_skipped_and_preserved() {
        isolated(|store| {
            let mut b = chat(B, 3);
            b["revision"] = json!(store.save(&b, None, None).unwrap());
            let path = store.chats().unwrap().join(format!("{A}.json"));
            for bytes in [b"{".to_vec(), serde_json::to_vec(&chat(B, 1)).unwrap()] {
                fs::write(&path, &bytes).unwrap();
                let data = store.load().unwrap();
                assert_eq!(data["chats"], json!([b]));
                assert!(data["warning"].is_string());
                assert!(store.save(&chat(A, 2), None, None).is_err());
                assert!(store.delete(A).is_err());
                assert_eq!(fs::read(&path).unwrap(), bytes);
            }
            let settings = store.0.join("settings.json");
            fs::write(&settings, b"broken").unwrap();
            assert_eq!(store.load().unwrap()["chats"], json!([b]));
            assert!(store.connection().is_err());
            assert!(
                store
                    .configure(&json!({"base":LOCAL,"model":"local","key":""}))
                    .is_err()
            );
            assert_eq!(fs::read(settings).unwrap(), b"broken");
        });
    }

    #[test]
    fn runtime_defaults_require_a_valid_endpoint_and_model_but_no_key() {
        let fallback = (LOCAL.to_owned(), String::new(), String::new());
        let profile = |base: Option<&str>, model: Option<&str>, key: Option<&str>| {
            defaults(|name| match name {
                "RMT_INPUT_BASE_URL" => base.map(str::to_owned),
                "RMT_INPUT_MODEL" => model.map(str::to_owned),
                "RMT_INPUT_API_KEY" => key.map(str::to_owned),
                _ => panic!("unexpected variable"),
            })
        };
        let url = "https://example.invalid/v1";
        assert_eq!(profile(None, None, Some("private")), fallback);
        assert_eq!(profile(Some(url), None, Some("private")), fallback);
        assert_eq!(
            profile(Some("http://remote.invalid"), Some("demo"), Some("private")),
            fallback
        );
        assert_eq!(
            profile(Some(url), Some("demo"), None),
            (url.into(), "demo".into(), "".into())
        );
        assert_eq!(
            profile(Some(url), Some("demo"), Some("private")),
            (url.into(), "demo".into(), "private".into())
        );
    }

    #[test]
    fn unreadable_keys_require_explicit_replacement_and_backup() {
        isolated(|store| {
            directory(&store.0).unwrap();
            let path = store.0.join("settings.json");
            let original =
                json!({"base":LOCAL,"model":"demo","protectedKey":"!invalid!"}).to_string();
            fs::write(&path, &original).unwrap();
            let data = store.load().unwrap();
            assert_eq!(data["settings"], public_settings(LOCAL, "demo", false));
            assert_eq!(data["warning"], BAD_KEY);
            assert!(store.connection().is_err());
            assert!(
                store
                    .configure(&json!({"base":LOCAL,"model":"demo"}))
                    .is_err()
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
            store
                .configure(&json!({"base":LOCAL,"model":"demo","key":""}))
                .unwrap();
            assert_eq!(store.connection().unwrap().2, "");
            let backup = fs::read_dir(&store.0)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|file| file.extension().is_some_and(|ext| ext == "bak"))
                .unwrap();
            assert_eq!(fs::read_to_string(backup).unwrap(), original);
        });
    }

    #[test]
    fn keyless_local_settings_work_without_platform_protection() {
        isolated(|store| {
            let params = json!({"base":LOCAL,"model":"","key":""});
            assert_eq!(
                store.configure(&params).unwrap(),
                public_settings(LOCAL, "", false)
            );
            assert_eq!(
                store.connection().unwrap(),
                (LOCAL.into(), "".into(), "".into())
            );
            for key in [json!(null), json!("a\nb")] {
                assert!(
                    store
                        .configure(&json!({"base":LOCAL,"model":"other","key":key}))
                        .is_err()
                );
            }
            #[cfg(not(windows))]
            assert!(
                store
                    .configure(&json!({"base":LOCAL,"model":"other","key":"test"}))
                    .is_err()
            );
            assert_eq!(
                store.connection().unwrap(),
                (LOCAL.into(), "".into(), "".into())
            );
        });
    }

    #[cfg(windows)]
    #[test]
    fn protected_keys_survive_restart_and_stay_bound_to_the_endpoint() {
        isolated(|store| {
            let key = "private-test-token";
            let other = "http://127.0.0.1:11434/other";
            let params = json!({"base":LOCAL,"model":"demo","key":key});
            assert_eq!(
                store.configure(&params).unwrap(),
                public_settings(LOCAL, "demo", true)
            );
            let file = store.0.join("settings.json");
            let raw = fs::read_to_string(&file).unwrap();
            assert!(!raw.contains(key));
            let recipient = store.recipient(LOCAL, key).unwrap();
            let reopened = Store::new(store.0.parent().unwrap());
            for same in [
                params.clone(),
                json!({"base":format!("{LOCAL}/"),"model":" demo "}),
            ] {
                assert!(matches!(
                    reopened.update_settings(&same, false).unwrap(),
                    SettingsUpdate::Unchanged(_)
                ));
            }
            for changed in [
                json!({"base":LOCAL,"model":"demo","key":""}),
                json!({"base":LOCAL,"model":"demo","key":"different"}),
                json!({"base":LOCAL,"model":"other"}),
                json!({"base":other,"model":"demo"}),
            ] {
                assert!(matches!(
                    reopened.update_settings(&changed, false).unwrap(),
                    SettingsUpdate::NeedsConfirmation
                ));
            }
            assert_eq!(fs::read_to_string(&file).unwrap(), raw);
            assert_eq!(reopened.connection().unwrap().2, key);
            assert!(!reopened.load().unwrap().to_string().contains(key));
            reopened
                .configure(&json!({"base":format!("{LOCAL}/"),"model":"next"}))
                .unwrap();
            let (base, _, saved_key) = reopened.connection().unwrap();
            assert_eq!(saved_key, key);
            assert_eq!(reopened.recipient(&base, &saved_key).unwrap(), recipient);
            reopened
                .configure(&json!({"base":other,"model":"demo"}))
                .unwrap();
            assert_eq!(reopened.connection().unwrap().2, "");
            reopened.configure(&params).unwrap();
            reopened
                .configure(&json!({"base":LOCAL,"model":"demo","key":""}))
                .unwrap();
            assert_eq!(reopened.connection().unwrap().2, "");
            fs::write(&file, raw.replace(LOCAL, other)).unwrap();
            assert!(reopened.connection().is_err());
        });
    }
}
