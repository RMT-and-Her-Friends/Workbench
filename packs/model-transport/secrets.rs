//! User-level credential protection. The caller owns the storage directory,
//! connection identity and the exact endpoint binding.
#[cfg(windows)]
const BAD_KEY: &str = "无法解密已保存的 API 密钥。请核对地址和账户。";

pub fn valid_key(key: &str) -> bool {
    key.len() <= 16 * 1024 && key.bytes().all(|b| b.is_ascii_graphic())
}

#[cfg(windows)]
pub fn dpapi(input: &[u8], base: &str, protect: bool) -> Result<Vec<u8>, String> {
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
            return Err(BAD_KEY.into());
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
pub fn dpapi(_: &[u8], _: &str, _: bool) -> Result<Vec<u8>, String> {
    Err("当前系统不支持 Windows 用户密钥保护，无法保存或读取 API 密钥。".into())
}
