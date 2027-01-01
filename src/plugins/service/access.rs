//! Apply the same consumer policy in the upgrade preview, startup, discovery
//! and at the final dispatch boundary. Registration can only narrow it.
use super::Provider;
use rmt_service_contract::Registration;
use serde_json::Value;

pub(crate) struct Access<'a> {
    consumer: &'a Value,
    id: &'a str,
    version: u64,
    contract: &'a Value,
    registration: Option<&'a Registration>,
}

impl<'a> Access<'a> {
    pub fn declared(consumer: &'a Value, id: &'a str, version: u64, contract: &'a Value) -> Self {
        Self {
            consumer,
            id,
            version,
            contract,
            registration: None,
        }
    }
    pub fn new(
        consumer: &'a Value,
        p: &'a Provider,
        registration: Option<&'a Registration>,
    ) -> Self {
        Self {
            consumer,
            id: &p.id,
            version: p.version,
            contract: &p.contract,
            registration,
        }
    }
    pub fn listed(&self) -> bool {
        (self.consumer["requiresServices"][self.id] == self.version
            || self.consumer["uses"][self.id] == self.version)
            && super::selection::accepts(self.consumer, self.id, self.contract)
    }
    pub fn authorize(&self, method: &str) -> Result<(), String> {
        self.authorized_tool(method).map(drop)
    }
    /// Only an authorized delegated method can yield a tool selection.
    /// All discovery and dispatch paths share the same decision.
    pub(crate) fn authorized_tool(
        &self,
        method: &str,
    ) -> Result<Option<crate::tool_grants::ToolGrant>, String> {
        if !self.listed() {
            return Err("未声明服务或版本不匹配".into());
        }
        let rule = &self.contract["operations"][method];
        let scopes = rule
            .get("requires")
            .unwrap_or(&self.contract["requires"])
            .as_array();
        // Both pages and service links pass through this check. A declared
        // permission cannot turn either of them into the management client.
        if scopes.is_some_and(|list| {
            list.iter().any(|s| {
                matches!(
                    s.as_str(),
                    Some("headless.task.start" | "headless.task.query")
                )
            })
        }) {
            return Err("此任务命令仅供无界面管理会话调用。".into());
        }
        // Reading an older installation must not revive an obsolete authority
        // or silently run the operation without its required decision.
        if rule.get("runAuthority").is_some() {
            return Err("此方法依赖已移除的运行归属查询，请更新服务。".into());
        }
        if matches!(
            rmt_service_contract::task_role(rule),
            Some(rmt_service_contract::TaskRole::TakesOver { .. })
        ) && !self.consumer["permissions"]
            .as_array()
            .is_some_and(|p| p.iter().any(|v| v == "tasks.handover"))
        {
            return Err("工作区未声明任务交互接管权限。".into());
        }
        if self.contract["contractId"].is_string() && !rule.is_object() {
            return Err("方法未在服务契约中声明。".into());
        }
        let granted = &self.consumer["servicePermissions"][self.id];
        if !self.contract.is_null()
            && !scopes.is_some_and(|scopes| {
                !scopes.is_empty()
                    && granted
                        .as_array()
                        .is_some_and(|g| scopes.iter().all(|s| s.is_string() && g.contains(s)))
            })
        {
            return Err("未授权调用该服务方法".into());
        }
        if rule["picker"].is_string() && !cfg!(windows)
            || self.registration.is_some_and(|r| !r.supports(method, rule))
        {
            return Err(format!("服务未提供 {}.{method}。", self.id));
        }
        if rule.get("delegation").is_some() {
            return super::delegation::resolve(self.contract, self.consumer, self.id, method)
                .map(Some);
        }
        if self.consumer["toolDelegations"][self.id]
            .get(method)
            .is_some()
        {
            return Err("该服务版本不支持请求的委托范围。".into());
        }
        Ok(None)
    }
    pub fn required(&self) -> Result<(), String> {
        for op in self.consumer["requiredOperations"][self.id]
            .as_array()
            .into_iter()
            .flatten()
        {
            let name = op.as_str().ok_or("无效的必需方法。")?;
            if !self.contract["operations"][name].is_object() || self.authorize(name).is_err() {
                return Err(format!(
                    "{} v{} 缺少已授权的必需方法 {name}。",
                    self.id, self.version
                ));
            }
        }
        Ok(())
    }
    pub fn operations(&self) -> Vec<&str> {
        self.contract["operations"]
            .as_object()
            .into_iter()
            .flat_map(|ops| ops.keys())
            .filter(|op| self.authorize(op).is_ok())
            .map(String::as_str)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matching_service_permissions_do_not_grant_the_management_session() {
        let consumer = json!({"uses":{"jobs":1},"servicePermissions":{
            "jobs":["headless.task.start","headless.task.query","jobs.read"]
        }});
        let contract = json!({"contractId":"jobs","requires":["headless.task.start"],
            "operations":{"start":{},"query":{"requires":["headless.task.query"]},
                "mixed":{"requires":["jobs.read","headless.task.start"]},
                "read":{"requires":["jobs.read"]}}});
        let access = Access::declared(&consumer, "jobs", 1, &contract);
        assert_eq!(access.operations(), ["read"]);
    }
    #[test]
    fn legacy_owner_dependent_methods_are_unavailable_even_with_matching_grants() {
        let mut consumer =
            json!({"uses":{"readings":1},"servicePermissions":{"readings":["browse"]}});
        let contract = json!({"contractId":"readings","requires":["browse"],"operations":{"list":{},"inspect":{"optional":true,"runAuthority":"former"}}});
        let read = Access::declared(&consumer, "readings", 1, &contract);
        assert_eq!(read.operations(), ["list"]);
        assert!(read.authorize("inspect").is_err());
        consumer["requiredOperations"] = json!({"readings":["inspect"]});
        assert!(
            Access::declared(&consumer, "readings", 1, &contract)
                .required()
                .is_err()
        );
    }
}
