use super::*;
use rmt_local_path::MAX_PATH;

pub(super) fn catalog() -> Vec<Value> {
    let path = json!({"type":"string","title":"文件绝对路径（.xlsx 或 .csv）","minLength":1,"maxLength":MAX_PATH});
    let sheet = json!({"type":"string","title":"工作表名称（留空取首表）","maxLength":31});
    let position = json!({
        "path":path, "sheet":sheet,
        "row":{"type":"integer","title":"起始行","minimum":1,"maximum":MAX_ROW,"default":1},
        "column":{"type":"integer","title":"起始列","minimum":1,"maximum":MAX_COL,"default":1}
    });
    let order = json!({"type":"string","title":"数组方向","enum":["按行","按列"],"default":"按行"});
    let mut read = position.clone();
    read["rows"] =
        json!({"type":"integer","minimum":1,"maximum":MAX_ROW,"title":"行数（留空至末行）"});
    read["columns"] =
        json!({"type":"integer","minimum":1,"maximum":MAX_COL,"title":"列数（留空至末列）"});
    let mut find = read.clone();
    find["query"] = json!({"type":"string","minLength":1,"maxLength":256,"title":"查找内容"});
    find["exact"] = json!({"type":"boolean","title":"整格匹配","default":false});
    read["order"] = order.clone();
    let mut write = position;
    write["order"] = order;
    write["values"] = json!({"title":"写入内容（JSON 值或数组）","description":"引用变量或填写 JSON，如 \"文本\"、42、[1,2]、[[1,2],[3,4]]。null 清空单元格。"});
    let cell = json!({
        "sheet":{"type":"string","title":"工作表名称"},
        "row":{"type":"integer","title":"行号"},
        "column":{"type":"integer","title":"列号"}
    });
    let mut area = cell.clone();
    area["rows"] = json!({"type":"integer","title":"行数"});
    area["columns"] = json!({"type":"integer","title":"列数"});
    let mut written = area.clone();
    written["created"] = json!({"type":"boolean","title":"是否新建文件"});
    area["values"] =
        json!({"type":"array","items":{"type":"array","items":{}},"title":"二维数组（可遍历）"});
    area["value"] = json!({"title":"左上角的值"});
    let mut found = cell;
    found["found"] = json!({"type":"boolean","title":"是否找到"});
    found["value"] = json!({"title":"匹配值"});
    let tool = |name: &str,
                title: &str,
                description: &str,
                fields: Value,
                required: &[&str],
                outputs: Value,
                risk: &str| {
        let keys: Vec<_> = outputs.as_object().unwrap().keys().collect();
        json!({
            "name":name,"title":title,"description":description,"risk":risk,
            "parameters":{"type":"object","additionalProperties":false,"properties":fields,"required":required},
            "outputSchema":{"type":"object","additionalProperties":false,"properties":outputs,"required":keys}
        })
    };
    vec![
        tool(
            "list_sheets",
            "列出工作表",
            "按工作簿顺序列出工作表名称。UTF-8 CSV 只有一张名为 CSV 的表。",
            json!({"path":path}),
            &["path"],
            json!({"sheets":{"type":"array","items":{"type":"string"},"title":"工作表名称列表"}}),
            "localRead",
        ),
        tool(
            "read_range",
            "读取表格区域",
            "从第 1 行、第 1 列开始计数。行数和列数均填 1 可读单元格，留空读到末尾。返回左上角的值和按行或按列排列的二维数组。公式只取文件中的缓存值。",
            read,
            &["path"],
            area,
            "localRead",
        ),
        tool(
            "write_range",
            "写入表格区域",
            "从指定位置覆盖单元格或矩形区域，文件不存在时新建。拒绝覆盖公式和不支持的复杂单元格。",
            write.clone(),
            &["path", "values"],
            written.clone(),
            "localWrite",
        ),
        tool(
            "append_range",
            "追加表格数据",
            "按行在表尾向下追加，按列在最右侧向右追加，起始行列是允许的最小位置。文件不存在时新建。",
            write,
            &["path", "values"],
            written,
            "localWrite",
        ),
        tool(
            "find_cell",
            "查找单元格",
            "在区域中逐行查找首个匹配单元格，区分大小写。未找到时行列号均为 0。",
            find,
            &["path", "query"],
            found,
            "localRead",
        ),
    ]
}
