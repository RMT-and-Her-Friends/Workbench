use std::collections::{BTreeMap, HashSet};

use crate::{Result, Warnings};

const BAD: &str = "旧配置包格式不正确或文件被截断";
const BAD_PATH: &str = "旧配置包包含无效路径、重复文件或目录冲突";
const COUNT_MARKER: u32 = 0x524d434e;

// Keep in sync with legacy-steps.js. Unsupported stores can contain credentials.
fn relevant(path: &str) -> bool {
    let Some((stem, "toml" | "ini")) = path.rsplit_once('.') else {
        return false;
    };
    matches!(
        stem,
        "macrofile"
            | "keydatafile"
            | "intervalfile"
            | "movedatafile"
            | "mmprofile"
            | "outputfile"
            | "variablefile"
            | "submacrofile"
            | "loopfile"
            | "comparefile"
            | "commentfile"
            | "promptfile"
            | "waitfile"
            | "graphnodefile"
            | "graphstartnodefile"
            | "bgkeyfile"
            | "bgmousefile"
            | "windowmanagefile"
            | "timingfile"
    )
}

fn path(raw: &[u8]) -> Result<String> {
    let raw = raw.strip_suffix(&[0]).ok_or(BAD_PATH)?;
    let name = std::str::from_utf8(raw)
        .map_err(|_| BAD_PATH)?
        .to_lowercase();
    if name
        .chars()
        .any(|c| c.is_control() || "<>:\"/|?*".contains(c))
    {
        return Err(BAD_PATH.into());
    }
    for (i, segment) in name.split('\\').enumerate() {
        let base = segment.split('.').next().unwrap_or("").trim_end();
        if i >= 64
            || segment.is_empty()
            || segment.ends_with([' ', '.'])
            || matches!(base, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
            || base
                .strip_prefix("com")
                .or_else(|| base.strip_prefix("lpt"))
                .is_some_and(|n| {
                    matches!(
                        n,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
        {
            return Err(BAD_PATH.into());
        }
    }
    Ok(name)
}

fn take<const N: usize>(data: &mut &[u8]) -> Result<[u8; N]> {
    let (head, rest) = data.split_first_chunk().ok_or(BAD)?;
    *data = rest;
    Ok(*head)
}

// Both generations have a 16-byte RMPK header. Before the count marker was
// introduced bytes 4..12 held a timer, not a trustworthy entry count.
pub fn read<'a>(mut data: &'a [u8], warnings: &mut Warnings) -> Result<BTreeMap<String, &'a [u8]>> {
    if data.starts_with(b"RMTC") {
        return Err("不支持加密配置包，请从旧版导出未加密的 .rmt 文件".into());
    }
    if !data.starts_with(b"RMPK") {
        return Ok(BTreeMap::from([("macrofile".into(), data)]));
    }
    let header = take::<16>(&mut data)?;
    if header[12..] != 1u32.to_le_bytes() {
        return Err("不支持此旧配置包版本".into());
    }
    let mut entries = HashSet::new();
    let mut files = BTreeMap::new();
    while !data.is_empty() {
        if entries.len() >= 10_000 {
            return Err("旧配置包超过 10000 个文件".into());
        }
        let len = u32::from_le_bytes(take(&mut data)?) as usize;
        if !(2..=4096).contains(&len) {
            return Err(BAD_PATH.into());
        }
        let name = path(data.split_off(..len).ok_or(BAD)?)?;
        let size = u64::from_le_bytes(take(&mut data)?);
        let bytes = data
            .split_off(..usize::try_from(size).map_err(|_| BAD)?)
            .ok_or(BAD)?;
        if relevant(&name) {
            files.insert(name.clone(), bytes);
        } else if name != "rmtversion.toml" {
            warnings.insert("已忽略包中的非指令配置、图片等附加文件，引用的资源需手动补充");
        }
        if !entries.insert(name) {
            return Err(BAD_PATH.into());
        }
    }
    if header[8..12] == COUNT_MARKER.to_le_bytes()
        && header[4..8] != (entries.len() as u32).to_le_bytes()
    {
        return Err(BAD.into());
    }
    for name in &entries {
        if name
            .match_indices('\\')
            .any(|(i, _)| entries.contains(&name[..i]))
        {
            return Err(BAD_PATH.into());
        }
    }
    for name in files.keys() {
        if let Some(stem) = name.strip_suffix(".ini")
            && files.contains_key(&format!("{stem}.toml"))
        {
            return Err("旧配置包同时包含同名 TOML 和 INI 配置，无法确定来源".into());
        }
    }
    Ok(files)
}
