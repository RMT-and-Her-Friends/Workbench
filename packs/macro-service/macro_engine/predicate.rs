//! The first comparison retains the original saved step fields. Evaluate
//! additional comparisons in order against the same shared variable snapshot.
use super::{
    Comparison, Fault, HashSet, Node, StepData, Value, Variables, bindings, check_path, debug,
    lookup,
};
use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Join {
    #[default]
    All,
    Any,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Predicate {
    #[serde(flatten)]
    first: Term,
    #[serde(default)]
    join: Join,
    #[serde(default)]
    extra: Vec<Term>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Term {
    pub(super) left: String,
    op: Comparison,
    pub(super) right: Value,
}

pub(super) fn pattern(value: &Value) -> Result<regex::Regex, String> {
    let raw = value.as_str().ok_or("正则表达式需要文本。")?;
    if raw.is_empty() || raw.chars().count() > 1024 {
        return Err("正则表达式应为 1 至 1024 个字符。".into());
    }
    regex::RegexBuilder::new(raw)
        .nest_limit(64)
        .size_limit(512 * 1024)
        .dfa_size_limit(1024 * 1024)
        .build()
        .map_err(|_| "正则表达式无效或过于复杂。".into())
}

impl Term {
    pub(super) fn unary(&self) -> bool {
        matches!(self.op, Comparison::Exists | Comparison::Missing)
    }
    pub(super) fn validate(&mut self, available: &HashSet<String>) -> Result<(), String> {
        if self.unary() {
            if self
                .left
                .split('.')
                .any(|part| part.trim().is_empty() || part.chars().any(char::is_control))
            {
                return Err("请填写有效的变量路径。".into());
            }
            return Ok(());
        }
        check_path(available, &self.left)?;
        bindings(&mut self.right, &|path| check_path(available, path))?;
        if matches!(self.op, Comparison::Matches) && self.right.get("$var").is_none() {
            pattern(&self.right)?;
        }
        Ok(())
    }
}

impl Predicate {
    pub(super) fn terms(&self) -> impl Iterator<Item = &Term> {
        std::iter::once(&self.first).chain(&self.extra)
    }

    pub(super) fn validate(&mut self, available: &HashSet<String>) -> Result<(), String> {
        if self.extra.len() >= 64 {
            return Err("每个条件判断最多 64 项。".into());
        }
        for term in std::iter::once(&mut self.first).chain(&mut self.extra) {
            term.validate(available)?;
        }
        Ok(())
    }

    pub(super) fn decide(
        &self,
        node: &Node,
        vars: &mut Variables,
        debugging: bool,
        completed: u32,
        dispatch: &mut impl FnMut(&Node, StepData) -> Result<Value, Fault>,
    ) -> Result<bool, Fault> {
        let any = matches!(self.join, Join::Any);
        let mut trace = String::new();
        let mut evaluate = || {
            for term in self.terms() {
                let left = lookup(vars, &term.left);
                let mut right = Value::Null;
                let matched = if term.unary() {
                    left.is_ok() == matches!(term.op, Comparison::Exists)
                } else {
                    let lhs = left.as_ref().map_err(Clone::clone)?;
                    right = term.right.clone();
                    bindings(&mut right, &|path| {
                        lookup(vars, path).map(|v| Some(v.clone()))
                    })?;
                    term.op.test(lhs, &right)?
                };
                if debugging && trace.len() < 4096 {
                    if !trace.is_empty() {
                        trace.push('\n')
                    }
                    if term.unary() {
                        trace.push_str(&debug::preview(&(&term.left, term.op, matched)));
                    } else {
                        trace.push_str(&debug::preview(&(left.ok(), term.op, &right)));
                    }
                    trace.truncate(trace.floor_char_boundary(4096));
                }
                if matched == any {
                    return Ok(any);
                }
            }
            Ok(!any)
        };
        let result = evaluate().and_then(|matched| {
            if matched
                && let super::Action::While { max_iterations, .. } = &node.action
                && completed >= *max_iterations
            {
                return Err(format!(
                    "变量条件循环已达 {max_iterations} 次上限，条件仍成立。"
                ));
            }
            Ok(matched)
        });
        node.clear_shared(vars);
        let matched = result == Ok(true);
        dispatch(node, StepData::Branch(result, debugging.then_some(trace)))?;
        Ok(matched)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Engine;
    use serde_json::{Value, json};

    fn steps() -> Value {
        json!([
            {"id":"set","kind":"variable","scope":"macro","name":"记录","op":"set",
             "value":{"name":"项目A","values":[2,3,null],"pattern":"^项目[A-Z]$"}},
            {"id":"share","kind":"variable","scope":"shared","name":"目标","op":"set","value":3},
            {"id":"check","kind":"if","left":"宏.记录.name","op":"matches","right":{"$var":"宏.记录.pattern"},
             "join":"all","extra":[
                {"left":"宏.记录.values","op":"contains","right":{"$var":"共享.目标"}},
                {"left":"宏.记录.values.2","op":"exists","right":null},
                {"left":"宏.记录.values.3","op":"missing","right":null},
                {"left":"共享.目标","op":"eq","right":3},
                {"left":"宏.记录.name","op":"contains","right":"目"}
             ],"then":[{"id":"yes","kind":"return","value":true}],
             "else":[{"id":"no","kind":"return","value":false}]}
        ])
    }

    #[test]
    fn comparisons_share_one_snapshot_and_distinguish_null_from_absent() {
        let mut nodes = steps();
        let run = |nodes: &Value| Engine::new(nodes, vec![]).unwrap().run(|_| true);
        assert_eq!(run(&nodes).unwrap(), Some(json!(true)));
        nodes[2]["extra"][0]["right"] = json!(4);
        nodes[2]["extra"][1] = json!({"left":"宏.记录.missing","op":"eq","right":false});
        assert_eq!(run(&nodes).unwrap(), Some(json!(false)));
        nodes[2]["join"] = json!("any");
        assert_eq!(run(&nodes).unwrap(), Some(json!(true)));
        nodes[2]["right"] = json!("^B");
        assert!(run(&nodes).unwrap_err().contains("宏.记录.missing"));
    }

    #[test]
    fn validates_even_skipped_terms_before_execution() {
        let mut nodes = steps();
        nodes[2]["join"] = json!("any");
        nodes[2]["extra"][0] = json!({"left":"宏.记录.name","op":"matches","right":"("});
        assert!(Engine::new(&nodes, vec![]).is_err());
        nodes[2]["extra"] = json!(vec![
            json!({"left":"宏.记录","op":"exists","right":null});
            64
        ]);
        assert!(Engine::new(&nodes, vec![]).is_err());
        nodes[2]["extra"] = json!([]);
        nodes[2]["join"] = json!("sometimes");
        assert!(Engine::new(&nodes, vec![]).is_err());
    }

    #[test]
    fn while_reloads_shared_bindings_and_keeps_only_macro_writes_per_turn() {
        let steps = json!([
            {"id":"init","kind":"variable","scope":"macro","name":"n","op":"set","value":0},
            {"id":"local","kind":"variable","scope":"local","name":"x","op":"set","value":7},
            {"id":"seed","kind":"variable","scope":"shared","name":"limit","op":"set","value":5},
            {"id":"loop","kind":"while","left":"宏.n","op":"lt","right":{"$var":"共享.limit"},
                "join":"all","extra":[{"left":"局部.x","op":"eq","right":7}],
                "maxIterations":3,"body":[
                    {"id":"inner","kind":"while","left":"共享.limit","op":"exists","right":null,
                     "maxIterations":1,"body":[{"id":"exit","kind":"break"}]},
                    {"id":"add","kind":"variable","scope":"macro","name":"n","op":"add","value":1},
                    {"id":"dec","kind":"variable","scope":"shared","name":"limit","op":"subtract","value":1},
                    {"id":"temp","kind":"variable","scope":"local","name":"x","op":"add","value":1,"saveAs":"tmp"},
                    {"id":"next","kind":"continue"},
                    {"id":"skip","kind":"return","value":"unreachable"}
                ]},
            {"id":"end","kind":"return","value":[{"$var":"宏.n"},{"$var":"共享.limit"},{"$var":"局部.x"}]}
        ]);
        let mut engine = Engine::new(&steps, vec![]).unwrap();
        // Worker receives the checked nodes, including the allowed shared input names.
        engine.nodes = serde_json::from_slice(&serde_json::to_vec(&engine.nodes).unwrap()).unwrap();
        let (scope, result) = engine.execute(|_| true).unwrap();
        assert_eq!(result, Some(json!([3, 2, 7])));
        assert!(!scope.contains_key("tmp"));
        assert!(!scope.contains_key("共享.limit"));
    }

    #[test]
    fn while_limit_is_checked_before_running_and_catchable_only_if_still_matched() {
        let mut node = json!({"id":"loop","kind":"while","left":"共享.stop","op":"missing",
        "right":null,"maxIterations":2,"body":[
            {"id":"add","kind":"variable","scope":"macro","name":"n","op":"add","value":1}
        ]});
        let run = |node: &Value| {
            let steps = json!([{"id":"guard","kind":"try","body":[node],"finally":[],
                "catch":[{"id":"catch","kind":"return","value":[{"$var":"错误.nodeId"},{"$var":"宏.n"}]}]}]);
            Engine::new(&steps, vec![]).unwrap().run(|_| true).unwrap()
        };
        assert_eq!(run(&node), Some(json!(["loop", 2])));
        node["op"] = json!("exists");
        assert_eq!(run(&node), None);
        for bad in [json!(0), json!(100001), json!(1.5), json!(null)] {
            node["maxIterations"] = bad;
            assert!(Engine::new(&json!([node]), vec![]).is_err());
        }
        node["maxIterations"] = json!(100000);
        node["body"][0]["value"] = json!({"$var":"局部.missing"});
        assert!(Engine::new(&json!([node]), vec![]).is_err());
    }

    #[test]
    fn while_can_stop_even_with_an_empty_body() {
        let steps = json!([{"id":"loop","kind":"while","left":"共享.stop","op":"missing",
            "right":null,"maxIterations":1000,"body":[]}]);
        let engine = Engine::new(&steps, vec![]).unwrap();
        let stop = engine.cancelled.clone();
        let result = engine.run(|event| {
            if event["step"]["state"] == "success" {
                assert_eq!(event["step"]["seq"], 1);
                stop.store(true, std::sync::atomic::Ordering::Release);
            }
            true
        });
        assert_eq!(result.unwrap_err(), crate::tool_executor::CANCELLED);
    }
}
