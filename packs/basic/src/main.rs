//! Date/time tools, cancellable delays, random integers, arithmetic and macro control flow.
mod dates;

use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_EXPRESSION: usize = 512;
const MAX_WAIT_MS: u64 = 10_000;
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;
const DEFAULT_COUNT: u64 = 3;
const DEFAULT_INTERVAL_MS: u64 = 500;
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
const BAD_ARGS: &str = "工具参数格式不正确。";
const BAD_EXPRESSION: &str = "请输入有效的四则运算表达式。";

fn main() {
    rmt_mcp_server::serve("rmt-basic", env!("CARGO_PKG_VERSION"), catalog(), execute)
}

fn catalog() -> Vec<Value> {
    let integers = RandomInteger::default();
    let delay = RandomDelay::default();
    let mut tools = vec![
        json!({
            "name":"calculate","risk":"localRead", "title":"计算", "group":"basic",
            "description":"计算十进制四则运算，支持 +、-、*、/、括号和一元负号。使用浮点数，结果可能有舍入误差。",
            "approval":false, "parameters":{
                "type":"object","additionalProperties":false,"required":["expression"],
                "properties":{"expression":{"type":"string","minLength":1,"maxLength":MAX_EXPRESSION}}
            },
            "outputSchema":{
                "type":"object","additionalProperties":false,"required":["value"],
                "properties":{"value":{"type":"number","title":"计算结果"}}
            }
        }),
        json!({
            "name":"get_current_time","risk":"localRead", "title":"获取本机时间", "group":"basic",
            "description":"获取用户电脑的本地日期和时间，精确到秒。",
            "approval":false, "parameters":{
                "type":"object","properties":{},"required":[],"additionalProperties":false
            }
        }),
        json!({
            "name":"wait","risk":"localRead", "title":"等待", "group":"basic",
            "description":"等待指定毫秒数再执行后续步骤。适合短暂等待窗口刷新，最长 10 秒，支持中途停止。",
            "approval":false, "parameters":{
                "type":"object","additionalProperties":false,"required":["milliseconds"],
                "properties":{"milliseconds":{"type":"integer","minimum":1,"maximum":MAX_WAIT_MS}}
            }
        }),
        json!({
            "name":"random_integer","risk":"localRead", "title":"随机整数", "group":"basic",
            "description":"在下限与上限之间随机取一个整数，包含两端。下限不能大于上限。",
            "approval":false, "parameters":{
                "type":"object","additionalProperties":false,"required":[],
                "properties":{
                    "min":{"type":"integer","title":"下限","minimum":-MAX_SAFE_INTEGER,"maximum":MAX_SAFE_INTEGER,"default":integers.min},
                    "max":{"type":"integer","title":"上限","minimum":-MAX_SAFE_INTEGER,"maximum":MAX_SAFE_INTEGER,"default":integers.max}
                }
            },
            "outputSchema":{
                "type":"object","additionalProperties":false,"required":["value"],
                "properties":{"value":{"type":"integer","title":"随机整数","minimum":-MAX_SAFE_INTEGER,"maximum":MAX_SAFE_INTEGER}}
            }
        }),
        json!({
            "name":"random_wait","risk":"localRead", "title":"随机间隔", "group":"basic",
            "description":"在指定范围内随机等待整数毫秒，包含两端。下限不能大于上限，最长 10 秒，支持中途停止。",
            "approval":false, "parameters":{
                "type":"object","additionalProperties":false,"required":[],
                "properties":{
                    "min_ms":{"type":"integer","title":"最短间隔（毫秒）","minimum":1,"maximum":MAX_WAIT_MS,"default":delay.min_ms},
                    "max_ms":{"type":"integer","title":"最长间隔（毫秒）","minimum":1,"maximum":MAX_WAIT_MS,"default":delay.max_ms}
                }
            },
            "outputSchema":{
                "type":"object","additionalProperties":false,"required":["milliseconds"],
                "properties":{"milliseconds":{"type":"integer","title":"选定间隔（毫秒）","minimum":1,"maximum":MAX_WAIT_MS}}
            }
        }),
        json!({
            "name":"repeat_count","risk":"localRead", "title":"次数循环", "group":"basic",
            "description":"按指定次数执行循环体，返回从 1 开始的当前轮次。由宿主传入上轮状态。",
            "approval":false, "parameters":{
                "type":"object","additionalProperties":false,"required":["_flow"],
                "properties":{
                    "count":{"type":"integer","title":"次数","minimum":1,"default":DEFAULT_COUNT},
                    "_flow":{
                        "type":"object","additionalProperties":false,
                        "required":["state","previous","result"],
                        "properties":{
                            "state":{"type":["integer","null"],"minimum":1},
                            "previous":{"enum":[null,"body"]},
                            "result":{}
                        }
                    }
                }
            }
        }),
        condition_tool(
            "wait_condition",
            "等待条件",
            "定期检测条件，达到目标状态或等待超时后执行对应分支。",
        ),
        condition_tool(
            "while_condition",
            "条件循环",
            "每轮先检测条件，符合目标状态时执行循环体，间隔一段时间再检测。",
        ),
        json!({
            "name":"calculate_expression","risk":"localRead","title":"变量计算","group":"basic","approval":false,
            "description":"用显式绑定的数字计算四则运算表达式，例如 单价 * 数量 - 优惠。支持括号和一元负号，浮点结果可能有舍入误差。",
            "parameters":{
                "type":"object","additionalProperties":false,"required":["expression","variables"],
                "properties":{
                    "expression":{"type":"string","title":"表达式","minLength":1,"maxLength":MAX_EXPRESSION},
                    "variables":{"type":"object","title":"变量绑定","default":{},
                        "description":"名称由字母、汉字、数字或下划线组成，不能以数字开头。每个名称对应一个数字。",
                        "additionalProperties":{"type":"number"}}
                }
            },
            "outputSchema":{
                "type":"object","additionalProperties":false,"required":["value"],
                "properties":{"value":{"type":"number","title":"计算结果"}}
            }
        }),
    ];
    tools.extend(dates::catalog());
    tools
}

fn condition_tool(name: &str, title: &str, description: &str) -> Value {
    let waiting = name == "wait_condition";
    let previous = if waiting {
        json!([null, "matched", "timeout"])
    } else {
        json!([null, "body"])
    };
    let mut properties = json!({
        "when":{"type":"string","title":"目标状态","enum":["matched","unmatched"],"default":"matched"},
        "interval_ms":{"type":"integer","title":"检测间隔 (ms)","minimum":1,"default":DEFAULT_INTERVAL_MS},
        "_flow":{
            "type":"object","additionalProperties":false,
            "required":["state","previous","result","matched","elapsedMs"],
            "properties":{
                "state":{"type":"null"},
                "previous":{"enum":previous},
                "result":{},
                "matched":{"type":["boolean","null"]},
                "elapsedMs":{"type":"integer","minimum":0}
            }
        }
    });
    if waiting {
        properties["timeout_ms"] = json!({"type":"integer","title":"超时时间 (ms)","minimum":1,"default":DEFAULT_TIMEOUT_MS});
    }
    json!({
        "name":name,"risk":"localRead","title":title,"group":"basic","description":description,"approval":false,
        "parameters":{"type":"object","additionalProperties":false,"required":["_flow"],"properties":properties}
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Calculation {
    expression: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoundCalculation {
    expression: String,
    variables: BTreeMap<String, f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delay {
    milliseconds: u64,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RandomInteger {
    min: i64,
    max: i64,
}

impl Default for RandomInteger {
    fn default() -> Self {
        Self { min: 0, max: 10 }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RandomDelay {
    min_ms: u64,
    max_ms: u64,
}

impl Default for RandomDelay {
    fn default() -> Self {
        Self {
            min_ms: 500,
            max_ms: 1000,
        }
    }
}

fn random_integer(min: i64, max: i64) -> Result<i64, String> {
    if min > max {
        return Err("下限不能大于上限。".into());
    }
    if min < -MAX_SAFE_INTEGER || max > MAX_SAFE_INTEGER {
        return Err(format!(
            "随机整数应在 -{MAX_SAFE_INTEGER} 至 {MAX_SAFE_INTEGER} 之间。"
        ));
    }
    if min == max {
        return Ok(min);
    }
    let width = (max - min + 1) as u64;
    // Discard 2^64 % width outcomes so each remainder is equally likely.
    let threshold = width.wrapping_neg() % width;
    loop {
        let draw = getrandom::u64().map_err(|_| "无法获取系统随机数。")?;
        if draw >= threshold {
            return Ok(min + (draw % width) as i64);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Repeat {
    #[serde(default = "default_count")]
    count: u64,
    #[serde(rename = "_flow")]
    flow: serde_json::Map<String, Value>,
}

fn default_count() -> u64 {
    DEFAULT_COUNT
}

fn repeat_count(arguments: &str) -> Result<Value, String> {
    let Repeat { count, flow } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
    if count == 0 {
        return Err("循环次数应为正整数。".into());
    }
    if flow.len() != 3 || !flow.contains_key("result") {
        return Err(BAD_ARGS.into());
    }
    let completed = match (flow.get("state"), flow.get("previous")) {
        (Some(Value::Null), Some(Value::Null)) => 0,
        (Some(state), Some(previous)) if previous == "body" => state
            .as_u64()
            .filter(|n| (1..=count).contains(n))
            .ok_or(BAD_ARGS)?,
        _ => return Err(BAD_ARGS.into()),
    };
    if completed == count {
        return Ok(json!({"op":"done","value":count}));
    }
    let next = completed + 1;
    Ok(json!({"op":"run","branch":"body","value":next,"state":next}))
}

fn condition_step(name: &str, arguments: &str) -> Result<Value, String> {
    let mut args: serde_json::Map<String, Value> =
        serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
    let target = match args.remove("when") {
        None => true,
        Some(v) if v == "matched" => true,
        Some(v) if v == "unmatched" => false,
        _ => return Err(BAD_ARGS.into()),
    };
    let positive = |value: Option<Value>, default| match value {
        None => Ok(default),
        Some(v) => v.as_u64().filter(|n| *n > 0).ok_or(BAD_ARGS),
    };
    let interval = positive(args.remove("interval_ms"), DEFAULT_INTERVAL_MS)?;
    let timeout = if name == "wait_condition" {
        Some(positive(args.remove("timeout_ms"), DEFAULT_TIMEOUT_MS)?)
    } else {
        None
    };
    let flow = args
        .get("_flow")
        .and_then(Value::as_object)
        .ok_or(BAD_ARGS)?;
    if args.len() != 1
        || flow.len() != 5
        || flow.get("state") != Some(&Value::Null)
        || !flow.contains_key("result")
    {
        return Err(BAD_ARGS.into());
    }
    let elapsed = flow
        .get("elapsedMs")
        .and_then(Value::as_u64)
        .ok_or(BAD_ARGS)?;
    let matched = flow.get("matched").ok_or(BAD_ARGS)?;
    let previous = flow.get("previous").ok_or(BAD_ARGS)?;
    if !previous.is_null() {
        if !matched.is_null() {
            return Err(BAD_ARGS.into());
        }
        return match (timeout, previous.as_str()) {
            (Some(_), Some("matched")) => Ok(json!({"op":"done","useSample":true})),
            (Some(_), Some("timeout")) => Ok(json!({"op":"done"})),
            (None, Some("body")) => Ok(json!({"op":"wait","milliseconds":interval})),
            _ => Err(BAD_ARGS.into()),
        };
    }
    // A probe that finishes after the deadline must not trigger a late
    // action. A branch already selected above always finishes normally.
    match (matched, timeout) {
        (Value::Bool(_) | Value::Null, Some(limit)) if elapsed >= limit => {
            Ok(json!({"op":"run","branch":"timeout"}))
        }
        (Value::Null, _) => Ok(json!({"op":"check"})),
        (Value::Bool(value), _) if *value == target => {
            let branch = if timeout.is_some() { "matched" } else { "body" };
            Ok(json!({"op":"run","branch":branch,"useSample":true}))
        }
        (Value::Bool(_), Some(limit)) => {
            Ok(json!({"op":"wait","milliseconds":interval.min(limit-elapsed)}))
        }
        (Value::Bool(_), None) => Ok(json!({"op":"done","useSample":true})),
        _ => Err(BAD_ARGS.into()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn check(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("已取消".into())
    } else {
        Ok(())
    }
}

fn checked_delay(ms: u64) -> Result<u64, String> {
    if !(1..=MAX_WAIT_MS).contains(&ms) {
        return Err(format!("等待时间应为 1 至 {MAX_WAIT_MS} 毫秒。"));
    }
    Ok(ms)
}

fn wait(milliseconds: u64, cancelled: &AtomicBool) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_millis(milliseconds);
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        check(cancelled)?;
        std::thread::sleep(remaining.min(Duration::from_millis(20)));
    }
    Ok(json!({"milliseconds":milliseconds}))
}

fn execute(name: &str, arguments: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    check(cancelled)?;
    // Require objects because serde also accepts positional arrays for structs.
    if arguments.len() > 16 * 1024 || !arguments.trim_start().starts_with('{') {
        return Err(BAD_ARGS.into());
    }
    let value = match name {
        "repeat_count" => repeat_count(arguments)?,
        "wait_condition" | "while_condition" => condition_step(name, arguments)?,
        "random_integer" => {
            let RandomInteger { min, max } =
                serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            json!({"value":random_integer(min, max)?})
        }
        "wait" => {
            let Delay { milliseconds } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            wait(checked_delay(milliseconds)?, cancelled)?
        }
        "random_wait" => {
            let RandomDelay { min_ms, max_ms } =
                serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            let min = checked_delay(min_ms)? as i64;
            let max = checked_delay(max_ms)? as i64;
            wait(random_integer(min, max)? as u64, cancelled)?
        }
        "calculate" => {
            let Calculation { expression } =
                serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if !expression.is_ascii() {
                return Err(BAD_EXPRESSION.into());
            }
            calculate(&expression, &BTreeMap::new())?
        }
        "calculate_expression" => {
            let BoundCalculation {
                expression,
                variables,
            } = serde_json::from_str(arguments).map_err(|_| "请为每个表达式变量绑定一个数字。")?;
            calculate(&expression, &variables)?
        }
        "get_current_time" => {
            let Empty {} = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            json!({"local":local_time()?})
        }
        _ => dates::execute(name, arguments)?,
    };
    check(cancelled)?;
    Ok(value)
}

fn identifier_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn identifier_part(c: char) -> bool {
    identifier_start(c) || c.is_ascii_digit()
}

fn calculate(expression: &str, variables: &BTreeMap<String, f64>) -> Result<Value, String> {
    if expression.chars().count() > MAX_EXPRESSION {
        return Err(BAD_EXPRESSION.into());
    }
    for name in variables.keys() {
        if !name.starts_with(identifier_start) || !name.chars().all(identifier_part) {
            return Err("表达式变量名应以字母、汉字或下划线开头，后续还可以包含数字。".into());
        }
    }
    let mut input = expression;
    let parsed = Expression::parse(&mut input, variables, 1, 0)?;
    if !input.trim().is_empty() {
        return Err(BAD_EXPRESSION.into());
    }
    Ok(json!({"value":parsed.value()?}))
}

enum Expression {
    Number(f64),
    Negative(Box<Self>),
    Binary(Box<Self>, u8, Box<Self>),
}

impl Expression {
    fn parse(
        input: &mut &str,
        variables: &BTreeMap<String, f64>,
        minimum: u8,
        depth: usize,
    ) -> Result<Self, String> {
        if depth > 32 {
            return Err("表达式嵌套过深。".into());
        }
        *input = input.trim_start();
        let mut left = if let Some(tail) = input.strip_prefix('-') {
            *input = tail;
            Self::Negative(Box::new(Self::parse(input, variables, 3, depth + 1)?))
        } else if let Some(tail) = input.strip_prefix('(') {
            *input = tail;
            let nested = Self::parse(input, variables, 1, depth + 1)?;
            *input = input.trim_start().strip_prefix(')').ok_or(BAD_EXPRESSION)?;
            nested
        } else if input.starts_with(identifier_start) {
            let rest = input.trim_start_matches(identifier_part);
            let name = &input[..input.len() - rest.len()];
            *input = rest;
            Self::Number(
                *variables
                    .get(name)
                    .ok_or_else(|| format!("未绑定表达式变量「{name}」。"))?,
            )
        } else {
            let rest = input.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
            let number = input[..input.len() - rest.len()]
                .parse::<f64>()
                .map_err(|_| BAD_EXPRESSION)?;
            *input = rest;
            Self::Number(number)
        };
        loop {
            *input = input.trim_start();
            let Some(&op) = input.as_bytes().first() else {
                break;
            };
            let precedence = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                _ => break,
            };
            if precedence < minimum {
                break;
            }
            *input = &input[1..];
            let right = Self::parse(input, variables, precedence + 1, depth + 1)?;
            left = Self::Binary(Box::new(left), op, Box::new(right));
        }
        Ok(left)
    }

    fn value(&self) -> Result<f64, String> {
        let result = match self {
            Self::Number(n) => *n,
            Self::Negative(expr) => -expr.value()?,
            Self::Binary(left, op, right) => {
                let (a, b) = (left.value()?, right.value()?);
                match op {
                    b'+' => a + b,
                    b'-' => a - b,
                    b'*' => a * b,
                    b'/' if b == 0.0 => return Err("除数不能为零。".into()),
                    b'/' => a / b,
                    _ => return Err(BAD_EXPRESSION.into()),
                }
            }
        };
        if !result.is_finite() {
            return Err("数值超出可计算范围。".into());
        }
        Ok(result)
    }
}

fn local_time() -> Result<String, String> {
    #[cfg(windows)]
    let parts = {
        // SAFETY: GetLocalTime has no preconditions and returns a SYSTEMTIME by value.
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    };
    #[cfg(unix)]
    let parts = {
        use std::{mem::MaybeUninit, ptr};
        let mut result = MaybeUninit::<libc::tm>::uninit();
        // SAFETY: localtime_r writes the entire caller-owned tm on success.
        let t = unsafe {
            let now = libc::time(ptr::null_mut());
            if now == -1 || libc::localtime_r(&now, result.as_mut_ptr()).is_null() {
                return Err("无法获取本机时间。".into());
            }
            result.assume_init()
        };
        (
            t.tm_year + 1900,
            t.tm_mon + 1,
            t.tm_mday,
            t.tm_hour,
            t.tm_min,
            t.tm_sec,
        )
    };
    let (year, month, day, hour, minute, second) = parts;
    Ok(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &str, arguments: &str) -> Result<Value, String> {
        execute(name, arguments, &AtomicBool::new(false))
    }

    #[test]
    fn catalog_has_strict_schemas_and_no_approvals() {
        let tools = catalog();
        assert_eq!(tools.len(), 16);
        assert_eq!(tools[0]["outputSchema"]["required"], json!(["value"]));
        assert_eq!(
            tools[0]["outputSchema"]["properties"]["value"]["type"],
            "number"
        );
        for (item, name) in tools.iter().zip([
            "calculate",
            "get_current_time",
            "wait",
            "random_integer",
            "random_wait",
            "repeat_count",
            "wait_condition",
            "while_condition",
            "calculate_expression",
            "timestamp_to_date",
            "date_to_timestamp",
            "format_date",
            "add_time",
            "time_difference",
            "wait_duration",
            "wait_until",
        ]) {
            assert_eq!(item["name"], name);
            assert_eq!(item["group"], "basic");
            assert_eq!(item["approval"], false);
            assert_eq!(item["parameters"]["type"], "object");
            assert_eq!(item["parameters"]["additionalProperties"], false);
            for args in [r#"{"other":"arg"}"#, "[]", "null", "{}{}", r#"["123"]"#] {
                assert!(run(name, args).is_err());
            }
        }
        assert!(run("unknown", "{}").is_err());
        assert!(run("calculate", r#"{"expression":"1","expression":"2"}"#).is_err());
        assert!(run("calculate", r#"{"expression":3}"#).is_err());
    }

    #[test]
    fn repeat_returns_one_branch_per_call_then_finishes() {
        let mut flow = json!({"state":null,"previous":null,"result":null});
        for i in 1..=3 {
            let step = run("repeat_count", &json!({"_flow":flow}).to_string()).unwrap();
            assert_eq!(
                step,
                json!({"op":"run","branch":"body","value":i,"state":i})
            );
            flow = json!({"state":step["state"],"previous":step["branch"],"result":{"x":i}});
        }
        assert_eq!(
            run("repeat_count", &json!({"_flow":flow}).to_string()).unwrap(),
            json!({"op":"done","value":3})
        );
        let last =
            json!({"count":u64::MAX,"_flow":{"state":u64::MAX,"previous":"body","result":null}});
        assert_eq!(
            run("repeat_count", &last.to_string()).unwrap(),
            json!({"op":"done","value":u64::MAX})
        );
    }

    #[test]
    fn repeat_rejects_invalid_counts_and_inconsistent_state() {
        for count in [json!(0), json!(-1), json!(1.5), json!("2"), json!(null)] {
            let args = json!({"count":count,"_flow":{"state":null,"previous":null,"result":null}});
            assert!(run("repeat_count", &args.to_string()).is_err());
        }
        for args in [
            json!({}),
            json!({"_flow":[null,null,null]}),
            json!({"_flow":{"state":null,"previous":null}}),
            json!({"_flow":{"state":0,"previous":"body","result":null}}),
            json!({"_flow":{"state":4,"previous":"body","result":null}}),
            json!({"_flow":{"state":1,"previous":null,"result":null}}),
            json!({"_flow":{"state":null,"previous":"body","result":null}}),
            json!({"_flow":{"state":1,"previous":"other","result":null}}),
        ] {
            assert!(run("repeat_count", &args.to_string()).is_err(), "{args}");
        }
    }

    #[test]
    fn waiting_checks_immediately_and_limits_delay_to_remaining_time() {
        let step = |matched: Option<bool>, previous: Option<&str>, elapsed| {
            run("wait_condition", &json!({"_flow":{"state":null,"previous":previous,"result":null,"matched":matched,"elapsedMs":elapsed}}).to_string()).unwrap()
        };
        assert_eq!(step(None, None, 0), json!({"op":"check"}));
        assert_eq!(
            step(Some(false), None, 0),
            json!({"op":"wait","milliseconds":500})
        );
        assert_eq!(step(None, None, 500), json!({"op":"check"}));
        assert_eq!(
            step(Some(false), None, 9999),
            json!({"op":"wait","milliseconds":1})
        );
        assert_eq!(
            step(None, None, 10000),
            json!({"op":"run","branch":"timeout"})
        );
        assert_eq!(
            step(Some(false), None, 10001),
            json!({"op":"run","branch":"timeout"})
        );
        assert_eq!(
            step(Some(true), None, 10001),
            json!({"op":"run","branch":"timeout"})
        );
        assert_eq!(step(None, Some("timeout"), 10002), json!({"op":"done"}));
        assert_eq!(
            step(Some(true), None, 9999),
            json!({"op":"run","branch":"matched","useSample":true})
        );
        assert_eq!(
            step(None, Some("matched"), 10002),
            json!({"op":"done","useSample":true})
        );
    }

    #[test]
    fn loop_checks_before_each_run_and_waits_only_after_the_body() {
        let step = |matched: Option<bool>, previous: Option<&str>| {
            run("while_condition", &json!({"when":"unmatched","interval_ms":100001,"_flow":{"state":null,"previous":previous,"result":null,"matched":matched,"elapsedMs":20000}}).to_string()).unwrap()
        };
        assert_eq!(step(None, None), json!({"op":"check"}));
        assert_eq!(
            step(Some(false), None),
            json!({"op":"run","branch":"body","useSample":true})
        );
        assert_eq!(
            step(None, Some("body")),
            json!({"op":"wait","milliseconds":100001})
        );
        assert_eq!(
            step(Some(true), None),
            json!({"op":"done","useSample":true})
        );
    }

    #[test]
    fn conditions_reject_invalid_parameters_and_inconsistent_feedback() {
        let flow = json!({"state":null,"previous":null,"result":null,"matched":null,"elapsedMs":0});
        for name in ["wait_condition", "while_condition"] {
            for mut args in [
                json!({"when":"other"}),
                json!({"when":null}),
                json!({"interval_ms":0}),
                json!({"interval_ms":0.5}),
                json!({"timeout_ms":0}),
                json!({"extra":1}),
            ] {
                args["_flow"] = flow.clone();
                assert!(run(name, &args.to_string()).is_err(), "{args}");
            }
            for (field, value) in [
                ("matched", json!(1)),
                ("state", json!(true)),
                ("elapsedMs", json!(-1)),
                ("previous", json!("other")),
                ("extra", Value::Null),
            ] {
                let mut args = json!({"_flow":flow});
                args["_flow"][field] = value;
                assert!(run(name, &args.to_string()).is_err(), "{args}");
            }
            let mut args = json!({"_flow":flow});
            args["_flow"]["previous"] = json!(if name == "wait_condition" {
                "matched"
            } else {
                "body"
            });
            args["_flow"]["matched"] = json!(true);
            assert!(run(name, &args.to_string()).is_err());
            for key in flow.as_object().unwrap().keys() {
                let mut incomplete = flow.clone();
                incomplete.as_object_mut().unwrap().remove(key);
                assert!(run(name, &json!({"_flow":incomplete}).to_string()).is_err());
            }
        }
        assert!(
            run(
                "while_condition",
                &json!({"_flow":flow,"timeout_ms":5}).to_string()
            )
            .is_err()
        );
    }

    #[test]
    fn arithmetic_is_bounded_and_respects_precedence_and_unary_minus() {
        let calc = |s: &str| run("calculate", &json!({"expression":s}).to_string());
        for (expression, expected) in [
            ("2 + 3 * 5", 17.0),
            ("-(7.5 - 1.5) / -2", 3.0),
            ("1--2", 3.0),
            ("10 - 3 - 2", 5.0),
            ("8/4/2", 1.0),
            ("-.5 * 3", -1.5),
        ] {
            let value = calc(expression).unwrap();
            assert_eq!(value["value"].as_f64(), Some(expected));
        }
        for invalid in [
            "", ".", "+1", "1e20", "1..0", "1 2", "(1", "1)", "x()", "1;2", "2**3",
        ] {
            assert!(calc(invalid).is_err());
        }
        assert!(calc(&"1".repeat(MAX_EXPRESSION + 1)).is_err());
        assert!(calc(&format!("{}1", "-".repeat(50))).is_err());
        assert!(calc("4 / (3 - 3)").is_err());
        assert!(calc(&"9".repeat(400)).is_err());
    }

    #[test]
    fn expression_names_resolve_only_to_supplied_numbers() {
        let calc = |expression: &str, variables: Value| {
            run(
                "calculate_expression",
                &json!({"expression":expression,"variables":variables}).to_string(),
            )
        };
        let vars = json!({"单价":12.5,"n2":3,"_discount":2});
        assert_eq!(
            calc("-(单价*n2 - _discount) / 2", vars.clone()).unwrap()["value"],
            -17.75
        );
        for expression in [
            "单价 + 未定义",
            "单价.value",
            "单价()",
            "单价[0]",
            "单价;1",
            "单价/(n2-3)",
            "2单价",
        ] {
            assert!(calc(expression, vars.clone()).is_err());
        }
        for invalid in [
            json!({"n":"1+2"}),
            json!({"n":true}),
            json!({"n":{"$var":"x"}}),
            json!({"n":[2]}),
            json!({"n":2,"1bad":1}),
            json!({"n":2,"":3}),
        ] {
            assert!(calc("n", invalid).is_err());
        }
        assert!(calc(&"名".repeat(MAX_EXPRESSION + 1), json!({})).is_err());
        assert!(run("calculate", r#"{"expression":"n","variables":{"n":2}}"#).is_err());
    }

    #[test]
    fn time_is_local_and_cancellable() {
        let value = run("get_current_time", "{}").unwrap();
        let local = value["local"].as_str().unwrap();
        assert_eq!(local.len(), 19);
        assert_eq!(&local[10..11], " ");
        assert_eq!(
            execute("get_current_time", "{}", &AtomicBool::new(true)).unwrap_err(),
            "已取消"
        );
    }

    #[test]
    fn random_integer_accepts_signed_safe_inclusive_ranges() {
        for endpoint in [-MAX_SAFE_INTEGER, -1, 0, MAX_SAFE_INTEGER] {
            let args = json!({"min":endpoint,"max":endpoint});
            assert_eq!(
                run("random_integer", &args.to_string()).unwrap(),
                json!({"value":endpoint})
            );
        }
        for (args, range) in [
            (json!({}), 0..=10),
            (json!({"max":0}), 0..=0),
            (json!({"min":10}), 10..=10),
            (json!({"min":-8,"max":-3}), -8..=-3),
            (
                json!({"min":-MAX_SAFE_INTEGER,"max":MAX_SAFE_INTEGER}),
                -MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER,
            ),
        ] {
            let result = run("random_integer", &args.to_string()).unwrap();
            assert!(range.contains(&result["value"].as_i64().unwrap()));
        }
        for args in [
            json!({"min":1,"max":0}),
            json!({"min":-MAX_SAFE_INTEGER-1}),
            json!({"max":MAX_SAFE_INTEGER+1}),
            json!({"min":null}),
            json!({"min":"0"}),
            json!({"max":1.5}),
        ] {
            assert!(run("random_integer", &args.to_string()).is_err());
        }
    }

    #[test]
    fn random_wait_validates_both_bounds_and_reports_the_selected_delay() {
        let defaults: RandomDelay = serde_json::from_str("{}").unwrap();
        assert_eq!((defaults.min_ms, defaults.max_ms), (500, 1000));
        for args in [
            json!({"min_ms":0}),
            json!({"max_ms":MAX_WAIT_MS+1}),
            json!({"min_ms":3,"max_ms":2}),
            json!({"min_ms":1.5}),
            json!({"max_ms":"1"}),
            json!({"min_ms":null}),
        ] {
            assert!(run("random_wait", &args.to_string()).is_err());
        }
        for max in [1, 5] {
            let args = json!({"min_ms":1,"max_ms":max});
            let start = Instant::now();
            let result = run("random_wait", &args.to_string()).unwrap();
            let ms = result["milliseconds"].as_u64().unwrap();
            assert!((1..=max).contains(&ms));
            assert!(start.elapsed() >= Duration::from_millis(ms));
        }
    }

    #[test]
    fn wait_accepts_only_bounded_positive_integers_and_can_be_interrupted() {
        for ms in ["0", "-1", "10001", "0.5", r#""1""#] {
            assert!(run("wait", &format!(r#"{{"milliseconds":{ms}}}"#)).is_err());
        }
        let before = Instant::now();
        assert_eq!(
            run("wait", r#"{"milliseconds":5}"#).unwrap(),
            json!({"milliseconds":5})
        );
        assert!(before.elapsed() >= Duration::from_millis(5));

        assert_wait_interruptible("wait", r#"{"milliseconds":10000}"#);
        assert_wait_interruptible("random_wait", r#"{"min_ms":10000,"max_ms":10000}"#);
    }

    fn assert_wait_interruptible(name: &str, arguments: &str) {
        let cancelled = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(25));
                cancelled.store(true, Ordering::Release);
            });
            let start = Instant::now();
            assert_eq!(execute(name, arguments, &cancelled).unwrap_err(), "已取消");
            assert!(start.elapsed() < Duration::from_secs(2));
        });
    }
}
