use crate::engine::Result;
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    time::Duration,
};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindowAsync,
    SW_RESTORE, WM_PAINT,
};

pub enum Action {
    Open,
    Check,
    Exit,
}

pub struct Tray {
    _icon: TrayIcon,
    _timer: Sender<()>,
    pub actions: Receiver<Action>,
    pub wake: Wake,
}

#[derive(Clone)]
pub struct Wake {
    window: isize,
    ctx: egui::Context,
}

impl Wake {
    pub fn request(&self) {
        self.ctx.request_repaint();
        self.request_hidden_frame();
    }

    fn request_hidden_frame(&self) {
        let window = self.window as _;
        // Windows can suppress winit's redraw requests after the viewport is hidden.
        unsafe {
            if IsWindowVisible(window) == 0 {
                PostMessageW(window, WM_PAINT, 0, 0);
            }
        }
    }
}

impl Tray {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self> {
        let RawWindowHandle::Win32(window) = cc.window_handle()?.as_raw() else {
            return Err("Не удалось получить окно Portico.".into());
        };
        let wake = Wake {
            window: window.hwnd.get(),
            ctx: cc.egui_ctx.clone(),
        };
        let menu = Menu::new();
        let open = MenuItem::new("Открыть Portico", true, None);
        let check = MenuItem::new("Проверить обновления", true, None);
        let exit = MenuItem::new("Выход", true, None);
        menu.append_items(&[&open, &check, &exit])?;
        let (open_id, check_id, exit_id) =
            (open.id().clone(), check.id().clone(), exit.id().clone());

        let icon = TrayIconBuilder::new()
            .with_tooltip("Portico")
            .with_icon(icon()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;

        let (sender, actions) = mpsc::channel();
        let click_sender = sender.clone();
        let click_wake = wake.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let _ = click_sender.send(Action::Open);
                click_wake.request();
            }
        }));

        let menu_wake = wake.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let action = if event.id == open_id {
                Action::Open
            } else if event.id == check_id {
                Action::Check
            } else if event.id == exit_id {
                Action::Exit
            } else {
                return;
            };
            let _ = sender.send(action);
            menu_wake.request();
        }));
        let (timer, stop) = mpsc::channel();
        let timer_wake = wake.clone();
        std::thread::spawn(move || {
            while stop.recv_timeout(Duration::from_secs(15)) == Err(RecvTimeoutError::Timeout) {
                timer_wake.request_hidden_frame();
            }
        });
        Ok(Self {
            _icon: icon,
            _timer: timer,
            actions,
            wake,
        })
    }
}

fn icon() -> Result<Icon> {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0_i32..32 {
        for x in 0_i32..32 {
            let dx = (x - 15).abs();
            let dy = (y - 15).abs();
            let color = if dx.max(dy) > 13 || dx + dy > 23 {
                [0, 0, 0, 0]
            } else if (dx <= 8 && (7..=10).contains(&y))
                || ((5..=8).contains(&dx) && (10..=24).contains(&y))
            {
                [255, 255, 255, 255]
            } else {
                [0, 83, 160, 255]
            };
            rgba.extend_from_slice(&color);
        }
    }
    Ok(Icon::from_rgba(rgba, 32, 32)?)
}

pub fn show_existing(activate: bool) -> bool {
    let class: Vec<u16> = "Window Class\0".encode_utf16().collect();
    let title: Vec<u16> = "Portico\0".encode_utf16().collect();
    // Both strings live through the call. The handle is only used to request activation.
    let window = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
    if window.is_null() {
        return false;
    }
    if activate {
        unsafe {
            if IsWindowVisible(window) == 0 || IsIconic(window) != 0 {
                ShowWindowAsync(window, SW_RESTORE);
            }
            SetForegroundWindow(window);
        }
    }
    true
}
