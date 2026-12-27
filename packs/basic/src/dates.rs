//! Civil dates never inherit a machine time zone. Only conversion to/from a
//! Unix instant applies the caller's fixed UTC offset.
use super::{BAD_ARGS, MAX_SAFE_INTEGER};
use jiff::{SignedDuration, Timestamp, civil::DateTime, fmt::strtime};
use serde::Deserialize;
use serde_json::{Value, json};

const EPOCH: DateTime = DateTime::constant(1970, 1, 1, 0, 0, 0, 0);
const DATE_RANGE: &str = "日期超出范围，年份应为 0001 至 9999。";
const DATE_FORMAT: &str = "请使用 YYYY-MM-DD 或 YYYY-MM-DD HH:mm:ss，可附加三位毫秒。";
const DEFAULT_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const MAX_FORMAT: usize = 128;

fn tool(
    name: &str,
    title: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    output: Value,
) -> Value {
    let mut spec = json!({
        "name":name,"risk":"localRead","title":title,"group":"basic","approval":false,"description":description,
        "parameters":{"type":"object","additionalProperties":false,"required":required,"properties":properties}
    });
    if let Some(fields) = output.as_object() {
        let keys: Vec<_> = fields.keys().collect();
        spec["outputSchema"] = json!({"type":"object","additionalProperties":false,"required":keys,"properties":output});
    }
    spec
}

pub(super) fn catalog() -> Vec<Value> {
    let date = |title: &str| json!({"type":"string","title":title,"description":DATE_FORMAT,"minLength":10,"maxLength":23});
    let offset = json!({"type":"integer","title":"UTC 偏移（分钟）","minimum":-840,"maximum":840,"default":0,
        "description":"默认 UTC。北京时间填 480，UTC-05:00 填 -300。使用固定偏移，不自动切换夏令时。"});
    let precision = json!({"type":"string","title":"时间戳单位","enum":["milliseconds","seconds"],"default":"milliseconds"});
    let units = |default: &str| {
        json!({"type":"string","title":"单位",
        "enum":["milliseconds","seconds","minutes","hours","days"],"default":default})
    };
    let date_output = json!({"date":{"type":"string","title":"日期时间"}});
    let flow = json!({
        "type":"object","additionalProperties":false,"required":["state","previous","result"],
        "properties":{"state":{"enum":[null,"waiting","ready"]},"previous":{"enum":[null,"body"]},"result":{}}
    });
    vec![
        tool(
            "timestamp_to_date",
            "时间戳转日期",
            "将 Unix 秒或毫秒时间戳转为对应时区的日期时间。默认 UTC，北京时间填 480。",
            json!({
                "timestamp":{"type":"integer","title":"Unix 时间戳"},"unit":precision,"offset_minutes":offset
            }),
            &["timestamp"],
            date_output.clone(),
        ),
        tool(
            "date_to_timestamp",
            "日期转时间戳",
            "将日期时间转为 Unix 时间戳。默认 UTC，北京时间填 480。输出秒时向下取整。",
            json!({
                "date":date("日期时间"),"unit":precision,"offset_minutes":offset
            }),
            &["date"],
            json!({"timestamp":{"type":"integer","title":"Unix 时间戳"}}),
        ),
        tool(
            "format_date",
            "格式化日期",
            "按自定义格式输出日期时间，例如 %Y年%m月%d日 %H:%M:%S.%3f。",
            json!({
                "date":date("日期时间"),
                "format":{"type":"string","title":"输出格式","default":DEFAULT_FORMAT,"minLength":1,"maxLength":MAX_FORMAT,
                    "description":"%Y 年、%m 月、%d 日、%H 时、%M 分、%S 秒、%3f 毫秒、%% 百分号。"}
            }),
            &["date"],
            json!({"text":{"type":"string","title":"格式化结果"}}),
        ),
        tool(
            "add_time",
            "时间加减",
            "在日期时间上加减整数时长，负数表示减去。一天按 24 小时计算。",
            json!({
                "date":date("起始时间"),"amount":{"type":"integer","title":"增减量","minimum":-MAX_SAFE_INTEGER,"maximum":MAX_SAFE_INTEGER},
                "unit":units("seconds")
            }),
            &["date", "amount"],
            date_output,
        ),
        tool(
            "time_difference",
            "时间差",
            "计算同一固定时区内的结束时间减开始时间，保留小数。一天按 24 小时计算。",
            json!({
                "start":date("开始时间"),"end":date("结束时间"),"unit":units("seconds")
            }),
            &["start", "end"],
            json!({"value":{"type":"number","title":"时间差"}}),
        ),
        tool(
            "wait_duration",
            "等待时长",
            "等待指定的正整数时长后执行分支，支持长时间等待和中途停止。一天按 24 小时计算。",
            json!({
                "amount":{"type":"integer","title":"等待时长","minimum":1,"maximum":MAX_SAFE_INTEGER},
                "unit":units("milliseconds"),"_flow":flow
            }),
            &["amount", "_flow"],
            Value::Null,
        ),
        tool(
            "wait_until",
            "等待到指定时间",
            "等待到目标日期时间后执行分支。默认 UTC，北京时间填 480。已到或已过则立即执行，支持中途停止。",
            json!({
                "date":date("目标日期时间"),"offset_minutes":offset,"_flow":flow
            }),
            &["date", "_flow"],
            Value::Null,
        ),
    ]
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Unit {
    #[default]
    Milliseconds,
    Seconds,
    Minutes,
    Hours,
    Days,
}

impl Unit {
    fn milliseconds(self) -> i64 {
        match self {
            Self::Milliseconds => 1,
            Self::Seconds => 1000,
            Self::Minutes => 60_000,
            Self::Hours => 3_600_000,
            Self::Days => 86_400_000,
        }
    }

    fn precision(self) -> Result<i64, String> {
        match self {
            Self::Milliseconds | Self::Seconds => Ok(self.milliseconds()),
            _ => Err("时间戳仅支持秒或毫秒。".into()),
        }
    }

    fn duration(self, amount: i64) -> Result<i64, String> {
        amount
            .checked_mul(self.milliseconds())
            .filter(|ms| ms.unsigned_abs() <= MAX_SAFE_INTEGER as u64)
            .ok_or_else(|| "时长超出安全毫秒范围。".into())
    }
}

fn seconds() -> Unit {
    Unit::Seconds
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FromTimestamp {
    timestamp: i64,
    #[serde(default)]
    unit: Unit,
    #[serde(default)]
    offset_minutes: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToTimestamp {
    date: String,
    #[serde(default)]
    unit: Unit,
    #[serde(default)]
    offset_minutes: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Format {
    date: String,
    #[serde(default = "default_format")]
    format: String,
}

fn default_format() -> String {
    DEFAULT_FORMAT.into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    date: String,
    amount: i64,
    #[serde(default = "seconds")]
    unit: Unit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Difference {
    start: String,
    end: String,
    #[serde(default = "seconds")]
    unit: Unit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DurationWait {
    amount: i64,
    #[serde(default)]
    unit: Unit,
    #[serde(rename = "_flow")]
    flow: Context,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Until {
    date: String,
    #[serde(default)]
    offset_minutes: i32,
    #[serde(rename = "_flow")]
    flow: Context,
}

fn parse(input: &str) -> Result<DateTime, String> {
    let normalized = match input.len() {
        10 => format!("{input} 00:00:00"),
        19 | 23 => input.replace('T', " "),
        _ => return Err(DATE_FORMAT.into()),
    };
    let format = if normalized.len() == 23 {
        "%F %T.%3f"
    } else {
        DEFAULT_FORMAT
    };
    let date = DateTime::strptime(format, &normalized).map_err(|_| DATE_FORMAT)?;
    // Reject normalized leap seconds, missing padding and unexpected whitespace.
    if date.year() < 1 || date.strftime(format).to_string() != normalized {
        return Err(DATE_FORMAT.into());
    }
    Ok(date)
}

fn offset_ms(minutes: i32) -> Result<i64, String> {
    if !(-840..=840).contains(&minutes) {
        return Err("UTC 偏移应为 -840 至 840 分钟。".into());
    }
    Ok(i64::from(minutes) * 60_000)
}

fn unix_ms(date: &str, minutes: i32) -> Result<i64, String> {
    Ok(parse(date)?.duration_since(EPOCH).as_millis() as i64 - offset_ms(minutes)?)
}

fn shifted(date: DateTime, ms: i64) -> Result<Value, String> {
    let result = date
        .checked_add(SignedDuration::from_millis(ms))
        .map_err(|_| DATE_RANGE)?;
    if result.year() < 1 {
        return Err(DATE_RANGE.into());
    }
    let format = if result.millisecond() == 0 {
        DEFAULT_FORMAT
    } else {
        "%F %T.%3f"
    };
    Ok(json!({"date":result.strftime(format).to_string()}))
}

type Context = serde_json::Map<String, Value>;

enum Wait {
    Duration(i64),
    Until(i64),
}

// Each call returns immediately. The host owns the interruptible wait and
// sends back only the continuation state, even when the branch is empty.
fn decision(flow: Context, wait: Wait, now: i64) -> Result<Value, String> {
    let state = flow.get("state").ok_or(BAD_ARGS)?;
    let previous = flow.get("previous").ok_or(BAD_ARGS)?;
    let result = flow.get("result").ok_or(BAD_ARGS)?;
    if flow.len() != 3 {
        return Err(BAD_ARGS.into());
    }
    if previous == "body" && state == "ready" {
        return Ok(json!({"op":"done"}));
    }
    if !previous.is_null() || !result.is_null() || !(state.is_null() || state == "waiting") {
        return Err(BAD_ARGS.into());
    }
    let remaining = match wait {
        Wait::Duration(ms) if state.is_null() => ms,
        Wait::Duration(_) => 0,
        // Re-check the wall clock after sleep or clock changes.
        Wait::Until(target) => target.saturating_sub(now).min(60_000),
    };
    if remaining > 0 {
        Ok(json!({"op":"wait","milliseconds":remaining,"state":"waiting"}))
    } else {
        Ok(json!({"op":"run","branch":"body","state":"ready"}))
    }
}

pub(super) fn execute(name: &str, arguments: &str) -> Result<Value, String> {
    match name {
        "timestamp_to_date" => {
            let args: FromTimestamp = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            let offset = offset_ms(args.offset_minutes)?;
            let ms = args
                .timestamp
                .checked_mul(args.unit.precision()?)
                .and_then(|value| value.checked_add(offset))
                .ok_or(DATE_RANGE)?;
            shifted(EPOCH, ms)
        }
        "date_to_timestamp" => {
            let args: ToTimestamp = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            let ms = unix_ms(&args.date, args.offset_minutes)?;
            Ok(json!({"timestamp":ms.div_euclid(args.unit.precision()?)}))
        }
        "format_date" => {
            let args: Format = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if args.format.is_empty() || args.format.chars().count() > MAX_FORMAT {
                return Err(format!("输出格式应为 1 至 {MAX_FORMAT} 个字符。"));
            }
            // User-supplied directives may fail. Avoid Display::to_string here.
            let text = strtime::format(&args.format, parse(&args.date)?)
                .map_err(|_| "请检查日期输出格式。")?;
            Ok(json!({"text":text}))
        }
        "add_time" => {
            let args: Add = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            shifted(parse(&args.date)?, args.unit.duration(args.amount)?)
        }
        "time_difference" => {
            let args: Difference = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            let ms = parse(&args.end)?
                .duration_since(parse(&args.start)?)
                .as_millis();
            Ok(json!({"value":ms as f64 / args.unit.milliseconds() as f64}))
        }
        "wait_duration" => {
            let args: DurationWait = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if args.amount < 1 {
                return Err("等待时长必须为正整数。".into());
            }
            decision(
                args.flow,
                Wait::Duration(args.unit.duration(args.amount)?),
                0,
            )
        }
        "wait_until" => {
            let args: Until = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            let target = unix_ms(&args.date, args.offset_minutes)?;
            decision(
                args.flow,
                Wait::Until(target),
                Timestamp::now().as_millisecond(),
            )
        }
        _ => Err("不支持此工具。".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn call(name: &str, input: Value) -> Result<Value, String> {
        crate::execute(name, &input.to_string(), &AtomicBool::new(false))
    }

    #[test]
    fn timestamp_round_trips_include_negative_instants_offsets_and_boundaries() {
        for (stamp, unit, offset, date) in [
            (0, "milliseconds", 480, "1970-01-01 08:00:00"),
            (-1, "milliseconds", 0, "1969-12-31 23:59:59.999"),
            (5, "seconds", -330, "1969-12-31 18:30:05"),
            (
                -62_135_596_800_000i64,
                "milliseconds",
                0,
                "0001-01-01 00:00:00",
            ),
            (
                253_402_300_799_999,
                "milliseconds",
                0,
                "9999-12-31 23:59:59.999",
            ),
        ] {
            let output = call(
                "timestamp_to_date",
                json!({"timestamp":stamp, "unit":unit,"offset_minutes":offset}),
            )
            .unwrap();
            assert_eq!(output["date"], date);
            let back = call(
                "date_to_timestamp",
                json!({"date":date, "unit":unit,"offset_minutes":offset}),
            )
            .unwrap();
            assert_eq!(back["timestamp"], stamp);
        }
        assert_eq!(
            call(
                "date_to_timestamp",
                json!({"date":"1969-12-31T23:59:59.999","unit":"seconds"})
            )
            .unwrap()["timestamp"],
            -1
        );
        assert_eq!(
            call("date_to_timestamp", json!({"date":"1970-01-01"})).unwrap()["timestamp"],
            0
        );
        assert_eq!(
            call("timestamp_to_date", json!({"timestamp":1})).unwrap()["date"],
            "1970-01-01 00:00:00.001"
        );
    }

    #[test]
    fn calendar_operations_use_real_dates_and_keep_subseconds() {
        let date = "2024-03-01 00:00:00";
        let leap = "2024-02-29 23:59:59.900";
        assert_eq!(
            call(
                "add_time",
                json!({"date":date,"amount":-100,"unit":"milliseconds"})
            )
            .unwrap()["date"],
            leap
        );
        assert_eq!(
            call(
                "add_time",
                json!({"date":"2024-02-28","amount":2,"unit":"days"})
            )
            .unwrap()["date"],
            date
        );
        assert_eq!(
            call("add_time", json!({"date":date,"amount":-1})).unwrap()["date"],
            "2024-02-29 23:59:59"
        );
        assert_eq!(
            call("time_difference", json!({"start":date,"end":leap})).unwrap()["value"],
            -0.1
        );
        assert_eq!(
            call(
                "time_difference",
                json!({"start":"2024-02-29 12:00:00","end":date,"unit":"days"})
            )
            .unwrap()["value"],
            0.5
        );
        assert_eq!(
            call(
                "format_date",
                json!({"date":leap,"format":"%Y年%m月%d日 %H:%M:%S.%3f %%"})
            )
            .unwrap()["text"],
            "2024年02月29日 23:59:59.900 %"
        );
    }

    #[test]
    fn malformed_dates_and_huge_intervals_fail_without_normalization_or_panics() {
        for date in [
            "0000-12-31",
            "2023-02-29",
            "2024-13-01",
            "2024-01-01 24:00:00",
            "2024-01-01 23:59:60",
            "2024-01-01T11:22:33Z",
            "2024-01-01 12:00:00.1234",
            "2024-01-01T00:00:00+08:00",
        ] {
            assert!(
                call("date_to_timestamp", json!({"date":date})).is_err(),
                "{date}"
            );
        }
        for args in [
            json!({"timestamp":1.5}),
            json!({"timestamp":0,"unit":"minutes"}),
            json!({"timestamp":0,"offset_minutes":841}),
            json!({"timestamp":0,"offset_minutes":-841}),
            json!({"timestamp":i64::MIN}),
            json!({"timestamp":i64::MAX}),
            json!({"timestamp":i64::MAX,"unit":"seconds"}),
            json!({"timestamp":i64::MIN,"offset_minutes":-1}),
        ] {
            assert!(call("timestamp_to_date", args).is_err());
        }
        for args in [
            json!({"date":"9999-12-31 23:59:59","amount":1}),
            json!({"date":"0001-01-01","amount":-1}),
            json!({"date":"2024-01-01","amount":i64::MIN,"unit":"days"}),
        ] {
            assert!(call("add_time", args).is_err());
        }
        for format in ["", "%", "%Z", "%9999999f", &"x".repeat(MAX_FORMAT + 1)] {
            assert!(call("format_date", json!({"date":"2024-01-01","format":format})).is_err());
        }
    }

    fn context(state: Value, previous: Value) -> Value {
        json!({"state":state,"previous":previous,"result":null})
    }

    #[test]
    fn long_wait_yields_to_host_then_runs_branch_once_and_checks_cancellation() {
        let first = context(Value::Null, Value::Null);
        let mut args = json!({"amount":2,"unit":"days","_flow":first});
        let wait = call("wait_duration", args.clone()).unwrap();
        assert_eq!(
            wait,
            json!({"op":"wait","milliseconds":172800000,"state":"waiting"})
        );
        args["_flow"]["state"] = wait["state"].clone();
        assert_eq!(
            crate::execute("wait_duration", &args.to_string(), &AtomicBool::new(true)).unwrap_err(),
            "已取消"
        );
        let run = call("wait_duration", args.clone()).unwrap();
        assert_eq!(run, json!({"op":"run","branch":"body","state":"ready"}));
        args["_flow"] = context(run["state"].clone(), run["branch"].clone());
        assert_eq!(call("wait_duration", args).unwrap(), json!({"op":"done"}));
        for flow in [
            json!([null, null, null]),
            json!({"state":null,"previous":null}),
            json!({"state":null,"previous":null,"result":null,"extra":true}),
        ] {
            assert!(call("wait_duration", json!({"amount":1,"_flow":flow})).is_err());
        }
        for amount in [0, -1, i64::MIN, i64::MAX, MAX_SAFE_INTEGER] {
            assert!(
                call(
                    "wait_duration",
                    json!({"amount":amount,"unit":"days","_flow":first})
                )
                .is_err()
            );
        }
        assert!(
            call(
                "wait_duration",
                json!({"amount":1,"_flow":context(json!("ready"),Value::Null)})
            )
            .is_err()
        );
        assert!(
            call(
                "wait_duration",
                json!({"amount":1,"_flow":context(Value::Null,json!("body"))})
            )
            .is_err()
        );
    }

    #[test]
    fn target_time_rechecks_wall_clock_and_skips_wait_for_past_dates() {
        let first = context(Value::Null, Value::Null);
        let check = |now| {
            decision(
                serde_json::from_value(context(json!("waiting"), Value::Null)).unwrap(),
                Wait::Until(120_000),
                now,
            )
            .unwrap()
        };
        assert_eq!(check(0)["milliseconds"], 60_000);
        assert_eq!(check(119_999)["milliseconds"], 1);
        assert_eq!(check(120_000)["op"], "run");
        assert_eq!(check(121_000)["op"], "run");
        let past = json!({"date":"1970-01-01 08:00:00","offset_minutes":480,"_flow":first});
        assert_eq!(call("wait_until", past).unwrap()["op"], "run");
        let future = json!({"date":"9999-12-31","_flow":first});
        assert_eq!(call("wait_until", future.clone()).unwrap()["op"], "wait");
        assert_eq!(
            crate::execute("wait_until", &future.to_string(), &AtomicBool::new(true)).unwrap_err(),
            "已取消"
        );
    }
}
