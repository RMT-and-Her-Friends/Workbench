//! Never persist a plaintext key or a reusable plain hash of it.
//! Account markers are private to this provider's storage instance.
use super::*;
use aws_lc_rs::hmac;

impl Store {
    pub(crate) fn file(&self, name: &str) -> Result<PathBuf, String> {
        let file = self.area()?.join(name);
        match fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_file() && rmt_local_path::ordinary(&meta) => Ok(file),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(file),
            _ => Err(BAD.into()),
        }
    }

    fn binding(&self, p: &Profile) -> String {
        format!("rmt/model-key/v1/{}/{}/{}", self.identity, p.id, p.base)
    }

    pub(super) fn seal(&self, profile: &Profile, key: &str) -> Result<String, String> {
        if key.is_empty() || !valid_key(key) {
            return Err(INVALID.into());
        }
        let protected = dpapi(key.as_bytes(), &self.binding(profile), true)?;
        Ok(BASE64_STANDARD.encode(protected))
    }
    fn seal_key(&self) -> Result<hmac::Key, String> {
        let file = self.file("recipient.bin")?;
        let entropy = format!("rmt/model-identity/v1/{}", self.identity);
        let raw: [u8; 32] = match storage::read(&file, 64 * 1024) {
            Ok(blob) => dpapi(&blob, &entropy, false)?.try_into().map_err(|_| KEY)?,
            Err(e) if e.code == "notFound" => {
                let mut bytes = [0; 32];
                getrandom::fill(&mut bytes).map_err(|_| KEY)?;
                let sealed = dpapi(&bytes, &entropy, true)?;
                storage::write(&file, &sealed).map_err(|_| KEY)?;
                bytes
            }
            Err(_) => return Err(KEY.into()),
        };
        Ok(hmac::Key::new(hmac::HMAC_SHA256, &raw))
    }

    fn recipient(&self, base: &str, key: &str) -> Result<String, String> {
        let scope = format!("recipient/v1\0{}\0{base}", self.identity);
        if key.is_empty() {
            return Ok(digest(scope.as_bytes()));
        }
        let mut mac = hmac::Context::with_key(&self.seal_key()?);
        mac.update(scope.as_bytes());
        mac.update(&[0]);
        mac.update(key.as_bytes());
        Ok(BASE64_URL_SAFE_NO_PAD.encode(mac.sign().as_ref()))
    }
    pub(super) fn open(&self, r: &Record) -> Result<(String, String), String> {
        let key = if r.protected_key.is_empty() {
            String::new()
        } else {
            let bytes = BASE64_STANDARD.decode(&r.protected_key).map_err(|_| KEY)?;
            let key = String::from_utf8(dpapi(&bytes, &self.binding(&r.profile), false)?)
                .map_err(|_| KEY)?;
            if key.is_empty() || !valid_key(&key) {
                return Err(KEY.into());
            }
            key
        };
        let recipient = self.recipient(&r.profile.base, &key)?;
        Ok((key, recipient))
    }

    // Keep duplicate detection without writing even a request fingerprint
    // based on an unprotected API key.
    pub(super) fn intent(&self, params: &Value) -> Result<Value, String> {
        let mut clean = params.clone();
        if let Some(value) = params["credential"].get("value") {
            let key = value.as_str().filter(|s| valid_key(s)).ok_or(INVALID)?;
            let account =
                self.recipient(params["profile"]["base"].as_str().ok_or(INVALID)?, key)?;
            clean["credential"]["value"] = json!(account);
        }
        Ok(clean)
    }
}
