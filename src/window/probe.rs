//! Reuse the desktop event loop and the normal resource policy, with an
//! independent browser context and only the read-only upgrade protocol.
use super::*;
use crate::updates::trial::Probe;
use tao::{
    event_loop::EventLoop, platform::run_return::EventLoopExtRunReturn, window::WindowBuilder,
};

pub(super) fn check(
    events: &mut EventLoop<host::Event>,
    probe: Probe,
) -> Result<(), Box<dyn std::error::Error>> {
    let state = Arc::new(Mutex::new(probe));
    let assets = state.clone();
    let calls = state.clone();
    let proxy = events.create_proxy();
    let window = WindowBuilder::new().with_visible(false).build(events)?;
    let mut context = WebContext::new(Some(state.lock().unwrap().context.clone()));
    let init = "if(window===top)Object.defineProperty(window,'rmtPost',{value:msg=>window.ipc.postMessage(msg)})";
    let builder = chrome::webview(&mut context)
        .with_custom_protocol("rmt".into(), move |_, request| {
            resource(&assets.lock().unwrap().ui, request.uri().path())
        })
        .with_navigation_handler(|url| {
            matches!(
                url.as_str(),
                "rmt://localhost/ui/index.html?trial" | "http://rmt.localhost/ui/index.html?trial"
            )
        })
        .with_initialization_script(init)
        .with_ipc_handler(move |message| {
            if message.body().len() > 4096 {
                return;
            }
            if let Ok(request) = serde_json::from_str::<host::Request>(message.body()) {
                let result = calls.lock().unwrap().handle(&request);
                host::reply(&proxy, &request.epoch, request.id, result);
            }
        })
        .with_url("rmt://localhost/ui/index.html?trial");
    #[cfg(target_os = "linux")]
    let view = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().ok_or("GTK container")?)?
    };
    #[cfg(not(target_os = "linux"))]
    let view = builder.build(&window)?;
    let limit = Instant::now() + Duration::from_secs(40);
    events.run_return(|event, _, flow| {
        if let Event::UserEvent(host::Event::Reply(reply)) = event {
            let _ = view.evaluate_script(&format!("window.rmtReceive?.({reply})"));
        }
        *flow = if state.lock().unwrap().finished() || Instant::now() >= limit {
            ControlFlow::Exit
        } else {
            ControlFlow::WaitUntil(limit)
        };
    });
    if !state.lock().unwrap().usable() {
        return Err("试运行未能打开工作台基本入口。".into());
    }
    Ok(())
}
