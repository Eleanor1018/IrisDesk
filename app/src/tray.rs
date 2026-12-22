//! Native tray actions. Only the local user can stop or exit here.
use crate::{desktop, Controller};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, Wry,
};

pub struct Tray {
    icon: TrayIcon,
    stop: MenuItem<Wry>,
}

impl Tray {
    pub fn install(app: &AppHandle) -> Option<Self> {
        #[cfg(target_os = "linux")]
        if !linux_tray_host() {
            return None;
        }
        let show = MenuItem::with_id(app, "iris-show", "显示 IrisDesk", true, None::<&str>).ok()?;
        let stop = MenuItem::with_id(app, "iris-stop", "停止共享", false, None::<&str>).ok()?;
        let separator = PredefinedMenuItem::separator(app).ok()?;
        let quit = MenuItem::with_id(app, "iris-quit", "退出 IrisDesk", true, None::<&str>).ok()?;
        let menu = Menu::with_items(app, &[&show, &stop, &separator, &quit]).ok()?;
        let icon = TrayIconBuilder::with_id("iris-desktop")
            .icon(app.default_window_icon()?.clone())
            .tooltip("IrisDesk")
            .menu(&menu)
            .show_menu_on_left_click(!cfg!(windows))
            .on_tray_icon_event(|tray, event| {
                if cfg!(windows)
                    && matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    )
                {
                    desktop::show(tray.app_handle(), true);
                }
            })
            .on_menu_event(|app, event| match event.id.as_ref() {
                "iris-show" => desktop::show(app, true),
                "iris-stop" if desktop::is_sharing(app) => {
                    app.state::<Controller>().shutdown(false)
                }
                "iris-quit" => app.exit(0),
                _ => {}
            })
            .build(app)
            .ok()?;
        Some(Self { icon, stop })
    }

    #[cfg(debug_assertions)]
    pub fn can_stop(&self) -> bool {
        self.stop.is_enabled().expect("read stop menu state")
    }

    pub fn update(&self, control: Option<bool>) {
        let text = match control {
            None => "IrisDesk",
            Some(true) => "IrisDesk · 正在共享，允许操作",
            Some(false) => "IrisDesk · 正在共享，仅观看",
        };
        let _ = self.icon.set_tooltip(Some(text));
        let stop = match control {
            None => "停止共享",
            Some(true) => "停止共享（允许操作）",
            Some(false) => "停止共享（仅观看）",
        };
        let _ = self.stop.set_text(stop);
        let _ = self.stop.set_enabled(control.is_some());
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let _ = self.icon.set_title(control.map(|_| "共享中"));
    }
}

/// A successful AppIndicator allocation does not imply a visible panel icon.
/// GNOME without an indicator host must keep a normal, reachable window.
#[cfg(target_os = "linux")]
fn linux_tray_host() -> bool {
    use zbus::blocking::{connection::Builder, Proxy};
    let Ok(bus) = Builder::session().and_then(|builder| {
        builder
            .method_timeout(std::time::Duration::from_millis(500))
            .build()
    }) else {
        return false;
    };
    let name = "org.kde.StatusNotifierWatcher";
    Proxy::new(&bus, name, "/StatusNotifierWatcher", name)
        .and_then(|watcher| watcher.get_property::<bool>("IsStatusNotifierHostRegistered"))
        .unwrap_or(false)
}
