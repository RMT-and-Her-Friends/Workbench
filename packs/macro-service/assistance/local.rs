//! Discover advisors on the macro service's own interactive grant. This is a
//! data-only request. No action, screenshot, or other tool handle is shared.
use super::*;
use crate::domain::Entry;
use std::sync::atomic::{AtomicBool, Ordering};

const UNAVAILABLE: &str = "辅助插件已变化或不可用，请重新选择。";
impl Purpose {
    pub(super) fn provider(self, spec: &Value) -> bool {
        let metadata = &spec["metadata"];
        let declared = match metadata.get("local.rmt.macro-assistance.v1") {
            Some(info) => fields(info, &["purpose"]) && info["purpose"] == json!(self),
            None => {
                // Existing local extensions exposed these two hints. They
                // cannot imply access to any other purpose or to images.
                let action = &metadata["local.rmt.actions.v1"];
                action["macro"] == true
                    && match self {
                        Self::Edit => false,
                        Self::Organize => action["recording"]["mode"] == "organize",
                        Self::Repair => action["repair"]["mode"] == "suggest",
                    }
            }
        };
        declared
            && spec["group"] == "external"
            && spec["readOnly"] == true
            && spec["localOnly"] == true
            && metadata.get("local.rmt.flows.v1").is_none()
            && spec["blocked"] != true
            && spec["approval"] == false
            && spec["parameters"]["properties"]["context"]["type"] == "object"
            && nonempty(&spec["grantId"], 2048)
    }

    pub(super) fn options(self, entries: &[Entry]) -> Vec<Value> {
        entries.iter().map(|e|&e.spec).filter(|s|self.provider(s)).map(|s|{
            json!({"id":s["grantId"],"title":s["title"],"plugin":s["plugin"],"argumentKiB":s["argumentKiB"]})
        }).collect()
    }
    pub(super) fn current(self, entries: &[Entry], selection: &str) -> bool {
        entries
            .iter()
            .any(|e| e.spec["grantId"] == selection && self.provider(&e.spec))
    }
}

impl Review {
    pub(super) fn local(
        &self,
        entries: Vec<Entry>,
        selection: &str,
        stop: &AtomicBool,
    ) -> Result<Value, String> {
        require(self.images.is_empty(), "本地辅助工具不接收截图。")?;
        let tool = entries
            .into_iter()
            .find(|e| e.spec["grantId"] == selection && self.purpose.provider(&e.spec))
            .ok_or(UNAVAILABLE)?;
        require(!stop.load(Ordering::Acquire), "已取消")?;
        let args = serde_json::Map::from_iter([("context".into(), self.context.clone())]);
        let result = tool.call(args, stop)?;
        require(!stop.load(Ordering::Acquire), "已取消")?;
        let answer = if fields(&result, &["text"])
            && let Some(text) = result["text"].as_str()
        {
            let text = text.trim();
            let body = text
                .strip_prefix("```json")
                .or_else(|| text.strip_prefix("```"))
                .and_then(|s| s.strip_suffix("```"))
                .unwrap_or(text);
            serde_json::from_str(body).map_err(|_| REJECTED)?
        } else {
            result
        };
        self.check(&answer)?;
        Ok(answer)
    }
}
