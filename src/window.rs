use crate::{
    geometry::Geometry,
    host,
    tray::{self, Action, Tray},
};
use rmt_workbench::{
    config::{BACKGROUND, CLOSE_TIMEOUT_MS, close_labels},
    session::Session,
    shell::asset,
};
use std::{
    borrow::Cow,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
};
use wry::{NewWindowResponse, WebContext, WebViewBuilder, http::Response};

const PAGE: &str = "rmt://localhost/ui/index.html";
const WINDOWS_PAGE: &str = "http://rmt.localhost/ui/index.html";
const POLICY: &str = "default-src 'none'; script-src 'self' rmt:; style-src 'self' rmt: 'unsafe-inline'; img-src 'self' data:; base-uri 'none'; frame-src http://rmtui.localhost; form-action 'none'";

fn resource(
    path: &str,
    modules: Option<&rmt_workbench::client::Assets>,
) -> Response<Cow<'static, [u8]>> {
    let mime = match path.rsplit('.').next() {
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        Some("html") => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    };
    let extension = modules.is_some();
    let (bytes, policy) = if let Some(modules) = modules {
        (
            modules.get(path).map(Cow::Owned),
            "default-src 'none'; sandbox allow-scripts; script-src http://rmtui.localhost; style-src http://rmtui.localhost 'unsafe-inline'; font-src http://rmtui.localhost; img-src http://rmtui.localhost data:; base-uri 'none'; form-action 'none'; frame-ancestors http://rmt.localhost",
        )
    } else {
        (asset(path).map(Cow::Borrowed), POLICY)
    };
    let mut response = Response::builder()
        .status(if bytes.is_some() { 200 } else { 404 })
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", policy);
    // Extension pages run in an opaque-origin sandbox. ES module scripts are
    // always fetched in CORS mode, so allow the local, token-scoped asset origin
    // to serve them without granting the frame a real origin.
    if extension {
        response = response.header("Access-Control-Allow-Origin", "*");
    }
    response.body(bytes.unwrap_or_default()).unwrap()
}

pub fn run(
    root: PathBuf,
    mut unconfirmed: bool,
    paused: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let session = Session::acquire(root)
        .map_err(|e| std::io::Error::other(format!("{} {:?}", e.code, e.detail)))?;
    let title = if session.number == 1 {
        rmt_workbench::config::NAME.to_owned()
    } else {
        format!("{} #{}", rmt_workbench::config::NAME, session.number)
    };
    let slot = session.slot.clone();
    let mut geometry = Geometry::load(&slot);
    let events = EventLoopBuilder::<host::Event>::with_user_event().build();
    let proxy = events.create_proxy();
    let window_proxy = proxy.clone();
    let tray_proxy = proxy.clone();
    let (tx, rx) = mpsc::sync_channel::<String>(rmt_workbench::config::HOST_QUEUE);
    let modules = rmt_workbench::client::Assets::default();
    let key = rmt_workbench::packages::token().map_err(|e| std::io::Error::other(e.code))?;
    let init = format!(
        "if(window===top && (location.href==='{PAGE}' || location.href==='{WINDOWS_PAGE}'))Object.defineProperty(window,'rmtPost',{{value:msg=>window.ipc.postMessage('{key}'+msg)}})"
    );
    let runtime = modules.clone();
    thread::Builder::new()
        .name("rmt-host".into())
        .spawn(move || host::serve(session, runtime, paused, rx, proxy))?;
    let window = crate::chrome::frame(geometry.builder(events.available_monitors(), &title))
        .build(&events)?;
    let mut context = WebContext::new(Some(slot.join("webview")));
    let ipc = tx;
    let [r, g, b, a] = BACKGROUND;
    let (resources, requests) = mpsc::sync_channel::<(String, wry::RequestAsyncResponder)>(
        rmt_workbench::config::HOST_QUEUE,
    );
    thread::spawn(move || {
        for (path, responder) in requests {
            responder.respond(resource(&path, Some(&modules)))
        }
    });
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_background_color((r, g, b, a))
        .with_custom_protocol("rmt".into(), move |_, request| {
            resource(request.uri().path(), None)
        })
        .with_initialization_script(&init)
        .with_asynchronous_custom_protocol("rmtui".into(), move |_, request, responder| {
            if let Err(err) = resources.try_send((request.uri().path().to_owned(), responder)) {
                let (mpsc::TrySendError::Full((_, responder))
                | mpsc::TrySendError::Disconnected((_, responder))) = err;
                responder.respond(
                    Response::builder()
                        .status(503)
                        .body(Vec::<u8>::new())
                        .unwrap(),
                );
            }
        })
        .with_navigation_handler(|url| url == PAGE || url == WINDOWS_PAGE)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler(move |request| {
            let body = request.into_body();
            let Some(raw) = body.strip_prefix(&key) else {
                return;
            };
            let message = raw.to_owned();
            if let Some(lang) = message.strip_prefix("tray:locale:") {
                let _ = window_proxy.send_event(host::Event::Tray(Action::Locale(lang.to_owned())));
            } else if message == "tray:show" {
                let _ = window_proxy.send_event(host::Event::Tray(Action::Show));
            } else if message == "tray:hide" {
                let _ = window_proxy.send_event(host::Event::Tray(Action::Hide));
            } else if let Some(token) = message.strip_prefix("wake:") {
                let _ = window_proxy.send_event(host::Event::Restored(token.to_owned()));
            } else if matches!(message.as_str(), "close:pending" | "close:prompt") {
                let _ = window_proxy.send_event(host::Event::Closing(message == "close:pending"));
            } else if let Some(action) = crate::chrome::Action::parse(&message) {
                let _ = window_proxy.send_event(host::Event::Window(action));
            } else if message == "close" {
                let _ = window_proxy.send_event(host::Event::Exit);
            } else if let Err(error) = ipc.try_send(message) {
                let reply = match error {
                    mpsc::TrySendError::Full(raw) => host::failure(&raw, "stateBusy"),
                    mpsc::TrySendError::Disconnected(raw) => host::failure(&raw, "disconnected"),
                };
                let _ = window_proxy.send_event(host::Event::Reply(reply));
            }
        })
        .with_url(PAGE);
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_browser_accelerator_keys(false)
    };
    #[cfg(target_os = "linux")]
    let view = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().ok_or("GTK container")?)?
    };
    #[cfg(not(target_os = "linux"))]
    let view = builder.build(&window)?;
    let mut hidden: Option<crate::wake::Hidden> = None;
    let mut maximized = None;
    let mut tray: Option<Tray> = None;
    let mut language = String::new();
    let mut closing = None;
    let timeout = Duration::from_millis(CLOSE_TIMEOUT_MS as u64);
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let _keep_alive = (&window, &context);
        let sync_frame = matches!(
            &event,
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } | Event::UserEvent(host::Event::Window(_))
        );
        match event {
            Event::UserEvent(host::Event::Tray(Action::Locale(lang))) => {
                if let Some(tray) = &tray {
                    tray.localize(&lang);
                } else {
                    tray = Tray::create(tray_proxy.clone(), &lang, &title)
                        .map_err(|e| eprintln!("{e}"))
                        .ok();
                }
                let _ = view.evaluate_script(&format!("window.rmtTrayState?.({})", tray.is_some()));
                language = lang;
                if unconfirmed {
                    unconfirmed = false;
                    let _ = view.evaluate_script("window.rmtWindowError?.('wakeTimeout')");
                }
            }
            Event::UserEvent(host::Event::Tray(Action::Show)) => {
                tray::show(&window);
                if let Some(state) = hidden.as_mut()
                    && !state.restoring()
                {
                    let _ = view.evaluate_script(&state.challenge());
                }
            }
            Event::UserEvent(host::Event::Tray(Action::Hide)) if tray.is_some() => {
                closing = None;
                if hidden.as_ref().is_some_and(|state| state.restoring()) {
                    hidden = None;
                }
                if hidden.is_none() {
                    match crate::wake::Hidden::begin(&slot) {
                        Ok(lease) => {
                            geometry.update(&window);
                            hidden = Some(lease);
                            window.set_visible(false);
                        }
                        Err(_) => {
                            let _ = view.evaluate_script("window.rmtWindowError?.('wakeFailed')");
                        }
                    }
                }
            }
            Event::UserEvent(host::Event::Restored(token)) => {
                if hidden.as_ref().is_some_and(|state| state.confirm(&token)) {
                    hidden = None;
                }
            }
            Event::UserEvent(host::Event::Closing(pending)) => {
                closing = pending.then(|| Instant::now() + timeout);
            }
            Event::UserEvent(host::Event::Tray(Action::Quit))
            | Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if closing.is_none() {
                    let script = if matches!(event, Event::WindowEvent { .. }) {
                        "(window.rmtRequestClose || window.rmtClose)?.()"
                    } else {
                        "window.rmtClose?.()"
                    };
                    closing = Some(if view.evaluate_script(script).is_ok() {
                        Instant::now() + timeout
                    } else {
                        Instant::now()
                    });
                }
            }
            Event::UserEvent(host::Event::Window(action)) => {
                if matches!(action, crate::chrome::Action::Query) {
                    maximized = None;
                }
                if !action.apply(&window) {
                    let _ = view.evaluate_script("window.rmtWindowError?.('windowActionFailed')");
                }
            }
            Event::WindowEvent {
                event: WindowEvent::Moved(_) | WindowEvent::Resized(_),
                ..
            } => geometry.update(&window),
            Event::UserEvent(host::Event::Reply(reply)) => {
                if view
                    .evaluate_script(&format!("window.rmtReceive({reply})"))
                    .is_err()
                {
                    let _ = view.evaluate_script("window.rmtDisconnect?.()");
                }
            }
            Event::UserEvent(host::Event::Exit) => {
                geometry.update(&window);
                geometry.save(&slot);
                drop(hidden.take());
                drop(tray.take());
                *flow = ControlFlow::Exit;
                return;
            }
            _ => (),
        }
        if let Some(state) = hidden.as_mut() {
            if state.restoring() && Instant::now() >= state.deadline {
                hidden = None;
            } else if state.requested() {
                tray::show(&window);
                let _ = view.evaluate_script(&state.challenge());
            }
        }
        if closing.is_some_and(|deadline| Instant::now() >= deadline) {
            closing = None;
            tray::show(&window);
            if crate::prompt::confirm(&window, &title, close_labels(&language)) {
                let _ = tray_proxy.send_event(host::Event::Exit);
            }
        }
        if let Some(deadline) = closing
            .into_iter()
            .chain(hidden.as_ref().map(|state| state.deadline))
            .min()
        {
            *flow = ControlFlow::WaitUntil(deadline);
        }
        if sync_frame && maximized != Some(window.is_maximized()) {
            let state = window.is_maximized();
            maximized = Some(state);
            let _ = view.evaluate_script(&format!("window.rmtWindowState?.({state})"));
        }
    })
}
