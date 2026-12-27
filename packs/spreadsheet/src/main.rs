//! Local spreadsheet tools. Never launch Excel, evaluate formulas or resolve external resources.
mod catalog;
mod csv;
mod storage;
#[cfg(test)]
mod tests;
mod xlsx;

use rmt_local_path::{check, save::SaveError};
use rmt_mcp_server::{Effect, ToolError};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

const MAX_BYTES: usize = 64 * 1024;
const MAX_FILE: usize = 4 * 1024 * 1024;
const MAX_CELLS: usize = 100_000;
const MAX_REGION: usize = 4096;
const MAX_ROW: usize = 1_048_576;
const MAX_COL: usize = 16_384;
const BAD_ARGS: &str = "请检查表格工具参数，行列从 1 开始。";
const BAD_RANGE: &str = "区域超出表格范围，请检查起始位置和行列数。";
const LARGE: &str = "表格文件限 4 MiB，工作表最多 10 万个单元格。";
const REDUCE: &str = "单次最多读写 4096 格，结果最多 64 KiB，请缩小区域分批处理。";

type Grid = BTreeMap<(usize, usize), Value>;
type Matrix = Vec<Vec<Value>>;

fn main() {
    rmt_mcp_server::serve_connected(
        "rmt-spreadsheet",
        env!("CARGO_PKG_VERSION"),
        catalog::catalog(),
        execute,
    );
}

#[derive(Deserialize, Default, PartialEq)]
enum Order {
    #[default]
    #[serde(rename = "按行")]
    Rows,
    #[serde(rename = "按列")]
    Columns,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    path: String,
    #[serde(default)]
    sheet: String,
    #[serde(default = "one")]
    row: usize,
    #[serde(default = "one")]
    column: usize,
    rows: Option<usize>,
    columns: Option<usize>,
    #[serde(default)]
    order: Order,
    #[serde(default)]
    values: Value,
    #[serde(default)]
    query: String,
    #[serde(default)]
    exact: bool,
}

fn one() -> usize {
    1
}

fn execute(name: &str, args: &str, cancel: &AtomicBool) -> Result<Value, ToolError> {
    let writing = matches!(name, "write_range" | "append_range");
    run(name, args, writing, cancel).map_err(|error| match error {
        // All plain failures precede the single save at the end of run.
        ToolError::Failure(_) if writing => error.with_effect(Effect::None),
        _ => error,
    })
}

fn save_error(error: SaveError) -> ToolError {
    let (message, effect) = match error {
        SaveError::Unchanged(message) => (message, Effect::None),
        SaveError::Applied(message) => (message, Effect::Applied),
        SaveError::Unknown(message) => (message, Effect::Unknown),
    };
    ToolError::Hint {
        message,
        key: "save_failed",
    }
    .with_effect(effect)
}

fn run(name: &str, args: &str, writing: bool, cancel: &AtomicBool) -> Result<Value, ToolError> {
    check(cancel)?;
    if args.len() > MAX_BYTES {
        return Err("表格插件单次参数最多 64 KiB，请分批处理。".into());
    }
    let params: Args = serde_json::from_str(args).map_err(|_| BAD_ARGS)?;
    let object =
        serde_json::from_str::<serde_json::Map<String, Value>>(args).map_err(|_| BAD_ARGS)?;
    if !matches!(name, "list_sheets" | "read_range" | "find_cell") && !writing
        || writing != object.contains_key("values")
        || object.iter().any(|(key, v)| {
            key != "values" && v.is_null()
                || match key.as_str() {
                    "path" | "values" => false,
                    "query" | "exact" => name != "find_cell",
                    "order" => name != "read_range" && !writing,
                    "rows" | "columns" => name != "read_range" && name != "find_cell",
                    _ => name == "list_sheets",
                }
        })
        || params.sheet.encode_utf16().count() > 31
        || (name == "find_cell" && (params.query.is_empty() || params.query.chars().count() > 256))
    {
        return Err(BAD_ARGS.into());
    }
    if !(1..=MAX_ROW).contains(&params.row)
        || !(1..=MAX_COL).contains(&params.column)
        || params.rows.is_some_and(|n| !(1..=MAX_ROW).contains(&n))
        || params.columns.is_some_and(|n| !(1..=MAX_COL).contains(&n))
    {
        return Err(BAD_RANGE.into());
    }
    let path = Path::new(&params.path);
    let is_csv = match path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("csv") => true,
        Some("xlsx") => false,
        _ => return Err("仅支持 .xlsx 或 UTF-8 .csv 文件。".into()),
    };
    let file = storage::Snapshot::open(path, writing, cancel)?;
    let book = if is_csv {
        None
    } else {
        Some(xlsx::Workbook::open(
            file.bytes.as_deref(),
            &params.sheet,
            cancel,
        )?)
    };
    let names = book
        .as_ref()
        .map(|b| b.names())
        .unwrap_or_else(|| vec!["CSV"]);
    let mut grid = if is_csv {
        csv::parse(file.bytes.as_deref().unwrap_or_default(), cancel)?
    } else {
        Grid::new()
    };
    if name == "list_sheets" {
        return bounded(json!({"sheets":names}));
    }
    let sheet = if params.sheet.is_empty() {
        names[0]
    } else {
        names
            .into_iter()
            .find(|s| *s == params.sheet)
            .ok_or("找不到指定工作表，请先列出工作表。")?
    };
    if let Some(b) = &book {
        grid = b.read(sheet, cancel)?;
    }
    let (last_row, last_col) = grid
        .keys()
        .fold((0, 0), |(r, c), &(i, j)| (r.max(i), c.max(j)));
    let by_col = params.order == Order::Columns;
    let (mut row, mut col) = (params.row, params.column);
    if name == "append_range" {
        if by_col {
            col = col.max(last_col + 1)
        } else {
            row = row.max(last_row + 1)
        }
    }
    let data = if writing {
        matrix(params.values, by_col)?
    } else {
        vec![]
    };
    let (rows, cols) = if writing {
        (data.len(), data[0].len())
    } else {
        (
            params.rows.unwrap_or((last_row + 1).saturating_sub(row)),
            params.columns.unwrap_or((last_col + 1).saturating_sub(col)),
        )
    };
    if row + rows > MAX_ROW + 1 || col + cols > MAX_COL + 1 {
        return Err(BAD_RANGE.into());
    }
    check(cancel)?;
    if name == "find_cell" {
        for (&(i, j), v) in grid.range((row, 1)..(row + rows, 1)) {
            check(cancel)?;
            if j < col || j >= col + cols || v.is_null() {
                continue;
            }
            let text = as_text(v);
            let found = if params.exact {
                text == params.query
            } else {
                text.contains(&params.query)
            };
            if found {
                return bounded(json!({"sheet":sheet,"found":true,"row":i,"column":j,"value":v}));
            }
        }
        return Ok(json!({"sheet":sheet,"found":false,"row":0,"column":0,"value":null}));
    }
    if rows.saturating_mul(cols) > MAX_REGION {
        return Err(REDUCE.into());
    }
    let mut result = json!({"sheet":sheet,"row":row,"column":col,"rows":rows,"columns":cols});
    if !writing {
        let mut values = vec![];
        let (outer, inner) = if by_col { (cols, rows) } else { (rows, cols) };
        if inner > 0 {
            for a in 0..outer {
                check(cancel)?;
                let mut line = vec![];
                for b in 0..inner {
                    let pos = if by_col {
                        (row + b, col + a)
                    } else {
                        (row + a, col + b)
                    };
                    line.push(grid.remove(&pos).unwrap_or(Value::Null));
                }
                values.push(Value::Array(line));
            }
        }
        result["value"] = values.first().map_or(Value::Null, |v| v[0].clone());
        result["values"] = Value::Array(values);
        return bounded(result);
    }
    let created = file.bytes.is_none();
    let bytes = if let Some(book) = &book {
        book.write(sheet, row, col, &data, cancel)?
    } else {
        csv::write(file.bytes.as_deref(), grid, row, col, data, cancel)?
    };
    file.save(&bytes, cancel).map_err(save_error)?;
    result["created"] = json!(created);
    Ok(result)
}

fn bounded(value: Value) -> Result<Value, ToolError> {
    if value.to_string().len() > MAX_BYTES {
        return Err(REDUCE.into());
    }
    Ok(value)
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => v.to_string(),
    }
}

fn matrix(value: Value, by_col: bool) -> Result<Matrix, String> {
    let error = "请填写单个值、一维数组或每行等长的非空二维数组。";
    let rows = match value {
        Value::Array(a) if a.first().is_some_and(Value::is_array) => a
            .into_iter()
            .map(|v| match v {
                Value::Array(a) => Ok(a),
                _ => Err(error),
            })
            .collect::<Result<Matrix, _>>()?,
        Value::Array(a) => vec![a],
        v => vec![vec![v]],
    };
    let width = rows[0].len();
    if width == 0 || rows.iter().any(|r| r.len() != width) {
        return Err(error.into());
    }
    if rows.len() * width > MAX_REGION {
        return Err(REDUCE.into());
    }
    for v in rows.iter().flatten() {
        match v {
            Value::Array(_) | Value::Object(_) => return Err(error.into()),
            Value::String(s)
                if s.encode_utf16().count() > 32767
                    || s.chars().any(|c| {
                        c < ' ' && !matches!(c, '\t' | '\r' | '\n')
                            || matches!(c, '\u{fffe}' | '\u{ffff}')
                    }) =>
            {
                return Err("单元格文字过长或含有不支持的字符。".into());
            }
            Value::Number(n) if n.as_f64().is_none_or(|n| n.abs() > 9_007_199_254_740_991.0) => {
                return Err("数字超出安全范围，请把长编号写为文本。".into());
            }
            _ => {}
        }
    }
    if !by_col {
        return Ok(rows);
    }
    let mut out = vec![vec![]; width];
    for r in rows {
        for (line, v) in out.iter_mut().zip(r) {
            line.push(v)
        }
    }
    Ok(out)
}
