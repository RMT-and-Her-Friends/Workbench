//! Conversation tools only return validated data. The agent presents questions
//! and records the user's choice. Neither action executes text from the model.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, Ordering},
};

const BAD_ARGS: &str = "工具参数格式不正确。";

const MAX_STEPS: usize = 10;
const MAX_STEP_TEXT: usize = 120;
const MAX_QUESTION: usize = 240;
const MAX_OPTION: usize = 80;
const MIN_OPTIONS: usize = 2;
const MAX_OPTIONS: usize = 5;
const STATUSES: [&str; 3] = ["pending", "in_progress", "completed"];
const BAD_PLAN: &str = "计划需要 1 至 10 个步骤，每步最多 120 字，同时最多一个步骤进行中。";
const BAD_QUESTION: &str = "问题最多 240 字，请提供 2 至 5 个不同的选项，每项最多 80 字。";

fn main() {
    rmt_mcp_server::serve(
        "rmt-conversation",
        env!("CARGO_PKG_VERSION"),
        catalog(),
        execute,
    )
}

fn catalog() -> Vec<Value> {
    let text = |limit: usize| json!({"type":"string","minLength":1,"maxLength":limit});
    vec![
        json!({
            "name":"update_plan","risk":"localRead", "title":"更新计划", "group":"conversation",
            "description":"展示任务的完整步骤和当前进度。每次提交全部步骤，最多 10 步，同时最多一步进行中。",
            "approval":false, "confirm":"none",
            "parameters":{"type":"object","additionalProperties":false,"required":["steps"],
                "properties":{"steps":{
                    "type":"array","minItems":1,"maxItems":MAX_STEPS,
                    "items":{"type":"object","additionalProperties":false,"required":["text","status"],
                        "properties":{"text":text(MAX_STEP_TEXT),"status":{"type":"string","enum":STATUSES}}}
                }}}
        }),
        json!({
            "name":"ask_user","risk":"localRead", "title":"请用户选择", "group":"conversation",
            "description":"提出一个明确问题，请用户从 2 至 5 个不同的纯文本选项中选择一项。选择仅用于回答问题，不会授权或执行操作。",
            "approval":false, "confirm":"question",
            "parameters":{"type":"object","additionalProperties":false,"required":["question","options"],
                "properties":{"question":text(MAX_QUESTION),"options":{
                    "type":"array","minItems":MIN_OPTIONS,"maxItems":MAX_OPTIONS,
                    "uniqueItems":true,"items":text(MAX_OPTION)
                }}}
        }),
    ]
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    text: String,
    status: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    steps: Vec<Step>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Question {
    question: String,
    options: Vec<String>,
}

fn clean(text: &mut String, max: usize) -> bool {
    let unsafe_label = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{feff}'
            )
    };
    if text.chars().count() > max || text.chars().any(unsafe_label) {
        return false;
    }
    *text = text.trim().to_owned();
    // Joiners are legitimate inside words and emoji but cannot label a button alone.
    text.chars()
        .any(|c| !c.is_whitespace() && !matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0f}'))
}

fn execute(name: &str, arguments: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if arguments.len() > 16 * 1024 || !arguments.trim_start().starts_with('{') {
        return Err(BAD_ARGS.into());
    }
    match name {
        "update_plan" => {
            let mut plan: Plan = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if !(1..=MAX_STEPS).contains(&plan.steps.len()) {
                return Err(BAD_PLAN.into());
            }
            // Struct deserialization also accepts positional arrays. Verify
            // nested object shape without losing duplicate-field diagnostics.
            let raw: Value = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if raw["steps"]
                .as_array()
                .is_none_or(|steps| steps.iter().any(|step| !step.is_object()))
            {
                return Err(BAD_ARGS.into());
            }
            let mut running = 0;
            for step in &mut plan.steps {
                if !clean(&mut step.text, MAX_STEP_TEXT)
                    || !STATUSES.contains(&step.status.as_str())
                {
                    return Err(BAD_PLAN.into());
                }
                if step.status == "in_progress" {
                    running += 1;
                }
            }
            if running > 1 {
                return Err(BAD_PLAN.into());
            }
            Ok(json!(plan))
        }
        "ask_user" => {
            let mut question: Question = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if !clean(&mut question.question, MAX_QUESTION)
                || !(MIN_OPTIONS..=MAX_OPTIONS).contains(&question.options.len())
            {
                return Err(BAD_QUESTION.into());
            }
            let mut seen = HashSet::new();
            for option in &mut question.options {
                if !clean(option, MAX_OPTION) {
                    return Err(BAD_QUESTION.into());
                }
                let label = option
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase();
                if !seen.insert(label) {
                    return Err(BAD_QUESTION.into());
                }
            }
            Ok(json!(question))
        }
        _ => Err("不支持此工具。".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &str, arguments: &str) -> Result<Value, String> {
        execute(name, arguments, &AtomicBool::new(false))
    }

    #[test]
    fn catalog_separates_questions_from_approvals() {
        let tools = catalog();
        assert_eq!(tools.len(), 2);
        assert!(run("unknown", "{}").is_err());
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            for args in [r#"{"other":"arg"}"#, "[]", "null", "{}{}", r#"["123"]"#] {
                assert!(run(name, args).is_err());
            }
            assert_eq!(tool["group"], "conversation");
            assert_eq!(tool["approval"], false);
            assert_eq!(tool["parameters"]["additionalProperties"], false);
            assert_eq!(
                tool["confirm"],
                if tool["name"] == "ask_user" {
                    "question"
                } else {
                    "none"
                }
            );
        }
    }

    #[test]
    fn plan_retains_order_and_reports_progress() {
        let data = json!({"steps":[
            {"text":"读取", "status":"completed"},
            {"text":"检查", "status":"in_progress"},
            {"text":"保存", "status":"pending"}
        ]});
        let arguments = data.to_string();
        assert_eq!(run("update_plan", &arguments).unwrap(), data);
        assert_eq!(
            execute("update_plan", &arguments, &AtomicBool::new(true)).unwrap_err(),
            "已取消"
        );
        let step = json!({"text":"步".repeat(MAX_STEP_TEXT),"status":"pending"});
        for (count, allowed) in [(0, false), (1, true), (10, true), (11, false)] {
            let raw = json!({"steps":vec![step.clone();count]});
            assert_eq!(run("update_plan", &raw.to_string()).is_ok(), allowed);
        }
    }

    #[test]
    fn plan_rejects_malformed_or_conflicting_steps() {
        for bad in [
            r#"{"steps":[["读","pending"]]}"#,
            r#"{"steps":[{"text":"读","status":"pending","status":"completed"}]}"#,
            r#"{"steps":[{"text":"读","status":"unknown"}]}"#,
            r#"{"steps":[{"text":"读","status":"pending","command":"extra"}]}"#,
            r#"{"steps":[{"text":" ","status":"completed"}]}"#,
            r#"{"steps":[{"text":"读","status":"in_progress"},{"text":"写","status":"in_progress"}]}"#,
        ] {
            assert!(run("update_plan", bad).is_err());
        }
        let long = json!({"steps":[{"text":"步".repeat(MAX_STEP_TEXT+1),"status":"pending"}]});
        assert!(run("update_plan", &long.to_string()).is_err());
    }

    #[test]
    fn only_the_host_supplies_the_choice() {
        let args = r#"{"question":" 选择格式？ ","options":[" 文本","表格 "]}"#;
        let expected = json!({"question":"选择格式？","options":["文本","表格"]});
        assert_eq!(run("ask_user", args).unwrap(), expected);
        assert_eq!(
            execute("ask_user", args, &AtomicBool::new(true)).unwrap_err(),
            "已取消"
        );
        let max = json!({"question":"问".repeat(MAX_QUESTION),"options":["一","二","三","四","五".repeat(MAX_OPTION)]});
        assert!(run("ask_user", &max.to_string()).is_ok());
    }

    #[test]
    fn questions_are_bounded_distinct_text_only() {
        for bad in [
            r#"["问",["甲","乙"]]"#,
            r#"{"question":"问","options":["甲"]}"#,
            r#"{"question":"问","options":["1","2","3","4","5","6"]}"#,
            r#"{"question":"问","options":["甲"," 甲 "]}"#,
            r#"{"question":"问","options":["Aa B","aa   b"]}"#,
            r#"{"question":"  ","options":["甲","乙"]}"#,
            r#"{"question":"问","options":["甲","\u200b"]}"#,
            r#"{"question":"问","options":["甲","\u200d"]}"#,
            r#"{"question":"问","options":["甲","乙\n丙"]}"#,
            r#"{"question":"问","options":["甲",{"command":"run"}]}"#,
            r#"{"question":"问","options":["甲","乙"],"choice":"甲"}"#,
            r#"{"question":"问","options":["甲","乙"],"allow_input":true}"#,
            r#"{"question":"问","options":["甲","乙"],"command":"run"}"#,
        ] {
            assert!(run("ask_user", bad).is_err());
        }
        for bad in [
            json!({"question":"问".repeat(MAX_QUESTION+1),"options":["甲","乙"]}),
            json!({"question":"问","options":["甲","乙".repeat(MAX_OPTION+1)]}),
        ] {
            assert!(run("ask_user", &bad.to_string()).is_err());
        }
    }
}
