#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod devices;
mod direct;
mod model;
mod native;
mod origin;
use iris_protocol as protocol;
mod session;
mod transport;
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
    halt: Arc<AtomicBool>,
    approvals: Sender<Approval>,
    task: JoinHandle<()>,
}
#[derive(Default)]
struct Controller {
    current: Mutex<Option<Running>>,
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
            if let Some(r) = guard.take() {
                let _ = r.task.join();
            }
        } else if guard.as_ref().is_none_or(|r| r.task.is_finished()) {
            *guard = None;
            *self.status.lock().unwrap() = Status::default();
        }
    }
}

#[tauri::command]
fn status(service: State<Controller>, devices: State<Devices>) -> Result<Status, String> {
    let mut s = service.status.lock().unwrap().clone();
    s.devices = devices.list()?;
    s.peers = devices.peers()?;
    Ok(s)
}
#[tauri::command]
fn start(
    mut options: Options,
    app: tauri::AppHandle,
    service: State<Controller>,
) -> Result<(), String> {
    options.validate()?;
    app.state::<Devices>()
        .check_target(&options.expected_peer, &options.server)?;
    let mut guard = service.current.lock().unwrap();
    if guard.as_ref().is_some_and(|r| !r.task.is_finished()) {
        return Err("请先结束当前会话".into());
    }
    let status = service.status.clone();
    let (approvals, rx) = bounded(1);
    let halt = Arc::new(AtomicBool::new(false));
    let stop = halt.clone();
    *status.lock().unwrap() = Status {
        phase: Phase::Starting,
        role: Some(options.role),
        server: options.server.clone(),
        view_only: options.host() && native::Capture::view_only(),
        message: "正在准备连接".into(),
        ..Default::default()
    };
    let task = std::thread::Builder::new()
        .name("iris-session".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                session::run(app, options, status.clone(), stop.clone(), rx)
            }))
            .unwrap_or_else(|_| Err("会话异常终止，请重新连接".into()));
            let mut s = status.lock().unwrap();
            *s = Status::default();
            if !stop.load(Ordering::Acquire) {
                if let Err(message) = result {
                    s.set(Phase::Error, &message)
                }
            }
        })
        .map_err(|_| {
            *service.status.lock().unwrap() = Status::default();
            "无法启动会话线程"
        })?;
    *guard = Some(Running {
        halt,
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
) -> Result<(), String> {
    let server = service
        .status
        .lock()
        .unwrap()
        .verified_endpoint(&peer_id)?
        .to_owned();
    devices.pin(&peer_id, &name, &server)
}
#[tauri::command]
fn rename_peer(peer_id: String, name: String, devices: State<Devices>) -> Result<(), String> {
    devices.rename_peer(&peer_id, &name)
}
#[tauri::command]
fn forget_peer(peer_id: String, devices: State<Devices>) -> Result<(), String> {
    devices.forget_peer(&peer_id)
}

fn main() {
    let mut context = tauri::generate_context!();
    let smoke = cfg!(debug_assertions) && std::env::args().any(|v| v == "--window-smoke");
    if smoke {
        context.config_mut().app.windows[0].visible = false;
    }
    tauri::Builder::default()
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("local-navigation")
                .on_navigation(|_, url| origin::allowed(url))
                .build(),
        )
        .manage(Controller::default())
        .setup(move |app| {
            if smoke {
                app.manage(Devices::open(std::path::Path::new(":memory:"))?);
                return Ok(());
            }
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            app.manage(Devices::open(&dir.join("devices.sqlite3"))?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            status,
            start,
            approve,
            stop,
            remember,
            forget,
            pin_peer,
            rename_peer,
            forget_peer
        ])
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
                window.state::<Controller>().shutdown(false);
            }
        })
        .build(context)
        .expect("无法启动 IrisDesk")
        .run(move |app, event| {
            #[cfg(debug_assertions)]
            if smoke && matches!(event, tauri::RunEvent::Ready) {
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

            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<Controller>().shutdown(true)
            }
        })
}
