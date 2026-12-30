//! Resolve one activated frontend at the request boundary. The source
//! label is display metadata, never evidence of initiation or ownership.
use super::{INVALID, Service, State, Task};
use crate::{
    plugins::Publication,
    services::{TaskChannel, TaskProducer},
};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Audience {
    pub(super) initiator: Option<String>,
    pub(super) producer: Option<TaskProducer>,
}

impl Audience {
    pub(super) fn native(channel: &TaskChannel) -> Self {
        Self {
            initiator: channel.initiator().map(str::to_owned),
            producer: channel.producer().cloned(),
        }
    }
}

pub(super) struct Client {
    activation: String,
    own: bool,
    all: bool,
    brief: bool,
    control: bool,
    page: Option<String>,
    service: Option<(TaskProducer, String)>,
}

pub(super) enum Access {
    Platform,
    Frontend(Client),
}

impl Access {
    pub(super) fn resolve(catalog: &Publication, identity: &Value) -> Option<Self> {
        let caller = catalog.caller(identity)?;
        if identity["callerActivation"] != caller.id() {
            return None;
        }
        catalog.with_frontend(&caller.name, &caller.stamp, |ui| {
            let permissions = ui["permissions"].as_array()?;
            let has = |key: &str| permissions.iter().any(|p| p == key);
            // Earlier presenters requested all details and declared the
            // source on a required service. Never bind by label alone.
            let legacy = || {
                let mut candidates =
                    ui["requiresServices"]
                        .as_object()?
                        .iter()
                        .filter_map(|(id, version)| {
                            let provider = catalog.serving(caller, id)?;
                            let label = provider.task_label()?;
                            (*version == provider.version
                                && ui["taskSource"] == label
                                && identity["required"][id] == provider.activation.id())
                            .then(|| (TaskProducer::from(&provider), label))
                        });
                let candidate = candidates.next()?;
                candidates.next().is_none().then_some(candidate)
            };
            let service = if has("tasks.service") {
                let id = ui["taskService"].as_str()?;
                let provider = catalog.serving(caller, id)?;
                if identity["providerActivation"] != provider.activation.id()
                    || ui["requiresServices"][id] != provider.version
                    || provider.task_source.as_deref()? != ui["taskSource"].as_str()?
                {
                    return None;
                }
                Some((TaskProducer::from(&provider), provider.task_label()?))
            } else if has("tasks.read") && has("tasks.provide") {
                legacy()
            } else {
                None
            };
            let page = ui["taskSource"]
                .as_str()
                .filter(|s| {
                    has("tasks.provide")
                        && (**s == caller.name
                            || s.strip_prefix(&caller.name)
                                .is_some_and(|rest| rest.starts_with('.')))
                })
                .map(str::to_owned);
            Some(Self::Frontend(Client {
                activation: caller.id().to_owned(),
                own: has("tasks.own"),
                all: has("tasks.read"),
                brief: has("tasks.summary"),
                control: has("tasks.control"),
                page,
                service,
            }))
        })?
    }

    pub(super) fn page(&self, source: &str) -> Result<Audience, String> {
        match self {
            Self::Platform => Ok(Audience::default()),
            Self::Frontend(c) if c.page.as_deref() == Some(source) => Ok(Audience {
                initiator: Some(c.activation.clone()),
                producer: None,
            }),
            _ => Err(INVALID.into()),
        }
    }

    fn details(&self, t: &Task) -> bool {
        match self {
            Self::Platform => true,
            Self::Frontend(c) => {
                c.all
                    || (c.own && t.audience.initiator.as_ref() == Some(&c.activation))
                    || c.service
                        .as_ref()
                        .is_some_and(|(p, _)| t.audience.producer.as_ref() == Some(p))
            }
        }
    }

    pub(super) fn control(&self, t: &Task) -> bool {
        match self {
            Self::Platform => true,
            Self::Frontend(c) => c.control && (c.brief || self.details(t)),
        }
    }

    pub(super) fn acknowledge(&self) -> bool {
        matches!(self, Self::Platform) || matches!(self, Self::Frontend(c) if c.all && c.control)
    }

    pub(super) fn manages(&self, t: &Task) -> bool {
        match self {
            Self::Platform => true,
            Self::Frontend(c) => {
                if t.native {
                    c.service
                        .as_ref()
                        .is_some_and(|(p, _)| t.audience.producer.as_ref() == Some(p))
                } else {
                    !t.external && t.audience.initiator.as_ref() == Some(&c.activation)
                }
            }
        }
    }

    pub(super) fn presenter(&self, source: &str) -> bool {
        matches!(self, Self::Platform)
            || matches!(self,Self::Frontend(c)
            if c.service.as_ref().is_some_and(|(_,s)| s==source))
    }

    pub(super) fn edits(&self, source: &str) -> bool {
        self.presenter(source)
            || matches!(self,Self::Frontend(c) if c.page.as_deref()==Some(source))
    }
}

pub(super) fn brief(t: &Task, control: bool) -> Value {
    let mut row = json!({"native":t.native,"external":t.external,"id":t.id,"source":t.source,"revision":t.revision,"name":t.name,
        "state":t.state,"stage":t.stage,"kind":t.kind,"step":t.step,
        "startedAt":t.started_at,"endedAt":t.ended_at,"ms":t.ms,
        "canPause":control&&t.can_pause,"canResume":control&&t.can_resume,"canStop":control&&t.can_stop});
    if t.indicator && !t.state.terminal() {
        row["indicator"] = json!(true);
    }
    row
}

impl Service {
    pub(super) fn visible(
        &self,
        access: &Access,
        known_history: Option<u64>,
    ) -> Result<Value, String> {
        let Access::Frontend(client) = access else {
            return Ok(self.snapshot(known_history));
        };
        if !(client.all || client.own || client.brief || client.service.is_some()) {
            return Err(INVALID.into());
        }
        let project = |t: &Task| {
            if access.details(t) {
                let mut row = json!(t);
                if !client.control {
                    for key in ["canStop", "canPause", "canResume"] {
                        row[key] = json!(false);
                    }
                }
                Some(row)
            } else {
                client.brief.then(|| brief(t, client.control))
            }
        };
        let active: Vec<_> = self.active.iter().filter_map(project).collect();
        let mut snapshot = json!({"revision":self.revision,"active":active,"historyRevision":self.history_revision});
        if let Some((producer, source)) = &client.service {
            snapshot["taskSource"] = json!(source);
            snapshot["providerActivation"] = json!(producer.activation);
        }
        if known_history != Some(self.history_revision) {
            snapshot["recent"] = json!(self.recent.iter().filter_map(project).collect::<Vec<_>>());
        }
        if client.all || client.own || client.service.is_some() {
            let mut errors = 0u64;
            let mut failures = Vec::new();
            for row in self.failures.iter().filter(|t| access.details(t)) {
                errors = errors.saturating_add(row.count);
                if failures.len() < 20 && known_history != Some(self.history_revision) {
                    failures.push(project(row).expect("visible detail"));
                }
            }
            snapshot["waiting"] = json!(
                self.active
                    .iter()
                    .filter(|t| t.state == State::Approval && !t.deciding && access.details(t))
                    .count()
            );
            snapshot["errors"] = json!(errors);
            if known_history != Some(self.history_revision) {
                snapshot["failures"] = json!(failures);
            }
        }
        Ok(snapshot)
    }
}
