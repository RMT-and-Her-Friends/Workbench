use super::*;
use crate::variables::{Values, Vars};
use std::collections::HashSet;

#[derive(Debug)]
pub(super) struct Call {
    pub id: String,
    pub independent: bool,
    inputs: HashMap<String, String>,
    outputs: HashMap<String, String>,
}
impl Call {
    pub fn parse(step: &Value) -> Result<Self, String> {
        let parse = |key: &str| {
            if let Some(v) = step.get(key) {
                serde_json::from_value::<HashMap<String, String>>(v.clone())
                    .map_err(|_| "调用绑定格式错误")
            } else {
                Ok(HashMap::new())
            }
        };
        let id = step["callee"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or("请选择目标宏")?;
        Ok(Self {
            id: id.into(),
            independent: step["kind"] == "trigger",
            inputs: parse("bindings")?,
            outputs: parse("outputs")?,
        })
    }
    pub fn arguments(&self, caller: &Vars, callee: &Vars) -> Result<Values, String> {
        let mut args = Values::new();
        for (id, source) in &self.inputs {
            let (name, def) = callee
                .defs
                .iter()
                .find(|(_, d)| d.id == *id && d.parameter)
                .ok_or("目标参数已移除")?;
            args.insert(name.clone(), caller.resolve(&def.kind, source)?);
        }
        Ok(args)
    }
    pub fn returns(&self, caller: &Vars, callee: &Vars) -> Result<Values, String> {
        let mut result = Values::new();
        for (id, name) in &self.outputs {
            if self.independent {
                return Err("独立触发不能接收返回值".into());
            }
            let (returned, def) = callee
                .defs
                .iter()
                .find(|(_, d)| d.id == *id && d.output)
                .ok_or("目标返回值已移除")?;
            if caller.definition(name)?.kind != def.kind {
                return Err(format!("返回值 {returned} 和变量 {name} 类型不匹配"));
            }
            if result
                .insert(name.clone(), callee.values[returned].clone())
                .is_some()
            {
                return Err(format!("多个返回值写入了 {name}"));
            }
        }
        Ok(result)
    }
}

#[derive(Default, Debug)]
pub struct Plan {
    pub programs: HashMap<String, Program>,
    pub items: HashMap<String, Value>,
}
impl Plan {
    pub fn build(doc: &Value, id: &str) -> Result<Self, String> {
        let mut plan = Self::default();
        plan.add(doc, id, &mut HashSet::new())?;
        Ok(plan)
    }
    fn add(&mut self, doc: &Value, id: &str, stack: &mut HashSet<String>) -> Result<(), String> {
        if self.programs.contains_key(id) {
            return Ok(());
        }
        let item = &resolved(doc, id)?;
        let title = item["name"].as_str().unwrap_or(id);
        if !stack.insert(id.into()) {
            return Err(format!("存在循环调用「{title}」"));
        }
        if stack.len() > 48 {
            return Err("宏调用嵌套过深".into());
        }
        let program = prepare(item, &doc["globals"]).map_err(|e| format!("「{title}」{e}"))?;
        for key in ["onStart", "onEnd", "onStop"] {
            if let Some(other) = item[key].as_str().filter(|s| !s.is_empty()) {
                self.add(doc, other, stack)
                    .map_err(|e| format!("「{title}」关联宏 · {e}"))?;
            }
        }
        self.validate(doc, &program.nodes, &program.variables, stack)
            .map_err(|e| format!("「{title}」{e}"))?;
        stack.remove(id);
        self.programs.insert(id.into(), program);
        self.items.insert(id.into(), item.clone());
        Ok(())
    }
    fn validate(
        &mut self,
        doc: &Value,
        list: &[Node],
        vars: &Vars,
        stack: &mut HashSet<String>,
    ) -> Result<(), String> {
        for (i, node) in list.iter().enumerate() {
            let error = |e: String| format!("第 {} 步 · {e}", i + 1);
            match &node.action {
                Action::Call(call) => {
                    self.add(doc, &call.id, stack).map_err(error)?;
                    let target = &self.programs[&call.id].variables;
                    call.arguments(vars, target).map_err(error)?;
                    call.returns(vars, target).map_err(error)?;
                }
                Action::Stop(id) => {
                    macro_item(doc, id).map_err(error)?;
                }
                Action::Choose(parts) => {
                    for b in parts {
                        self.validate(doc, &b.body, vars, stack).map_err(error)?;
                    }
                }
                Action::Group(_, body) => self.validate(doc, body, vars, stack).map_err(error)?,
                Action::Repeat(_, body) => {
                    let mut inner = vars.clone();
                    inner.current_round(Some(1));
                    self.validate(doc, body, &inner, stack).map_err(error)?;
                }
                _ => (),
            }
        }
        Ok(())
    }
}
pub fn macro_item<'a>(doc: &'a Value, id: &str) -> Result<&'a Value, String> {
    doc["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["id"] == id && item["kind"] == "macro" && item["deleted"] != true)
        .ok_or_else(|| format!("目标宏不存在 {id}"))
}

pub trait Host {
    fn system(
        &mut self,
        _id: &str,
        _kind: &str,
        _value: &Value,
        _target: &Value,
    ) -> Result<Value, String> {
        Err("系统操作不可用".into())
    }
    fn vision(&mut self, _id: &str, _action: &Value) -> Result<Value, String> {
        Err("视觉模块不可用".into())
    }
    fn library(&self) -> Option<&Library> {
        None
    }
    fn press(&mut self, id: &str, key: &str) -> Result<(), String>;
    fn input(&mut self, _id: &str, _action: &Value) -> Result<(), String> {
        Err("输入设备不可用".into())
    }
    fn trigger(&mut self, _caller: &str, _id: &str, _args: Values) -> Result<(), String> {
        Err("未提供调度器".into())
    }
    fn stop(&self, _id: &str) -> Result<(), String> {
        Err("未提供停止控制".into())
    }
}

#[test]
fn invalid_calls_fail_before_execution() {
    let mut doc = json!({"items":[
        {"id":"a","name":"外层","kind":"macro","steps":[{"id":"1","kind":"call","callee":"b"}]},
        {"id":"b","name":"内层","kind":"macro","steps":[{"id":"2","kind":"trigger","callee":"a"}]}
    ]});
    let error = Plan::build(&doc, "a").unwrap_err();
    assert!(error.contains("循环调用") && error.contains("外层") && error.contains("内层"));
    doc["items"][1]["steps"][0] = json!({"id":"2","kind":"return"});
    let step = &mut doc["items"][0]["steps"][0];
    step["bindings"] = json!({"missing":"1"});
    assert!(
        Plan::build(&doc, "a")
            .unwrap_err()
            .contains("目标参数已移除")
    );
    doc["items"][1]["deleted"] = json!(true);
    assert!(Plan::build(&doc, "a").unwrap_err().contains("目标宏不存在"));
}
