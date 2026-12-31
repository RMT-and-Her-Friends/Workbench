//! A chat carries only an opaque recipient ID, never credentials, a reusable
//! API-key hash, or the local secret used to derive the ID.
use super::{Store, valid_key, validate_base};
use aws_lc_rs::hmac;
use base64::prelude::*;
use sha2::{Digest, Sha256};

#[cfg(windows)]
const BAD_IDENTITY: &str = "无法确认模型连接身份，请检查 Windows 用户和数据目录权限。若 ai/recipient.bin 损坏，请备份并移走该文件，重新确认历史接收方。";

impl Store {
    pub fn recipient(&self, base: &str, key: &str) -> Result<String, String> {
        let base = validate_base(base)?;
        let audience = format!("recipient/v2\0{}\0{base}", self.storage_id);
        if key.is_empty() {
            return Ok(BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(audience.as_bytes())));
        }
        if !valid_key(key) {
            return Err("API 密钥格式无效。".into());
        }
        let secret = self.recipient_secret()?;
        let signer = hmac::Key::new(hmac::HMAC_SHA256, &secret);
        let mut context = hmac::Context::with_key(&signer);
        context.update(audience.as_bytes());
        context.update(&[0]);
        context.update(key.as_bytes());
        Ok(BASE64_URL_SAFE_NO_PAD.encode(context.sign().as_ref()))
    }

    #[cfg(windows)]
    fn recipient_secret(&self) -> Result<[u8; 32], String> {
        use super::{directory, dpapi, exists};
        use rmt_runtime::storage;
        use std::sync::Mutex;

        const PURPOSE: &str = "rmt-workbench/ai/recipient/v1";
        static INIT: Mutex<()> = Mutex::new(());
        let _guard = INIT.lock().map_err(|_| BAD_IDENTITY)?;
        directory(&self.root)?;
        let path = self.root.join("recipient.bin");
        if exists(&path, false)? {
            let blob = storage::read(&path, super::SETTINGS_LIMIT).map_err(|_| BAD_IDENTITY)?;
            let bytes = dpapi(&blob, PURPOSE, false).map_err(|_| BAD_IDENTITY)?;
            return bytes.try_into().map_err(|_| BAD_IDENTITY.into());
        }
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).map_err(|_| BAD_IDENTITY)?;
        let blob = dpapi(&secret, PURPOSE, true).map_err(|_| BAD_IDENTITY)?;
        storage::write(&path, &blob).map_err(|_| BAD_IDENTITY)?;
        Ok(secret)
    }

    #[cfg(not(windows))]
    fn recipient_secret(&self) -> Result<[u8; 32], String> {
        // Environment credentials on systems without DPAPI must be confirmed
        // again on restart. Never write a plaintext verifier for them.
        static SECRET: std::sync::OnceLock<Option<[u8; 32]>> = std::sync::OnceLock::new();
        SECRET
            .get_or_init(|| {
                let mut secret = [0; 32];
                getrandom::fill(&mut secret).ok().map(|_| secret)
            })
            .ok_or_else(|| "无法初始化模型连接身份。".into())
    }
}
