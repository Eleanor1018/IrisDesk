#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod devices;
mod direct;
mod model;
mod native;
mod protocol;
mod session;
mod transport;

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
            self.status
                .lock()
                .unwrap()
                .set(Phase::Connecting, "正在结束会话");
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
    Ok(s)
}
#[tauri::command]
fn start(
    mut options: Options,
    app: tauri::AppHandle,
    service: State<Controller>,
) -> Result<(), String> {
    options.validate()?;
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
fn approve(control: bool, clipboard: bool, service: State<Controller>) -> Result<(), String> {
    let guard = service.current.lock().unwrap();
    let run = guard.as_ref().ok_or("邀请已失效")?;
    let mut s = service.status.lock().unwrap();
    if run.halt.load(Ordering::Acquire) || s.phase != Phase::Approval {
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

fn main() {
    tauri::Builder::default()
        .manage(Controller::default())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            app.manage(Devices::open(&dir.join("devices.sqlite3"))?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            status, start, approve, stop, remember, forget
        ])
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
                window.state::<Controller>().shutdown(false);
            }
        })
        .build(tauri::generate_context!())
        .expect("无法启动 IrisDesk")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<Controller>().shutdown(true)
            }
        })
}
