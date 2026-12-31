#[cfg(windows)]
use crate::tray::{Action as TrayAction, Tray};
mod probe;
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
};
use wry::{WebContext, http::Response};

const TITLE: &str = "若梦兔 AI";
const PAGE: &str = "rmt://localhost/ui/index.html";
const WINDOWS_PAGE: &str = "http://rmt.localhost/ui/index.html";
const POLICY: &str = "default-src 'none'; frame-src 'self' rmt:; img-src data:; script-src 'self' rmt:; style-src 'self' rmt: 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

// The frame bootstraps from embedded, public SDK assets only. Plugin bytes are
// sent on the activation's private port after the opaque document has loaded.
fn frame_document(workspace: bool) -> Vec<u8> {
    let assets =
        if workspace {
            serde_json::json!({
            "scripts":{
                "sdk/core.js":include_str!("../sdk/core.js"),
                "sdk/workspace.js":include_str!("../sdk/workspace.js"),
                "sdk/entry.js":include_str!("../sdk/entry.js"),
                "sdk/frame-api.js":include_str!("../sdk/frame-api.js"),
                "sdk/platform/contributions.js":include_str!("../sdk/platform/contributions.js"),
                "sdk/platform/dom.js":include_str!("../sdk/platform/dom.js"),
                "sdk/platform/commands.js":include_str!("../sdk/platform/commands.js")
            }
        }).to_string().replace('<',"\\u003c")
        } else {
            "null".into()
        };
    format!("<!doctype html><html lang=zh-CN><meta charset=utf-8><body><script type=application/json id=assets>{assets}</script><script>{}</script>",include_str!("../sdk/isolated.js")).into_bytes()
}

fn resource(ui: &Interface, path: &str) -> Response<Cow<'static, [u8]>> {
    if matches!(path, "/sdk/isolated.html" | "/sdk/workspace.html") {
        return Response::builder()
            .header("Content-Type","text/html; charset=utf-8")
            .header("Content-Security-Policy","sandbox allow-scripts allow-forms; default-src 'none'; script-src 'unsafe-inline' blob:; style-src 'unsafe-inline'; img-src data: blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'self'")
            .header("Cache-Control","no-store")
            .body(Cow::Owned(frame_document(path=="/sdk/workspace.html"))).unwrap();
    }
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

pub(crate) fn check_shell(
    candidate: crate::updates::trial::Probe,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut events = EventLoopBuilder::<host::Event>::with_user_event().build();
    probe::check(&mut events, candidate)
}

pub fn run(session: Session, owner: Owner) -> Result<(), Box<dyn std::error::Error>> {
    let root = session.root.clone();
    let mut events = EventLoopBuilder::<host::Event>::with_user_event().build();
    crate::updates::trial::startup(
        &root,
        |state| probe::check(&mut events, state),
        host::commands::trial,
    )?;
    let builtin = std::env::args_os().skip(1).any(|v| v == "--builtin-ui");
    let ui = Arc::new(Mutex::new(Interface::open(&root, builtin)));
    let assets = ui.clone();
    let updates = ui.clone();
    let lease = session.hold_lease();
    let mut geometry = Geometry::load(&root);
    let proxy = events.create_proxy();
    #[cfg(plugin_trial)]
    {
        let stop = proxy.clone();
        thread::spawn(move || {
            let _ = std::io::stdin().read_line(&mut String::new());
            let _ = stop.send_event(host::Event::Exit);
        });
    }
    let ipc_proxy = proxy.clone();
    let worker_proxy = proxy.clone();
    let mut endpoint = owner.listen(proxy.clone())?;
    let (tx, rx) = mpsc::sync_channel(HOST_QUEUE);
    let runtime = host::Runtime::open(&root, proxy.clone());
    let inbox = Rc::new(host::inbox::Inbox::new(proxy.clone(), runtime.clone()));
    let task_inbox = inbox.clone();
    let tx = Rc::new(tx);
    let ipc = Rc::downgrade(&tx);
    let key = rmt_workbench::token().map_err(|e| std::io::Error::other(e.code))?;
    let init = format!(
        "if(window===top && (location.href==='{PAGE}' || location.href==='{WINDOWS_PAGE}'))Object.defineProperty(window,'rmtRecovery',{{value:{builtin}}}),Object.defineProperty(window,'rmtPost',{{value:msg=>window.ipc.postMessage('{key}'+msg)}})"
    );
    let worker = thread::Builder::new()
        .name("rmt-host".into())
        .spawn(move || host::serve(session, rx, worker_proxy, updates, runtime))?;
    let mut worker = Some((tx, worker));
    let window =
        chrome::frame(geometry.builder(events.available_monitors(), TITLE)).build(&events)?;
    let mut context = WebContext::new(Some(root.join("webview")));
    let [r, g, b, a] = BACKGROUND;
    let builder = chrome::webview(&mut context)
        .with_background_color((r, g, b, a))
        .with_custom_protocol("rmt".into(), move |_, request| {
            resource(&assets.lock().unwrap(), request.uri().path())
        })
        .with_initialization_script(&init)
        .with_navigation_handler(|url| url == PAGE || url == WINDOWS_PAGE)
        .with_ipc_handler(move |request| {
            let Some(tx) = ipc.upgrade() else { return };
            let body = request.into_body();
            let Some(message) = body.strip_prefix(&key) else {
                return;
            };
            #[cfg(plugin_trial)]
            if let Some(report) = message.strip_prefix("trial:") {
                println!("{report}");
                return;
            }
            #[cfg(windows)]
            if let Some(raw) = message.strip_prefix("surface:") {
                let _ = ipc_proxy.send_event(host::Event::Surface(raw.into()));
                return;
            }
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
    let mut tray = {
        let target = proxy.clone();
        Tray::install(&window, move |action| {
            let _ = target.send_event(host::Event::Tray(action));
        })
    };
    let mut maximized = None;
    let mut closing = None;
    let timeout = Duration::from_millis(CLOSE_TIMEOUT_MS as u64);
    #[cfg(windows)]
    let mut overlays = crate::overlay::Overlays::default();
    #[cfg(windows)]
    let mut task_windows = crate::overlay::TaskWindows::default();
    let mut review: Option<crate::review::Pending> = None;
    events.run(move |event, _target, flow| {
        let _keep_alive = (&window, &context, &lease);
        // A display surface must never close, resize or persist geometry for the main window.
        if matches!(&event,Event::WindowEvent{window_id,..} if *window_id!=window.id()) {
            return;
        }
        *flow = ControlFlow::Wait;
        let sync_frame = matches!(
            &event,
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } | Event::UserEvent(host::Event::Window(_))
        );
        match event {
            Event::UserEvent(host::Event::Review(review_serial, raw, plan)) => {
                if !task_inbox.reviewing(review_serial) {
                    // The request was cancelled before the prompt opened.
                } else if review.is_none() && closing.is_none() {
                    let target = proxy.clone();
                    let decision = move |approved| {
                        let _ = target.send_event(host::Event::Reviewed(review_serial, approved));
                    };
                    match crate::review::Pending::open(&window, decision, review_serial, plan, raw)
                    {
                        Ok(pending) => review = Some(pending),
                        Err(raw) => {
                            task_inbox.finish_review(review_serial);
                            let _ = proxy.send_event(host::Event::Reply(host::failure(
                                &raw,
                                "reviewUnavailable",
                            )));
                        }
                    }
                } else {
                    task_inbox.finish_review(review_serial);
                    let _ = proxy.send_event(host::Event::Reply(host::failure(&raw, "stateBusy")));
                }
            }
            Event::UserEvent(host::Event::Reviewed(id, approved)) => {
                if review.as_ref().is_some_and(|v| v.id == id)
                    && let Some(pending) = review.take()
                    && let Some((tx, _)) = &worker
                    && let Some(reply) = task_inbox.reviewed(
                        id,
                        tx,
                        &pending.raw,
                        approved && Instant::now() < pending.deadline,
                    )
                {
                    let _ = proxy.send_event(host::Event::Reply(reply));
                }
            }
            Event::UserEvent(host::Event::ReloadInterface) => {
                if closing.is_some() || review.is_some() || view.reload().is_err() {
                    ui.lock().unwrap().fallback(&root);
                }
            }
            Event::UserEvent(host::Event::CheckInterface) => {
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
                chrome::show(&window);
                let _ = shown.send(());
            }
            Event::UserEvent(host::Event::Closing(pending)) => {
                closing = pending.then(|| Instant::now() + timeout);
                if !pending {
                    // A failed save needs a visible confirmation dialog.
                    chrome::show(&window);
                }
            }
            #[cfg(windows)]
            Event::UserEvent(host::Event::Tray(action)) => match action {
                TrayAction::Show => chrome::show(&window),
                TrayAction::Tasks => {
                    chrome::show(&window);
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
                    chrome::show(&window);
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
                            chrome::show(&window);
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
            #[cfg(windows)]
            Event::UserEvent(host::Event::Surface(raw)) => {
                if !task_windows.configure(&raw) {
                    overlays.update(&raw, _target, &mut context, &proxy, &window, &view)
                }
            }
            #[cfg(windows)]
            Event::UserEvent(host::Event::TaskWindows(list)) => {
                task_windows.sync(list, _target, &mut context, &proxy, &task_inbox);
            }
            #[cfg(windows)]
            Event::UserEvent(host::Event::SurfaceMessage(key, raw)) => {
                if !task_windows.message(&key, &raw, &window, &view, &task_inbox) {
                    overlays.message(&key, &raw, &window, &view)
                }
            }
            Event::UserEvent(host::Event::TasksChanged) => task_inbox.task_notice(),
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
            chrome::show(&window);
            if crate::prompt::confirm(&window, TITLE, close_labels("zh-CN")) {
                let _ = proxy.send_event(host::Event::Exit);
            }
        }
        if let Some(deadline) = closing {
            *flow = ControlFlow::WaitUntil(deadline);
        }
        #[cfg(windows)]
        if let Some(next) = overlays
            .tick(&window)
            .into_iter()
            .chain(task_windows.tick(&window, &task_inbox))
            .min()
        {
            *flow = ControlFlow::WaitUntil(closing.map_or(next, |deadline| deadline.min(next)));
        }
        if let Some(pending) = &review {
            if Instant::now() >= pending.deadline {
                let _ = proxy.send_event(host::Event::Reviewed(pending.id, false));
            } else if !matches!(*flow,ControlFlow::WaitUntil(t) if t<=pending.deadline) {
                *flow = ControlFlow::WaitUntil(pending.deadline);
            }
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
