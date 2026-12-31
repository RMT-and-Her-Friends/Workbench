//! Read the process entry and the individual grants separately. A service
//! name is always resolved in its declaring package, never by row order.
use super::*;

const PROFILE: &str = "共享进程须逐项声明同名的服务、主版本和带发布者的契约。";
const SHARED: &str = "共享能力不能继承进程输入、数据目录或其他能力的权限。";
pub(super) const CAPABILITY: &str = "services.channels.v1";
const LIMIT: usize = 16;

#[derive(Clone, Copy)]
pub(crate) struct Declaration<'a> {
    pub runtime: &'a Value,
    pub id: &'a str,
    pub version: u64,
    pub policy: &'a Value,
}

impl<'a> Declaration<'a> {
    pub(crate) fn for_source(
        runtime: &'a Value,
        source: &crate::tool_grants::Source,
    ) -> Option<Self> {
        match (source.channel(), runtime.get("channels")) {
            (Some(id), Some(_)) => Self::get(runtime, id),
            (None, None) => {
                let mut entries = Self::all(runtime);
                let only = entries.next()?;
                entries.next().is_none().then_some(only)
            }
            _ => None,
        }
    }
    pub(crate) fn get(runtime: &'a Value, id: &str) -> Option<Self> {
        let (id, version) = runtime["provides"].as_object()?.get_key_value(id)?;
        let policy = match runtime.get("channels") {
            None => runtime,
            Some(entries) => entries.get(id)?,
        };
        Some(Self {
            runtime,
            id,
            version: version.as_u64()?,
            policy,
        })
    }
    pub(crate) fn contract(self) -> &'a Value {
        &self.policy["contract"]
    }
    pub(crate) fn all(runtime: &'a Value) -> impl Iterator<Item = Self> {
        runtime["provides"]
            .as_object()
            .into_iter()
            .flat_map(|map| map.keys())
            .filter_map(|id| Self::get(runtime, id))
    }
}

// Installation still has one executable. A multi-channel process must opt
// in explicitly. An old malformed provides table never becomes executable.
pub(super) fn validate_table(runtime: &Value) -> Result<(), String> {
    let provides = runtime["provides"].as_object().ok_or(BAD)?;
    if provides.is_empty()
        || provides.len() > LIMIT
        || provides.contains_key("runtime")
        || !provides
            .iter()
            .all(|(id, v)| valid_tool_id(id) && v.as_u64().is_some_and(|n| n > 0))
    {
        return Err(BAD.into());
    }
    let Some(channels) = runtime.get("channels") else {
        return if provides.len() == 1 {
            Ok(())
        } else {
            Err(BAD.into())
        };
    };
    let entries = channels.as_object().ok_or(PROFILE)?;
    if entries.len() != provides.len() || !provides.keys().all(|id| entries.contains_key(id)) {
        return Err(PROFILE.into());
    }
    Ok(())
}

pub(super) fn validate_policy(runtime: &Value) -> Result<(), String> {
    if !runtime.as_object().is_some_and(|r| {
        r.keys().all(|key| {
            matches!(
                key.as_str(),
                "api" | "script" | "executable" | "provides" | "channels"
            )
        })
    }) {
        return Err(SHARED.into());
    }
    validate_table(runtime)?;
    let mut delegated = 0;
    for entry in Declaration::all(runtime) {
        let spec = entry.policy;
        let contract = entry.contract();
        if !spec.as_object().is_some_and(|s| {
            s.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "contract" | "taskSource" | "permissions" | "links"
                )
            })
        }) || spec.get("taskSource").is_some_and(|v| !identifier(v))
            || contract.get("publisher").is_none()
        {
            return Err(PROFILE.into());
        }
        // An on-demand group has a single environment and lifecycle.
        // No ambient files, credentials or implicit startup of sibling roles.
        if spec["permissions"].as_array().is_some_and(|items| {
            items.iter().any(|v| {
                !matches!(
                    v.as_str(),
                    Some(
                        "journal.write"
                            | "tools.catalog"
                            | "tools.remember"
                            | "skills.read"
                            | "skills.manual"
                            | "skills.automatic"
                    )
                )
            })
        }) || contract.get("startup").is_some()
            || contract["shortcuts"] == true
        {
            return Err(SHARED.into());
        }
        if delegation::enabled(contract) {
            delegated += 1;
        }
        capability_policy(spec)?;
    }
    if delegated != 0 && delegated != runtime["provides"].as_object().unwrap().len() {
        return Err("逐次委托的能力不能与直接调用共用进程。".into());
    }
    Ok(())
}

// A scoped grant is one atomic string in plugins.enabled.json. Old hosts
// can still read the rest of the file, but a scoped string can never equal
// an unqualified installation stamp. Service IDs cannot contain a slash.
const PREFIX: &str = "channels.v1/";
const SELECTION: &str = "请至少选择一项已声明的服务能力，不能重复选择。";
#[derive(Debug)]
pub(crate) struct Grant {
    ids: std::collections::BTreeSet<String>,
    pub(crate) frontend: bool,
}
const UI: &str = "frontend.v1/";
const NATIVE: &str = "native.v1/";

impl Grant {
    pub(crate) fn ui_only(&self) -> bool {
        self.ids.is_empty()
    }

    pub(crate) fn scope(
        plugin: &Plugin,
        frontend: Option<bool>,
        ids: Option<&[String]>,
    ) -> Result<Option<Self>, String> {
        let Some(frontend) = frontend else {
            return Self::request(plugin.runtime.as_ref(), ids);
        };
        if !plugin.mixed() {
            return Err(SELECTION.into());
        }
        let ids = ids.ok_or(SELECTION)?;
        if ids.is_empty() {
            return if frontend {
                Ok(Some(Self {
                    ids: Default::default(),
                    frontend,
                }))
            } else {
                Err(SELECTION.into())
            };
        }
        if !plugin.shared_services() {
            let spec = plugin.runtime.as_ref().ok_or(SELECTION)?;
            if ids.len() != 1 || Declaration::get(spec, &ids[0]).is_none() {
                return Err(SELECTION.into());
            }
            return Ok((!frontend).then(|| Self {
                frontend,
                ids: ids.iter().cloned().collect(),
            }));
        }
        let mut grant = Self::request(plugin.runtime.as_ref(), Some(ids))?.ok_or(SELECTION)?;
        grant.frontend = frontend;
        Ok(Some(grant))
    }

    pub(crate) fn request(
        runtime: Option<&Value>,
        ids: Option<&[String]>,
    ) -> Result<Option<Self>, String> {
        let Some(spec) = runtime.filter(|s| s.get("channels").is_some()) else {
            return if ids.is_none() {
                Ok(None)
            } else {
                Err(SELECTION.into())
            };
        };
        let chosen = ids
            .filter(|v| !v.is_empty() && v.len() <= LIMIT)
            .ok_or(SELECTION)?;
        let mut set = std::collections::BTreeSet::new();
        for id in chosen {
            if !valid_tool_id(id) || Declaration::get(spec, id).is_none() || !set.insert(id.clone())
            {
                return Err(SELECTION.into());
            }
        }
        Ok(Some(Self {
            ids: set,
            frontend: true,
        }))
    }

    pub(crate) fn encode(&self, stamp: &str) -> String {
        if self.ui_only() {
            return format!("{UI}{stamp}");
        }
        let prefix = if self.frontend { PREFIX } else { NATIVE };
        format!(
            "{prefix}{stamp}/{}",
            self.ids
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("/")
        )
    }

    fn parts(value: &str) -> Option<(&str, Vec<String>)> {
        let (revision, raw) = value
            .strip_prefix(PREFIX)
            .or_else(|| value.strip_prefix(NATIVE))?
            .split_once('/')?;
        if !hash(revision) || raw.is_empty() || raw.len() > LIMIT * 65 {
            return None;
        }
        let ids = raw.split('/').map(str::to_owned).collect::<Vec<_>>();
        if ids.len() > LIMIT
            || !ids.iter().all(|id| valid_tool_id(id))
            || !ids.windows(2).all(|pair| pair[0] < pair[1])
        {
            return None;
        }
        Some((revision, ids))
    }
    pub(crate) fn valid_record(value: &str) -> bool {
        value.strip_prefix(UI).is_some_and(hash) || Self::parts(value).is_some()
    }

    pub(crate) fn restore(plugin: &Plugin, setting: Option<&String>) -> Option<Self> {
        let value = setting?;
        if let Some(stamp) = value.strip_prefix(UI) {
            return (stamp == plugin.stamp && plugin.mixed()).then(|| Self {
                frontend: true,
                ids: Default::default(),
            });
        }
        let (stamp, ids) = Self::parts(value)?;
        if stamp != plugin.stamp {
            return None;
        }
        Self::scope(
            plugin,
            value.starts_with(NATIVE).then_some(false),
            Some(&ids),
        )
        .ok()
        .flatten()
    }

    pub(crate) fn project(&self, runtime: &mut Value) -> Vec<String> {
        if self.ui_only() {
            *runtime = Value::Null;
            return vec![];
        }
        let mut denied = Vec::new();
        for key in ["provides", "channels"] {
            if let Some(entries) = runtime.get_mut(key).and_then(Value::as_object_mut) {
                entries.retain(|id, _| {
                    if self.ids.contains(id) {
                        return true;
                    }
                    if key == "provides" {
                        denied.push(id.clone());
                    }
                    false
                });
            }
        }
        denied
    }

    pub(crate) fn matches<'a>(&self, ids: impl Iterator<Item = &'a String>) -> bool {
        self.ids.iter().eq(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn runtime() -> Value {
        let channel = |id: &str| {
            json!({"taskSource":"common",
            "contract":{"publisher":"example.lab","contractId":id,"requires":["sample.read"],"operations":{"read":{}}}})
        };
        json!({"api":1,"script":"server.mjs","provides":{"one":1,"two":2},
            "channels":{"one":channel("one"),"two":channel("two")}})
    }

    #[test]
    fn handover_requires_its_own_host_capability() {
        let mut spec = runtime();
        spec["channels"]["one"]["contract"]["operations"] = json!({
            "start":{"task":{"opens":"orders"}},
            "read":{"task":{"continues":"orders","field":"job"},
                "params":{"type":"object","required":["job"],"properties":{"job":{"type":"string"}}}},
            "take":{"task":{"takesOver":"orders","field":"job"},"write":true,"requires":["sample.take"],
                "params":{"type":"object","required":["job"],"maxProperties":1,"properties":{"job":{"type":"string"}}},
                "result":{"type":"string"}}
        });
        let settings = |capabilities: &[&str]| json!({"runtimeService":spec,"requires":{"capabilities":capabilities}});
        let mut required = vec![
            "services.bindings.v1",
            CAPABILITY,
            "tasks.continuation.v1",
            "tasks.admission.v1",
        ];
        assert!(super::super::package(&settings(&required)).is_err());
        required.push("tasks.handover.v1");
        super::super::package(&settings(&required)).unwrap();
        let mut caller = json!({"frontend":{"permissions":["tasks.handover"]}});
        assert!(super::super::package(&caller).is_err());
        caller["requires"] = json!({"capabilities":["tasks.handover.v1"]});
        super::super::package(&caller).unwrap();
    }

    #[test]
    fn linked_tasks_require_the_source_on_their_own_channel_and_both_host_capabilities() {
        let mut spec = runtime();
        spec["channels"]["one"]["contract"]["operations"]["read"]["task"] =
            json!({"opens":"entry"});
        let required = [
            "services.bindings.v1",
            CAPABILITY,
            "tasks.continuation.v1",
            "tasks.admission.v1",
        ];
        let check = |runtime: &Value, list: &[&str]| {
            super::super::package(
                &json!({"runtimeService":runtime,"requires":{"capabilities":list}}),
            )
        };
        check(&spec, &required).unwrap();
        for missing in ["tasks.admission.v1", "tasks.continuation.v1"] {
            let partial = required
                .into_iter()
                .filter(|id| *id != missing)
                .collect::<Vec<_>>();
            assert!(check(&spec, &partial).is_err());
        }
        spec["channels"]["one"]
            .as_object_mut()
            .unwrap()
            .remove("taskSource");
        assert!(check(&spec, &required).is_err());
    }

    #[test]
    fn shared_capabilities_cannot_merge_launch_authority_or_borrow_sibling_inputs() {
        let spec = runtime();
        assert!(validate(&spec).is_ok());
        for (field, value) in [
            ("inputs", json!(["TOKEN"])),
            ("permissions", json!(["service.inputs"])),
            ("contract", spec["channels"]["one"]["contract"].clone()),
            ("background", json!(true)),
            ("taskSource", json!("common")),
            ("environment", json!(["PATH"])),
        ] {
            let mut bad = spec.clone();
            bad[field] = value;
            assert!(validate(&bad).is_err(), "{field}");
        }
        for permission in [
            "data.root",
            "data.private",
            "data.exchange",
            "window.session",
            "service.inputs",
            "unknown",
        ] {
            let mut bad = spec.clone();
            bad["channels"]["two"]["permissions"] = json!([permission]);
            assert!(validate(&bad).is_err(), "{permission}");
        }
        for (field, value) in [
            ("startup", json!({})),
            ("shortcuts", json!(true)),
            ("publisher", Value::Null),
        ] {
            let mut bad = spec.clone();
            bad["channels"]["two"]["contract"][field] = value;
            assert!(validate(&bad).is_err(), "{field}");
        }
    }

    #[test]
    fn both_capabilities_and_a_complete_table_are_required_before_any_registration() {
        let spec = runtime();
        let package = |required: Value| {
            selection::package(&json!({"runtimeService":spec,"requires":{"capabilities":required}}))
        };
        assert!(package(json!(["services.bindings.v1", CAPABILITY])).is_ok());
        for required in [
            json!([]),
            json!([CAPABILITY]),
            json!(["services.bindings.v1"]),
        ] {
            assert!(package(required).is_err());
        }
        for missing in ["channels", "provides"] {
            let mut bad = spec.clone();
            bad[missing].as_object_mut().unwrap().remove("one");
            assert!(validate(&bad).is_err());
        }
        let mut legacy = spec;
        legacy.as_object_mut().unwrap().remove("channels");
        assert!(validate(&legacy).is_err());
    }
}
