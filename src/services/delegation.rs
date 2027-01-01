//! A native review owns the exact tool handle and input. Nothing in the
//! plugin's JSON can turn a service request into a reviewed one.
use super::*;
use crate::domain::{Arguments, Dispatch, Entry, OperationAttempt};
use crate::mcp::ConsentScope;
use crate::plugins::{Publication, service::delegation::outputs};
use crate::tool_grants::Delegator;
use std::collections::BTreeSet;
use std::sync::OnceLock;

const DENIED: &str = "当前请求没有有效的工具委托。";
const UNCERTAIN: &str = "未能取得约定产物，请核对原操作。本次委托不会重发。";

struct Action {
    entry: Entry,
    args: Arguments,
    fields: BTreeSet<String>,
    shape: Value,
    attempt: OperationAttempt,
}

pub(crate) struct Offer {
    authority: Arc<crate::mcp::ActionGrant>,
    request: String,
    actor: Delegator,
    action: Action,
    text: String,
    decision: Decision,
}

enum Decision {
    Once,
    Ask(ConsentScope),
    Save(ConsentScope),
    Matched,
}
impl std::fmt::Debug for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Offer")
            .field("actor", &self.actor)
            .finish_non_exhaustive()
    }
}

fn fingerprint(req: &Request) -> String {
    crate::plugins::digest(&serde_json::to_vec(req).expect("JSON request"))
}

// The native prompt must include each scalar exactly as dispatched. Do
// not let an unknown field, a line break or a text-direction control move
// the actual target outside the reviewable text.
fn reviewable_input(shape: &Value, args: &Value) -> Result<Arguments, String> {
    rmt_service_contract::check(shape, args)?;
    let fields = outputs(&shape["required"])?;
    let input = args.as_object().ok_or(DENIED)?;
    fn hidden(c: char) -> bool {
        c.is_control()
            || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}')
    }
    if args.to_string().len() > 768
        || input.len() != fields.len()
        || input.iter().any(|(name, value)| {
            !fields.contains(name)
                || match value {
                    Value::String(text) => text.chars().any(hidden),
                    Value::Number(_) | Value::Bool(_) => false,
                    _ => true,
                }
        })
    {
        return Err("无法完整确认委托参数，请缩小请求范围。".into());
    }
    Ok(input.clone())
}

impl Offer {
    pub(crate) fn prepare(
        catalog: &Publication,
        registry: &Arc<Registry>,
        provider: &Provider,
        req: &Request,
    ) -> Result<Box<Self>, String> {
        let p = &req.params;
        let caller = p["caller"].as_str().ok_or(DENIED)?;
        let stamp = p["stamp"].as_str().ok_or(DENIED)?;
        let method = p["operation"].as_str().ok_or(DENIED)?;
        let spec = &provider.contract["operations"][method];
        if req.method != "services.call"
            || req.epoch.is_empty()
            || p["service"] != provider.id
            || p["version"] != provider.version
            || p["providerStamp"] != provider.activation.stamp
            || !catalog.runtime_enabled(provider)
            || !spec["delegation"].is_object()
        {
            return Err(DENIED.into());
        }
        let grant = catalog
            .with_frontend(caller, stamp, |consumer| {
                let access = Access::new(consumer, provider, None);
                access.required()?;
                access
                    .authorized_tool(method)?
                    .ok_or_else(|| DENIED.to_owned())
            })
            .ok_or(DENIED)??;
        let args = &p["params"];
        let input = reviewable_input(&spec["params"], args)?;
        let fields = outputs(&spec["result"]["required"])?;
        let actor = Delegator {
            caller_activation: catalog
                .activation(caller, stamp)
                .ok_or(DENIED)?
                .id()
                .to_owned(),
            service_activation: provider.activation.id().to_owned(),
            caller: caller.into(),
            stamp: stamp.into(),
            method: method.into(),
            service: provider.id.clone(),
            epoch: req.epoch.clone(),
            id: req.id,
        };
        let (entry, authority) = registry.delegated_entry(provider, &grant, &actor)?;
        if !authority.current() {
            return Err(DENIED.into());
        }
        let tool = grant.single_interactive().ok_or(DENIED)?;
        let target = &entry.spec;
        if !fields.is_subset(&outputs(&target["delegatedOutputs"])?) {
            return Err("工具未允许交付所需的委托字段。".into());
        }
        let revision = target["sourceStamp"].as_str().ok_or(DENIED)?;
        let definition = target["definition"].as_str().ok_or(DENIED)?;
        // Execution always needs a new, live offer. The caller and the
        // provider must have negotiated the exact-interactive profile.
        let can_remember = spec["delegation"]["remember"] == "exact"
            && target["strict"] == false
            && target["localOnly"] == true;
        let decision = if can_remember {
            let scope = ConsentScope {
                caller: caller.into(),
                caller_stamp: stamp.into(),
                provider: provider.activation.name.clone(),
                provider_stamp: provider.activation.stamp.clone(),
                service: provider.id.clone(),
                version: provider.version,
                method: method.into(),
                plugin: tool.plugin.clone(),
                stamp: revision.into(),
                server: tool.server.clone(),
                raw_name: tool.raw_name.clone(),
                definition: definition.into(),
                inputs: input.keys().cloned().collect(),
                deliver: fields.clone(),
                digest: crate::plugins::digest(
                    &serde_json::to_vec(&("interactive", args)).expect("JSON input"),
                ),
            };
            if authority.match_consent(&scope)? {
                Decision::Matched
            } else {
                Decision::Ask(scope)
            }
        } else {
            Decision::Once
        };
        let (title, limit) = match &decision {
            Decision::Ask(scope) => (
                "是否允许本次工具委托？",
                format!(
                    "范围摘要　{}\n记住仅适用于当前安装、相同用途、完整参数和交付字段。可在「安全与权限」撤回。",
                    scope.digest
                ),
            ),
            _ => (
                "仅允许本次工具委托？",
                "本次允许不会保存为长期授权。".to_owned(),
            ),
        };
        let usage = if target["localOnly"] == true {
            "仅本机工具调用（按工具声明）"
        } else {
            "工具可能访问外部环境"
        };
        let text = format!(
            "{title}\n用途　手动交互 · {usage}\n发起插件　{caller}（{stamp}）\n服务　{} · {}.{method}（{}）\n工具　{} · {}/{}（{revision}）\n定义　{definition}\n完整参数　{args}\n仅交付　{}\n本次授权不含录制、自动触发或向模型外发。{limit}",
            provider.activation.name,
            provider.id,
            provider.activation.stamp,
            tool.plugin,
            tool.server,
            tool.raw_name,
            fields.iter().cloned().collect::<Vec<_>>().join("、")
        );
        let attempt = OperationAttempt {
            id: rmt_workbench::token().map_err(|_| DENIED)?,
            number: 1,
        };
        Ok(Box::new(Self {
            authority,
            request: fingerprint(req),
            actor,
            text,
            decision,
            action: Action {
                entry,
                args: input,
                fields,
                shape: spec["result"].clone(),
                attempt,
            },
        }))
    }

    pub(crate) fn matched(&self) -> bool {
        matches!(self.decision, Decision::Matched)
    }
    pub(crate) fn can_remember(&self) -> bool {
        matches!(self.decision, Decision::Ask(_))
    }
    pub(crate) fn approve_once(&mut self) {
        if self.can_remember() {
            self.decision = Decision::Once;
        }
    }
    pub(crate) fn request_save(&mut self) -> bool {
        if let Decision::Ask(scope) = &self.decision {
            self.decision = Decision::Save(scope.clone());
            true
        } else {
            false
        }
    }
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn bind(self, req: &Request, cancel: Arc<Cancellation>) -> Result<Lease, String> {
        if self.request != fingerprint(req) || cancel.cancelled() || !self.authority.current() {
            return Err(DENIED.into());
        }
        match self.decision {
            Decision::Ask(_) => return Err(DENIED.into()),
            Decision::Save(scope) => self.authority.remember_consent(scope)?,
            Decision::Matched | Decision::Once => {}
        }
        Ok(Lease {
            authority: self.authority,
            token: rmt_workbench::token().map_err(|_| DENIED)?,
            actor: self.actor,
            action: Some(self.action),
            cancel,
            artifact: Arc::default(),
        })
    }
}

// Owned by exactly one pending Page in one provider connection. Dropping
// that page withdraws an in-flight dispatch as well as unused authority.
pub(super) struct Lease {
    authority: Arc<crate::mcp::ActionGrant>,
    pub token: String,
    actor: Delegator,
    action: Option<Action>,
    cancel: Arc<Cancellation>,
    artifact: Arc<OnceLock<Value>>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.cancel.cancel()
    }
}

impl Lease {
    // The supervisor checks this after a cold handshake, without locking
    // the queue across a catalog or policy lookup.
    pub fn authority(&self) -> Arc<crate::mcp::ActionGrant> {
        self.authority.clone()
    }

    pub fn claim(&mut self, token: &str, epoch: &str) -> Option<Execution> {
        if self.token != token || self.actor.epoch != epoch || self.cancel.cancelled() {
            return None;
        }
        Some(Execution {
            action: self.action.take()?,
            cancel: self.cancel.clone(),
            artifact: self.artifact.clone(),
        })
    }

    // Neither service-supplied success data nor error text is an artifact.
    pub fn deliver(
        &self,
        reply: &Value,
        catalog: &Catalog,
        epoch: &str,
    ) -> Result<Value, &'static str> {
        if reply.get("value") != Some(&Value::Null)
            || reply.get("error").is_some()
            || self.actor.epoch != epoch
            || self.cancel.cancelled()
            || !self.authority.current()
            || catalog
                .with_frontend(&self.actor.caller, &self.actor.stamp, |_| ())
                .is_none()
        {
            return Err(UNCERTAIN);
        }
        self.artifact.get().cloned().ok_or(UNCERTAIN)
    }
}

pub(super) struct Execution {
    action: Action,
    cancel: Arc<Cancellation>,
    artifact: Arc<OnceLock<Value>>,
}

impl Execution {
    pub fn run(self) -> Result<(), &'static str> {
        let Action {
            entry,
            args,
            fields,
            shape,
            attempt,
        } = self.action;
        if self.cancel.cancelled() {
            return Err(DENIED);
        }
        let raw = (entry.invoke)(
            args,
            Dispatch {
                cancelled: &self.cancel.cancelled,
                operation: Some(&attempt),
                before_click: None,
                selector: None,
            },
        )
        .map_err(|_| UNCERTAIN)?;
        let mut projection = Value::Object(Default::default());
        for field in fields {
            let value = raw.get(&field).ok_or(UNCERTAIN)?;
            if value.is_object()
                || value.is_array()
                || value.as_str().is_some_and(|s| s.len() > 4096)
            {
                return Err(UNCERTAIN);
            }
            projection[field] = value.clone()
        }
        rmt_service_contract::check(&shape, &projection).map_err(|_| UNCERTAIN)?;
        if self.cancel.cancelled() {
            return Err(UNCERTAIN);
        }
        self.artifact.set(projection).map_err(|_| UNCERTAIN)
    }
}
