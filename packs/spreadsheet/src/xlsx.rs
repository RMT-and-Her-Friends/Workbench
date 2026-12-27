//! Bounded OOXML package access. Parts are never extracted to the filesystem.
use super::*;
use roxmltree::{Document, Node, ParsingOptions};
use std::io::{Cursor, Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

#[path = "worksheet.rs"]
mod worksheet;

const INVALID: &str = "无法读取工作簿，请检查 .xlsx 格式、工作表引用和文件完整性。";
const UNSAFE: &str = "此工作簿或目标区域含有不支持安全修改的内容，原文件未改动。";
const SIZE: &str = "工作簿解压后不得超过 16 MiB、512 个部件。";
const XML: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const MAX_UNPACKED: usize = 16 * 1024 * 1024;
const BOOK: &str = "xl/workbook.xml";
const LINKS: &str = "xl/_rels/workbook.xml.rels";
const STRINGS: &str = "xl/sharedStrings.xml";
type Parts = BTreeMap<String, Vec<u8>>;

pub(super) struct Workbook {
    parts: Parts,
    sheets: Vec<(String, String)>,
}

fn document(bytes: &[u8]) -> Result<Document<'_>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    Document::parse_with_options(
        text,
        ParsingOptions {
            nodes_limit: 500_000,
            ..Default::default()
        },
    )
    .map_err(|_| INVALID.into())
}

fn unpack(bytes: &[u8], cancel: &AtomicBool) -> Result<Parts, String> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| INVALID)?;
    if zip.len() > 512 {
        return Err(SIZE.into());
    }
    if zip.has_duplicate_names() || zip.has_overlapping_entries().map_err(|_| INVALID)? {
        return Err(INVALID.into());
    }
    let mut parts = Parts::new();
    let mut remaining = MAX_UNPACKED;
    for i in 0..zip.len() {
        check(cancel)?;
        let mut f = zip.by_index(i).map_err(|_| INVALID)?;
        let path = std::str::from_utf8(f.name_raw())
            .map_err(|_| INVALID)?
            .to_owned();
        if path.starts_with('/')
            || path.contains(['\\', ':', '\0'])
            || path.split('/').any(|s| matches!(s, "." | ".."))
            || f.encrypted()
        {
            return Err(INVALID.into());
        }
        if f.size() > remaining as u64 {
            return Err(SIZE.into());
        }
        let mut data = vec![];
        let mut chunk = [0u8; 16384];
        loop {
            check(cancel)?;
            let n = f.read(&mut chunk).map_err(|_| INVALID)?;
            if n == 0 {
                break;
            }
            remaining = remaining.checked_sub(n).ok_or(SIZE)?;
            data.extend_from_slice(&chunk[..n]);
        }
        if data.len() as u64 != f.size() || parts.insert(path, data).is_some() {
            return Err(INVALID.into());
        }
    }
    Ok(parts)
}

fn pack(parts: &Parts, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    if parts.values().map(Vec::len).sum::<usize>() > MAX_UNPACKED {
        return Err(SIZE.into());
    }
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in parts {
        check(cancel)?;
        zip.start_file(name, options).map_err(|_| INVALID)?;
        for chunk in data.chunks(65536) {
            check(cancel)?;
            zip.write_all(chunk).map_err(|_| INVALID)?;
        }
    }
    Ok(zip.finish().map_err(|_| INVALID)?.into_inner())
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\r', "&#13;")
}

fn new_book(sheet: &str) -> Result<Parts, String> {
    let name = if sheet.is_empty() { "Sheet1" } else { sheet };
    if name.trim().is_empty()
        || name.contains(['[', ']', ':', '*', '?', '/', '\\'])
        || name.starts_with('\'')
        || name.ends_with('\'')
        || name.contains(char::is_control)
        || name.eq_ignore_ascii_case("History")
    {
        return Err("新工作表名称无效。".into());
    }
    let title = escape(name);
    Ok([
        ("[Content_Types].xml",r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#.to_string()),
        ("_rels/.rels",format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        (BOOK,format!(r#"<workbook xmlns="{XML}" xmlns:r="{REL}"><sheets><sheet name="{title}" sheetId="1" r:id="rId1"/></sheets></workbook>"#)),
        (LINKS,format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#)),
        ("xl/worksheets/sheet1.xml",format!(r#"<worksheet xmlns="{XML}"><sheetData/></worksheet>"#)),
    ].into_iter().map(|(k,v)|(k.to_owned(),v.into_bytes())).collect())
}

impl Workbook {
    pub fn open(bytes: Option<&[u8]>, sheet: &str, cancel: &AtomicBool) -> Result<Self, String> {
        let parts = match bytes {
            Some(b) => unpack(b, cancel)?,
            None => new_book(sheet)?,
        };
        let book = document(parts.get(BOOK).ok_or(INVALID)?)?;
        if !book.root_element().has_tag_name((XML, "workbook")) {
            return Err(INVALID.into());
        }
        let links = document(parts.get(LINKS).ok_or(INVALID)?)?;
        let mut paths = BTreeMap::new();
        for link in links
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((PKG, "Relationship")))
        {
            if link.attribute("Type") != Some(&format!("{REL}/worksheet")) {
                continue;
            }
            if link
                .attribute("TargetMode")
                .is_some_and(|s| s != "Internal")
            {
                return Err(INVALID.into());
            }
            let rel = link.attribute("Id").ok_or(INVALID)?;
            let target = link.attribute("Target").ok_or(INVALID)?;
            let path = if let Some(p) = target.strip_prefix('/') {
                p.to_owned()
            } else {
                format!("xl/{target}")
            };
            if !path.starts_with("xl/worksheets/")
                || !parts.contains_key(&path)
                || paths.insert(rel, path).is_some()
            {
                return Err(INVALID.into());
            }
        }
        let tabs = book
            .root_element()
            .children()
            .find(|n| n.has_tag_name((XML, "sheets")))
            .ok_or(INVALID)?;
        let mut sheets = Vec::new();
        for tab in tabs.children().filter(|n| n.has_tag_name((XML, "sheet"))) {
            let name = tab.attribute("name").ok_or(INVALID)?;
            let id = tab.attribute((REL, "id")).ok_or(INVALID)?;
            let path = paths.remove(id).ok_or(INVALID)?;
            if name.is_empty()
                || name.encode_utf16().count() > 31
                || sheets.iter().any(|(title, p)| title == name || p == &path)
            {
                return Err(INVALID.into());
            }
            sheets.push((name.to_owned(), path));
        }
        if sheets.is_empty() {
            return Err(INVALID.into());
        }
        Ok(Self { parts, sheets })
    }

    pub fn names(&self) -> Vec<&str> {
        self.sheets.iter().map(|(name, _)| name.as_str()).collect()
    }

    fn path(&self, name: &str) -> Result<&str, String> {
        self.sheets
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, p)| p.as_str())
            .ok_or_else(|| INVALID.into())
    }

    pub fn read(&self, name: &str, cancel: &AtomicBool) -> Result<Grid, String> {
        let path = self.path(name)?;
        let shared = self
            .parts
            .get(STRINGS)
            .map(|b| worksheet::shared(b))
            .transpose()?
            .unwrap_or_default();
        worksheet::read(&document(&self.parts[path])?, &shared, cancel)
    }

    pub fn write(
        &self,
        name: &str,
        row: usize,
        col: usize,
        data: &Matrix,
        cancel: &AtomicBool,
    ) -> Result<Vec<u8>, String> {
        if self.parts.keys().any(|key| {
            key.to_ascii_lowercase().starts_with("_xmlsignatures/")
                || key.to_ascii_lowercase().ends_with("vbaproject.bin")
        }) || document(&self.parts[BOOK])?
            .descendants()
            .any(|n| n.has_tag_name((XML, "workbookProtection")))
        {
            return Err(UNSAFE.into());
        }
        let path = self.path(name)?;
        let doc = document(&self.parts[path])?;

        // Validate the changed XML and limits before touching the original.
        let shared = self
            .parts
            .get(STRINGS)
            .map(|b| worksheet::shared(b))
            .transpose()?
            .unwrap_or_default();
        let edited = worksheet::write(&doc, row, col, data, &shared, cancel)?;
        let verified = worksheet::read(&document(edited.as_bytes())?, &shared, cancel)?;
        for (i, line) in data.iter().enumerate() {
            for (j, v) in line.iter().enumerate() {
                if verified.get(&(row + i, col + j)) != Some(v) {
                    return Err(UNSAFE.into());
                }
            }
        }
        let mut parts = self.parts.clone();
        parts.insert(path.to_owned(), edited.into_bytes());
        pack(&parts, cancel)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_edits_preserve_other_parts_styles_formulas_and_row_properties() {
        let stop = AtomicBool::new(false);
        let mut parts = new_book("首页").unwrap();
        parts.insert(BOOK.into(),format!(r#"<workbook xmlns="{XML}" xmlns:r="{REL}"><sheets><sheet name="首页" sheetId="1" r:id="rId1"/><sheet name="明细" sheetId="7" r:id="rId9"/></sheets></workbook>"#).into_bytes());
        parts.insert(LINKS.into(),format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId9" Type="{REL}/worksheet" Target="/xl/worksheets/detail.xml"/></Relationships>"#).into_bytes());
        parts.insert(STRINGS.into(),format!(r#"<sst xmlns="{XML}"><si><t>共享文字</t></si><si><r><t>字</t></r><r><t>体</t></r></si></sst>"#).into_bytes());
        let target = "xl/worksheets/detail.xml";
        parts.insert(target.into(),format!(r#"<worksheet xmlns="{XML}"><dimension ref="B2:E2"/><sheetData><row r="2" spans="2:5" ht="40"><c r="B2" s="4" t="s"><v>0</v></c><c r="C2"><f>1+1</f><v>2</v></c><c r="D2" t="s"><v>1</v></c><c r="E2"><f>A1</f></c></row></sheetData><mergeCells><mergeCell ref="F4:G4"/></mergeCells></worksheet>"#).into_bytes());
        let bytes = pack(&parts, &stop).unwrap();
        let book = Workbook::open(Some(&bytes), "", &stop).unwrap();
        assert_eq!(book.names(), ["首页", "明细"]);
        let grid = book.read("明细", &stop).unwrap();
        assert_eq!(grid[&(2, 2)], "共享文字");
        assert_eq!(grid[&(2, 3)], 2);
        assert_eq!(grid[&(2, 4)], "字体");
        assert_eq!(grid[&(2, 5)], Value::Null);
        let data = vec![
            vec![json!(1), json!(2)],
            vec![json!(3), json!(4)],
            vec![json!(5), json!(6)],
        ];
        for (r, c) in [(2, 3), (2, 4), (2, 5), (4, 7)] {
            assert!(
                book.write("明细", r, c, &vec![vec![json!("abc")]], &stop)
                    .is_err()
            );
        }
        let changed = book.write("明细", 1, 1, &data, &stop).unwrap();
        let other = Workbook::open(Some(&changed), "", &stop).unwrap();
        for (name, bytes) in parts {
            if name != target {
                assert_eq!(bytes, other.parts[&name])
            }
        }
        let xml = std::str::from_utf8(&other.parts[target]).unwrap();
        assert!(xml.contains(r#"ref="A1:E3""#) && xml.contains(r#"ht="40""#));
        assert!(xml.contains(r#"<c r="B2" s="4"><v>4</v></c>"#));
        assert!(xml.contains(r#"<c r="C2"><f>1+1</f><v>2</v></c>"#));
    }

    #[test]
    fn protected_or_unsupported_content_is_never_rewritten() {
        let stop = AtomicBool::new(false);
        for extra in ["<sheetProtection/>", "<tableParts/>", "<AlternateContent/>"] {
            let mut parts = new_book("表").unwrap();
            parts.insert(
                "xl/worksheets/sheet1.xml".into(),
                format!(r#"<worksheet xmlns="{XML}"><sheetData/>{extra}</worksheet>"#).into_bytes(),
            );
            let bytes = pack(&parts, &stop).unwrap();
            let book = Workbook::open(Some(&bytes), "", &stop).unwrap();
            assert!(
                book.write("表", 1, 1, &vec![vec![json!("x")]], &stop)
                    .is_err()
            );
        }
        assert!(document(br#"<!DOCTYPE worksheet><worksheet/>"#).is_err());
        let mut parts = new_book("表").unwrap();
        parts.insert("../wrong.xml".into(), vec![]);
        assert!(unpack(&pack(&parts, &stop).unwrap(), &stop).is_err());
        assert!(
            unpack(
                &pack(&new_book("表").unwrap(), &stop).unwrap(),
                &AtomicBool::new(true)
            )
            .is_err()
        );
    }
}
