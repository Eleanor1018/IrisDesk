//! Desktop registration, saved permissions and call dispatch. The shared
//! paired-call worker owns the directory handshake and retry state.
use crate::{
    devices::Devices,
    model::{Access, Options, Presence, Quality, Role, Status},
    Controller,
};
use iris_directory::{Directory, Hints, Letter, Note};
pub use iris_session::call::{Call, Inbox, Route};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, State};

#[derive(Default)]
pub struct Hub(Mutex<Option<Registration>>);

struct Registration {
    directory: Directory,
    server: String,
    generation: Arc<()>,
}

impl Hub {
    pub fn registered(&self, server: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|reg| reg.server == server)
    }

    pub fn matches(&self, local: &str, server: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|reg| reg.directory.id == local && reg.server == server)
    }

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
        let address = app
            .state::<Controller>()
            .profile
            .lock()
            .unwrap()
            .resolve(&endpoint)?;
        let key = crate::vault::local_key(true)?.ok_or("请先启用设备身份")?;
        let app_handle = app.clone();
        let mut guard = self.0.lock().unwrap();
        let generation = Arc::new(());
        let source = generation.clone();
        let directory = Directory::connect(&address, key, db.ids()?, move |from, msg| {
            incoming(&app_handle, &source, from, msg);
        })?;
        db.set_directory(&endpoint)?;
        *guard = Some(Registration {
            directory,
            server: endpoint,
            generation,
        });
        Ok(())
    }

    pub fn current(&self, route: &Route) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|reg| route.current(&reg.generation))
    }

    pub(crate) fn route(&self, peer: &str) -> Result<Route, String> {
        let guard = self.0.lock().unwrap();
        let registration = guard.as_ref().ok_or("请先启用在线目录")?;
        Route::online(
            &registration.directory,
            &registration.server,
            peer,
            registration.generation.clone(),
        )
    }
}

#[tauri::command]
pub fn set_directory(app: AppHandle, server: String) -> Result<(), String> {
    let service = app.state::<Controller>();
    let _settings = service
        .configuration
        .try_lock()
        .map_err(|_| "正在载入连接配置，请稍后重试")?;
    let guard = service.current.lock().unwrap();
    if guard
        .as_ref()
        .is_some_and(|r| !r.task.is_finished() && r.inbox.is_some())
    {
        return Err("请先结束在线会话".into());
    }
    app.state::<Hub>().install(&app, &server)?;
    service.profile.lock().unwrap().directory_error.clear();
    crate::desk::reconfigure(&app);
    Ok(())
}

#[tauri::command]
pub fn set_access(app: AppHandle, peer_id: String, access: Access) -> Result<(), String> {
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
pub fn set_host_media(
    quality: Quality,
    hardware: bool,
    devices: State<Devices>,
) -> Result<(), String> {
    devices.set_host_media(quality, hardware)
}

#[tauri::command]
pub fn dial_peer(
    app: AppHandle,
    peer_id: String,
    quality: Quality,
    hardware: bool,
    relay: bool,
    pixel_perfect: bool,
    clipboard: Option<bool>,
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
        clipboard: clipboard.unwrap_or_default(),
    };
    let id = iris_session::call::random_id();
    crate::launch(app, options, Some((route, id)))
}

pub(crate) fn host_options(db: &Devices, peer: &str, server: &str) -> Result<Options, String> {
    let (quality, hardware) = db.host_media()?;
    Ok(Options {
        role: Role::Host,
        identity: true,
        expected_peer: peer.into(),
        server: server.into(),
        invite: String::new(),
        quality,
        hardware,
        relay: false,
        pixel_perfect: false,
        clipboard: false,
    })
}

fn incoming(app: &AppHandle, source: &Arc<()>, peer: &str, mut letter: Letter) {
    let service = app.state::<Controller>();
    if matches!(letter.note, Note::Wake(_) | Note::WakeResult(_)) {
        if let Ok(route) = app.state::<Hub>().route(peer) {
            if route.current(source) && letter.round == 0 {
                crate::wake::receive(&app.state::<Devices>(), &service.wake, &route, letter);
            }
        }
        return;
    }
    {
        let guard = service.current.lock().unwrap();
        if let Some(r) = guard.as_ref().filter(|r| !r.task.is_finished()) {
            if let Some(inbox) = &r.inbox {
                let Some(unrelated) = inbox.deliver(source, peer, letter, &r.halt, &r.remote_end)
                else {
                    return;
                };
                letter = unrelated;
            }
        }
    }
    // End may have been lost with the previous directory socket. Answer a
    // stale offer or retry so the other side can stop instead of waiting for
    // a new invitation. Never respond to terminal messages or start capture.
    if matches!(letter.note, Note::Busy | Note::End) {
        return;
    }
    let Ok(route) = app.state::<Hub>().route(peer) else {
        return;
    };
    if !route.current(source) {
        return;
    }
    let sender = route.sender.clone();
    let id = letter.call;
    let db = app.state::<Devices>();
    if letter.round != 0
        || letter.note != Note::Dial
        || !matches!(db.claim_call(peer, &id), Ok(true))
    {
        sender.send(
            peer,
            Letter {
                hints: Hints::default(),
                call: id,
                round: 0,
                note: Note::End,
            },
        );
        return;
    }
    let result = host_options(&db, peer, &route.server).and_then(|mut options| {
        // A smooth preference at either end caps the session. Hardware
        // selection remains strictly local, even when the viewer asks.
        if letter.hints.smooth {
            options.quality = Quality::Smooth;
        }
        crate::launch(app.clone(), options, Some((route, id.clone())))
    });
    if result.is_err() {
        sender.send(
            peer,
            Letter {
                hints: Hints::default(),
                call: id,
                round: 0,
                note: Note::Busy,
            },
        );
    }
}

pub fn check_access(call: &Call, app: &AppHandle) -> Result<(), String> {
    let db = app.state::<Devices>();
    let route = call.route();
    if !app.state::<Hub>().current(route)
        || db.access(&route.peer)? != call.access
        || db.directory()? != route.server
    {
        return Err("设备权限已变更，连接已停止".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_host_uses_local_media_preferences_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.sqlite3");
        let peer = "a".repeat(64);
        let server = "wss://one.test:443";
        let options = |db: &Devices| host_options(db, &peer, server).unwrap();
        {
            let db = Devices::open(&path).unwrap();
            let defaults = options(&db);
            assert!(defaults.text() && defaults.hardware);
            db.set_host_media(Quality::Smooth, false).unwrap();
        }
        let db = Devices::open(&path).unwrap();
        let saved = options(&db);
        assert!(!saved.text() && !saved.hardware);
        assert!(saved.host() && saved.identity && !saved.clipboard);
        assert_eq!(saved.expected_peer, peer);
        assert_eq!(saved.server, server);

        db.set_host_media(Quality::Text, false).unwrap();
        let software = options(&db);
        assert!(software.text() && !software.hardware);
        db.set_host_media(Quality::Smooth, true).unwrap();
        let accelerated = options(&db);
        assert!(!accelerated.text() && accelerated.hardware);
    }
}
