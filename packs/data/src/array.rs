//! Stateless array transformations. The host iterates the returned array locally.
use super::{MAX_ITEMS, check_json, tool};
use serde_json::{Map, Value, json};

pub(super) fn catalog() -> Vec<Value> {
    let items = json!({
        "type":"array","title":"数组","items":{},"default":[],"maxItems":MAX_ITEMS,
        "description":"输入 JSON 数组或引用数组变量，例如 [1,\"文本\",true]。"
    });
    let index = json!({
        "type":"integer","title":"位置","minimum":1,"maximum":MAX_ITEMS,
        "description":"从 1 开始，省略时取 1。插入时可填长度加 1。"
    });
    let value = json!({"title":"元素","description":"任意 JSON 值，包括数组、对象和 null。"});
    let count = json!({"type":"integer","title":"长度","minimum":0,"maximum":MAX_ITEMS});
    let mut get_index = index.clone();
    get_index["default"] = json!(1);
    get_index["description"] = json!("从 1 开始，默认取第一项。");
    let each = tool(
        "for_each",
        "遍历数组",
        "按原数组顺序执行循环体，每轮提供元素、位置和长度，正常完成后返回长度。",
        json!({"items":items,"_flow":{
            "type":"object","additionalProperties":false,"required":["state","previous","result"],
            "properties":{"state":{"type":"null"},"previous":{"type":"null"},"result":{"type":"null"}}
        }}),
        &["items", "_flow"],
        json!({"op":{"const":"each"},"branch":{"const":"body"},"items":items}),
    );
    vec![
        tool(
            "array_edit",
            "编辑数组",
            "返回新数组和长度，原数组不变。创建和克隆均复制输入数组。仅赋值、插入、移除接受位置，仅赋值、插入、追加需要元素。",
            json!({
                "operation":{"type":"string","title":"操作","default":"创建",
                    "enum":["创建","克隆","赋值","插入","追加","移除","移除最后","反转","清空"]},
                "items":items,"index":index,"value":value
            }),
            &["items"],
            json!({"items":items,"count":count}),
        ),
        tool(
            "array_get",
            "数组取值",
            "按从 1 开始的位置读取一个元素，同时返回位置和长度。",
            json!({"items":items,"index":get_index}),
            &["items"],
            json!({"value":value,"index":index,"count":count}),
        ),
        tool(
            "array_find",
            "数组查找",
            "查找第一个相等的元素，区分数字和文本。找不到时位置为 0。",
            json!({"items":items,"value":value}),
            &["items", "value"],
            json!({"found":{"type":"boolean","title":"是否包含"},
                   "index":{"type":"integer","title":"首次出现的位置","minimum":0,"maximum":MAX_ITEMS},
                   "count":count}),
        ),
        tool(
            "array_count",
            "数组长度",
            "返回数组顶层的元素数量。",
            json!({"items":items}),
            &["items"],
            json!({"count":count}),
        ),
        each,
    ]
}

type Args = Map<String, Value>;

fn position(args: &mut Args, limit: usize) -> Result<usize, String> {
    let index = match args.remove("index") {
        None => 1.0,
        Some(n) => n
            .as_f64()
            .filter(|n| n.fract() == 0.0)
            .ok_or("位置应为从 1 开始的整数。")?,
    };
    if index < 1.0 || index > limit as f64 {
        return Err("位置超出数组范围。".into());
    }
    Ok(index as usize)
}

fn element(args: &mut Args) -> Result<Value, String> {
    let value = args.remove("value").ok_or("请提供元素。")?;
    // The containing array adds one level to the element's nesting.
    super::check_depth(&value, 1)?;
    Ok(value)
}

fn edit(mut items: Vec<Value>, args: &mut Args) -> Result<Value, String> {
    let count = items.len();
    let operation = args.remove("operation").unwrap_or_else(|| json!("创建"));
    match operation.as_str() {
        Some("创建" | "克隆") => {}
        Some("赋值") => items[position(args, count)? - 1] = element(args)?,
        Some("插入") => items.insert(position(args, count + 1)? - 1, element(args)?),
        Some("追加") => items.push(element(args)?),
        Some("移除") => {
            items.remove(position(args, count)? - 1);
        }
        Some("移除最后") => {
            items.pop().ok_or("空数组没有可移除的元素。")?;
        }
        Some("反转") => items.reverse(),
        Some("清空") => items.clear(),
        _ => return Err("无效的数组操作。".into()),
    }
    if items.len() > MAX_ITEMS {
        return Err(format!("数组最多允许 {MAX_ITEMS} 个元素。"));
    }
    let mut result = json!({"count":items.len()});
    result["items"] = Value::Array(items);
    Ok(result)
}

fn for_each(items: Vec<Value>, args: &mut Args) -> Result<Value, String> {
    if args.remove("_flow") != Some(json!({"state":null,"previous":null,"result":null})) {
        return Err("无效的数组遍历初始状态。".into());
    }
    let mut reply = json!({"op":"each","branch":"body"});
    reply["items"] = Value::Array(items);
    Ok(reply)
}

pub(super) fn execute(name: &str, args: &str) -> Result<Value, String> {
    let mut args: Args = serde_json::from_str(args).map_err(|_| "数组参数应为 JSON 对象。")?;
    if let Some(items) = args.get("items") {
        check_json(items)?;
    }
    let Some(Value::Array(items)) = args.remove("items") else {
        return Err("请提供 JSON 数组。".into());
    };
    let count = items.len();
    let result = match name {
        "array_count" => json!({"count":count}),
        "array_get" => {
            let index = position(&mut args, count)?;
            json!({"value":items[index-1],"index":index,"count":count})
        }
        "array_find" => {
            let value = element(&mut args)?;
            let index = items
                .iter()
                .position(|item| rmt_value::equal(item, &value))
                .map_or(0, |i| i + 1);
            json!({"found":index!=0,"index":index,"count":count})
        }
        "array_edit" => edit(items, &mut args)?,
        "for_each" => for_each(items, &mut args)?,
        _ => return Err("无效的数组工具。".into()),
    };
    if !args.is_empty() {
        return Err("存在此操作不支持的数组参数。".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &str, args: Value) -> Value {
        execute(name, &args.to_string()).unwrap()
    }

    #[test]
    fn read_and_find_preserve_types_and_pick_first_match() {
        let items = json!([null,"1",1,{"a":[true]},1]);
        assert_eq!(
            run("array_count", json!({"items":items})),
            json!({"count":5})
        );
        assert_eq!(
            run("array_get", json!({"items":items})),
            json!({"value":null,"index":1,"count":5})
        );
        for (i, value) in items.as_array().unwrap()[..4].iter().enumerate() {
            assert_eq!(
                run("array_find", json!({"items":items,"value":value})),
                json!({"found":true,"index":i+1,"count":5})
            );
            assert_eq!(
                run("array_get", json!({"items":items,"index":i+1}))["value"],
                *value
            );
        }
        assert_eq!(
            run("array_find", json!({"items":items,"value":false})),
            json!({"found":false,"index":0,"count":5})
        );
    }

    #[test]
    fn find_compares_json_numbers_by_value_at_every_depth() {
        let items = json!(["2",2.0,2,{"a":[2.0,{"b":3}]}]);
        for (value, index) in [
            (json!(2), 2),
            (json!(2.0), 2),
            (json!("2"), 1),
            (json!({"a":[2,{"b":3.0}]}), 4),
            (json!({"a":["2",{"b":3}]}), 0),
            (json!({"a":[2]}), 0),
            (json!({"a":[2,{"b":3}],"other":null}), 0),
        ] {
            assert_eq!(
                run("array_find", json!({"items":items,"value":value}))["index"],
                index
            );
        }
    }

    #[test]
    fn positions_accept_whole_numbers_without_truncating_fractions() {
        assert_eq!(
            run("array_get", json!({"items":[1,3],"index":2.0}))["value"],
            3
        );
        assert_eq!(
            run(
                "array_edit",
                json!({"items":[1,3],"operation":"移除","index":2.0})
            )["items"],
            json!([1])
        );
        for index in [json!(-1.0), json!(1.9), json!("2"), json!(0.0), json!(3.0)] {
            let mut args = json!({"items":[1,3],"index":index});
            assert!(execute("array_get", &args.to_string()).is_err());
            args["operation"] = json!("移除");
            assert!(execute("array_edit", &args.to_string()).is_err());
        }
    }

    #[test]
    fn edits_return_new_arrays_and_lengths() {
        for (mut args, expected) in [
            (json!({}), json!([1, 2])),
            (json!({"operation":"克隆"}), json!([1, 2])),
            (json!({"operation":"赋值","value":null}), json!([null, 2])),
            (
                json!({"operation":"插入","index":3,"value":[3]}),
                json!([1, 2, [3]]),
            ),
            (
                json!({"operation":"插入","index":2,"value":false}),
                json!([1, false, 2]),
            ),
            (
                json!({"operation":"追加","value":{"x":1}}),
                json!([1,2,{"x":1}]),
            ),
            (json!({"operation":"移除"}), json!([2])),
            (json!({"operation":"移除最后"}), json!([1])),
            (json!({"operation":"反转"}), json!([2, 1])),
            (json!({"operation":"清空"}), json!([])),
        ] {
            args["items"] = json!([1, 2]);
            assert_eq!(
                run("array_edit", args),
                json!({"items":expected,"count":expected.as_array().unwrap().len()})
            );
        }
    }

    #[test]
    fn reject_missing_unused_and_invalid_fields_and_oversize_arrays() {
        for (name, args) in [
            ("array_count", json!({})),
            ("array_count", json!({"items":{}})),
            ("array_count", json!({"items":vec![1;MAX_ITEMS+1]})),
            (
                "array_edit",
                json!({"items":[],"operation":"追加","value":{"id":u64::MAX}}),
            ),
            ("array_get", json!({"items":[vec![1;MAX_ITEMS+1]]})),
            ("array_find", json!({"items":[]})),
            ("array_get", json!({"items":[]})),
            ("array_get", json!({"items":[1],"index":0})),
            ("array_get", json!({"items":[1],"index":-1})),
            ("array_get", json!({"items":[1],"index":1.5})),
            ("array_get", json!({"items":[1],"index":u64::MAX})),
            (
                "array_edit",
                json!({"items":[1],"operation":"赋值","index":2,"value":null}),
            ),
            (
                "array_edit",
                json!({"items":[1],"operation":"插入","index":3,"value":1}),
            ),
            ("array_edit", json!({"items":[],"operation":"移除最后"})),
            ("array_edit", json!({"items":[],"operation":"移除"})),
            ("array_edit", json!({"items":[],"operation":"未知"})),
            (
                "array_edit",
                json!({"items":[],"operation":"反转","value":null}),
            ),
            ("array_edit", json!({"items":[],"operation":"追加"})),
            (
                "array_edit",
                json!({"items":vec![1;MAX_ITEMS],"operation":"追加","value":null}),
            ),
        ] {
            assert!(execute(name, &args.to_string()).is_err(), "{name} {args}");
        }
    }

    #[test]
    fn each_returns_the_complete_input_once_including_empty_arrays() {
        let initial = json!({"state":null,"previous":null,"result":null});
        for items in [
            json!([]),
            json!([{"x":1},null,false,[1]]),
            json!(vec![1; MAX_ITEMS]),
        ] {
            assert_eq!(
                run("for_each", json!({"items":items,"_flow":initial})),
                json!({"op":"each","branch":"body","items":items})
            );
        }
    }

    #[test]
    fn each_validates_host_context() {
        for flow in [
            json!(null),
            json!({"state":null,"previous":null}),
            json!({"state":null,"previous":null,"result":1}),
            json!({"state":1,"previous":"body","result":null}),
            json!({"state":null,"previous":null,"result":null,"extra":true}),
            json!({"state":0,"previous":"body","result":null}),
            json!({"state":1,"previous":null,"result":null}),
            json!({"state":1,"previous":"other","result":null}),
            json!({"state":2,"previous":"body","result":null}),
            json!({"state":1,"previous":"body","result":null,"extra":true}),
        ] {
            assert!(execute("for_each", &json!({"items":[1],"_flow":flow}).to_string()).is_err());
        }
    }
}
