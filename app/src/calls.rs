//! A directory call has a lifetime independent of a single MiniRTC transport.
//! Only a viewer initiates a round. The same call and contact must still be live
//! on the host to resume. Neither an old offer nor a retry can create a new call.
use crate::{
    devices::Devices,
    model::{Access, Options, Phase, Presence, Quality, Role, Shared, Status},
    native::Capture,
    Controller,
};
use crossbeam_channel::{bounded, Receiver, Sender};
use iris_directory::{Directory, Letter, Note};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

#[derive(Default)]
pub struct Hub(Mutex<Option<Registration>>);

struct Registration {
    directory: Directory,
    generation: Arc<()>,
}

impl Hub {
    pub fn fill(&self, status: &mut Status) {
        let hub = self.0.lock().unwrap();
        let Some(Registration { directory: dir, .. }) = hub.as_ref() else {
            if !status.directory.is_empty() {
                status.presence = Presence::Offline;
            }
            return;
        };
        let snapshot = dir.sender.snapshot();
        status.presence = if snapshot.connected {
            Presence::Online
        } else {
            Presence::Connecting
        };
        for p in &mut status.peers {
            p.online = snapshot.online.contains(&p.id);
        }
    }

    pub fn refresh(&self, db: &Devices) -> Result<(), String> {
        if let Some(dir) = self.0.lock().unwrap().as_ref() {
            dir.directory.watch(db.ids()?)?;
        }
        Ok(())
    }

    pub fn clear(&self) {
        self.0.lock().unwrap().take();
    }

    pub fn install(&self, app: &AppHandle, server: &str) -> Result<(), String> {
        let db = app.state::<Devices>();
        if server.is_empty() {
            db.set_directory("")?;
            self.clear();
            return Ok(());
        }
        let endpoint = iris_directory::endpoint(server)?;
        let key = crate::vault::local_key(true)?.ok_or("请先启用设备身份")?;
        let app_handle = app.clone();
        let mut guard = self.0.lock().unwrap();
        let generation = Arc::new(());
        let source = generation.clone();
        let directory = Directory::connect(&endpoint, key, db.ids()?, move |from, msg| {
            incoming(&app_handle, &source, from, msg);
        })?;
        db.set_directory(&endpoint)?;
        *guard = Some(Registration {
            directory,
            generation,
        });
        Ok(())
    }

    pub fn current(&self, route: &Route) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|reg| Arc::ptr_eq(&reg.generation, &route.generation))
    }

    fn route(&self, peer: &str) -> Result<Route, String> {
        let guard = self.0.lock().unwrap();
        let registration = guard.as_ref().ok_or("请先启用在线目录")?;
        let dir = &registration.directory;
        if !dir.sender.snapshot().online.contains(peer) {
            return Err("该设备已离线".into());
        }
        Ok(Route {
            server: dir.endpoint.clone(),
            local: dir.id.clone(),
            peer: peer.into(),
            sender: dir.sender.clone(),
            generation: registration.generation.clone(),
        })
    }
}

#[tauri::command]
pub fn set_directory(app: AppHandle, server: String) -> Result<(), String> {
    let service = app.state::<Controller>();
    let guard = service.current.lock().unwrap();
    if guard
        .as_ref()
        .is_some_and(|r| !r.task.is_finished() && r.inbox.is_some())
    {
        return Err("请先结束在线会话".into());
    }
    app.state::<Hub>().install(&app, &server)
}

#[tauri::command]
pub fn set_access(app: AppHandle, peer_id: String, access: Access) -> Result<(), String> {
    if access == Access::Control && Capture::view_only() {
        return Err("此桌面仅支持观看".into());
    }
    let service = app.state::<Controller>();
    let guard = service.current.lock().unwrap();
    let db = app.state::<Devices>();
    let old = db.access(&peer_id)?;
    if old != access {
        db.set_access(&peer_id, access)?;
        if let Some(running) = guard.as_ref() {
            running.revoke(&peer_id, &service.status);
        }
    }
    Ok(())
}

#[tauri::command]
pub fn dial_peer(
    app: AppHandle,
    peer_id: String,
    quality: Quality,
    hardware: bool,
    relay: bool,
    pixel_perfect: bool,
) -> Result<(), String> {
    let route = app.state::<Hub>().route(&peer_id)?;
    let options = Options {
        role: Role::Viewer,
        identity: true,
        expected_peer: peer_id,
        invite: String::new(),
        server: route.server.clone(),
        quality,
        hardware,
        relay,
        pixel_perfect,
        clipboard: false,
    };
    let id = format!(
        "{:032x}{:032x}",
        rand::random::<u128>(),
        rand::random::<u128>()
    );
    crate::launch(app, options, Some((route, id)))
}

pub struct Route {
    pub server: String,
    local: String,
    pub peer: String,
    sender: iris_directory::Sender,
    generation: Arc<()>,
}

fn incoming(app: &AppHandle, source: &Arc<()>, peer: &str, letter: Letter) {
    let service = app.state::<Controller>();
    {
        let guard = service.current.lock().unwrap();
        if let Some(r) = guard.as_ref().filter(|r| !r.task.is_finished()) {
            if let Some(inbox) = &r.inbox {
                if Arc::ptr_eq(source, &inbox.generation)
                    && inbox.peer == peer
                    && inbox.id == letter.call
                {
                    if letter.note == Note::End {
                        r.halt.store(true, Ordering::Release);
                    } else {
                        let _ = inbox.tx.try_send(letter);
                    }
                    return;
                }
            }
        }
    }
    // A retry after a local stop or an app restart must never start a capture.
    if letter.note != Note::Dial || letter.round != 0 {
        return;
    }
    let Ok(route) = app.state::<Hub>().route(peer) else {
        return;
    };
    if !Arc::ptr_eq(source, &route.generation) {
        return;
    }
    let sender = route.sender.clone();
    let id = letter.call;
    if !matches!(app.state::<Devices>().claim_call(peer, &id), Ok(true)) {
        sender.send(
            peer,
            Letter {
                call: id,
                round: 0,
                note: Note::End,
            },
        );
        return;
    }
    let options = Options {
        role: Role::Host,
        identity: true,
        expected_peer: peer.into(),
        server: route.server.clone(),
        invite: String::new(),
        quality: Quality::Text,
        hardware: true,
        relay: false,
        pixel_perfect: false,
        clipboard: false,
    };
    if crate::launch(app.clone(), options, Some((route, id.clone()))).is_err() {
        sender.send(
            peer,
            Letter {
                call: id,
                round: 0,
                note: Note::Busy,
            },
        );
    }
}

pub struct Inbox {
    pub peer: String,
    id: String,
    tx: Sender<Letter>,
    sender: iris_directory::Sender,
    generation: Arc<()>,
}

impl Inbox {
    // End is call-wide. Enqueue it before removing mutual visibility,
    // without waiting for the media thread to finish teardown.
    pub fn end(&self) {
        self.sender.send(
            &self.peer,
            Letter {
                call: self.id.clone(),
                round: 0,
                note: Note::End,
            },
        );
    }
}

pub struct Call {
    route: Route,
    id: String,
    round: u32,
    rx: Receiver<Letter>,
    pub access: Access,
    offer: Option<String>,
    next: Instant,
}

impl Call {
    pub fn new(route: Route, id: String, access: Access) -> (Inbox, Self) {
        let (tx, rx) = bounded(16);
        let inbox = Inbox {
            peer: route.peer.clone(),
            id: id.clone(),
            tx,
            sender: route.sender.clone(),
            generation: route.generation.clone(),
        };
        (
            inbox,
            Self {
                route,
                id,
                round: 0,
                rx,
                access,
                offer: None,
                next: Instant::now(),
            },
        )
    }

    fn send(&self, note: Note) {
        self.route.sender.send(
            &self.route.peer,
            Letter {
                call: self.id.clone(),
                round: self.round,
                note,
            },
        );
    }
    pub fn check_key(&self, key: Option<&iris_protocol::DeviceKey>) -> Result<(), String> {
        if key.is_none_or(|key| key.id() != self.route.local) {
            return Err("本机身份已更换".into());
        }
        Ok(())
    }

    pub fn check_access(&self, app: &AppHandle) -> Result<(), String> {
        let db = app.state::<Devices>();
        if db.access(&self.route.peer)? != self.access || db.directory()? != self.route.server {
            return Err("设备权限已变更，连接已停止".into());
        }
        Ok(())
    }

    pub fn publish(&mut self, offer: Option<String>, ready: bool) {
        if ready {
            self.offer = None;
            return;
        }
        if offer.is_some() {
            self.offer = offer;
            self.next = Instant::now();
        }
        if let Some(invite) = self.offer.as_ref().filter(|_| Instant::now() >= self.next) {
            self.send(Note::Offer(invite.clone()));
            self.next = Instant::now() + Duration::from_secs(2);
        }
    }

    pub fn prepare(
        &mut self,
        options: &mut Options,
        status: &Shared,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        if self.round == 0 && options.host() {
            return Ok(());
        }
        let reconnecting = self.round != 0;
        {
            let mut s = status.lock().unwrap();
            s.set(
                Phase::Connecting,
                if reconnecting {
                    "正在重新连接"
                } else {
                    "正在联系设备"
                },
            );
            s.reconnecting = reconnecting;
        }
        let end = Instant::now() + Duration::from_secs(if reconnecting { 45 } else { 35 });
        let mut dial = Instant::now();
        while !stop.load(Ordering::Acquire) && Instant::now() < end {
            if !options.host() && Instant::now() >= dial {
                self.send(Note::Dial);
                dial = Instant::now() + Duration::from_secs(2);
            }
            if let Ok(msg) = self.rx.recv_timeout(Duration::from_millis(100)) {
                if msg.call != self.id || msg.round != self.round {
                    continue;
                }
                match msg.note {
                    Note::Busy => return Err("设备忙，请稍后再试".into()),
                    Note::Dial if options.host() => return Ok(()),
                    Note::Offer(invite) if !options.host() => {
                        options.invite = invite;
                        return options.validate();
                    }
                    _ => {}
                }
            }
        }
        Err("设备未响应，请检查网络后重新连接".into())
    }

    pub fn advance(&mut self) -> Result<(), String> {
        self.round = self.round.checked_add(1).ok_or("连接已结束")?;
        self.offer = None;
        Ok(())
    }
}
impl Drop for Call {
    fn drop(&mut self) {
        self.send(Note::End);
    }
}
