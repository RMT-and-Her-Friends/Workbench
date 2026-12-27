//! Retain unrelated XML verbatim. Only replace targeted cells, preserving style indexes.
use super::*;
use std::fmt::Write as _;

type Element<'a> = Node<'a, 'a>;

fn position(s: &str) -> Result<(usize, usize), String> {
    let n = s.bytes().take_while(u8::is_ascii_uppercase).count();
    if !(1..=3).contains(&n) {
        return Err(INVALID.into());
    }
    let col = s[..n]
        .bytes()
        .fold(0, |c, x| c * 26 + (x - b'A' + 1) as usize);
    let row = s[n..].parse::<usize>().map_err(|_| INVALID)?;
    if row == 0 || row > MAX_ROW || col > MAX_COL {
        return Err(INVALID.into());
    }
    Ok((row, col))
}

fn address(row: usize, mut col: usize) -> String {
    let mut s = String::new();
    while col > 0 {
        col -= 1;
        s.insert(0, (b'A' + (col % 26) as u8) as char);
        col /= 26;
    }
    format!("{s}{row}")
}

// SpreadsheetML uses _xHHHH_ escapes in addition to ordinary XML escaping.
fn escaped(s: &str) -> Option<u16> {
    let e = s.get(..7)?;
    if !e.starts_with("_x") || !e.ends_with('_') || !e[2..6].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    u16::from_str_radix(&e[2..6], 16).ok()
}

fn text(n: Element) -> Result<String, String> {
    let mut s = String::new();
    for t in n.descendants().filter(|t| {
        t.has_tag_name((XML, "t")) && !t.ancestors().any(|a| a.has_tag_name((XML, "rPh")))
    }) {
        for child in t.children().filter(Node::is_text) {
            s.push_str(child.text().unwrap_or_default())
        }
    }
    if !s.contains("_x") {
        return Ok(s);
    }
    let mut out = Vec::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find("_x") {
        out.extend(rest[..i].encode_utf16());
        rest = &rest[i..];
        if let Some(v) = escaped(rest) {
            out.push(v);
            rest = &rest[7..]
        } else {
            out.push(b'_' as u16);
            rest = &rest[1..]
        }
    }
    out.extend(rest.encode_utf16());
    String::from_utf16(&out).map_err(|_| INVALID.into())
}

pub(super) fn shared(bytes: &[u8]) -> Result<Vec<(String, bool)>, String> {
    let doc = document(bytes)?;
    let root = doc.root_element();
    if !root.has_tag_name((XML, "sst")) {
        return Err(INVALID.into());
    }
    root.children()
        .filter(|n| n.has_tag_name((XML, "si")))
        .map(|si| Ok((text(si)?, si.children().any(|c| c.has_tag_name((XML, "r"))))))
        .collect()
}

fn shared_value<'a>(
    c: Element,
    shared: &'a [(String, bool)],
) -> Result<&'a (String, bool), String> {
    let index = c
        .children()
        .find(|n| n.has_tag_name((XML, "v")))
        .and_then(|v| v.text())
        .and_then(|t| t.parse::<usize>().ok())
        .ok_or(INVALID)?;
    shared.get(index).ok_or_else(|| INVALID.into())
}

fn value(c: Element, shared: &[(String, bool)]) -> Result<Value, String> {
    let kind = c.attribute("t").unwrap_or("n");
    if kind == "inlineStr" {
        return Ok(Value::String(text(c)?));
    }
    let Some(raw) = c
        .children()
        .find(|n| n.has_tag_name((XML, "v")))
        .and_then(|v| v.text())
    else {
        return Ok(Value::Null);
    };
    Ok(match kind {
        "n" => match raw.parse::<serde_json::Number>() {
            Ok(n)
                if n.as_f64()
                    .is_some_and(|v| v.abs() <= 9_007_199_254_740_991.0) =>
            {
                Value::Number(n)
            }
            _ => Value::String(raw.into()),
        },
        "s" => Value::String(shared_value(c, shared)?.0.clone()),
        "str" | "e" | "d" => Value::String(raw.into()),
        "b" => Value::Bool(match raw {
            "1" | "true" => true,
            "0" | "false" => false,
            _ => return Err(INVALID.into()),
        }),
        _ => return Err(INVALID.into()),
    })
}

fn sheet_data<'a>(doc: &'a Document) -> Result<Element<'a>, String> {
    let root = doc.root_element();
    if !root.has_tag_name((XML, "worksheet")) {
        return Err(INVALID.into());
    }
    let mut blocks = root
        .children()
        .filter(|n| n.has_tag_name((XML, "sheetData")));
    let block = blocks.next().ok_or(INVALID)?;
    if blocks.next().is_some() {
        return Err(INVALID.into());
    }
    Ok(block)
}

fn row_number(row: Element) -> Result<usize, String> {
    row.attribute("r")
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| INVALID.into())
}

pub(super) fn read(
    doc: &Document,
    shared: &[(String, bool)],
    cancel: &AtomicBool,
) -> Result<Grid, String> {
    let mut cells = Grid::new();
    let mut remaining = MAX_UNPACKED;
    let mut last = 0;
    for row in sheet_data(doc)?.children().filter(Node::is_element) {
        check(cancel)?;
        let r = row_number(row)?;
        if !row.has_tag_name((XML, "row")) || r <= last || r > MAX_ROW {
            return Err(INVALID.into());
        }
        last = r;
        let mut previous = 0;
        for c in row.children().filter(Node::is_element) {
            if !c.has_tag_name((XML, "c")) {
                return Err(INVALID.into());
            }
            let (i, j) = position(c.attribute("r").ok_or(INVALID)?)?;
            if i != r || j <= previous {
                return Err(INVALID.into());
            }
            previous = j;
            if cells.len() >= MAX_CELLS {
                return Err(LARGE.into());
            }
            let v = value(c, shared)?;
            if let Some(text) = v.as_str() {
                remaining = remaining.checked_sub(text.len()).ok_or(SIZE)?
            }
            cells.insert((i, j), v);
        }
    }
    Ok(cells)
}

fn new_cell(
    row: usize,
    col: usize,
    v: &Value,
    old: Option<Element>,
    shared: &[(String, bool)],
) -> Result<String, String> {
    let mut out = format!(r#"<c r="{}""#, address(row, col));
    if let Some(c) = old {
        if c.attributes()
            .any(|a| a.namespace().is_some() || !matches!(a.name(), "r" | "t" | "s"))
            || c.children().any(|n| {
                n.is_element() && !n.has_tag_name((XML, "v")) && !n.has_tag_name((XML, "is"))
            })
            || c.descendants().any(|n| n.has_tag_name((XML, "r")))
            || c.attribute("t") == Some("s") && shared_value(c, shared)?.1
        {
            return Err("不能覆盖公式、富文本或带扩展属性的单元格。".into());
        }
        if let Some(style) = c.attribute("s") {
            let index = style.parse::<u32>().map_err(|_| UNSAFE)?;
            write!(&mut out, r#" s="{index}""#).unwrap();
        }
    }
    match v {
        Value::Null => out.push_str("/>"),
        Value::Bool(b) => write!(&mut out, r#" t="b"><v>{}</v></c>"#, u8::from(*b)).unwrap(),
        Value::Number(n) => write!(&mut out, "><v>{n}</v></c>").unwrap(),
        Value::String(s) => {
            let mut literal = String::new();
            for (i, ch) in s.char_indices() {
                if ch == '_' && escaped(&s[i..]).is_some() {
                    literal.push_str("_x005F_")
                } else {
                    literal.push(ch)
                }
            }
            write!(
                &mut out,
                r#" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
                escape(&literal)
            )
            .unwrap()
        }
        _ => return Err(BAD_ARGS.into()),
    }
    Ok(out)
}

// Replace/inject a consecutive run of child elements. Both rows and cells are
// already ordered and checked by read(). Reuse all unchanged byte ranges.
fn overlay(
    parent: Element,
    start: usize,
    count: usize,
    key: impl Fn(Element) -> Result<usize, String>,
    mut make: impl FnMut(usize, Option<Element>) -> Result<String, String>,
) -> Result<String, String> {
    if parent.default_namespace() != Some(XML) {
        return Err(UNSAFE.into());
    }
    let xml = parent.document().input_text();
    let raw = &xml[parent.range()];
    let mut result = String::new();
    let mut cursor = parent.range().start;
    let mut index = start;
    let stop = start + count;
    for old in parent.children().filter(Node::is_element) {
        if index == stop {
            break;
        }
        let pos = key(old)?;
        if pos < index {
            continue;
        }
        result.push_str(&xml[cursor..old.range().start]);
        while index < pos && index < stop {
            result.push_str(&make(index, None)?);
            index += 1;
        }
        if pos == index && index < stop {
            result.push_str(&make(index, Some(old))?);
            index += 1;
            cursor = old.range().end;
        } else {
            cursor = old.range().start
        }
    }
    if index == stop {
        result.push_str(&xml[cursor..parent.range().end]);
        return Ok(result);
    }
    let closing = if let Some(open) = raw.strip_suffix("/>") {
        result.push_str(open);
        result.push('>');
        format!("</{}>", parent.tag_name().name())
    } else {
        let end = parent.range().start + raw.rfind("</").ok_or(UNSAFE)?;
        result.push_str(&xml[cursor..end]);
        xml[end..parent.range().end].to_owned()
    };
    while index < stop {
        result.push_str(&make(index, None)?);
        index += 1;
    }
    result.push_str(&closing);
    Ok(result)
}

pub(super) fn write(
    doc: &Document,
    row: usize,
    col: usize,
    data: &Matrix,
    shared: &[(String, bool)],
    cancel: &AtomicBool,
) -> Result<String, String> {
    let block = sheet_data(doc)?;
    let end = (row + data.len() - 1, col + data[0].len() - 1);
    for n in doc.descendants().filter(Node::is_element) {
        if matches!(
            n.tag_name().name(),
            "sheetProtection" | "tableParts" | "AlternateContent"
        ) {
            return Err(UNSAFE.into());
        }
        if n.has_tag_name((XML, "mergeCell"))
            || n.has_tag_name((XML, "f")) && n.has_attribute("ref")
        {
            let range = n.attribute("ref").ok_or(UNSAFE)?;
            let (from, to) = range.split_once(':').unwrap_or((range, range));
            let (r1, c1) = position(from)?;
            let (r2, c2) = position(to)?;
            if r1 <= end.0 && r2 >= row && c1 <= end.1 && c2 >= col {
                return Err("不能修改合并区域或数组公式区域。".into());
            }
        }
    }
    let rows = overlay(block, row, data.len(), row_number, |r, old| {
        check(cancel)?;
        let line = &data[r - row];
        if let Some(old) = old {
            let mut replaced = overlay(
                old,
                col,
                line.len(),
                |n| Ok(position(n.attribute("r").ok_or(INVALID)?)?.1),
                |c, node| new_cell(r, c, &line[c - col], node, shared),
            )?;
            if let Some(spans) = old.attribute_node("spans") {
                let start = old.range().start;
                replaced.replace_range(spans.range().start - start..spans.range().end - start, "");
            }
            Ok(replaced)
        } else {
            let mut result = format!(r#"<row r="{r}">"#);
            for (offset, v) in line.iter().enumerate() {
                result.push_str(&new_cell(r, col + offset, v, None, shared)?)
            }
            result.push_str("</row>");
            Ok(result)
        }
    })?;
    let mut xml = doc.input_text().to_string();
    xml.replace_range(block.range(), &rows);
    if let Some(dimension) = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name((XML, "dimension")))
    {
        if dimension.range().end > block.range().start {
            return Err(UNSAFE.into());
        }
        let attr = dimension.attribute_node("ref").ok_or(UNSAFE)?;
        let (a, b) = attr
            .value()
            .split_once(':')
            .unwrap_or((attr.value(), attr.value()));
        let (r1, c1) = position(a)?;
        let (r2, c2) = position(b)?;
        let changed = format!(
            "{}:{}",
            address(r1.min(row), c1.min(col)),
            address(r2.max(end.0), c2.max(end.1))
        );
        xml.replace_range(attr.range_value(), &changed);
    }
    Ok(xml)
}
