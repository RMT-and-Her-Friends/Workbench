//! Inert documents attached by the host to one request envelope. No API
//! resolves a command string into an instruction or an execution permit.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Read,
    Manual,
    Automatic,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub id: String,
    pub revision: String,
    pub context: String,
    pub mode: Mode,
    #[serde(default)]
    pub resources: Vec<String>,
}

#[derive(Deserialize)]
pub struct Resource {
    pub id: String,
    pub kind: String,
    pub version: String,
    pub revision: String,
    pub text: String,
}
#[derive(Deserialize)]
pub struct Source {
    pub plugin: String,
    pub stamp: String,
    pub owner: String,
}
#[derive(Deserialize)]
pub struct Guide {
    pub id: String,
    pub revision: String,
    pub context: String,
    pub version: Option<String>,
    pub source: Source,
    pub command: String,
    pub mode: Mode,
    pub description: String,
    pub instructions: String,
    pub resources: Vec<Resource>,
    pub missing: Vec<String>,
    pub limited: Vec<String>,
}

fn key(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|v| v.is_ascii_hexdigit() && !v.is_ascii_uppercase())
}

impl Selection {
    pub fn valid(&self) -> bool {
        key(&self.id)
            && key(&self.revision)
            && key(&self.context)
            && self.resources.len() <= 32
            && self.resources.iter().enumerate().all(|(i, r)| {
                rmt_protocol::domain::valid_tool_id(r) && !self.resources[..i].contains(r)
            })
    }
    pub fn matches(&self, guide: &Guide) -> bool {
        self.id == guide.id
            && self.revision == guide.revision
            && self.context == guide.context
            && self.mode == guide.mode
            && self.resources.len() == guide.resources.len()
            && guide
                .resources
                .iter()
                .all(|r| self.resources.contains(&r.id))
    }
}

/// Call on the outer message passed to listen(), before decoding params.
/// A service must keep this selection scoped to that one request.
pub fn take(frame: &mut Value) -> Result<Vec<Guide>, String> {
    const INVALID: &str = "技能交付与资源记录无效。";
    let Some(raw) = frame.as_object_mut().and_then(|v| v.remove("skills")) else {
        return Ok(vec![]);
    };
    let guides: Vec<Guide> = serde_json::from_value(raw).map_err(|_| INVALID)?;
    if !frame["id"].is_u64() || !(1..=8).contains(&guides.len()) {
        return Err(INVALID.into());
    }
    for (i, g) in guides.iter().enumerate() {
        let valid = [
            &g.id,
            &g.revision,
            &g.context,
            &g.source.stamp,
            &g.source.owner,
        ]
        .iter()
        .all(|s| key(s));
        if !valid
            || g.instructions.is_empty()
            || g.command.is_empty()
            || guides[..i].iter().any(|old| old.id == g.id)
            || g.mode != Mode::Read && !g.missing.is_empty()
            || g.resources.len() > 32
            || g.resources.iter().enumerate().any(|(i, r)| {
                !key(&r.revision)
                    || !rmt_protocol::domain::valid_tool_id(&r.id)
                    || !matches!(r.kind.as_str(), "example" | "reference" | "template")
                    || g.resources[..i].iter().any(|old| old.id == r.id)
            })
        {
            return Err(INVALID.into());
        }
    }
    Ok(guides)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_the_outer_envelope_can_supply_a_guide_and_only_once() {
        let k = "a".repeat(64);
        let guide = json!({"id":k,"context":k,"revision":k,"mode":"manual","source":{"owner":k,"stamp":k,"plugin":"guide"},
            "command":"/guide:check","description":"check","instructions":"issued","missing":[],"limited":[],"resources":[]});
        let mut frame = json!({"id":3,"params":{"skills":[guide]}});
        assert!(take(&mut frame).unwrap().is_empty());
        frame["skills"] = json!([guide]);
        let selected = take(&mut frame).unwrap();
        assert_eq!(selected[0].instructions, "issued");
        assert!(take(&mut frame).unwrap().is_empty());
        frame["skills"] = json!([guide, guide]);
        assert!(take(&mut frame).is_err());
    }
}
