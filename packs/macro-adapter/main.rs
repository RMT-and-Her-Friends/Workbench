//! Stateless adapter. No plugin storage, tools, environment inputs or tasks.
mod model;
mod prompt;
use rmt_macro_assistance::{Purpose, Review};
use rmt_service_sdk::{host, services::Services};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(test)]
mod tests;

use rmt_macro_assistance::{INVALID, fields, require};
use rmt_service_sdk as native;
native::service_methods! {
    enum Operation("macroAssistant"){
        Advisors=>"advisors",
        Suggest=>"suggest",
    }
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Submission {
    operation_id: String,
    offer: String,
    purpose: Purpose,
    context: Value,
    images: Vec<Value>,
}
fn dispatch(
    request: host::Request,
    peer: Option<Services>,
    stop: &AtomicBool,
) -> Result<Value, String> {
    let peer = peer.ok_or(INVALID)?;
    require(!stop.load(Ordering::Acquire), "已取消。")?;
    match Operation::parse(&request.method).ok_or(INVALID)? {
        Operation::Advisors => {
            require(fields(&request.params, &["purpose"]), INVALID)?;
            let purpose =
                serde_json::from_value(request.params["purpose"].clone()).map_err(|_| INVALID)?;
            model::offers(peer, purpose, stop)
        }
        Operation::Suggest => {
            let p: Submission = serde_json::from_value(request.params).map_err(|_| INVALID)?;
            require(
                native::domain::valid_id(&p.operation_id) && !p.offer.is_empty(),
                INVALID,
            )?;
            let review = Review::read(p.purpose, p.context, p.images, stop)?;
            model::suggest(peer, &p.offer, &p.operation_id, &review, stop)
        }
    }
}
fn main() -> Result<(), String> {
    use std::{sync::mpsc, thread};
    native::connect_registered(
        "macroAssistant",
        1,
        include_str!("plugin.json"),
        Operation::METHODS,
        &[],
    )?;
    let (tx, rx) = mpsc::channel::<()>();
    let mut jobs: Vec<thread::JoinHandle<()>> = Vec::new();
    native::listen_cancellable(move |frame, stop: Arc<AtomicBool>| {
        let _lifetime = &tx;
        if frame.get("control").is_some() {
            return;
        }
        let peer = Services::from_frame(&frame);
        let Ok(request) = serde_json::from_value::<host::Request>(frame) else {
            return;
        };
        jobs.retain(|j| !j.is_finished());
        if request.method == "runtime.idle" {
            return host::reply(
                &host::Proxy,
                &request.epoch,
                request.id,
                Ok(json!(jobs.is_empty())),
            );
        }
        let (epoch, id) = (request.epoch.clone(), request.id);
        let launch = || {
            thread::Builder::new().spawn(move || {
                let epoch = request.epoch.clone();
                let result = dispatch(request, peer, &stop);
                host::reply(&host::Proxy, &epoch, id, result)
            })
        };
        if jobs.len() < 8
            && let Ok(worker) = launch()
        {
            jobs.push(worker)
        } else {
            host::reply(
                &host::Proxy,
                &epoch,
                id,
                Err("辅助服务繁忙，请稍后再试。".into()),
            )
        }
    });
    let _ = rx.recv();
    Ok(())
}
