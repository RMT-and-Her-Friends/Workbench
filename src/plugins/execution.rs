//! Preferences record a user's choice independently from the evidence needed
//! to execute a particular revision. A legacy digest could be written by the
//! installer. It is never a receipt for a platform confirmation.
use super::{Catalog, STALE, Value, prefs, save_prefs, service};
use super::{Plugin, hash, install::data::Lineage, service::ChannelGrant};
use serde::Deserialize;
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

const PENDING: &str = "pending.v1/";
const INDIVIDUAL: &str = "individual.v1/";
const RUN: &str = "run.v1/";
const BACKGROUND: &str = "run-background.v1/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Review {
    // A proposed installation may be included in one explicit review.
    Proposed,
    // An independently changed package needs individual inspection.
    Individual,
}

pub(super) fn valid(value: &str) -> bool {
    value == "off"
        || hash(value)
        || ChannelGrant::valid_record(value)
        || [PENDING, INDIVIDUAL, RUN, BACKGROUND]
            .iter()
            .any(|prefix| value.strip_prefix(prefix).is_some_and(hash))
}

pub(super) fn pending(stamp: &str) -> String {
    format!("{PENDING}{stamp}")
}

pub(super) fn individual(stamp: &str) -> String {
    format!("{INDIVIDUAL}{stamp}")
}

impl Plugin {
    fn execution_scope(&self) -> &'static str {
        if self
            .runtime
            .as_ref()
            .is_some_and(|s| s["background"] == true)
        {
            BACKGROUND
        } else {
            RUN
        }
    }

    pub(super) fn execution_receipt(&self) -> String {
        format!("{}{}", self.execution_scope(), self.stamp)
    }

    pub(super) fn trusted(&self, setting: Option<&String>) -> bool {
        if self.shared_services() || setting.is_some_and(|s| ChannelGrant::valid_record(s)) {
            // These are explicit, revision-bound selections, never written
            // by the default installer. Restore only the selected channels.
            return ChannelGrant::restore(self, setting).is_some();
        }
        setting.is_some_and(|value| value.strip_prefix(self.execution_scope()) == Some(&self.stamp))
    }

    pub(super) fn requested_before(&self, setting: &String) -> bool {
        setting == &self.stamp
            || setting.strip_prefix(PENDING) == Some(&self.stamp)
            || self.trusted(Some(setting))
    }

    pub(super) fn managed_preference(&self, setting: &String) -> bool {
        setting == "off"
            || self.requested_before(setting)
            || setting.strip_prefix(INDIVIDUAL) == Some(&self.stamp)
    }

    pub(super) fn needs_review(&self, setting: Option<&String>) -> Option<Review> {
        if self.enabled || matches!(setting.map(String::as_str), Some("off")) {
            return None;
        }
        let bundled = self.bundled && !self.managed;
        if !bundled && setting.is_none() {
            return None;
        }
        let proposed = bundled
            || (matches!(self.owner.lineage, Lineage::Distribution)
                && setting.is_some_and(|value| self.requested_before(value)));
        Some(
            if proposed
                && !self.shared_services()
                && !self.mixed()
                && self.assessment.problem.is_none()
            {
                Review::Proposed
            } else {
                Review::Individual
            },
        )
    }
}

// The requester selects installed revisions only. All descriptive fields and
// permissions in the review come from a snapshot owned by the platform.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    items: Vec<Subject>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Subject {
    name: String,
    stamp: String,
}

#[derive(Debug)]
pub(crate) struct Proposal {
    items: BTreeMap<String, String>,
    choice: Choice,
}

#[derive(Debug, PartialEq, Eq)]
enum Choice {
    Run,
    StayOff,
}

impl Proposal {
    // A refusal changes only the preference for an unapproved revision.
    // It must never go through active plugin retirement or dispose a frame.
    pub(crate) fn decline(catalog: &Catalog, params: &Value) -> Result<Box<Self>, String> {
        let Subject { name, stamp } = serde_json::from_value(params.clone()).map_err(|_| STALE)?;
        let plan = Box::new(Self {
            items: BTreeMap::from([(name, stamp)]),
            choice: Choice::StayOff,
        });
        plan.members(catalog)?;
        Ok(plan)
    }

    pub(crate) fn review(catalog: &Catalog, params: &Value) -> Result<Box<Self>, String> {
        let Request { items } = serde_json::from_value(params.clone()).map_err(|_| STALE)?;
        if items.is_empty() || items.len() > 32 {
            return Err("请选择 1 到 32 个待确认的安装修订。".into());
        }
        let mut approved = BTreeMap::new();
        for subject in items {
            if !hash(&subject.stamp) || approved.insert(subject.name, subject.stamp).is_some() {
                return Err(STALE.into());
            }
        }
        let plan = Box::new(Self {
            items: approved,
            choice: Choice::Run,
        });
        plan.members(catalog)?;
        Ok(plan)
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.items.keys().map(String::as_str)
    }

    pub(crate) fn members<'a>(&self, catalog: &'a Catalog) -> Result<Vec<&'a Plugin>, String> {
        self.items
            .iter()
            .map(|(name, stamp)| {
                catalog
                    .plugins
                    .iter()
                    .find(|p| {
                        &p.name == name
                            && &p.stamp == stamp
                            && !p.enabled
                            && match self.choice {
                                Choice::StayOff => p.pending_review.is_some(),
                                Choice::Run => {
                                    p.pending_review == Some(Review::Proposed)
                                        && !p.shared_services()
                                        && !p.mixed()
                                        && p.assessment.problem.is_none()
                                }
                            }
                    })
                    .ok_or_else(|| STALE.to_owned())
            })
            .collect()
    }

    // Called under the extension writer lock. Verify the live publication
    // and all disk revisions again. No code from these packages is probed
    // or started by this preflight. The one preferences write is the commit.
    pub(crate) fn apply(
        self,
        current: &Catalog,
        home: &Path,
        bundled: &Path,
    ) -> Result<(), String> {
        self.members(current)?;
        let previous = prefs(home)?;
        let mut fresh = Catalog::load(home, bundled, None)?;
        let mut next = previous.clone();
        for p in self.members(&fresh)? {
            let decision = match self.choice {
                Choice::StayOff => "off".to_owned(),
                Choice::Run => p.execution_receipt(),
            };
            next.insert(p.name.clone(), decision);
        }
        if self.choice == Choice::Run {
            for p in &mut fresh.plugins {
                if self.items.contains_key(&p.name) {
                    p.enabled = true;
                }
            }
            service::resolve(&mut fresh.plugins, None, &mut next)?;
            if fresh
                .plugins
                .iter()
                .any(|p| self.items.contains_key(&p.name) && !p.enabled)
            {
                return Err("待启用的服务存在提供方冲突。请在插件管理中分别选择。".into());
            }
        }
        if prefs(home)? != previous {
            return Err(STALE.into());
        }
        save_prefs(home, &next)
    }
}
