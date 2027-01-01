#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod awake;
mod desktop;
mod instance;
mod tool_commands;
mod tray;
mod wake_command;

mod calls;
mod clipboard;
mod clipboard_worker;
mod desk;
mod devices;
mod wake;
use iris_link::{model, transport};
mod native;
mod origin;
mod refresh;
mod service;
use iris_protocol as protocol;
mod session;
mod shortcuts;
mod tools;
mod transfer;
mod vault;

use crossbeam_channel::{bounded, Sender};
use devices::Devices;
use model::{Approval, Options, Phase, Shared, Status};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
};
use tauri::{Manager, State};

struct Running {
    expected_peer: String,
    forgotten: std::collections::HashSet<String>,
    halt: Arc<AtomicBool>,
    remote_end: Arc<Mutex<Option<protocol::EndReason>>>,
    approvals: Sender<Approval>,
    task: JoinHandle<()>,
    inbox: Option<calls::Inbox>,
}
impl Running {
    fn revoke(&self, id: &str, status: &Shared) {
        if !id.is_empty() && (self.expected_peer == id || status.lock().unwrap().peer_id == id) {
            self.halt.store(true, Ordering::Release);
        }
    }
}
#[derive(Default)]
struct Controller {
    current: Mutex<Option<Running>>,
    // Serialize startup with explicit settings changes without keeping the
    // window-close/session mutex locked while the OS credential store opens.
    configuration: Mutex<()>,
    profile: Mutex<service::Profile>,
    lobby: desk::Lobby,
    exiting: AtomicBool,
    wake: wake::Pending,
    tools: tools::Bus,
    status: Shared,
}
impl Controller {
    fn shutdown(&self, wait: bool) {
        let mut guard = self.current.lock().unwrap();
        if let Some(r) = guard.as_ref() {
            r.halt.store(true, Ordering::Release);
            let mut s = self.status.lock().unwrap();
            if s.role.is_some() {
                s.set(Phase::Connecting, "正在结束会话");
            }
        }
        if wait {
            self.exiting.store(true, Ordering::Release);
            if let Some(r) = guard.take() {
                drop(guard);
                let _ = r.task.join();
            }
        } else if guard.as_ref().is_none_or(|r| r.task.is_finished()) {
            *guard = None;
            *self.status.lock().unwrap() = Status::default();
        }
    }
}

#[tauri::command]
fn status(
    service: State<Controller>,
    devices: State<Devices>,
    hub: State<calls::Hub>,
) -> Result<Status, String> {
    let mut s = service.status.lock().unwrap().snapshot();
    s.devices = devices.list()?;
    s.peers = devices.peers()?;
    s.directory = devices.directory()?;
    service.profile.lock().unwrap().fill(&mut s);
    hub.fill(&mut s);
    service.lobby.fill(&mut s);
    s.refresh_deadlines();
    Ok(s)
}
#[tauri::command]
fn start(mut options: Options, app: tauri::AppHandle) -> Result<(), String> {
    // A code specifies its protocol. A public code must never fall through
    // to LAN merely because a previous session used the local network.
    if !options.host() {
        options.invite = options.invite.trim().to_owned();
        if options.invite.starts_with("iris-lan-v1.") {
            options.server.clear();
        } else if (options.invite.starts_with("WAN1-") || options.invite.starts_with("IRIS1-"))
            && options.server.is_empty()
        {
            let controller = app.state::<Controller>();
            let db = app.state::<Devices>();
            let mut saved = Status {
                directory: db.directory()?,
                devices: db.list()?,
                ..Status::default()
            };
            controller.profile.lock().unwrap().fill(&mut saved);
            options.server = saved.default_server;
            if options.server.is_empty() {
                if options.invite.starts_with("IRIS1-") {
                    return Err("设备服务尚未连接，请稍后重试".into());
                }
                return Err("这是公网共享码，请在设置中配置与共享端相同的公网服务".into());
            }
        }
    }
    options.validate()?;
    launch(app, options, None)
}

#[tauri::command]
fn set_service(server: String, app: tauri::AppHandle) -> Result<(), String> {
    let controller = app.state::<Controller>();
    let _settings = controller
        .configuration
        .try_lock()
        .map_err(|_| "正在载入连接配置，请稍后重试")?;
    let guard = controller.current.lock().unwrap();
    if guard.as_ref().is_some_and(|run| !run.task.is_finished()) {
        return Err("请先结束当前会话".into());
    }
    let db = app.state::<Devices>();
    let mut profile = controller.profile.lock().unwrap();
    let rebound = profile.replace(&server, &db)?;
    let activate = !profile.name().is_empty()
        && (rebound || !db.directory_configured()? || db.directory()? == profile.name());
    drop(profile);
    if rebound {
        // Invalidate old routes while launches are still excluded. Reopen
        // outside the session lock, including slow OS credential lookups.
        app.state::<calls::Hub>().clear();
    }
    drop(guard);
    desk::reconfigure(&app);
    if activate {
        restore_directory(app.clone());
    }
    Ok(())
}

fn launch(
    app: tauri::AppHandle,
    options: Options,
    route: Option<(calls::Route, String)>,
) -> Result<(), String> {
    begin(app, options, route, None)
}

fn begin(
    app: tauri::AppHandle,
    mut options: Options,
    route: Option<(calls::Route, String)>,
    pending: Option<desk::Pending>,
) -> Result<(), String> {
    let service = app.state::<Controller>();
    let mut guard = service.current.lock().unwrap();
    if service.tools.paused() {
        return Err("请先关闭上次会话的系统对话框".into());
    }
    if service.exiting.load(Ordering::Acquire) {
        return Err("应用正在退出".into());
    }
    if pending.is_none() {
        app.state::<Devices>()
            .check_target(&options.expected_peer, &options.server)?;
    }
    if guard.as_ref().is_some_and(|r| !r.task.is_finished()) {
        return Err("请先结束当前会话".into());
    }
    let mut introduction = service.lobby.begin(&mut options, pending)?;
    let (inbox, mut paired) = if let Some((route, id)) = route {
        let db = app.state::<Devices>();
        if !app.state::<calls::Hub>().current(&route)
            || db.directory()? != route.server
            || options.expected_peer != route.peer
        {
            return Err("在线目录已变更".into());
        }
        let access = db.access(&route.peer)?;
        let (inbox, pair) = calls::Call::new(route, id, access);
        (Some(inbox), Some(pair))
    } else {
        (None, None)
    };
    let app = app.clone();
    let status = service.status.clone();
    let (approvals, rx) = bounded(1);
    let halt = Arc::new(AtomicBool::new(false));
    let stop = halt.clone();
    let remote_end = Arc::new(Mutex::new(None));
    let end = remote_end.clone();
    let mut initial = Status {
        phase: Phase::Starting,
        role: Some(options.role),
        server: options.server.clone(),
        message: "正在准备连接".into(),
        ..Default::default()
    };
    if !options.host() {
        initial.timing.start(std::time::Instant::now());
    }
    let expected_peer = options.expected_peer.clone();
    options.server = service.profile.lock().unwrap().resolve(&options.server)?;
    *status.lock().unwrap() = initial;
    service.lobby.busy(true);
    let task = std::thread::Builder::new()
        .name("iris-session".into())
        .spawn(move || {
            let result: Result<(), String> =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut options = options;
                    let revoked = Arc::new(tools::Revocations::default());
                    loop {
                        let login = if let Some(call) = paired.as_mut() {
                            let login = call.prepare(&mut options, &status, &stop)?;
                            crate::calls::check_access(call, &app)?;
                            login
                        } else {
                            None
                        };
                        if stop.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        let exit = session::run(
                            app.clone(),
                            options.clone(),
                            status.clone(),
                            stop.clone(),
                            rx.clone(),
                            paired.as_mut(),
                            session::Setup {
                                login,
                                introduction: introduction.take(),
                                revoked: revoked.clone(),
                            },
                        )?;
                        if let session::Exit::Remote(reason) = exit {
                            *end.lock().unwrap() = Some(reason);
                            return Ok(());
                        }
                        if exit == session::Exit::Finished || stop.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        let call = paired.as_mut().ok_or("连接中断，请重新邀请")?;
                        call.advance()?;
                        options.invite.clear();
                    }
                }))
                .unwrap_or_else(|_| Err("会话异常终止，请重新连接".into()));
            use protocol::EndReason;
            let reason = *end.lock().unwrap();
            let mut s = status.lock().unwrap();
            *s = Status::default();
            match reason {
                Some(EndReason::Declined) => s.set(Phase::Idle, "对方拒绝了连接请求"),
                Some(EndReason::Stopped) => s.set(Phase::Idle, "对方已结束会话"),
                Some(EndReason::Failed) => s.set(Phase::Error, "对方的会话发生错误，连接已结束"),
                None if !stop.load(Ordering::Acquire) => {
                    if let Err(message) = result {
                        s.set(Phase::Error, &message)
                    }
                }
                None => {}
            }
            drop(s);
            app.state::<Controller>().lobby.busy(false);
        })
        .map_err(|_| {
            *service.status.lock().unwrap() = Status::default();
            service.lobby.busy(false);
            "无法启动会话线程"
        })?;
    *guard = Some(Running {
        expected_peer,
        forgotten: Default::default(),
        inbox,
        halt,
        remote_end,
        approvals,
        task,
    });
    Ok(())
}
#[tauri::command]
fn approve(
    approval_id: String,
    control: bool,
    clipboard: bool,
    service: State<Controller>,
) -> Result<(), String> {
    let guard = service.current.lock().unwrap();
    let run = guard.as_ref().ok_or("邀请已失效")?;
    let mut s = service.status.lock().unwrap();
    if run.halt.load(Ordering::Acquire) || !s.permit(&approval_id, control, clipboard) {
        return Err("没有待确认的连接".into());
    }
    run.approvals
        .try_send(Approval { control, clipboard })
        .map_err(|_| "连接已结束")?;
    s.set(Phase::Connecting, "正在应用本次授权");
    Ok(())
}
#[tauri::command]
fn dismiss_result(message: String, service: State<Controller>) {
    // Dismissing a stale banner must never cancel a new incoming call.
    let mut status = service.status.lock().unwrap();
    if matches!(status.phase, Phase::Idle | Phase::Error) && status.message == message {
        *status = Status::default();
    }
}

#[tauri::command]
fn stop(service: State<Controller>) {
    service.shutdown(false)
}
#[tauri::command]
fn remember(name: String, endpoint: String, devices: State<Devices>) -> Result<(), String> {
    devices.remember(&name, &endpoint)
}
#[tauri::command]
fn forget(name: String, devices: State<Devices>) -> Result<(), String> {
    devices.forget(&name)
}

#[tauri::command]
fn pin_peer(
    peer_id: String,
    name: String,
    service: State<Controller>,
    devices: State<Devices>,
    hub: State<calls::Hub>,
) -> Result<(), String> {
    let server = service
        .status
        .lock()
        .unwrap()
        .verified_endpoint(&peer_id)?
        .to_owned();
    devices.pin(&peer_id, &name, &server)?;
    hub.refresh(&devices)
}
#[tauri::command]
fn rename_peer(peer_id: String, name: String, devices: State<Devices>) -> Result<(), String> {
    devices.rename_peer(&peer_id, &name)
}
#[tauri::command]
fn forget_peer(
    peer_id: String,
    devices: State<Devices>,
    service: State<Controller>,
    hub: State<calls::Hub>,
) -> Result<(), String> {
    let mut guard = service.current.lock().unwrap();
    devices.forget_peer(&peer_id)?;
    if let Some(r) = guard.as_mut() {
        r.forgotten.insert(peer_id.clone());
        r.revoke(&peer_id, &service.status);
        if let Some(inbox) = r
            .inbox
            .as_ref()
            .filter(|i| i.peer == peer_id && !r.task.is_finished())
        {
            inbox.end();
        }
    }
    hub.refresh(&devices)
}

fn restore_directory(handle: tauri::AppHandle) {
    std::thread::spawn(move || {
        let service = handle.state::<Controller>();
        let _settings = service.configuration.lock().unwrap();
        let db = handle.state::<Devices>();
        let restore = || -> Result<(), String> {
            let server = service.profile.lock().unwrap().directory_for_startup(&db)?;
            let hub = handle.state::<calls::Hub>();
            if !server.is_empty()
                && !service.exiting.load(Ordering::Acquire)
                && !hub.registered(&server)
            {
                hub.install(&handle, &server)?;
            }
            Ok(())
        };
        let error = restore().err().unwrap_or_default();
        service.profile.lock().unwrap().directory_error = error;
    });
}

fn main() {
    // Check the compiled defaults before opening a window or a user profile.
    // The build environment is only an expectation, never a runtime override.
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--verify-desktop-build")) {
        let gateway = std::env::var_os("IRISDESK_DESK_ORIGIN").unwrap_or_default();
        if gateway != desk::origin().unwrap_or_default()
            || args.next().as_deref() != Some(std::ffi::OsStr::new(env!("CARGO_PKG_VERSION")))
        {
            std::process::exit(1);
        }
        return;
    }
    let mut context = tauri::generate_context!();
    let tray_smoke = cfg!(debug_assertions) && std::env::args_os().any(|v| v == "--tray-smoke");
    let smoke = tray_smoke
        || (cfg!(debug_assertions) && std::env::args_os().any(|v| v == "--window-smoke"));
    // Do not flash a second window before acquiring the profile lock.
    context.config_mut().app.windows[0].visible = false;
    let mut builder = tauri::Builder::default();
    if !smoke {
        // macOS reopens the app via the native Reopen event. Avoid forwarding
        // launch arguments or working directories to a global macOS socket.
        #[cfg(any(windows, target_os = "linux"))]
        {
            builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
                desktop::show(app, true);
            }));
        }
        builder = builder
            .plugin(
                tauri_plugin_autostart::Builder::new()
                    .arg("--login")
                    .build(),
            )
            .plugin(tauri_plugin_dialog::init())
            .plugin(tauri_plugin_notification::init());
    }
    builder
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("local-navigation")
                .on_navigation(|_, url| origin::allowed(url))
                .build(),
        )
        .manage(calls::Hub::default())
        .manage(Controller::default())
        .setup(move |app| {
            if smoke {
                app.manage(Devices::open(std::path::Path::new(":memory:"))?);
                return Ok(());
            }
            native::audio::prepare_playback();
            let dir = app.path().app_data_dir()?;
            let Some(lock) = instance::acquire(&dir)? else {
                app.handle().exit(0);
                return Ok(());
            };
            app.manage(lock);
            app.manage(Devices::open(&dir.join("devices.sqlite3"))?);
            *app.state::<Controller>().profile.lock().unwrap() = service::Profile::open(&dir);
            desktop::install(app.handle())?;
            desk::reconfigure(app.handle());
            restore_directory(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            status,
            start,
            set_service,
            desk::configure_desk,
            desk::rotate_desk,
            approve,
            dismiss_result,
            stop,
            remember,
            forget,
            pin_peer,
            rename_peer,
            forget_peer,
            tool_commands::session_tools,
            tool_commands::session_action,
            wake::load_wake,
            wake::save_wake,
            wake_command::wake_peer,
            desktop::desktop_settings,
            desktop::set_desktop_setting,
            calls::set_host_media,
            calls::set_access,
            calls::dial_peer,
            calls::set_directory
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" && desktop::hide_on_close(window.app_handle()) {
                    api.prevent_close();
                } else {
                    window.state::<Controller>().shutdown(false);
                }
            }
        })
        .build(context)
        .expect("无法启动 IrisDesk")
        .run(move |app, event| {
            #[cfg(debug_assertions)]
            if smoke && matches!(event, tauri::RunEvent::Ready) {
                if tray_smoke {
                    desktop::smoke(app);
                    app.exit(0);
                    return;
                }
                extern "C" {
                    fn iris_view_test_cycle(frame: *const u8) -> i32;
                }
                let pattern = vec![128u8; 640 * 360 * 3 / 2];
                for n in 1..=100 {
                    let peer = native::Peer::new("", true, false, true, false).expect("peer");
                    assert_eq!(
                        unsafe { iris_view_test_cycle(pattern.as_ptr()) },
                        0,
                        "cycle {n}"
                    );
                    drop(peer);
                }
                eprintln!("100 native window/peer cycles passed");
                app.exit(0);
            }

            #[cfg(target_os = "macos")]
            if !smoke && matches!(event, tauri::RunEvent::Reopen { .. }) {
                desktop::show(app, true);
            }
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<Controller>().shutdown(true);
                app.state::<Controller>().lobby.reset(false);
                app.state::<calls::Hub>().clear();
            }
        })
}
