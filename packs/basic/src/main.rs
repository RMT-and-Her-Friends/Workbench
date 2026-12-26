//! Local time, cancellable delay, decimal arithmetic and counted loops.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_EXPRESSION: usize = 512;
const MAX_WAIT_MS: u64 = 10_000;
const DEFAULT_COUNT: u64 = 3;
const BAD_ARGS: &str = "工具参数格式不正确。";
const BAD_EXPRESSION: &str = "请输入有效的四则运算表达式。";

fn main() {
    rmt_mcp_server::serve("rmt-basic", env!("CARGO_PKG_VERSION"), catalog(), execute)
}

fn catalog() -> Vec<Value> {
    vec![
        json!({
            "name":"calculate", "title":"计算", "group":"basic",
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
            "name":"get_current_time", "title":"获取本机时间", "group":"basic",
            "description":"获取用户电脑的本地日期和时间，精确到秒。",
            "approval":false, "parameters":{
                "type":"object","properties":{},"required":[],"additionalProperties":false
            }
        }),
        json!({
            "name":"wait", "title":"等待", "group":"basic",
            "description":"等待指定毫秒数再执行后续步骤。适合短暂等待窗口刷新，最长 10 秒，支持中途停止。",
            "approval":false, "parameters":{
                "type":"object","additionalProperties":false,"required":["milliseconds"],
                "properties":{"milliseconds":{"type":"integer","minimum":1,"maximum":MAX_WAIT_MS}}
            }
        }),
        json!({
            "name":"repeat_count", "title":"次数循环", "group":"basic",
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
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Calculation {
    expression: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delay {
    milliseconds: u64,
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

fn execute(name: &str, arguments: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    check(cancelled)?;
    // Require objects because serde also accepts positional arrays for structs.
    if arguments.len() > 16 * 1024 || !arguments.trim_start().starts_with('{') {
        return Err(BAD_ARGS.into());
    }
    let value = match name {
        "repeat_count" => repeat_count(arguments)?,
        "wait" => {
            let Delay { milliseconds } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if !(1..=MAX_WAIT_MS).contains(&milliseconds) {
                return Err("等待时间应为 1 至 10000 毫秒。".into());
            }
            let deadline = Instant::now() + Duration::from_millis(milliseconds);
            while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                check(cancelled)?;
                std::thread::sleep(remaining.min(Duration::from_millis(20)));
            }
            json!({"milliseconds":milliseconds})
        }
        "calculate" => {
            let Calculation { expression } =
                serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if expression.len() > MAX_EXPRESSION || !expression.is_ascii() {
                return Err(BAD_EXPRESSION.into());
            }
            let mut input = expression.as_str();
            let parsed = Expression::parse(&mut input, 1, 0)?;
            if !input.trim().is_empty() {
                return Err(BAD_EXPRESSION.into());
            }
            json!({"value":parsed.value()?})
        }
        "get_current_time" => {
            let Empty {} = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            json!({"local":local_time()?})
        }
        _ => return Err("不支持此工具。".into()),
    };
    check(cancelled)?;
    Ok(value)
}

enum Expression {
    Number(f64),
    Negative(Box<Self>),
    Binary(Box<Self>, u8, Box<Self>),
}

impl Expression {
    fn parse(input: &mut &str, minimum: u8, depth: usize) -> Result<Self, String> {
        if depth > 32 {
            return Err("表达式嵌套过深。".into());
        }
        *input = input.trim_start();
        let mut left = if let Some(tail) = input.strip_prefix('-') {
            *input = tail;
            Self::Negative(Box::new(Self::parse(input, 3, depth + 1)?))
        } else if let Some(tail) = input.strip_prefix('(') {
            *input = tail;
            let nested = Self::parse(input, 1, depth + 1)?;
            *input = input.trim_start().strip_prefix(')').ok_or(BAD_EXPRESSION)?;
            nested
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
            let right = Self::parse(input, precedence + 1, depth + 1)?;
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
        assert_eq!(tools.len(), 4);
        assert_eq!(tools[0]["outputSchema"]["required"], json!(["value"]));
        assert_eq!(
            tools[0]["outputSchema"]["properties"]["value"]["type"],
            "number"
        );
        for (item, name) in
            tools
                .iter()
                .zip(["calculate", "get_current_time", "wait", "repeat_count"])
        {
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

        let cancelled = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(25));
                cancelled.store(true, Ordering::Release);
            });
            let start = Instant::now();
            assert_eq!(
                execute("wait", r#"{"milliseconds":10000}"#, &cancelled).unwrap_err(),
                "已取消"
            );
            assert!(start.elapsed() < Duration::from_secs(2));
        });
    }
}
