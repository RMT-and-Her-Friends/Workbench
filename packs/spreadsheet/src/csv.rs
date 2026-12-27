//! Strict CSV. A blank line occupies a row, including between quoted records.
use super::*;

const INVALID: &str = "CSV 必须是逗号分隔的 UTF-8 文本，双引号需配对并正确转义。";
const BOM: &str = "\u{feff}";

pub(super) fn parse(bytes: &[u8], cancel: &AtomicBool) -> Result<Grid, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let mut src = text.strip_prefix(BOM).unwrap_or(text).chars().peekable();
    let mut cells = Grid::new();
    let (mut r, mut c) = (1, 1);
    if src.peek().is_none() {
        return Ok(cells);
    }
    loop {
        check(cancel)?;
        if cells.len() >= MAX_CELLS || c > MAX_COL {
            return Err(LARGE.into());
        }
        let mut value = String::new();
        if src.next_if_eq(&'"').is_some() {
            loop {
                match src.next() {
                    Some('"') if src.next_if_eq(&'"').is_some() => value.push('"'),
                    Some('"') => break,
                    Some(ch) => value.push(ch),
                    None => return Err(INVALID.into()),
                }
            }
        } else {
            while let Some(ch) = src.next_if(|c| !matches!(c, ',' | '\r' | '\n')) {
                if ch == '"' {
                    return Err(INVALID.into());
                }
                value.push(ch);
            }
        }
        if value.contains('\0') {
            return Err(INVALID.into());
        }
        cells.insert((r, c), Value::String(value));
        match src.next() {
            Some(',') => c += 1,
            Some(eol @ ('\r' | '\n')) => {
                if eol == '\r' {
                    src.next_if_eq(&'\n');
                }
                if src.peek().is_none() {
                    break;
                }
                r += 1;
                c = 1;
            }
            None => break,
            _ => return Err(INVALID.into()),
        }
    }
    Ok(cells)
}

pub(super) fn write(
    original: Option<&[u8]>,
    mut cells: Grid,
    row: usize,
    col: usize,
    data: Matrix,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    let text = std::str::from_utf8(original.unwrap_or_default()).map_err(|_| INVALID)?;
    let newline = if text.contains("\r\n") || !text.contains(['\r', '\n']) {
        "\r\n"
    } else if text.contains('\n') {
        "\n"
    } else {
        "\r"
    };
    let mut result = String::new();
    if original.is_none() || text.starts_with(BOM) {
        result.push_str(BOM)
    }
    for (i, line) in data.into_iter().enumerate() {
        for (j, v) in line.into_iter().enumerate() {
            if let Value::String(s) = &v {
                let start = s.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
                if start.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
                    && !start.parse::<f64>().is_ok_and(f64::is_finite)
                {
                    return Err(
                        "CSV 中的文本可能被表格软件当作公式。请改用 .xlsx，或在文本前加单引号。"
                            .into(),
                    );
                }
            }
            cells.insert((row + i, col + j), v);
        }
    }
    let mut widths = BTreeMap::new();
    for &(r, c) in cells.keys() {
        widths.insert(r, c);
    }
    let last = widths.last_key_value().map(|(&r, _)| r).unwrap_or(0);
    let mut total = 0;
    for r in 1..=last {
        check(cancel)?;
        let width = widths.get(&r).copied().unwrap_or(1);
        total += width;
        if total > MAX_CELLS {
            return Err(LARGE.into());
        }
        for c in 1..=width {
            if c != 1 {
                result.push(',')
            }
            let v = cells.get(&(r, c)).map(as_text).unwrap_or_default();
            if v.contains([',', '\r', '\n', '"'])
                || v.starts_with(BOM)
                || width == 1 && v.is_empty()
            {
                result.push('"');
                result.push_str(&v.replace('"', "\"\""));
                result.push('"');
            } else {
                result.push_str(&v)
            }
        }
        if r < last || text.is_empty() || text.ends_with(['\n', '\r']) {
            result.push_str(newline)
        }
    }
    Ok(result.into_bytes())
}
