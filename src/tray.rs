//! Tray callbacks only wake the native UI loop. Keep native handles on its thread.
use crate::host::Event;
use rmt_workbench::config::{ICON_SIZE, tray_labels};
use tao::{event_loop::EventLoopProxy, window::Window};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

#[derive(Debug)]
pub enum Action {
    Show,
    Hide,
    Quit,
    Locale(String),
}

pub struct Tray {
    _icon: TrayIcon,
    items: [MenuItem; 3],
}

impl Tray {
    pub fn create(
        proxy: EventLoopProxy<Event>,
        lang: &str,
        title: &str,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let items = tray_labels(lang).map(|label| MenuItem::new(label, true, None));
        let menu = Menu::with_items(&[
            &items[0],
            &items[1],
            &PredefinedMenuItem::separator(),
            &items[2],
        ])?;
        let (width, height) = ICON_SIZE;
        let icon = Icon::from_rgba(
            include_bytes!(concat!(env!("OUT_DIR"), "/tray.rgba")).to_vec(),
            width,
            height,
        )?;
        let tray = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip(title)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        let [show, hide, quit] = items.each_ref().map(|item| item.id().clone());
        let menu_proxy = proxy.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            let action = if event.id() == &show {
                Action::Show
            } else if event.id() == &hide {
                Action::Hide
            } else if event.id() == &quit {
                Action::Quit
            } else {
                return;
            };
            let _ = menu_proxy.send_event(Event::Tray(action));
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let _ = proxy.send_event(Event::Tray(Action::Show));
            }
        }));
        Ok(Self { _icon: tray, items })
    }

    pub fn localize(&self, lang: &str) {
        for (item, label) in self.items.iter().zip(tray_labels(lang)) {
            item.set_text(label);
        }
    }
}

pub fn show(window: &Window) {
    window.set_visible(true);
    if window.is_minimized() {
        window.set_minimized(false);
    }
    window.set_focus();
}
