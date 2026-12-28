//! Short codes introduce two device keys. They grant no desktop permissions.
//! Solicited introductions still use a fresh WAN invitation and manual approval.
use crate::{
    model::{Options, Status},
    Controller, Devices,
};
use iris_directory::desk::{Desk, Incoming, Reply};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};

const OFFLINE: &str = "设备服务暂时离线，请稍后重试";
const CHANGED: &str = "设备或服务已更改，请重试";
const INVALID: &str = "请输入九位设备 ID 和十位临时验证码";

/// Only a public TLS origin may be part of a build. Never embed a routing token.
pub fn origin() -> Option<&'static str> {
    option_env!("IRISDESK_DESK_ORIGIN").filter(|s| !s.is_empty())
}

/// Viewer mode keeps outgoing calls available without publishing a code.
#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Lan,
    Viewer,
    Share,
}

#[derive(Default)]
struct State {
    worker: Option<Desk>,
    generation: Arc<()>,
    mode: Mode,
    available: bool,
    busy: bool,
    server: String,
    error: String,
}

#[derive(Default)]
pub struct Lobby(Mutex<State>);

impl State {
    fn update(&self) {
        if let Some(worker) = &self.worker {
            worker.enabled(self.mode == Mode::Share && !self.busy);
        }
    }

    fn current(&self, generation: &Arc<()>) -> bool {
        self.worker.is_some() && Arc::ptr_eq(generation, &self.generation)
    }
}

impl Lobby {
    pub fn reset(&self, available: bool) {
        let mut state = self.0.lock().unwrap();
        *state = State {
            mode: state.mode,
            busy: state.busy,
            available,
            ..State::default()
        };
    }

    pub fn fill(&self, status: &mut Status) {
        let state = self.0.lock().unwrap();
        status.desk_available = state.available;
        status.desk_error.clone_from(&state.error);
        if let Some(worker) = &state.worker {
            let snapshot = worker.snapshot();
            status.desk_connected = snapshot.connected;
            status.desk_number = snapshot.number;
            if snapshot.failed && status.desk_error.is_empty() {
                status.desk_error = OFFLINE.into();
            }
            if state.mode == Mode::Share && !state.busy && snapshot.connected {
                status.desk_pin = snapshot.pin;
                status.desk_remaining_secs = snapshot.remaining;
            }
        }
    }

    pub fn paired(&self, server: &str, peer: &str) {
        let state = self.0.lock().unwrap();
        if state.server == server {
            if let Some(worker) = &state.worker {
                worker.paired(peer);
            }
        }
    }

    pub fn busy(&self, active: bool) {
        let mut state = self.0.lock().unwrap();
        state.busy = active;
        state.update();
    }

    pub fn begin(
        &self,
        options: &mut Options,
        incoming: Option<Pending>,
    ) -> Result<Option<Introduction>, String> {
        if incoming.is_none() && !options.invite.starts_with("IRIS1-") {
            return Ok(None);
        }
        let state = self.0.lock().unwrap();
        let worker = state.worker.as_ref().ok_or(OFFLINE)?;
        if options.server.is_empty() || options.server != state.server || !options.identity {
            return Err(CHANGED.into());
        }
        if let Some(Pending {
            generation,
            request,
        }) = incoming
        {
            if state.mode != Mode::Share
                || state.busy
                || !state.current(&generation)
                || !options.host()
                || request.peer != options.expected_peer
            {
                return Err(CHANGED.into());
            }
            return Ok(Some(Introduction::Host(request)));
        }
        let (number, pin) = parse(&options.invite)?;
        let reply = worker.dial(number, pin)?;
        options.invite.clear();
        Ok(Some(Introduction::Viewer(reply)))
    }
}

pub struct Pending {
    generation: Arc<()>,
    request: Incoming,
}

pub enum Introduction {
    Host(Incoming),
    Viewer(mpsc::Receiver<Result<Reply, String>>),
}

impl Introduction {
    pub fn prepare(
        self,
        options: &mut Options,
        stop: &AtomicBool,
    ) -> Result<Option<Incoming>, String> {
        match self {
            Self::Host(request) => Ok(Some(request)),
            Self::Viewer(rx) => {
                let start = Instant::now();
                while !stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(60) {
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(reply) => {
                            let reply = reply?;
                            if !options.expected_peer.is_empty()
                                && options.expected_peer != reply.peer
                            {
                                return Err("对方身份与所选设备不符".into());
                            }
                            options.expected_peer = reply.peer;
                            options.invite = reply.invite;
                            options.validate()?;
                            return Ok(None);
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                Err("等待对方响应超时，请使用新的验证码".into())
            }
        }
    }
}

fn parse(invite: &str) -> Result<(&str, &str), String> {
    let (number, pin) = invite
        .strip_prefix("IRIS1-")
        .and_then(|s| s.split_once('-'))
        .ok_or(INVALID)?;
    if number.len() != 9
        || !number.bytes().all(|b| b.is_ascii_digit())
        || pin.len() != 10
        || !pin
            .bytes()
            .all(|b| b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ".contains(&b))
    {
        return Err(INVALID.into());
    }
    Ok((number, pin))
}

#[tauri::command]
pub fn configure_desk(app: AppHandle, mode: Mode) {
    let controller = app.state::<Controller>();
    {
        let mut state = controller.lobby.0.lock().unwrap();
        state.mode = mode;
        if mode == Mode::Lan {
            // Retire pending callbacks and the code. The paired directory has
            // its own opt-in and lifetime, independent of temporary assistance.
            *state = State {
                available: state.available,
                busy: state.busy,
                ..State::default()
            };
            return;
        }
        if let Some(worker) = &state.worker {
            state.update();
            worker.retry();
            return;
        }
    }
    connect(app);
}

#[tauri::command]
pub fn rotate_desk(app: AppHandle) {
    let controller = app.state::<Controller>();
    let guard = controller.lobby.0.lock().unwrap();
    if let Some(worker) = &guard.worker {
        worker.rotate();
    } else {
        drop(guard);
        connect(app);
    }
}

/// Called after a user changes their service/directory, with configuration locked.
pub fn reconfigure(app: &AppHandle) {
    let controller = app.state::<Controller>();
    let db = app.state::<Devices>();
    let available = origin().is_some_and(|base| {
        controller
            .profile
            .lock()
            .unwrap()
            .supports_desk(base, &db)
            .unwrap_or(false)
    });
    controller.lobby.reset(available);
    if available {
        connect(app.clone());
    }
}

fn connect(app: AppHandle) {
    let Some(base) = origin() else { return };
    std::thread::spawn(move || {
        let controller = app.state::<Controller>();
        let _guard = controller.configuration.lock().unwrap();
        let lobby = &controller.lobby;
        let generation = {
            let state = lobby.0.lock().unwrap();
            if state.mode == Mode::Lan
                || !state.available
                || state.worker.is_some()
                || controller.exiting.load(Ordering::Acquire)
            {
                return;
            }
            state.generation.clone()
        };
        let build = || {
            let key = crate::vault::local_key(true)?.ok_or("请启用设备身份")?;
            let ready_app = app.clone();
            let call_app = app.clone();
            let source = generation.clone();
            let ticket = generation.clone();
            Desk::connect(
                base,
                key,
                move |endpoint| match provision(&ready_app, &source, base, endpoint) {
                    Ok(()) => true,
                    Err(message) => {
                        let controller = ready_app.state::<Controller>();
                        let mut state = controller.lobby.0.lock().unwrap();
                        if state.current(&source) {
                            state.error = message;
                        }
                        false
                    }
                },
                move |request| {
                    let controller = call_app.state::<Controller>();
                    let server = controller.lobby.0.lock().unwrap().server.clone();
                    let db = call_app.state::<Devices>();
                    if let Ok(options) = crate::calls::host_options(&db, &request.peer, &server) {
                        let pending = Pending {
                            generation: ticket.clone(),
                            request,
                        };
                        let _ = crate::begin(call_app.clone(), options, None, Some(pending));
                    }
                },
            )
        };
        let worker = build();
        let mut state = lobby.0.lock().unwrap();
        if Arc::ptr_eq(&state.generation, &generation)
            && !controller.exiting.load(Ordering::Acquire)
        {
            match worker {
                Ok(worker) => {
                    state.error.clear();
                    state.worker = Some(worker);
                    state.update();
                }
                Err(message) => state.error = message,
            }
        }
    });
}

fn provision(app: &AppHandle, source: &Arc<()>, base: &str, address: &str) -> Result<(), String> {
    let controller = app.state::<Controller>();
    let _config = controller.configuration.lock().unwrap();
    if controller.exiting.load(Ordering::Acquire)
        || !controller.lobby.0.lock().unwrap().current(source)
    {
        return Err(CHANGED.into());
    }
    let db = app.state::<Devices>();
    let hub = app.state::<crate::calls::Hub>();
    let server = {
        let current = controller.current.lock().unwrap();
        let mut profile = controller.profile.lock().unwrap();
        let managed = profile.resolve(profile.name())?;
        if managed.starts_with(&format!("{base}/d/"))
            && managed != address
            && current.as_ref().is_some_and(|run| !run.task.is_finished())
        {
            return Err("此设备的接入凭据将在会话结束后更新".into());
        }
        let old = profile.name().to_owned();
        profile.enroll(base, address, &db)?;
        if !old.is_empty() && old != profile.name() {
            hub.clear();
        }
        profile.name().to_owned()
    };
    if !hub.registered(&server) {
        hub.install(app, &server)?;
    }
    controller.profile.lock().unwrap().directory_error.clear();
    let mut state = controller.lobby.0.lock().unwrap();
    if !state.current(source) {
        return Err(CHANGED.into());
    }
    state.server = server;
    state.error.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_delimited_short_code() {
        let code = "IRIS1-123456789-ABCDEFGHJK";
        assert_eq!(parse(code).unwrap(), ("123456789", "ABCDEFGHJK"));
        for invalid in [
            "IRIS1-123456789-ABCDEFGHIJ",
            "IRIS1-123-ABCDEFGHJK",
            "IRIS1-123456789-ABCDEFGHJK-",
            "WAN1-123456789-ABCDEFGHJK",
            "",
        ] {
            assert!(parse(invalid).is_err());
        }
    }
}
