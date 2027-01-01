//! Manual calls from host-rendered plugin views. The UI gets a one-use
//! ticket, never an entry, a persistent grant or a private session handle.
use super::{Arguments, Catalog, Entry, Registry, Server};
use crate::tools;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(180);
const MAX_CALLS: usize = 4;
const INVALID: &str = "插件视图请求无效。";
const EXPIRED: &str = "本次确认已失效，请重新操作。";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    plugin: String,
    stamp: String,
    view: String,
    block: usize,
    pub(super) definition: String,
    args: Arguments,
}

impl Request {
    pub(super) fn tool_for<'a>(&self, catalog: &'a Catalog, server: &Server) -> Option<&'a str> {
        if !server.external || server.plugin != self.plugin || server.stamp != self.stamp {
            return None;
        }
        let plugin = catalog
            .plugins
            .iter()
            .find(|p| p.name == self.plugin && p.stamp == self.stamp)?;
        let (id, raw) = plugin.view_tool(&self.view, self.block)?;
        (id == server.id).then_some(raw)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    ticket: String,
    #[serde(default)]
    confirmed: bool,
}

struct Pending {
    created: Instant,
    requires_confirmation: bool,
    entry: Entry,
    args: Arguments,
}

struct Job {
    cancelled: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(crate) struct Calls {
    epoch: String,
    pending: HashMap<String, Pending>,
    running: HashMap<String, Job>,
}

impl Calls {
    pub(crate) fn busy(&self) -> bool {
        self.running.values().any(|j| !j.thread.is_finished())
    }
    pub(crate) fn reset(&mut self, epoch: &str) {
        self.pending.clear();
        self.running.clear();
        epoch.clone_into(&mut self.epoch);
    }

    fn prepare(&mut self, registry: &Arc<Registry>, params: Value) -> Result<Value, String> {
        if self.pending.len() + self.running.len() >= MAX_CALLS {
            return Err("视图请求较多，请先完成或取消已有操作。".into());
        }
        let request: Request = serde_json::from_value(params).map_err(|_| INVALID)?;
        let entry = registry
            .collect_entries(super::Selection::View(&request))
            .pop()
            .ok_or("此视图的工具已变更、被禁止或不可用。")?;
        let args = request.args;
        tools::check_view(&entry.spec, &args)?;
        let ticket = rmt_workbench::token().map_err(|_| "无法创建视图确认请求。")?;
        let mut review = json!({"ticket":ticket, "plugin":entry.spec["plugin"],
            "stamp":entry.spec["sourceStamp"], "view":request.view,
            "server":entry.spec["server"], "rawName":entry.spec["rawName"], "args":args});
        // Absent means confirm, including for older clients and unknown effects.
        if entry.spec["approval"] == false
            || (entry.spec["ordinaryView"] == true && entry.spec["strict"] != true)
        {
            review["confirm"] = json!(false);
        }
        self.pending.insert(
            ticket,
            Pending {
                created: Instant::now(),
                requires_confirmation: review["confirm"] != false,
                entry,
                args,
            },
        );
        Ok(review)
    }

    // Only a successful run replies asynchronously. Its original binding
    // rechecks server identity, policy revision and full tool definition
    // after any wait for a service slot and immediately before dispatch.
    pub(crate) fn handle(
        &mut self,
        registry: &Arc<Registry>,
        epoch: &str,
        method: &str,
        params: Value,
        reply: impl FnOnce(Result<Value, String>) + Send + 'static,
    ) -> Result<Option<Value>, String> {
        if epoch.is_empty() || epoch != self.epoch {
            return Err(EXPIRED.into());
        }
        self.running.retain(|_, job| !job.thread.is_finished());
        self.pending.retain(|_, item| item.created.elapsed() < TTL);
        if !params.is_object() || (method == "views.prepare" && !params["args"].is_object()) {
            return Err(INVALID.into());
        }
        if method == "views.prepare" {
            return self.prepare(registry, params).map(Some);
        }
        let Confirmation { ticket, confirmed } =
            serde_json::from_value(params).map_err(|_| INVALID)?;
        if method == "views.cancel" {
            self.pending.remove(&ticket);
            if let Some(job) = self.running.get(&ticket) {
                job.cancelled.store(true, Ordering::Release);
            }
            return Ok(Some(Value::Null));
        }
        if method != "views.run" {
            return Err(INVALID.into());
        }
        let pending = self.pending.remove(&ticket).ok_or(EXPIRED)?;
        if pending.requires_confirmation && !confirmed {
            return Err("请先核对插件工具的实际参数。".into());
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let thread = thread::Builder::new()
            .name("plugin-view".into())
            .spawn(move || {
                // External tool results are capped by MCP decode. Send only to
                // the originating request, without adding to service data.
                let result = pending.entry.call(pending.args, &stop);
                if stop.load(Ordering::Acquire) {
                    reply(Err(crate::domain::CANCELLED.into()));
                } else {
                    reply(
                        result
                            .map(|value| json!({"value":value}))
                            .map_err(String::from),
                    );
                }
            })
            .map_err(|_| "无法启动视图操作。")?;
        self.running.insert(ticket, Job { cancelled, thread });
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::instance_tests::{Home, fixture_with_settings, until};
    use std::{fs, sync::mpsc};

    fn fixture() -> (Home, Arc<crate::extensions::Extensions>, Value) {
        let (home, registry) = fixture_with_settings(
            json!({
                "services":{"worker":{"instance":"shared"}},
                "views":{"page":{"target":"workbench.page","title":"测试","blocks":[
                    {"type":"tool","tool":"worker/first"},
                    {"type":"tool","tool":"worker/second"},
                    {"type":"text","tool":"worker/first"},
                    {"type":"tool","tool":"foreign/first"}
                ]}},
                "toolMetadata":{"local.rmt.actions.v1":{"worker/second":{"macro":true,"trigger":{"mode":"event"}}}},
                "toolAudiences":{"worker/second":["interactive","automation","recording","monitor"]}
            }),
            include_str!("../../tests/fixtures/instances.mjs"),
        );
        let catalog = registry.tools.snapshot();
        let plugin = catalog["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "probe")
            .unwrap();
        let tool = catalog["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["plugin"] == "probe" && t["rawName"] == "first")
            .unwrap();
        let request = json!({"plugin":"probe","stamp":plugin["stamp"],"view":"page",
            "block":0,"definition":tool["definition"],"args":{}});
        (home, registry, request)
    }

    fn sync(
        calls: &mut Calls,
        registry: &Arc<crate::extensions::Extensions>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        calls
            .handle(&registry.tools, "one", method, params, |_| {
                panic!("unexpected dispatch")
            })
            .map(Option::unwrap)
    }

    fn start(
        calls: &mut Calls,
        registry: &Arc<crate::extensions::Extensions>,
        ticket: &Value,
    ) -> mpsc::Receiver<Result<Value, String>> {
        let (tx, rx) = mpsc::channel();
        assert!(
            calls
                .handle(
                    &registry.tools,
                    "one",
                    "views.run",
                    json!({"ticket":ticket,"confirmed":true}),
                    move |v| {
                        tx.send(v).unwrap();
                    }
                )
                .unwrap()
                .is_none()
        );
        rx
    }

    #[test]
    fn only_the_declared_tool_and_confirmed_arguments_can_run_once() {
        let (_home, registry, params) = fixture();
        let mut calls = Calls::default();
        calls.reset("one");
        let tools = registry.tools.entries();
        let second = tools
            .iter()
            .find(|e| e.spec["plugin"] == "probe" && e.spec["rawName"] == "second")
            .unwrap();
        for changes in [
            json!({"plugin":"other"}),
            json!({"stamp":"old"}),
            json!({"view":"missing"}),
            json!({"definition":"previous"}),
            json!({"block":1,"definition":second.spec["definition"]}),
            json!({"block":2}),
            json!({"block":3}),
            json!({"block":32}),
            json!({"args":[]}),
            json!({"args":{"text":"x".repeat(17000)}}),
            json!({"command":"unrelated"}),
            json!({"server":"other"}),
        ] {
            let mut invalid = params.clone();
            invalid
                .as_object_mut()
                .unwrap()
                .extend(changes.as_object().unwrap().clone());
            assert!(sync(&mut calls, &registry, "views.prepare", invalid).is_err());
        }
        let unconfirmed = sync(&mut calls, &registry, "views.prepare", params.clone()).unwrap();
        assert!(
            sync(
                &mut calls,
                &registry,
                "views.run",
                json!({"ticket":unconfirmed["ticket"]})
            )
            .is_err()
        );
        let review = sync(&mut calls, &registry, "views.prepare", params.clone()).unwrap();
        let ticket = &review["ticket"];
        assert_eq!(
            review,
            json!({"ticket":ticket,"plugin":"probe","stamp":params["stamp"],"view":"page",
                "server":"probe/worker","rawName":"first","args":{}})
        );
        let run = json!({"ticket":ticket});
        assert!(
            calls
                .handle(&registry.tools, "another", "views.run", run.clone(), |_| {})
                .is_err()
        );
        assert!(
            sync(
                &mut calls,
                &registry,
                "views.run",
                json!({"ticket":ticket,"args":{"crash":true}})
            )
            .is_err()
        );
        let result = start(&mut calls, &registry, ticket)
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(result["value"]["call"], 1);
        assert!(sync(&mut calls, &registry, "views.run", run).is_err());
        let next = sync(&mut calls, &registry, "views.prepare", params).unwrap();
        calls
            .pending
            .get_mut(next["ticket"].as_str().unwrap())
            .unwrap()
            .created -= TTL;
        assert!(
            sync(
                &mut calls,
                &registry,
                "views.run",
                json!({"ticket":next["ticket"]})
            )
            .is_err()
        );
        drop(tools);
        registry.tools.shutdown();
    }

    #[test]
    fn revoke_restore_and_reenable_invalidate_pending_confirmation() {
        let (_home, registry, params) = fixture();
        let mut calls = Calls::default();
        calls.reset("one");
        let policy = |mode| {
            registry
                .tools
                .set_policy(
                    serde_json::from_value(json!({
                        "plugin":"probe","stamp":params["stamp"],"mode":mode,"source":"global"
                    }))
                    .unwrap(),
                )
                .unwrap()
        };
        let review = sync(&mut calls, &registry, "views.prepare", params.clone()).unwrap();
        policy("deny");
        assert!(sync(&mut calls, &registry, "views.prepare", params.clone()).is_err());
        policy("inherit");
        let result = start(&mut calls, &registry, &review["ticket"])
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!(result.unwrap_err(), crate::domain::CHANGED);
        let review = sync(&mut calls, &registry, "views.prepare", params.clone()).unwrap();
        for enabled in [false, true] {
            registry
                .reload(Some(
                    serde_json::from_value(json!({
                        "name":"probe","stamp":params["stamp"],"enabled":enabled
                    }))
                    .unwrap(),
                ))
                .unwrap();
        }
        let result = start(&mut calls, &registry, &review["ticket"])
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!(result.unwrap_err(), crate::domain::CHANGED);
        registry.tools.shutdown();
    }

    #[test]
    fn cancellation_and_epoch_change_stop_outstanding_calls() {
        let (_home, registry, mut params) = fixture();
        let mut calls = Calls::default();
        let data = registry.directory.snapshot().fixture_tool_data("probe");
        for hold in [1, 2] {
            calls.reset("one");
            params["args"] = json!({"hold":hold});
            let review = sync(&mut calls, &registry, "views.prepare", params.clone()).unwrap();
            let pending = sync(&mut calls, &registry, "views.prepare", params.clone()).unwrap();
            let result = start(&mut calls, &registry, &review["ticket"]);
            until(|| data.join(format!("entered-{hold}")).exists());
            if hold == 1 {
                for ticket in [&review["ticket"], &pending["ticket"]] {
                    assert_eq!(
                        sync(
                            &mut calls,
                            &registry,
                            "views.cancel",
                            json!({"ticket":ticket})
                        )
                        .unwrap(),
                        Value::Null
                    );
                }
            } else {
                calls.reset("two");
            }
            assert!(calls.pending.is_empty());
            assert_eq!(
                result
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap_err(),
                crate::domain::CANCELLED
            );
        }
        fs::write(data.join("release"), "").unwrap();
        registry.tools.shutdown();
    }
}
