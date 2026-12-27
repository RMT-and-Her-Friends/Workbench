mod dialog;
mod picker;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const BAD: &str = "交互参数无效，请检查内容、选项和等待时间。";
const FAILED: &str = "无法显示交互窗口。";
const CANCELLED: &str = "已取消";
const MODES: [&str; 7] = [
    "文本",
    "数字",
    "确认",
    "单选",
    "多选",
    "选择文件",
    "选择目录",
];

pub(super) fn catalog() -> Vec<Value> {
    vec![
        json!({
            "name":"request_input","risk":"localWrite","title":"用户输入","description":"弹出独立窗口，等待用户回答。取消或超时时 accepted=false，value=null，reason 表示原因。不要询问密码或密钥。",
            "parameters":{"type":"object","additionalProperties":false,"required":["prompt"],"properties":{
                "mode":{"type":"string","title":"交互方式","enum":MODES,"default":"文本"},
                "prompt":{"type":"string","title":"提示内容","minLength":1,"maxLength":120},
                "initial":{"type":"string","title":"初始值","maxLength":512},
                "options":{"type":"array","title":"选项","description":"2 至 16 个不同的选项，例如 [\"通过\",\"返工\"]。多选按原顺序返回数组。","items":{"type":"string","maxLength":40},"minItems":2,"maxItems":16},
                "timeout_ms":{"type":"integer","title":"等待上限（毫秒）","minimum":1000,"maximum":300000,"default":180000}
            }},
            "outputSchema":{"type":"object","required":["accepted","value","reason"],"properties":{
                "accepted":{"type":"boolean","title":"已确认"},"value":{"title":"输入值、选项、路径或确认结果"},"reason":{"type":"string","enum":["ok","cancel","timeout"]}}}
        }),
        json!({
            "name":"show_notification","risk":"localWrite","title":"显示通知","description":"在工作区右下角显示临时通知，不抢焦点。可显示倒计时，也可等待提示消失再继续。",
            "parameters":{"type":"object","additionalProperties":false,"required":["text"],"properties":{
                "text":{"type":"string","title":"通知内容","minLength":1,"maxLength":100},
                "duration_ms":{"type":"integer","title":"时长（毫秒）","minimum":500,"maximum":30000,"default":3000},
                "countdown":{"type":"boolean","title":"显示倒计时","default":false},
                "wait":{"type":"boolean","title":"等待通知结束","default":false}
            }},
            "outputSchema":{"type":"object","required":["shown"],"properties":{"shown":{"type":"boolean","title":"已显示"}}}
        }),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Question {
    prompt: String,
    mode: Option<String>,
    options: Option<Vec<String>>,
    initial: Option<String>,
    timeout_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Notice {
    text: String,
    duration_ms: Option<u64>,
    #[serde(default)]
    countdown: bool,
    #[serde(default)]
    wait: bool,
}

fn clean(text: &str, max: usize) -> bool {
    !text.trim().is_empty()&&text.chars().count()<=max&&!text.chars().any(|c|c.is_control()||matches!(c,'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}'))
}

impl Question {
    fn mode(&self) -> &str {
        self.mode.as_deref().unwrap_or("文本")
    }
    fn validate(&self) -> Result<(), String> {
        let mode = self.mode();
        if !clean(&self.prompt, 120)
            || !MODES.contains(&mode)
            || !(1000..=300000).contains(&self.timeout_ms.unwrap_or(180000))
        {
            return Err(BAD.into());
        }
        if let Some(value) = &self.initial
            && (!matches!(mode, "文本" | "数字") || (!value.is_empty() && !clean(value, 512)))
        {
            return Err("初始值仅用于文本或数字，最多 512 字。".into());
        }
        match (&self.options, mode) {
            (Some(items), "单选" | "多选")
                if (2..=16).contains(&items.len())
                    && items.iter().enumerate().all(|(i, s)| {
                        clean(s, 40) && !items[..i].iter().any(|v| v.trim() == s.trim())
                    }) =>
            {
                Ok(())
            }
            (None, "单选" | "多选") | (Some(_), _) => {
                Err("仅单选和多选可填写选项，需 2 至 16 个不同的非空选项，每项最多 40 字。".into())
            }
            _ => Ok(()),
        }
    }
}

fn accepted(value: Value) -> Value {
    json!({"accepted":true,"value":value,"reason":"ok"})
}
fn dismissed(timeout: bool) -> Value {
    json!({"accepted":false,"value":null,"reason":if timeout{"timeout"}else{"cancel"}})
}

#[derive(Clone)]
struct Limit {
    stop: Arc<AtomicBool>,
    end: Instant,
}
impl Limit {
    fn expired(&self) -> bool {
        self.stop.load(Ordering::Acquire) || Instant::now() >= self.end
    }
}

pub(super) fn execute(name: &str, raw: &str, stop: &Arc<AtomicBool>) -> Result<Value, String> {
    if stop.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    if raw.len() > 16384 || !raw.trim_start().starts_with('{') {
        return Err(BAD.into());
    }
    let result = match name {
        "request_input" => {
            let q: Question = serde_json::from_str(raw).map_err(|_| BAD)?;
            q.validate()?;
            let limit = Limit {
                stop: stop.clone(),
                end: Instant::now() + Duration::from_millis(q.timeout_ms.unwrap_or(180000)),
            };
            if matches!(q.mode(), "选择文件" | "选择目录") {
                picker::pick(&q, limit)
            } else {
                dialog::ask(&q, limit)
            }
        }
        "show_notification" => {
            let n: Notice = serde_json::from_str(raw).map_err(|_| BAD)?;
            if !(500..=30000).contains(&n.duration_ms.unwrap_or(3000))
                || !clean(&n.text.replace("\r\n", "\n").replace('\n', " "), 100)
                || n.text.lines().count() > 3
            {
                return Err("通知限 1 至 100 个字、最多三行，时长 500 至 30000 毫秒。".into());
            }
            dialog::notify(n, stop.clone())
        }
        _ => Err(BAD.into()),
    };
    if stop.load(Ordering::Acquire) {
        Err(CANCELLED.into())
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_before_display() {
        for args in [
            json!({}),
            json!({"prompt":"x","mode":"单选"}),
            json!({"prompt":"x","mode":"多选","options":["ok"," ok "]}),
            json!({"prompt":"x","initial":"abc","mode":"选择文件"}),
            json!({"prompt":"x","timeout_ms":1}),
            json!({"prompt":"\u{202e}"}),
        ] {
            let question = serde_json::from_value::<Question>(args);
            assert!(question.is_err() || question.unwrap().validate().is_err())
        }
        for name in ["request_input", "show_notification"] {
            assert_eq!(
                execute(name, "{}", &Arc::new(AtomicBool::new(true))).unwrap_err(),
                CANCELLED
            );
        }
        assert_ne!(dismissed(true), dismissed(false));
        assert_ne!(accepted(json!(false)), dismissed(false));
    }
}
