//! One native registration per chord in the workbench. Each service
//! connection owns its own subscription and bounded ordinary event queue.
//! Priority notifications bypass those queues, even while a service is busy.
use super::{Hotkeys, Press};
use crate::services::control::Controls;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
const LOST: &str = "快捷键监听已关闭。";
const FULL: &str = "快捷键通知过多，部分普通通知已丢失。";
const LIMIT: usize = 512;

#[derive(Default)]
struct Queue {
    events: VecDeque<Press>,
    overflow: bool,
}
impl Queue {
    fn push(&mut self, e: Press) {
        if self.events.len() >= LIMIT {
            self.overflow = true;
            self.events.pop_front();
        }
        self.events.push_back(e);
    }
    fn take(&mut self) -> Result<Vec<Press>, String> {
        let events = self.events.drain(..).collect();
        if std::mem::take(&mut self.overflow) {
            return Err(FULL.into());
        }
        Ok(events)
    }
}

enum Target {
    Normal(Arc<Mutex<Queue>>),
    Priority(Weak<Controls>),
}
impl Target {
    fn priority(&self) -> bool {
        matches!(self, Self::Priority(_))
    }
}

#[derive(Default)]
struct Subscribers(BTreeMap<String, BTreeMap<(u64, bool), Target>>);
impl Subscribers {
    fn add(
        &mut self,
        id: u64,
        key: &str,
        target: Target,
        bind: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        if !self.0.contains_key(key) {
            bind()?
        }
        self.0
            .entry(key.into())
            .or_default()
            .insert((id, target.priority()), target);
        Ok(())
    }
    fn remove(&mut self, id: u64, selection: Option<(&str, bool)>, mut release: impl FnMut(&str)) {
        self.0.retain(|key, targets| {
            targets.retain(|(owner, priority), target| {
                if *owner != id || selection.is_some_and(|k| k != (key.as_str(), *priority)) {
                    return true;
                }
                if let Target::Normal(queue) = target
                    && let Ok(mut queue) = queue.lock()
                {
                    queue.events.retain(|event| event.key != *key)
                }
                false
            });
            if targets.is_empty() {
                release(key);
                false
            } else {
                true
            }
        })
    }
    fn deliver(&self, press: Press) {
        let Some(targets) = self.0.get(&press.key) else {
            return;
        };
        for t in targets.values() {
            if let Target::Priority(controls) = t
                && let Some(c) = controls.upgrade()
            {
                c.emergency()
            }
        }
        for ((owner, _), t) in targets {
            if let Target::Normal(events) = t
                && !targets.contains_key(&(*owner, true))
                && let Ok(mut q) = events.lock()
            {
                q.push(press.clone())
            }
        }
    }
}

struct Change {
    owner: u64,
    key: String,
    priority: bool,
    target: Option<Target>,
    reply: Option<mpsc::Sender<Result<(), String>>>,
}

fn listen(inbox: mpsc::Receiver<Change>) {
    let mut keys = Hotkeys::default();
    let mut active = Subscribers::default();
    loop {
        let message = if active.0.is_empty() {
            inbox.recv().ok().map(Some)
        } else {
            match inbox.recv_timeout(Duration::from_millis(8)) {
                Ok(task) => Some(Some(task)),
                Err(mpsc::RecvTimeoutError::Timeout) => Some(None),
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
            }
        };
        // Route already queued presses according to the subscriptions in
        // force when they arrived. In particular old presses cannot follow
        // the chord to a new service, page or incarnation.
        for press in keys.drain() {
            active.deliver(press)
        }
        let Some(change) = message else { break };
        let Some(Change {
            owner,
            key,
            priority,
            target,
            reply,
        }) = change
        else {
            continue;
        };
        let result = if let Some(target) = target {
            active.add(owner, &key, target, || keys.register(&key))
        } else {
            active.remove(
                owner,
                reply.as_ref().map(|_| (key.as_str(), priority)),
                |chord| keys.unregister(chord),
            );
            Ok(())
        };
        if let Some(reply) = reply {
            let _ = reply.send(result);
        }
    }
}

#[derive(Default)]
struct Source {
    sender: std::sync::OnceLock<Result<mpsc::Sender<Change>, String>>,
    serial: AtomicU64,
}
#[derive(Clone, Default)]
pub(crate) struct Shared(Arc<Source>);
impl Shared {
    pub(crate) fn subscribe(&self) -> Subscription {
        Subscription {
            owner: self.0.serial.fetch_add(1, Ordering::Relaxed),
            source: self.clone(),
            queue: Default::default(),
            regular: Default::default(),
            priority: Default::default(),
        }
    }
    fn sender(&self) -> Result<&mpsc::Sender<Change>, String> {
        self.0
            .sender
            .get_or_init(|| {
                let (tx, rx) = mpsc::channel();
                std::thread::Builder::new()
                    .name("desktop-shortcuts".into())
                    .spawn(move || listen(rx))
                    .map_err(|_| LOST.to_string())?;
                Ok(tx)
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

pub(crate) struct Subscription {
    owner: u64,
    source: Shared,
    queue: Arc<Mutex<Queue>>,
    regular: std::collections::HashSet<String>,
    priority: std::collections::HashSet<String>,
}

impl Subscription {
    fn change(&mut self, key: &str, priority: bool, target: Option<Target>) -> Result<(), String> {
        let keys = if priority {
            &mut self.priority
        } else {
            &mut self.regular
        };
        let add = target.is_some();
        if keys.contains(key) == add {
            return Ok(());
        }
        if key.is_empty() {
            return Err("请指定快捷键。".into());
        }
        let (reply, rx) = mpsc::channel();
        self.source
            .sender()?
            .send(Change {
                owner: self.owner,
                key: key.to_owned(),
                priority,
                target,
                reply: Some(reply),
            })
            .map_err(|_| LOST)?;
        rx.recv().map_err(|_| LOST)??;
        if add {
            keys.insert(key.to_owned());
        } else {
            keys.remove(key);
        }
        Ok(())
    }
    pub(crate) fn handle(
        &mut self,
        controls: &Arc<Controls>,
        v: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        use serde_json::{Value, json};
        let key = v["key"].as_str().unwrap_or_default();
        match v["action"].as_str() {
            Some("register") => {
                self.change(key, false, Some(Target::Normal(self.queue.clone())))?
            }
            Some("unregister") => self.change(key, false, None)?,
            Some("arm") => {
                self.change(key, true, Some(Target::Priority(Arc::downgrade(controls))))?
            }
            Some("release") => self.change(key, true, None)?,
            Some("held") if self.regular.contains(key) => return Ok(json!(Hotkeys::held(key))),
            Some("drain") => {
                let presses = self.queue.lock().map_err(|_| LOST)?.take()?;
                return Ok(Value::Array(
                    presses
                        .into_iter()
                        .map(|e| json!([e.key, e.tick]))
                        .collect(),
                ));
            }
            _ => return Err("未授权的快捷键请求。".into()),
        }
        Ok(Value::Null)
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        if (!self.regular.is_empty() || !self.priority.is_empty())
            && let Ok(tx) = self.source.sender()
        {
            let _ = tx.send(Change {
                owner: self.owner,
                key: String::new(),
                priority: false,
                target: None,
                reply: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::control::Mailbox;
    use std::cell::Cell;

    fn client() -> Arc<Controls> {
        Arc::new(Controls::new(Mailbox::new(
            mpsc::sync_channel(1).0,
            mpsc::sync_channel(1).0,
        )))
    }
    fn event(tick: u64) -> Press {
        Press {
            key: "F18".into(),
            tick,
        }
    }
    #[test]
    fn one_registration_fans_out_to_multiple_clients_without_cross_release() {
        let mut active = Subscribers::default();
        let registrations = Cell::new(0);
        let bind = || {
            registrations.set(registrations.get() + 1);
            Ok(())
        };
        let first = Arc::new(Mutex::new(Queue::default()));
        let second = Arc::new(Mutex::new(Queue::default()));
        let a = client();
        let b = client();
        active
            .add(1, "F18", Target::Normal(first.clone()), bind)
            .unwrap();
        active
            .add(2, "F18", Target::Normal(second.clone()), bind)
            .unwrap();
        active
            .add(3, "F18", Target::Priority(Arc::downgrade(&a)), bind)
            .unwrap();
        active
            .add(4, "F18", Target::Priority(Arc::downgrade(&b)), bind)
            .unwrap();
        assert_eq!(registrations.get(), 1);
        active.deliver(event(4));
        assert_eq!(a.next().unwrap()["emergency"], true);
        assert_eq!(b.next().unwrap()["emergency"], true);
        // Dropping one connection clears only its undelivered presses.
        active.remove(1, None, |_| panic!());
        active.remove(3, None, |_| panic!());
        active.deliver(event(5));
        assert!(a.next().is_none());
        assert_eq!(b.next().unwrap()["emergency"], true);
        assert!(first.lock().unwrap().take().unwrap().is_empty());
        assert_eq!(
            second
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .into_iter()
                .map(|e| e.tick)
                .collect::<Vec<_>>(),
            [4, 5]
        );
        active.remove(4, None, |_| panic!());
        active.remove(2, None, |k| {
            assert_eq!(k, "F18");
            registrations.set(0)
        });
        assert_eq!(registrations.get(), 0);
        assert!(active.0.is_empty());
    }
    #[test]
    fn priority_results_belong_to_each_subscribed_connection() {
        let (a, b) = (client(), client());
        let mut active = Subscribers::default();
        for (id, c) in [(1, &a), (2, &b)] {
            c.receipts(true);
            active
                .add(id, "F18", Target::Priority(Arc::downgrade(c)), || Ok(()))
                .unwrap();
        }
        active.deliver(event(1));
        let frame = a.next().unwrap();
        a.acknowledge(frame["emergencyReceipt"].as_str().unwrap(), true);
        assert_eq!(a.report_priority(false), Some("received"));
        assert_eq!(b.priority_state(), Some("pending"));
        assert_eq!(b.report_priority(true), Some("unconfirmed"));
    }

    #[test]
    fn a_saturated_queue_does_not_block_priority_and_failed_registration_is_not_cached() {
        let mut active = Subscribers::default();
        let a = client();
        let queue = Arc::new(Mutex::new(Queue::default()));
        let urgent = || Target::Priority(Arc::downgrade(&a));
        assert!(
            active
                .add(1, "F18", urgent(), || Err("busy".into()))
                .is_err()
        );
        assert!(active.0.is_empty());
        active
            .add(1, "F18", Target::Normal(queue.clone()), || Ok(()))
            .unwrap();
        for i in 0..=LIMIT {
            active.deliver(event(i as u64))
        }
        active.add(1, "F18", urgent(), || panic!()).unwrap();
        active.deliver(event(600));
        assert!(queue.lock().unwrap().take().is_err());
        assert_eq!(a.next().unwrap()["emergency"], true);
        active.deliver(event(601));
        assert!(queue.lock().unwrap().take().unwrap().is_empty());
        active.remove(1, Some(("F18", true)), |_| panic!());
        active.deliver(event(602));
        assert_eq!(queue.lock().unwrap().take().unwrap()[0].tick, 602);
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "仅在全新 Windows 沙盒中注册并发送 F18、F19"]
    fn sandbox_shared_shortcuts() {
        use serde_json::json;
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        assert!(
            std::env::var("USERNAME")
                .unwrap()
                .eq_ignore_ascii_case("WDAGUtilityAccount")
        );
        let shared = Shared::default();
        let mut first = shared.subscribe();
        let mut second = shared.subscribe();
        let mut ordinary = shared.subscribe();
        let (a, b, c) = (client(), client(), client());
        let arm = |key: &str| json!({"action":"arm","key":key});
        let register = json!({"action":"register","key":"F18"});
        let drain = json!({"action":"drain"});
        first.handle(&a, &register).unwrap();
        ordinary.handle(&c, &register).unwrap();
        first.handle(&a, &arm("F18")).unwrap();
        second.handle(&b, &arm("F18")).unwrap();
        second.handle(&b, &arm("F19")).unwrap();
        let press = |vk: VIRTUAL_KEY| {
            let input = |flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            };
            let count = unsafe {
                SendInput(
                    &[input(KEYBD_EVENT_FLAGS(0)), input(KEYEVENTF_KEYUP)],
                    std::mem::size_of::<INPUT>() as i32,
                )
            };
            if count == 1 {
                unsafe {
                    SendInput(
                        &[input(KEYEVENTF_KEYUP)],
                        std::mem::size_of::<INPUT>() as i32,
                    )
                };
            }
            assert_eq!(count, 2);
        };
        let expect = |controls: &Controls| {
            let until = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                if let Some(event) = controls.next() {
                    assert_eq!(event["emergency"], true);
                    break;
                }
                assert!(std::time::Instant::now() < until, "没有收到优先停止通知");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        press(VK_F18);
        expect(&a);
        expect(&b);
        // 等待注册线程完成本轮普通分发，再读取独立队列。
        second
            .handle(&b, &json!({"action":"release","key":"F19"}))
            .unwrap();
        assert_eq!(first.handle(&a, &drain).unwrap(), json!([]));
        assert_eq!(ordinary.handle(&c, &drain).unwrap()[0][0], "F18");
        drop(first);
        second.handle(&b, &arm("F19")).unwrap();
        press(VK_F18);
        expect(&b);
        press(VK_F19);
        expect(&b);
        assert!(a.next().is_none() && c.next().is_none());
        assert!(b.next().is_none());
        assert_eq!(
            ordinary
                .handle(&c, &drain)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[cfg(windows)]
    #[test]
    fn private_thread_message_reaches_priority_clients_without_any_global_input() {
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::{PostThreadMessageW, WM_HOTKEY},
        };
        let a = client();
        let mut active = Subscribers::default();
        active
            .add(1, "F18", Target::Priority(Arc::downgrade(&a)), || Ok(()))
            .unwrap();
        let mut keys = Hotkeys::default();
        keys.drain();
        keys.ids.get_mut().insert(0x4000, Some("F18".into()));
        unsafe {
            PostThreadMessageW(GetCurrentThreadId(), WM_HOTKEY, WPARAM(0x4000), LPARAM(0)).unwrap()
        };
        for p in keys.drain() {
            active.deliver(p)
        }
        keys.ids.get_mut().clear();
        assert_eq!(a.next().unwrap()["emergency"], true);
    }
}
