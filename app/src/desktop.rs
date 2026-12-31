//! Desktop integration never authorizes a call. The system notification
//! can only reveal the existing approval window.
use crate::{awake, devices::DesktopPrefs, tray::Tray, Controller, Devices, Phase};
use serde::{Deserialize, Serialize};
use std::sync::{atomic::Ordering, Mutex};
use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_notification::NotificationExt;

struct Desktop {
    tray: Option<Tray>,
    local: Mutex<Local>,
}

#[derive(Default)]
struct Local {
    prefs: DesktopPrefs,
    sharing: Option<Share>,
}

struct Share {
    control: bool,
    awake: awake::Guard,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Setting {
    Background,
    Autostart,
    Notifications,
    KeepAwake,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    background: bool,
    autostart: Option<bool>,
    notifications: bool,
    keep_awake: bool,
    tray_available: bool,
    awake_failed: bool,
}

impl Local {
    fn update(&mut self, prefs: DesktopPrefs) {
        if self.prefs.keep_awake != prefs.keep_awake {
            if let Some(share) = &mut self.sharing {
                share.awake = awake::Guard::new(prefs.keep_awake);
            }
        }
        self.prefs = prefs;
    }

    fn snapshot(&self, tray_available: bool, autostart: Option<bool>) -> Settings {
        Settings {
            background: tray_available && self.prefs.background,
            autostart,
            notifications: self.prefs.notifications,
            keep_awake: self.prefs.keep_awake,
            tray_available,
            awake_failed: self.sharing.as_ref().is_some_and(|s| s.awake.failed()),
        }
    }
}

const STARTUP_ERROR: &str = "无法更新登录启动项，请检查系统设置";

#[tauri::command]
pub fn desktop_settings(app: AppHandle) -> Result<Settings, String> {
    let state = app.try_state::<Desktop>().ok_or("桌面服务尚未就绪")?;
    let autostart = app.autolaunch().is_enabled().ok();
    let local = state.local.lock().unwrap();
    Ok(local.snapshot(state.tray.is_some(), autostart))
}

#[tauri::command]
pub fn set_desktop_setting(
    app: AppHandle,
    key: Setting,
    enabled: bool,
) -> Result<Settings, String> {
    let state = app.try_state::<Desktop>().ok_or("桌面服务尚未就绪")?;
    if matches!(key, Setting::Autostart) {
        // The Windows library tries a machine-wide entry first when elevated.
        // Do not modify login items for other accounts in that context.
        #[cfg(windows)]
        if unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() } != 0 {
            return Err("请使用普通用户权限运行后再修改登录启动项".into());
        }
        let launcher = app.autolaunch();
        if launcher.is_enabled().map_err(|_| STARTUP_ERROR)? == enabled {
            return desktop_settings(app);
        }
        if enabled {
            launcher.enable()
        } else {
            launcher.disable()
        }
        .map_err(|_| STARTUP_ERROR)?;
        if launcher.is_enabled().map_err(|_| STARTUP_ERROR)? != enabled {
            return Err(STARTUP_ERROR.into());
        }
    } else {
        let mut local = state.local.lock().unwrap();
        let mut prefs = local.prefs;
        match key {
            Setting::Background if enabled && state.tray.is_none() => {
                return Err("系统托盘不可用".into())
            }
            Setting::Background => prefs.background = enabled,
            Setting::Notifications => prefs.notifications = enabled,
            Setting::KeepAwake => prefs.keep_awake = enabled,
            Setting::Autostart => unreachable!(),
        }
        app.state::<Devices>().set_desktop_prefs(prefs)?;
        local.update(prefs);
    }
    desktop_settings(app)
}

fn start_hidden(prefs: DesktopPrefs, tray_available: bool, login: bool) -> bool {
    login && tray_available && prefs.background
}

pub fn install(app: &AppHandle) -> Result<(), String> {
    let prefs = app.state::<Devices>().desktop_prefs()?;
    let tray = Tray::install(app);
    let hidden = start_hidden(
        prefs,
        tray.is_some(),
        std::env::args_os().any(|v| v == "--login"),
    );
    app.manage(Desktop {
        tray,
        local: Mutex::new(Local {
            prefs,
            sharing: None,
        }),
    });
    let handle = app.clone();
    let _ = app.notification().on_action(move |_| show(&handle, true));
    if !hidden {
        app.get_webview_window("main")
            .ok_or("主窗口不可用")?
            .show()
            .map_err(|_| "无法显示主窗口")?;
    }
    Ok(())
}

pub fn hide_on_close(app: &AppHandle) -> bool {
    let Some(state) = app.try_state::<Desktop>() else {
        return false;
    };
    if state.tray.is_none()
        || !state.local.lock().unwrap().prefs.background
        || app.state::<Controller>().exiting.load(Ordering::Acquire)
    {
        return false;
    }
    app.get_webview_window("main")
        .is_some_and(|w| w.hide().is_ok())
}

pub fn show(app: &AppHandle, focus: bool) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        if focus {
            let _ = window.set_focus();
        } else {
            let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
    }
}

pub fn show_tools(app: &AppHandle, focus: bool) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        {
            let service = handle.state::<Controller>();
            let mut status = service.status.lock().unwrap();
            if status.phase != Phase::Streaming {
                return;
            }
            status.tools_focus = status.tools_focus.wrapping_add(1);
        }
        show(&handle, focus);
    });
}

pub fn request_attention(app: &AppHandle) {
    let handle = app.clone();
    let request = app
        .state::<Controller>()
        .status
        .lock()
        .unwrap()
        .approval_id
        .clone();
    let _ = app.run_on_main_thread(move || {
        let controller = handle.state::<Controller>();
        {
            let status = controller.status.lock().unwrap();
            if status.phase != Phase::Approval || status.approval_id != request {
                return;
            }
        }
        show(&handle, false);
        if handle
            .state::<Desktop>()
            .local
            .lock()
            .unwrap()
            .prefs
            .notifications
        {
            // Never expose device names, addresses, or verification codes on a lock screen.
            let _ = handle
                .notification()
                .builder()
                .title("IrisDesk")
                .body("收到远程连接请求，请在应用中核对并确认。")
                .show();
        }
    });
}

pub fn is_sharing(app: &AppHandle) -> bool {
    app.state::<Desktop>()
        .local
        .lock()
        .unwrap()
        .sharing
        .is_some()
}

fn update_share(app: &AppHandle, control: Option<bool>) {
    let state = app.state::<Desktop>();
    {
        let mut local = state.local.lock().unwrap();
        local.sharing = control.map(|control| Share {
            control,
            awake: awake::Guard::new(local.prefs.keep_awake),
        });
    }
    refresh_tray(app);
}

/// Keep the existing awake guard and the stop-sharing menu item alive.
pub fn revoke_control(app: &AppHandle) {
    let state = app.state::<Desktop>();
    if let Some(share) = &mut state.local.lock().unwrap().sharing {
        share.control = false;
    }
    refresh_tray(app);
}

fn refresh_tray(app: &AppHandle) {
    // Never wait for the main thread during teardown. It may be joining the
    // media thread already. Read current state when the queued update runs.
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let state = handle.state::<Desktop>();
        if let Some(tray) = &state.tray {
            let control = state
                .local
                .lock()
                .unwrap()
                .sharing
                .as_ref()
                .map(|s| s.control);
            tray.update(control);
        }
    });
}

#[must_use]
pub struct Sharing(AppHandle);

pub fn sharing(app: &AppHandle, control: bool) -> Sharing {
    update_share(app, Some(control));
    Sharing(app.clone())
}

impl Drop for Sharing {
    fn drop(&mut self) {
        update_share(&self.0, None);
    }
}

/// Uses a temporary real tray menu, an initially hidden window, and the
/// in-memory test database. Never register login items or request power.
#[cfg(debug_assertions)]
pub fn smoke(app: &AppHandle) {
    let tray = Tray::install(app).expect("tray host required for --tray-smoke");
    assert!(!tray.can_stop());
    app.manage(Desktop {
        tray: Some(tray),
        local: Mutex::default(),
    });
    let state = app.state::<Desktop>();
    assert!(!hide_on_close(app));
    state.local.lock().unwrap().prefs.background = true;
    assert!(hide_on_close(app));
    for control in [false, true] {
        let guard = sharing(app, control);
        assert!(is_sharing(app));
        assert!(state.tray.as_ref().unwrap().can_stop());
        drop(guard);
        assert!(!is_sharing(app));
        assert!(!state.tray.as_ref().unwrap().can_stop());
    }
    eprintln!("Tray close policy and both sharing modes passed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_opted_in_login_with_a_tray_can_start_hidden() {
        for background in [false, true] {
            let prefs = DesktopPrefs {
                background,
                ..Default::default()
            };
            assert!(!start_hidden(prefs, false, true));
            assert!(!start_hidden(prefs, true, false));
            assert_eq!(start_hidden(prefs, true, true), background);
        }
    }

    #[test]
    fn an_unavailable_tray_never_masks_access_to_the_window() {
        let mut local = Local::default();
        local.update(DesktopPrefs {
            background: true,
            notifications: true,
            ..Default::default()
        });
        let plain = local.snapshot(false, None);
        assert!(!plain.background && !plain.tray_available);
        assert!(plain.notifications && plain.autostart.is_none());
        let restored = local.snapshot(true, Some(false));
        assert!(restored.background && !restored.awake_failed);
        assert_eq!(restored.autostart, Some(false));
    }
}
