//! The model has one flat namespace. Resolve conflicts without changing the
//! published identifiers, fingerprints, or plugin/server/raw tool bindings.
use super::{Arc, BTreeMap, Inventory, Server, State, Value, label, plugins};

type Provider<'a> = (&'a str, &'a str);

fn provider(server: &Server) -> Provider<'_> {
    (&server.plugin, &server.id)
}

// The lookup key is the model name. For bundled services it is always the
// original MCP name. External services already use qualified model names.
fn resolve<'a>(name: &str, claims: &[Provider<'a>]) -> (Option<Provider<'a>>, bool) {
    if name == "list_windows" {
        // The five trusted window packages intentionally share one entry.
        let rank = |&(plugin, server): &Provider<'_>| {
            (plugin.strip_prefix("rmt-") == Some(server))
                .then(|| {
                    ["desktop", "input", "vision", "ocr", "uia"]
                        .iter()
                        .position(|id| *id == server)
                })
                .flatten()
        };
        let winner = claims
            .iter()
            .filter_map(|claim| Some((rank(claim)?, *claim)))
            .min();
        return (
            winner.map(|(_, claim)| claim),
            claims.iter().any(|c| rank(c).is_none()),
        );
    }
    if let Some(owner) = plugins::bundled_owner(name) {
        let authorized = claims.iter().copied().find(|&(plugin, server)| {
            plugin == owner && owner.strip_prefix("rmt-") == Some(server)
        });
        return (authorized, authorized.is_none() || claims.len() != 1);
    }
    match claims {
        [one] if !name.starts_with("skill__") => (Some(*one), false),
        _ => (None, true),
    }
}

impl Inventory {
    pub(super) fn tools(
        &self,
        mut warnings: Option<&mut Vec<String>>,
    ) -> std::vec::IntoIter<(&Arc<Server>, State)> {
        let mut snapshots: Vec<_> = self.servers.iter().map(|s| (s, s.state())).collect();
        let mut claims: BTreeMap<String, Vec<Provider<'_>>> = BTreeMap::new();
        for (server, state) in &snapshots {
            for spec in &state.tools {
                let name = spec["name"].as_str().unwrap();
                claims
                    .entry(name.to_owned())
                    .or_default()
                    .push(provider(server));
            }
        }
        let mut owners = BTreeMap::new();
        for (name, origins) in claims {
            let (selected, conflict) = resolve(&name, &origins);
            if conflict && let Some(warnings) = warnings.as_deref_mut() {
                let sources = origins
                    .iter()
                    .map(|(plugin, id)| format!("{plugin}/{}", label(id, 160)))
                    .collect::<Vec<_>>()
                    .join("、");
                warnings.push(format!(
                    "工具名称「{name}」冲突或已被保留，已隐藏冲突项。来源为 {sources}。"
                ));
            }
            if let Some(owner) = selected {
                owners.insert(name, owner);
            }
        }
        for (server, state) in &mut snapshots {
            state.tools.retain(|tool| {
                owners.get(tool["name"].as_str().unwrap()) == Some(&provider(server))
            });
        }
        snapshots.into_iter()
    }

    // A sibling can introduce a collision while approval is open. Check the
    // original full definition and instance, then resolve just this name again.
    pub(super) fn current(
        &self,
        server: &Arc<Server>,
        expected: &Value,
        connection: Option<u64>,
    ) -> bool {
        if !self.servers.iter().any(|s| Arc::ptr_eq(server, s))
            || !server.has_tool(expected, connection)
        {
            return false;
        }
        let name = expected["name"].as_str().unwrap();
        let claims: Vec<_> = self
            .servers
            .iter()
            .filter(|s| {
                Arc::ptr_eq(s, server)
                    || s.catalog
                        .state
                        .lock()
                        .unwrap()
                        .tools
                        .iter()
                        .any(|spec| spec["name"] == name)
            })
            .map(|s| provider(s))
            .collect();
        resolve(name, &claims).0 == Some(provider(server))
    }
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn an_owner_cannot_be_replaced_by_loading_another_package_first() {
        let files = ("rmt-files", "files");
        let other = ("rmt-basic", "basic");
        for claims in [[files, other], [other, files]] {
            assert_eq!(resolve("write_file", &claims), (Some(files), true));
            assert_eq!(resolve("shared_name", &claims), (None, true));
        }
        assert_eq!(resolve("write_file", &[other]), (None, true));
        assert_eq!(
            resolve("write_file", &[("rmt-files", "other")]),
            (None, true)
        );
        assert_eq!(resolve("unrelated", &[other]), (Some(other), false));
        assert_eq!(resolve("skill__reserved", &[other]), (None, true));
    }

    #[test]
    fn window_alias_prefers_desktop_and_only_trusted_fallbacks() {
        let desktop = ("rmt-desktop", "desktop");
        let input = ("rmt-input", "input");
        let spoof = ("desktop", "desktop");
        assert_eq!(
            resolve("list_windows", &[input, desktop]),
            (Some(desktop), false)
        );
        assert_eq!(
            resolve("list_windows", &[spoof, input]),
            (Some(input), true)
        );
        assert_eq!(resolve("list_windows", &[spoof]), (None, true));
    }
}
