#[cfg(windows)]
use crate::tray::{Action as TrayAction, Tray};
use crate::{chrome, geometry::Geometry, host, updates::Interface, wake::Owner};
use rmt_workbench::{
    config::{BACKGROUND, CLOSE_TIMEOUT_MS, HOST_QUEUE, close_labels},
    session::Session,
};
use std::{
    borrow::Cow,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::Window,
};
use wry::{NewWindowResponse, WebContext, WebViewBuilder, http::Response};

const TITLE: &str = "若梦兔 AI";
const PAGE: &str = "rmt://localhost/ui/index.html";
const WINDOWS_PAGE: &str = "http://rmt.localhost/ui/index.html";
const POLICY: &str = "default-src 'none'; img-src data:; script-src 'self' rmt:; style-src 'self' rmt: 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn resource(ui: &Interface, path: &str) -> Response<Cow<'static, [u8]>> {
    let mime = match path.rsplit('.').next() {
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("html") => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    };
    let bytes = ui.asset(path);
    Response::builder()
        .status(if bytes.is_some() { 200 } else { 404 })
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", POLICY)
        .body(bytes.unwrap_or_default())
        .unwrap()
}

fn show(window: &Window) {
    window.set_visible(true);
    if window.is_minimized() {
        window.set_minimized(false);
    }
    window.set_focus();
}

fn request_quit(view: &wry::WebView, timeout: Duration) -> Instant {
    if view.evaluate_script("window.rmtClose?.()").is_ok() {
        Instant::now() + timeout
    } else {
        Instant::now()
    }
}

#[cfg(windows)]
fn request_hide(tx: &mpsc::SyncSender<host::inbox::Message>) -> bool {
    // Never hide a potentially active recorder if the host cannot accept the stop.
    tx.try_send("record:hide".into()).is_ok()
}

#[cfg(windows)]
#[test]
fn tray_hide_requires_a_queued_recording_stop() {
    let (tx, rx) = mpsc::sync_channel(1);
    tx.try_send("pending".into()).unwrap();
    assert!(!request_hide(&tx));
    assert_eq!(rx.try_recv().unwrap().raw, "pending");
    assert!(request_hide(&tx));
    assert_eq!(rx.try_recv().unwrap().raw, "record:hide");
    drop(rx);
    assert!(!request_hide(&tx));
}

pub fn run(session: Session, owner: Owner) -> Result<(), Box<dyn std::error::Error>> {
    let root = session.root.clone();
    let builtin = std::env::args_os().skip(1).any(|v| v == "--builtin-ui");
    let ui = Arc::new(Mutex::new(Interface::open(&root, builtin)));
    let assets = ui.clone();
    let updates = ui.clone();
    let lease = session.hold_lease();
    let mut geometry = Geometry::load(&root);
    let events = EventLoopBuilder::<host::Event>::with_user_event().build();
    let proxy = events.create_proxy();
    let ipc_proxy = proxy.clone();
    let worker_proxy = proxy.clone();
    let mut endpoint = owner.listen(proxy.clone())?;
    let (tx, rx) = mpsc::sync_channel(HOST_QUEUE);
    let stops = crate::macros::Stops::default();
    let inbox = host::inbox::Inbox::new(stops.clone());
    let tx = Rc::new(tx);
    let ipc = Rc::downgrade(&tx);
    let key = rmt_workbench::token().map_err(|e| std::io::Error::other(e.code))?;
    let init = format!(
        "if(window===top && (location.href==='{PAGE}' || location.href==='{WINDOWS_PAGE}'))Object.defineProperty(window,'rmtPost',{{value:msg=>window.ipc.postMessage('{key}'+msg)}})"
    );
    let worker = thread::Builder::new()
        .name("rmt-host".into())
        .spawn(move || host::serve(session, stops, rx, worker_proxy, updates))?;
    let mut worker = Some((tx, worker));
    let window =
        chrome::frame(geometry.builder(events.available_monitors(), TITLE)).build(&events)?;
    let mut context = WebContext::new(Some(root.join("webview")));
    let [r, g, b, a] = BACKGROUND;
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_background_color((r, g, b, a))
        .with_custom_protocol("rmt".into(), move |_, request| {
            resource(&assets.lock().unwrap(), request.uri().path())
        })
        .with_initialization_script(&init)
        .with_navigation_handler(|url| url == PAGE || url == WINDOWS_PAGE)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler(move |request| {
            let Some(tx) = ipc.upgrade() else { return };
            let body = request.into_body();
            let Some(message) = body.strip_prefix(&key) else {
                return;
            };
            #[cfg(windows)]
            if let Some(raw) = message.strip_prefix("window:tasks:") {
                if let Some(status) = crate::tray::Status::parse(raw) {
                    let _ = ipc_proxy.send_event(host::Event::Tray(TrayAction::Status(status)));
                }
                return;
            }
            let event = if matches!(message, "close:pending" | "close:prompt") {
                host::Event::Closing(message == "close:pending")
            } else if message == "window:close" {
                host::Event::CloseWindow
            } else if let Some(action) = chrome::Action::parse(message) {
                host::Event::Window(action)
            } else if message == "close" {
                host::Event::Exit
            } else {
                let Some(reply) = inbox.dispatch(&tx, message) else {
                    return;
                };
                host::Event::Reply(reply)
            };
            let _ = ipc_proxy.send_event(event);
        })
        .with_url(PAGE);
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        // The fixed WebView2 runtime in Windows Sandbox ignores the usual
        // environment override. Only the sandbox test build accepts a port.
        #[cfg(feature = "sandbox-e2e")]
        let builder = if std::env::var("USERNAME").as_deref() == Ok("WDAGUtilityAccount")
            && let Ok(args) = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
            && let Some(port) = args
                .strip_prefix("--remote-debugging-port=")
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|p| *p > 0)
        {
            builder.with_additional_browser_args(&format!("--remote-debugging-port={port}"))
        } else {
            builder
        };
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
    #[cfg(windows)]
    let mut tray = Tray::install(&window, proxy.clone());
    let mut maximized = None;
    let mut closing = None;
    let timeout = Duration::from_millis(CLOSE_TIMEOUT_MS as u64);
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let _keep_alive = (&window, &context, &lease);
        let sync_frame = matches!(
            &event,
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } | Event::UserEvent(host::Event::Window(_))
        );
        match event {
            Event::UserEvent(host::Event::CheckInterface) if closing.is_none() => {
                let mut active = ui.lock().unwrap();
                if !active.confirmed {
                    active.fallback(&root);
                    drop(active);
                    let _ = view.reload();
                }
            }
            #[cfg(windows)]
            Event::UserEvent(host::Event::FilePicker(epoch, id, image_only)) => {
                let value = crate::prompt::pick_file(&window, image_only);
                let reply = serde_json::json!({"epoch":epoch,"id":id,"value":value});
                let _ = proxy.send_event(host::Event::Reply(reply.to_string()));
            }
            Event::UserEvent(host::Event::Activate(shown)) => {
                show(&window);
                let _ = shown.send(());
            }
            Event::UserEvent(host::Event::Closing(pending)) => {
                closing = pending.then(|| Instant::now() + timeout);
                if !pending {
                    // A failed save needs a visible confirmation dialog.
                    show(&window);
                }
            }
            #[cfg(windows)]
            Event::UserEvent(host::Event::Tray(action)) => match action {
                TrayAction::Show => show(&window),
                TrayAction::Tasks => {
                    show(&window);
                    let _ = view.evaluate_script("window.rmtShowTasks?.()");
                }
                TrayAction::Status(status) => {
                    if let Some(tray) = tray.as_mut() {
                        tray.update(
                            status,
                            !window.is_visible() || window.is_minimized() || !window.is_focused(),
                        );
                    }
                }
                TrayAction::Exit if closing.is_none() => {
                    closing = Some(request_quit(&view, timeout));
                }
                TrayAction::TaskbarCreated
                    if tray.as_ref().is_some_and(|t| !t.ensure_visible()) =>
                {
                    tray.take();
                    show(&window);
                    let _ = proxy.send_event(host::Event::Window(chrome::Action::Query));
                }
                _ => {}
            },
            Event::UserEvent(host::Event::CloseWindow)
            | Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } if closing.is_none() => {
                #[cfg(windows)]
                if let Some(icon) = &tray {
                    if icon.ensure_visible() {
                        if worker.as_ref().is_some_and(|(tx, _)| request_hide(tx)) {
                            window.set_visible(false);
                        } else {
                            show(&window);
                            let _ = view
                                .evaluate_script("window.rmtWindowError?.('windowActionFailed')");
                        }
                        return;
                    }
                    tray.take();
                    let _ = proxy.send_event(host::Event::Window(chrome::Action::Query));
                }
                closing = Some(request_quit(&view, timeout));
            }
            Event::UserEvent(host::Event::Window(action)) => {
                if matches!(action, chrome::Action::Query) {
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
                geometry.save(&root);
                #[cfg(windows)]
                tray.take();
                endpoint.close();
                // The event loop exits the process without joining workers.
                // Disconnect IPC first so the host can stop its MCP services.
                if let Some((tx, worker)) = worker.take() {
                    drop(tx);
                    let _ = worker.join();
                }
                *flow = ControlFlow::Exit;
                return;
            }
            _ => (),
        }
        if closing.is_some_and(|deadline| Instant::now() >= deadline) {
            closing = None;
            show(&window);
            if crate::prompt::confirm(&window, TITLE, close_labels("zh-CN")) {
                let _ = proxy.send_event(host::Event::Exit);
            }
        }
        if let Some(deadline) = closing {
            *flow = ControlFlow::WaitUntil(deadline);
        }
        if sync_frame && maximized != Some(window.is_maximized()) {
            let state = window.is_maximized();
            maximized = Some(state);
            #[cfg(windows)]
            let tray_enabled = tray.is_some();
            #[cfg(not(windows))]
            let tray_enabled = false;
            let _ =
                view.evaluate_script(&format!("window.rmtWindowState?.({state},{tray_enabled})"));
        }
    })
}
