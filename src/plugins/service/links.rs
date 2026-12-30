//! Outbound service requests have their own declaration on each channel.
//! Convert that declaration into the same policy consumed by Access. No
//! frontend grants, task handles or process-wide defaults participate.
use super::*;

const INVALID: &str = "服务依赖须声明 services.clients.v1、services.bindings.v1、明确的契约、主版本、权限和允许的方法。";

pub(super) fn package(settings: &Value) -> Result<(), String> {
    let runtime = &settings["runtimeService"];
    if runtime.get("channels").is_some() && runtime.get("links").is_some() {
        return Err(INVALID.into());
    }
    for entry in Declaration::all(runtime) {
        if entry.policy.get("links").is_none() {
            continue;
        }
        let caps = settings["requires"]["capabilities"]
            .as_array()
            .ok_or(INVALID)?;
        if !caps.iter().any(|c| c == "services.clients.v1")
            || !caps.iter().any(|c| c == "services.bindings.v1")
        {
            return Err(INVALID.into());
        }
        validate(entry.policy)?;
    }
    Ok(())
}

pub(super) fn validate(spec: &Value) -> Result<(), String> {
    let Some(links) = spec.get("links") else {
        return Ok(());
    };
    let links = links
        .as_object()
        .filter(|entries| (1..=32).contains(&entries.len()))
        .ok_or(INVALID)?;
    if delegation::enabled(&spec["contract"]) || !spec["contract"]["contractId"].is_string() {
        return Err(INVALID.into());
    }
    for (id, link) in links {
        let unique = |list: &Value| {
            list.as_array().is_some_and(|items| {
                let mut seen = HashSet::new();
                items
                    .iter()
                    .all(|s| s.as_str().is_some_and(|name| seen.insert(name)))
            })
        };
        if !valid_tool_id(id)
            || id == "runtime"
            || !link.as_object().is_some_and(|m| m.len() == 5)
            || !matches!(link["version"].as_u64(), Some(1..=9_007_199_254_740_991))
            || !link["publisher"]
                .as_str()
                .zip(link["contractId"].as_str())
                .is_some_and(|(p, c)| rmt_service_contract::valid_reference(p, c))
            || !valid_scopes(&link["permissions"])
            || !unique(&link["permissions"])
            || !link["operations"]
                .as_array()
                .is_some_and(|a| (1..=64).contains(&a.len()) && a.iter().all(identifier))
            || !unique(&link["operations"])
        {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

pub(super) fn consumer(policy: &Value) -> Option<Value> {
    let mut manifest = json!({});
    for (id, link) in policy["links"].as_object()? {
        manifest["uses"][id] = link["version"].clone();
        manifest["serviceContracts"][id] =
            json!({"publisher":link["publisher"],"contractId":link["contractId"]});
        manifest["servicePermissions"][id] = link["permissions"].clone();
        manifest["requiredOperations"][id] = link["operations"].clone();
    }
    Some(manifest)
}

// An unattended hop cannot stand in for an operation that requires a
// privileged platform interaction, task origin or an additional lease.
pub(super) fn callable(contract: &Value, op: &str) -> bool {
    let rule = &contract["operations"][op];
    contract["publisher"].is_string()
        && contract["initializer"] != op
        && rule["params"].is_object()
        && rule["result"].is_object()
        && [
            "approval",
            "delegation",
            "skills",
            "picker",
            "task",
            "runAuthority",
        ]
        .iter()
        .all(|key| rule.get(key).is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn settings() -> Value {
        json!({"requires":{"capabilities":["services.bindings.v1","services.clients.v1"]},
        "runtimeService":{"provides":{"chart":1},"contract":{"contractId":"chart"},
        "links":{"meter":{"version":1,"publisher":"sample.lab","contractId":"meter","permissions":["meter.read"],"operations":["read"]}}}})
    }
    #[test]
    fn outbound_authority_has_one_exact_origin_and_a_bounded_method_set() {
        let ok = settings();
        package(&ok).unwrap();
        for (k, bad) in [
            ("version", json!(0)),
            ("publisher", json!("")),
            ("contractId", json!("")),
            ("permissions", json!(["meter.read", "meter.read"])),
            ("permissions", json!([])),
            ("operations", json!([])),
            ("operations", json!(["read", "read"])),
            ("operations", json!(["*"])),
            ("default", json!("some-package")),
        ] {
            let mut test = ok.clone();
            test["runtimeService"]["links"]["meter"][k] = bad;
            assert!(package(&test).is_err(), "{k}");
        }
        let mut bad = ok.clone();
        bad["requires"]["capabilities"] = json!(["services.bindings.v1"]);
        assert!(package(&bad).is_err());
        let mut bad = ok;
        bad["runtimeService"]["contract"]["operations"]["run"]["delegation"] = json!({});
        assert!(package(&bad).is_err());
    }
    #[test]
    fn an_ordinary_link_cannot_replace_a_credential_or_confirmation() {
        let contract = json!({"publisher":"sample.lab","operations":{"read":{"params":{"type":"object"},"result":{"type":"integer"}}}});
        assert!(callable(&contract, "read"));
        for special in [
            "approval",
            "skills",
            "picker",
            "delegation",
            "task",
            "runAuthority",
        ] {
            let mut c = contract.clone();
            c["operations"]["read"][special] = json!({});
            assert!(!callable(&c, "read"), "{special}");
        }
        assert!(!callable(&contract, "missing"));
    }
}
