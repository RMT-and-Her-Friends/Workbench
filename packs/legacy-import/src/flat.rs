use crate::{
    DUPLICATE, INVALID, MAX_MACROS, Object, Result, TOO_MANY, Warnings,
    tables::{CATEGORIES, MODULE_FIELDS},
};
use serde_json::{Value, json};

pub fn ini(text: &str) -> Result<Object> {
    let mut doc = Object::new();
    let mut section = "UserSettings";
    for (i, line) in text.lines().map(str::trim).enumerate() {
        if i >= 50_000 {
            return Err(crate::TOO_BIG.into());
        }
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if let Some(section_name) = line.strip_prefix('[') {
            section = section_name.strip_suffix(']').ok_or(INVALID)?.trim();
            if section.is_empty()
                || section.len() > 128
                || doc.insert(section.into(), json!({})).is_some()
            {
                return Err("旧 INI 配置段格式错误或重复".into());
            }
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(INVALID)?;
        let key = key.trim();
        let fields = doc
            .entry(section)
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or(INVALID)?;
        if key.is_empty()
            || key.len() > 512
            || fields.insert(key.into(), value.trim().into()).is_some()
        {
            return Err("旧 INI 字段格式错误或重复".into());
        }
    }
    Ok(doc)
}

fn put(root: &mut Object, key: String, value: Value) -> Result<()> {
    if root.insert(key, value).is_some() {
        return Err(DUPLICATE.into());
    }
    Ok(())
}

fn spans(info: &Value, count: usize, warnings: &mut Warnings) -> Result<Vec<usize>> {
    let mut owners = vec![0; count];
    let Some(ranges) = info.get("IndexSpanArr").and_then(Value::as_array) else {
        if !info.is_null() {
            warnings.insert("旧版模块缺少范围，已合并到首个模块");
        }
        return Ok(vec![1; count]);
    };
    if ranges.len() > MAX_MACROS {
        return Err(TOO_MANY.into());
    }
    for (i, range) in ranges.iter().enumerate() {
        let range = range.as_str().ok_or(INVALID)?;
        if range.is_empty() {
            continue;
        }
        let (start, end) = range.split_once('-').ok_or(INVALID)?;
        let start = start.parse::<usize>().map_err(|_| INVALID)?;
        let end = end.parse::<usize>().map_err(|_| INVALID)?;
        if start == 0 || start > end || start > count {
            continue;
        }
        for owner in &mut owners[start - 1..end.min(count)] {
            if *owner != 0 {
                return Err("旧 INI 模块范围重叠".into());
            }
            *owner = i + 1;
        }
    }
    for owner in &mut owners {
        if *owner == 0 {
            warnings.insert("旧版部分宏未分配模块，已归入首个模块");
            *owner = 1;
        }
    }
    Ok(owners)
}

// Version 1.2.2 used parallel π-separated arrays. Only infer the row count
// from MacroArrN when no authoritative state list exists: old files can keep
// stale MacroArrN values after a deletion.
pub fn expand(root: &mut Object, settings: &Object, warnings: &mut Warnings) -> Result<()> {
    let mut total = 0;
    for (symbol, _) in CATEGORIES {
        let has = |key: &str| settings.contains_key(&format!("{symbol}{key}"));
        if !has("ModeArr") && !has("MacroArr1") && !has("FoldInfo") {
            continue;
        }
        warnings.insert("已展开旧版扁平宏表，请核对旧指令参数、模块设置和子宏引用");
        let read = |key: &str| -> Result<&str> {
            match settings.get(&format!("{symbol}{key}")) {
                Some(value) => value.as_str().ok_or_else(|| INVALID.into()),
                None => Ok(""),
            }
        };
        let modes = read("ModeArr")?;
        let mut count = if modes.is_empty() {
            0
        } else {
            modes.split('π').count()
        };
        if count == 0
            && !["ModeArr", "ForbidArr", "TriggerTypeArr", "SerialArr"]
                .iter()
                .all(|k| has(k))
        {
            while count <= MAX_MACROS && has(&format!("MacroArr{}", count + 1)) {
                count += 1;
            }
        }
        total += count;
        if total > MAX_MACROS {
            return Err(TOO_MANY.into());
        }
        let prefix = format!("{symbol}MacroArr");
        if settings.keys().any(|k| {
            k.strip_prefix(&prefix)
                .and_then(|n| n.parse::<usize>().ok())
                .is_some_and(|n| n > count)
        }) {
            warnings.insert("旧版状态列表之外有残留宏正文，已跳过");
        }
        if count == 0 {
            continue;
        }
        let info = match read("FoldInfo")? {
            "" => Value::Null,
            s if s.len() > 512 * 1024 => return Err(crate::TOO_BIG.into()),
            s => serde_json::from_str(s).map_err(|_| "旧版模块 FoldInfo 格式错误")?,
        };
        let owners = spans(&info, count, warnings)?;
        let mut rows = vec![Object::new(); count];
        for field in [
            "TK",
            "HoldTime",
            "Mode",
            "Forbid",
            "Remark",
            "LoopCount",
            "TriggerType",
            "TimingSerial",
            "StartTipSound",
            "EndTipSound",
            "IcoPath",
            "UnorderedTrigger",
            "VoiceKeywords",
            "Serial",
        ] {
            let values = read(&format!("{field}Arr"))?;
            for (row, value) in rows.iter_mut().zip(values.split('π')) {
                if !value.is_empty() {
                    row.insert(field.into(), value.into());
                }
            }
        }
        let mut orders = vec![Vec::new(); owners.iter().copied().max().unwrap_or(1)];
        for (i, (mut row, owner)) in rows.into_iter().zip(owners).enumerate() {
            for field in ["Macro", "PreMacro", "PostMacro", "StopMacro"] {
                let raw = read(&format!("{field}Arr{}", i + 1))?;
                if !raw.is_empty() {
                    row.insert(field.into(), raw.replace('⫶', "\n").into());
                }
            }
            let order = &mut orders[owner - 1];
            let tail = format!("Macro{}", order.len() + 1);
            put(
                root,
                format!("{symbol}.Module{owner}.{tail}"),
                Value::Object(row),
            )?;
            order.push(tail);
        }
        let mut modules = Vec::new();
        for (i, order) in orders.into_iter().enumerate() {
            if order.is_empty() {
                continue;
            }
            let tail = format!("Module{}", i + 1);
            let mut module = json!({"MacroOrder":order});
            for field in MODULE_FIELDS {
                if let Some(value) = info.get(format!("{field}Arr")).and_then(|a| a.get(i)) {
                    module[field] = value.clone();
                }
            }
            put(root, format!("{symbol}.{tail}"), module)?;
            modules.push(tail);
        }
        put(root, symbol.into(), json!({"ModuleOrder":modules}))?;
    }
    Ok(())
}
