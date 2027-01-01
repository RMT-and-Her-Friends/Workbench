//! Optional macroAssistant capability. Discovery discloses only the purpose.
//! A selection denotes one offer on one live installation and one recipient.
//! No connection handle is carried from discovery into a later invocation.
use super::*;
use crate::native::services::{Reference, Service, Services};
use base64::prelude::*;
use rmt_macro_assistance::Offer;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, Ordering},
};

const UNAVAILABLE: &str = "已选辅助服务不可用，请检查绑定或改用本地辅助。";
const CHANGED: &str = "辅助服务、模型或接收方已变化。请重新选择并核对。";
const UNKNOWN: &str =
    "本次辅助请求可能已发送，未收到可核对的结果。再次发送前请检查模型服务的请求记录。";

struct Options {
    api: Service,
    choices: Vec<Choice>,
}
pub(super) struct Choice {
    id: String,
    plugin: String,
    offer: Offer,
}

impl Choice {
    fn new(purpose: Purpose, provider: &Reference, offer: Offer) -> Result<Self, String> {
        require(offer.valid(), REJECTED)?;
        let identity = serde_json::to_vec(&(
            purpose,
            &provider.plugin,
            &provider.stamp,
            &provider.activation,
            &provider.instance,
            &offer.id,
            &offer.destination,
        ))
        .map_err(|_| REJECTED)?;
        Ok(Self {
            id: format!(
                "peer-{}",
                BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(identity))
            ),
            plugin: provider.plugin.clone(),
            offer,
        })
    }
    fn describe(&self) -> Value {
        let d = &self.offer.destination;
        json!({"id": self.id, "plugin":self.plugin, "title":format!("{} · {}",self.offer.title,d.model),
            "primary":self.offer.primary, "images":d.images,
            "destination":format!("{} · {} · {} · {} · 接收方 {}",self.plugin,d.provider,d.base,d.model,d.recipient)})
    }
    pub(super) fn summary(&self, review: &Review) -> Result<Vec<String>, String> {
        let d = &self.offer.destination;
        require(review.images().is_empty() || d.images, CHANGED)?;
        let ctx = review.context();
        let count = |k: &str| ctx[k].as_array().map_or(0, Vec::len);
        let mut rows = vec![
            format!("辅助插件　{}", self.plugin),
            format!("模型服务　{}", d.provider),
            format!("连接　{}", d.connection),
            format!("接收方　{}", d.recipient),
            format!("配置版本　{}", d.revision),
        ];
        for (name, value) in [("地址", &d.base), ("模型", &d.model)] {
            let mut chars = value.chars().peekable();
            let mut label = name;
            while chars.peek().is_some() {
                let part = chars.by_ref().take(160).collect::<String>();
                rows.push(format!("{label}　{part}"));
                label = "续";
            }
        }
        rows.push(match review.purpose() {
            Purpose::Edit => format!(
                "编辑辅助　指令、{} 个步骤和 {} 项动作定义{}{}",
                count("steps"),
                count("catalog"),
                if ctx.get("relations").is_some() {
                    "、引用关系"
                } else {
                    ""
                },
                if ctx.get("failure").is_some() {
                    "、失败信息"
                } else {
                    ""
                }
            ),
            Purpose::Repair => format!(
                "定位修复　错误、查找范围、{} 个定位方法和 {} 个候选",
                count("methods"),
                count("candidates")
            ),
            Purpose::Organize => {
                let events = ctx["events"].as_array().ok_or(INVALID)?;
                let present = |key: &str| events.iter().filter(|e| e.get(key).is_some()).count();
                format!(
                    "录制整理　{} 个事件、{} 个候选，含 {} 条窗口信息、{} 条控件信息、{} 条详情",
                    events.len(),
                    count("candidates"),
                    present("window"),
                    present("control"),
                    present("detail")
                )
            }
        });
        rows.push(format!(
            "文字数据　{} 字节　截图　{} 张",
            ctx.to_string().len(),
            review.images().len()
        ));
        Ok(rows)
    }
}

fn read(
    peer: Option<Services>,
    purpose: Purpose,
    stop: &AtomicBool,
) -> Result<Option<Options>, String> {
    let Some(peer) = peer else { return Ok(None) };
    let Some(api) = peer
        .discover("macroAssistant", 1, stop)
        .map_err(|_| UNAVAILABLE)?
    else {
        return Ok(None);
    };
    let mut data = api
        .call("advisors", json!({"purpose":purpose}), stop)
        .map_err(|_| UNAVAILABLE)?;
    let offers: Vec<Offer> = serde_json::from_value(data["offers"].take()).map_err(|_| REJECTED)?;
    require(offers.len() <= 2048, REJECTED)?;
    let mut seen = HashSet::new();
    require(offers.iter().all(|o| seen.insert(&o.id)), REJECTED)?;
    let choices = offers
        .into_iter()
        .map(|o| Choice::new(purpose, api.reference(), o))
        .collect::<Result<_, _>>()?;
    Ok(Some(Options { api, choices }))
}

pub(super) fn options(
    peer: Option<Services>,
    purpose: Purpose,
    stop: &AtomicBool,
) -> Result<Value, String> {
    let mut plugins = read(peer, purpose, stop)?
        .map(|o| o.choices)
        .unwrap_or_default();
    plugins.sort_by_key(|o| !o.offer.primary);
    Ok(json!({"plugins":plugins.iter().map(Choice::describe).collect::<Vec<_>>() }))
}

pub(super) fn select(
    peer: Option<Services>,
    purpose: Purpose,
    id: &str,
    stop: &AtomicBool,
) -> Result<(Service, Choice), String> {
    let Options { api, choices } = read(peer, purpose, stop)?.ok_or(UNAVAILABLE)?;
    let choice = choices.into_iter().find(|o| o.id == id).ok_or(CHANGED)?;
    Ok((api, choice))
}

fn payload(offer: &str, operation: &str, review: &Review) -> Value {
    json!({"purpose":review.purpose(),"operationId":operation,"offer":offer,
           "context":review.context(),"images":review.images()})
}

pub(super) fn suggest(
    binding: (Service, Choice),
    review: &Review,
    operation: &str,
    stop: &AtomicBool,
) -> Result<Value, String> {
    let (api, choice) = binding;
    require(
        review.images().is_empty() || choice.offer.destination.images,
        CHANGED,
    )?;
    require(!stop.load(Ordering::Acquire), "已取消。")?;
    let answer = api
        .call(
            "suggest",
            payload(&choice.offer.id, operation, review),
            stop,
        )
        .map_err(|e| {
            if e.code == "notDispatched" {
                UNAVAILABLE
            } else {
                UNKNOWN
            }
        })?;
    review.check(&answer)?;
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Reference, Offer) {
        let peer=serde_json::from_value(json!({"service":"macroAssistant","version":1,
            "plugin":"independent","stamp":"release-one","activation":"active","instance":"running","operations":["advisors","suggest"]})).unwrap();
        let offer=serde_json::from_value(json!({"id":"reused","title":"Team","primary":true,
            "destination":{"provider":"reader","connection":"team","recipient":"first","revision":"v1",
            "base":"https://example.invalid/v1","model":"text","images":false}})).unwrap();
        (peer, offer)
    }

    #[test]
    fn recording_review_checks_the_recipient_and_counts_only_selected_details_and_frames() {
        let (peer, mut offer) = fixture();
        let choice = |o: &Offer| Choice::new(Purpose::Organize, &peer, o.clone()).unwrap();
        let plain = choice(&offer);
        let mut ctx = json!({"events":[
            {"index":2,"action":"focus_window","source":"window","window":"W1","gapMs":0},
            {"index":4,"action":"set_control_value","source":"text","window":"W1","gapMs":2000}],
            "candidates":[{"id":"wait-4-4","kind":"wait","title":"等待控件出现","start":4,"end":4}]});
        let minimal = Review::new(Purpose::Organize, ctx.clone(), vec![]).unwrap();
        let summary = plain.summary(&minimal).unwrap().join("\n");
        assert!(summary.contains("0 条控件信息、0 条详情"));
        assert!(summary.contains("截图　0 张"));
        assert_eq!(
            payload("reused", "first-call", &minimal),
            json!({"purpose":"organize","operationId":"first-call","offer":"reused","context":ctx,"images":[]})
        );

        ctx["events"][0]["detail"] = json!(r#"{"window":"private-window"}"#);
        ctx["events"][1]["detail"] = json!(r#"{"value":"private-input"}"#);
        ctx["events"][1]["control"] = json!(r#"{"name":"private-control"}"#);
        let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let frames = vec![json!({"index":4,"image":png})];
        let review = Review::new(Purpose::Organize, ctx.clone(), frames).unwrap();
        assert!(plain.summary(&review).is_err());
        offer.destination.images = true;
        let selected = choice(&offer);
        let summary = selected.summary(&review).unwrap().join("\n");
        assert!(summary.contains("接收方　first"));
        assert!(summary.contains("地址　https://example.invalid/v1"));
        assert!(summary.contains("2 个事件、1 个候选，含 2 条窗口信息、1 条控件信息、2 条详情"));
        assert!(summary.contains("截图　1 张"));
        assert!(!summary.contains("private-") && !summary.contains("base64"));
        let sent = payload("reused", "second-call", &review);
        assert_eq!(sent["context"], ctx);
        assert_eq!(sent["images"][0]["index"], 4);
        offer.destination.recipient = "second".into();
        assert_ne!(selected.id, choice(&offer).id);
    }

    #[test]
    fn consumers_pin_their_own_target_and_expose_only_the_projection() {
        let (mut peer, mut offer) = fixture();
        let first = Choice::new(Purpose::Repair, &peer, offer.clone()).unwrap();
        let selection =
            |p: &Reference, o: &Offer| Choice::new(Purpose::Repair, p, o.clone()).unwrap().id;
        offer.title = "Updated".into();
        offer.primary = false;
        assert_eq!(selection(&peer, &offer), first.id);
        offer.destination.recipient = "second".into();
        assert_ne!(selection(&peer, &offer), first.id);
        offer.destination.recipient = "first".into();
        peer.instance = "restarted".into();
        assert_ne!(selection(&peer, &offer), first.id);
        offer.destination.model = "hidden\nrow".into();
        assert!(Choice::new(Purpose::Repair, &peer, offer).is_err());

        let ctx = json!({"scope":"window","error":"private control","methods":[{"type":"text"}],"candidates":[]});
        let review = Review::new(Purpose::Repair, ctx.clone(), vec![]).unwrap();
        let rows = first.summary(&review).unwrap().join("\n");
        assert!(
            rows.contains("接收方　first")
                && rows.contains("截图　0 张")
                && !rows.contains("private control")
        );
        assert_eq!(
            payload("selected", "request", &review),
            json!({"purpose":"repair","offer":"selected","operationId":"request","context":ctx,"images":[]})
        );
    }
}
