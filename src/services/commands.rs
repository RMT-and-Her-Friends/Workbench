//! 本地管理会话的服务命令。只使用当前已获准并启动完成的后台服务，
//! 不借用工作区身份，不从发现结果恢复旧连接，不将任意服务方法转成命令。
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invocation {
    target: Value,
    params: Value,
}

// 仅接受协商摘要中明确声明的单一命令用途。服务默认权限、页面任务交互、
// 确认、选取、技能、回执或未知约束均不能经由管理会话派发。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Query,
    TaskQuery,
    TaskStart,
}

fn command_rule(rule: &Value) -> Option<Kind> {
    let [scope] = rule["requires"].as_array()?.as_slice() else {
        return None;
    };
    let kind = match scope.as_str()? {
        "headless.query" => Kind::Query,
        "headless.task.query" => Kind::TaskQuery,
        "headless.task.start" => Kind::TaskStart,
        _ => return None,
    };
    (rule["write"] == (kind == Kind::TaskStart)
        && rule["params"].is_object()
        && rule["result"].is_object()
        && rule.as_object()?.keys().all(|key| {
            matches!(
                key.as_str(),
                "requires" | "write" | "params" | "result" | "optional" | "timeout"
            )
        }))
    .then_some(kind)
}

struct ServiceCommand<'a> {
    provider: &'a Provider,
    instance: &'a str,
    operation: &'a str,
    rule: &'a Value,
    kind: Kind,
}

impl ServiceCommand<'_> {
    fn target(&self) -> Value {
        let p = self.provider;
        json!({
            "plugin":p.activation.name, "stamp":p.activation.stamp,
            "activationId":p.activation.id(), "instance":self.instance,
            "publisher":p.contract["publisher"], "contractId":p.contract["contractId"],
            "service":p.id, "version":p.version, "operation":self.operation
        })
    }

    fn describe(&self) -> Value {
        let mut row = json!({"target":self.target(),"params":self.rule["params"],
            "result":self.rule["result"],"write":self.rule["write"]});
        if self.kind != Kind::Query {
            row["taskSource"] = json!(self.provider.task_label());
        }
        row
    }
}

impl Hub {
    // 发现和调用共用筛选。握手只能缩小已获准修订的范围，不能授予执行资格。
    fn live_commands(&self) -> Vec<ServiceCommand<'_>> {
        let catalog = self.directory.snapshot();
        let mut result = Vec::new();
        for (slot, worker) in &self.workers {
            let p = worker.provider();
            if !p.background
                || !p.contract["contractId"].is_string()
                || !catalog.runtime_enabled(p)
                || self.busy(&p.activation.name)
                || !worker.online()
                || worker.frozen()
                || !self.background.get(slot).is_some_and(|state| {
                    state.activation == p.activation && state.status() == "ready"
                })
            {
                continue;
            }
            let Some(registration) = self
                .monitors
                .get(slot)
                .filter(|m| m.activation == p.activation && m.instance == worker.instance())
                .and_then(|m| m.registered())
                .filter(|r| r.verified())
            else {
                continue;
            };
            let Some(operations) = p.contract["operations"].as_object() else {
                continue;
            };
            for (operation, rule) in operations {
                let Some(kind) = command_rule(rule) else {
                    continue;
                };
                // 旧单提供方服务有契约和任务来源，也可登记任务。原来的
                // 一般只读查询仍必须有发布者，不能借任务准入扩大可见范围。
                let eligible = match kind {
                    Kind::Query => p.contract["publisher"].is_string(),
                    Kind::TaskStart | Kind::TaskQuery => p.task_source.is_some(),
                };
                if eligible
                    && registration.supports(operation, rule)
                    && p.contract["initializer"] != operation.as_str()
                    && !operations
                        .values()
                        .any(|other| other["approval"]["from"] == operation.as_str())
                {
                    result.push(ServiceCommand {
                        provider: p,
                        instance: worker.instance(),
                        operation,
                        rule,
                        kind,
                    });
                }
            }
        }
        result
    }

    pub(crate) fn queries(&self) -> Value {
        Value::Array(
            self.live_commands()
                .iter()
                .map(ServiceCommand::describe)
                .collect(),
        )
    }

    pub(crate) fn query(&mut self, request: Value) -> Result<Value, String> {
        let Invocation { target, params } =
            serde_json::from_value(request).map_err(|_| "请提供完整命令目标和参数。")?;
        let query = self
            .live_commands()
            .into_iter()
            .find(|q| q.target() == target)
            .ok_or("该命令不可用或服务实例已变更，请重新发现。")?;
        rmt_service_contract::check(&query.rule["params"], &params)
            .map_err(|reason| format!("命令参数不符合契约，{reason}。"))?;
        // 启动只等任务登记，执行在后台继续。保留维护与心跳，超时不重发。
        let starting = query.kind == Kind::TaskStart;
        let limit = if starting { 10_000 } else { 3_000 };
        let timeout = query.rule["timeout"].as_u64().unwrap_or(limit).min(limit);
        let failed = |reason: &str| {
            if starting {
                "[writeUnknown] 任务启动结果未知，请先核对原任务和写入记录，不要重发。".to_owned()
            } else {
                reason.to_owned()
            }
        };
        let until = Instant::now() + Duration::from_millis(timeout);
        let (reply, rx) = mpsc::channel();
        let slot = query.provider.slot();
        let method = format!("{}.{}", query.provider.id, query.operation);
        let dest = Destination::Query {
            generation: query.provider.activation.admission()?,
            operation: query.operation.into(),
            reply,
        };
        self.workers
            .get_mut(&slot)
            .ok_or("原服务已关闭。")?
            .issue(&method, params, dest, until)?;
        loop {
            let _ = self.poll();
            let now = Instant::now();
            if now >= until {
                return Err(failed("等待服务查询结果超时。"));
            }
            match rx.recv_timeout(self.wait().min(until - now)) {
                Ok(mut packet) => {
                    if let Some(error) = packet.get("error") {
                        // 管理协议使用字符串错误。服务可能只返回业务错误码，不能发空回执。
                        let detail = error["detail"]
                            .as_str()
                            .filter(|detail| !detail.trim().is_empty())
                            .unwrap_or("服务查询失败。");
                        return Err(match error["code"].as_str() {
                            Some(code) if crate::domain::valid_tool_id(code) => {
                                format!("[{code}] {detail}")
                            }
                            _ => detail.to_owned(),
                        });
                    }
                    return Ok(packet["value"].take());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(failed("服务连接已关闭。"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_commands_require_one_exact_scope_and_no_interaction_or_extra_authority() {
        let rule = json!({"requires":["headless.task.start"],"write":true,
            "params":{"type":"object"},"result":{"type":"object"}});
        assert!(command_rule(&rule) == Some(Kind::TaskStart));
        for (key, value) in [
            (
                "requires",
                json!(["headless.task.start", "headless.task.query"]),
            ),
            ("requires", json!(["headless.query"])),
            ("requires", json!(["headless.task.query"])),
            ("write", json!(false)),
            ("params", Value::Null),
            ("result", Value::Null),
            ("approval", json!({})),
            ("task", json!({"opens":"runner"})),
            ("delegation", json!({})),
            ("picker", json!("file")),
            ("skills", json!({})),
            ("receipt", json!("status")),
        ] {
            let mut bad = rule.clone();
            bad[key] = value;
            assert!(command_rule(&bad).is_none(), "{bad}");
        }
    }
}
