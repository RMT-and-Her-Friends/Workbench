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

// 仅接受在协商摘要中明确标为无界面只读查询的操作。不能从服务默认权限
// 推断此意图。需要确认、选取、技能、任务、回执或未知约束的操作一律不纳入。
fn query_rule(rule: &Value) -> bool {
    rule["requires"] == json!(["headless.query"])
        && rule["write"] == false
        && rule["params"].is_object()
        && rule["result"].is_object()
        && rule.as_object().is_some_and(|fields| {
            fields.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "requires" | "write" | "params" | "result" | "optional" | "timeout"
                )
            })
        })
}

struct Query<'a> {
    provider: &'a Provider,
    instance: &'a str,
    operation: &'a str,
    rule: &'a Value,
}

impl Query<'_> {
    fn target(&self) -> Value {
        let p = self.provider;
        json!({
            "plugin":p.activation.name, "stamp":p.activation.stamp,
            "activationId":p.activation.id(), "instance":self.instance,
            "publisher":p.contract["publisher"], "contractId":p.contract["contractId"],
            "service":p.id, "version":p.version, "operation":self.operation
        })
    }
}

impl Hub {
    // 发现和调用共用筛选。握手只能缩小已获准修订的范围，不能授予执行资格。
    fn live_queries(&self) -> Vec<Query<'_>> {
        let catalog = self.directory.snapshot();
        let mut result = Vec::new();
        for (slot, worker) in &self.workers {
            let p = worker.provider();
            if !p.background
                || !p.contract["publisher"].is_string()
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
                if query_rule(rule)
                    && registration.supports(operation, rule)
                    && p.contract["initializer"] != operation.as_str()
                    && !operations
                        .values()
                        .any(|other| other["approval"]["from"] == operation.as_str())
                {
                    result.push(Query {
                        provider: p,
                        instance: worker.instance(),
                        operation,
                        rule,
                    });
                }
            }
        }
        result
    }

    pub(crate) fn queries(&self) -> Value {
        Value::Array(self.live_queries().into_iter().map(|q| {
            json!({"target":q.target(),"params":q.rule["params"],"result":q.rule["result"]})
        }).collect())
    }

    pub(crate) fn query(&mut self, request: Value) -> Result<Value, String> {
        let Invocation { target, params } =
            serde_json::from_value(request).map_err(|_| "请提供完整命令目标和参数。")?;
        let query = self
            .live_queries()
            .into_iter()
            .find(|q| q.target() == target)
            .ok_or("该命令不可用或服务实例已变更，请重新发现。")?;
        rmt_service_contract::check(&query.rule["params"], &params)
            .map_err(|reason| format!("命令参数不符合契约，{reason}。"))?;
        // 前台等待只限短查询。保留宿主维护与服务心跳，超时不重发。
        let timeout = query.rule["timeout"].as_u64().unwrap_or(3000).min(3000);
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
                return Err("等待服务查询结果超时。".into());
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
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("服务连接已关闭。".into()),
            }
        }
    }
}
