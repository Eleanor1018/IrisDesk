//! A directory call has a lifetime independent of a single MiniRTC transport.
//! Only a viewer initiates a round. The same call and contact must still be live
//! on the host to resume. Neither an old offer nor a retry can create a new call.
use crate::{
    devices::Devices,
    model::{Access, Options, Phase, Presence, Quality, Role, Shared, Status},
    transport::ViewerLogin,
    Controller,
};
use crossbeam_channel::{bounded, Receiver, Sender};
use iris_directory::{Directory, Hints, Letter, Note};
use iris_protocol::EndReason;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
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
            .is_some_and(|reg| Arc::ptr_eq(&reg.generation, &route.generation))
    }

    pub(crate) fn route(&self, peer: &str) -> Result<Route, String> {
        let guard = self.0.lock().unwrap();
        let registration = guard.as_ref().ok_or("请先启用在线目录")?;
        let dir = &registration.directory;
        if !dir.sender.snapshot().online.contains(peer) {
            return Err("该设备已离线".into());
        }
        Ok(Route {
            server: registration.server.clone(),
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
    service.profile.lock().unwrap().error.clear();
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
    pub(crate) sender: iris_directory::Sender,
    generation: Arc<()>,
}

fn host_options(db: &Devices, peer: &str, server: &str) -> Result<Options, String> {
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

fn incoming(app: &AppHandle, source: &Arc<()>, peer: &str, letter: Letter) {
    let service = app.state::<Controller>();
    if matches!(letter.note, Note::Wake(_) | Note::WakeResult(_)) {
        if let Ok(route) = app.state::<Hub>().route(peer) {
            if Arc::ptr_eq(source, &route.generation) && letter.round == 0 {
                crate::wake::receive(&app.state::<Devices>(), &service.wake, &route, letter);
            }
        }
        return;
    }
    {
        let guard = service.current.lock().unwrap();
        if let Some(r) = guard.as_ref().filter(|r| !r.task.is_finished()) {
            if let Some(inbox) = &r.inbox {
                if Arc::ptr_eq(source, &inbox.generation)
                    && inbox.peer == peer
                    && inbox.id == letter.call
                {
                    if letter.note == Note::End {
                        let mut remote = r.remote_end.lock().unwrap();
                        if !r.halt.swap(true, Ordering::AcqRel) {
                            *remote = Some(letter.hints.ended.unwrap_or(EndReason::Stopped));
                        }
                    } else {
                        let _ = inbox.tx.try_send(letter);
                    }
                    return;
                }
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
    if !Arc::ptr_eq(source, &route.generation) {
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

pub struct Inbox {
    pub peer: String,
    id: String,
    tx: Sender<Letter>,
    pub(crate) sender: iris_directory::Sender,
    generation: Arc<()>,
}

impl Inbox {
    // End is call-wide. Enqueue it before removing mutual visibility,
    // without waiting for the media thread to finish teardown.
    pub fn end(&self) {
        self.sender.send(
            &self.peer,
            Letter {
                hints: Hints::default(),
                call: self.id.clone(),
                round: 0,
                note: Note::End,
            },
        );
    }
}

// The round is monotonic for the whole call. Only a confirmed presentation
// replenishes the retry budget. A fresh invitation alone is not a recovery.
#[derive(Default)]
struct Recovery {
    round: u32,
    attempts: u8,
    deadline: Option<Instant>,
    first_dial: Option<Instant>,
}

const RECOVERY_LIMIT: &str = "多次重连未成功，请检查网络后重新连接";
const FIRST_DIAL_WINDOW: Duration = Duration::from_secs(35);

impl Recovery {
    fn dialing(now: Instant) -> Self {
        Self {
            first_dial: Some(now),
            ..Self::default()
        }
    }

    fn retry_open(&self, now: Instant) -> bool {
        self.first_dial
            .is_none_or(|start| self.attempts == 0 && now < start + FIRST_DIAL_WINDOW)
    }

    fn advance(&mut self, now: Instant) -> Result<(), String> {
        // An ICE failure before either side can ask for permission gets
        // one fresh offer within the original dial window.
        if !self.retry_open(now) {
            return Err("首次连接未成功，请重新连接".into());
        }
        let until = self
            .first_dial
            .map_or(now + Duration::from_secs(60), |start| {
                start + FIRST_DIAL_WINDOW
            });
        if self.attempts >= 3 || now >= *self.deadline.get_or_insert(until) {
            return Err(RECOVERY_LIMIT.into());
        }
        self.round = self.round.checked_add(1).ok_or(RECOVERY_LIMIT)?;
        self.attempts += 1;
        Ok(())
    }

    fn backoff(&self) -> Duration {
        Duration::from_millis(match self.attempts {
            0 | 1 => 0,
            2 => 750,
            _ => 1500,
        })
    }

    fn requested(&self, msg: &Letter, can_start: bool) -> bool {
        (can_start || self.attempts != 0)
            && self.round.checked_add(1) == Some(msg.round)
            && msg.note == Note::Dial
    }

    fn presented(&mut self) {
        self.first_dial = None;
        self.attempts = 0;
        self.deadline = None;
    }
}

pub struct Call {
    pub end_reason: Option<EndReason>,
    route: Route,
    id: String,
    recovery: Recovery,
    rx: Receiver<Letter>,
    pending_dial: Option<Letter>,
    pub access: Access,
    pub peer_accepts_clipboard: bool,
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
                end_reason: None,
                route,
                id,
                recovery: Recovery::dialing(Instant::now()),
                rx,
                pending_dial: None,
                access,
                peer_accepts_clipboard: false,
                offer: None,
                next: Instant::now(),
            },
        )
    }

    // Resume can re-establish a screen, but clipboard consent belongs to
    // the first connection only. Never extend unattended access to copies.
    pub fn accepts_clipboard(&self) -> bool {
        self.access == Access::Ask && self.recovery.first_dial.is_some()
    }

    fn send(&self, note: Note, hints: Hints) -> bool {
        self.route.sender.send(
            &self.route.peer,
            Letter {
                call: self.id.clone(),
                round: self.recovery.round,
                hints,
                note,
            },
        )
    }
    pub fn check_key(&self, key: Option<&iris_protocol::DeviceKey>) -> Result<(), String> {
        if key.is_none_or(|key| key.id() != self.route.local) {
            return Err("本机身份已更换".into());
        }
        Ok(())
    }

    pub fn check_access(&self, app: &AppHandle) -> Result<(), String> {
        let db = app.state::<Devices>();
        if !app.state::<Hub>().current(&self.route)
            || db.access(&self.route.peer)? != self.access
            || db.directory()? != self.route.server
        {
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
            self.send(
                Note::Offer(invite.clone()),
                Hints {
                    supports_clipboard: self.accepts_clipboard(),
                    ..Hints::default()
                },
            );
            self.next = Instant::now() + Duration::from_secs(2);
        }
    }

    pub fn prepare(
        &mut self,
        options: &mut Options,
        status: &Shared,
        stop: &AtomicBool,
    ) -> Result<Option<ViewerLogin>, String> {
        if self.recovery.round == 0 && options.host() {
            return Ok(None);
        }
        let reconnecting = self.recovering();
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
        let now = Instant::now();
        let mut end = now + Duration::from_secs(if reconnecting { 45 } else { 35 });
        if let Some(limit) = self.recovery.deadline {
            end = end.min(limit);
        }
        // Back off the viewer's actual dial, never the host's notification:
        // the viewer may already be joining an obsolete invitation.
        let mut dial = if options.host() {
            now
        } else {
            now + self.recovery.backoff()
        };
        let mut login: Option<ViewerLogin> = None;
        let mut dialed = false;
        while !stop.load(Ordering::Acquire) && Instant::now() < end {
            if let Some(viewer) = &mut login {
                viewer.poll()?;
            }
            // Either side may notice the old route is gone first. A host's
            // hint cannot start a call or take the place of a viewer's Dial.
            if self.pending_dial.is_none() && Instant::now() >= dial {
                // While offline nothing is queued. Notice mutual presence
                // without spending a full redial interval.
                dial = Instant::now()
                    + if self.send(
                        Note::Dial,
                        Hints {
                            smooth: !options.text(),
                            ..Hints::default()
                        },
                    ) {
                        // Keep the login on this session thread. Only a matching
                        // authenticated Offer below may transfer it to media.
                        if !options.host() && !dialed {
                            // A synchronous MiniRtcInit failure can fall back
                            // to a normal login after the offer. TLS/login
                            // results arrive asynchronously and stay fatal.
                            dialed = true;
                            login = ViewerLogin::start(options).ok();
                        }
                        Duration::from_secs(2)
                    } else {
                        // recv_timeout below already paces offline polls.
                        Duration::ZERO
                    };
            }
            if let Some(msg) = self
                .pending_dial
                .take()
                .or_else(|| self.rx.recv_timeout(Duration::from_millis(100)).ok())
            {
                if msg.call != self.id {
                    continue;
                }
                // A host can fail before it has published any offer. The viewer
                // still owns the next Dial and must never reuse the old invite.
                if !options.host() && self.recovery.requested(&msg, false) {
                    login = None;
                    dialed = false;
                    self.advance()?;
                    dial = Instant::now() + self.recovery.backoff();
                    continue;
                }
                if msg.round != self.recovery.round {
                    continue;
                }
                match msg.note {
                    Note::Busy => return Err("设备忙，请稍后再试".into()),
                    Note::Dial if options.host() => return Ok(None),
                    Note::Offer(invite) if !options.host() => {
                        // Pre-capability hosts reject the entire call if the media
                        // request contains clipboard=true, even for a known peer.
                        self.peer_accepts_clipboard =
                            msg.hints.supports_clipboard && self.recovery.first_dial.is_some();
                        options.invite = invite;
                        options.validate()?;
                        return Ok(login);
                    }
                    _ => {}
                }
            }
        }
        Err("设备未响应，请检查网络后重新连接".into())
    }

    pub fn advance(&mut self) -> Result<(), String> {
        self.offer = None;
        self.recovery.advance(Instant::now())?;
        Ok(())
    }

    pub fn recovering(&self) -> bool {
        self.recovery.attempts != 0
    }

    pub fn retry_open(&self) -> bool {
        self.recovery.retry_open(Instant::now())
    }

    pub fn has_pending_dial(&self) -> bool {
        self.pending_dial.is_some()
    }

    pub fn check_deadline(&self, now: Instant) -> Result<(), String> {
        if self.recovery.deadline.is_some_and(|end| now >= end) {
            if self.recovery.first_dial.is_some() {
                return Err("首次连接超时，请重新连接".into());
            }
            return Err(RECOVERY_LIMIT.into());
        }
        Ok(())
    }

    pub fn recheck_directory(&self) {
        self.route.sender.recheck();
    }

    pub fn directory_lost_since(&self, last_seen: Instant) -> bool {
        self.route.sender.disconnected_since(last_seen)
    }

    pub fn presented(&mut self) {
        self.recovery.presented();
    }

    pub fn retry_requested(&mut self, can_start: bool, gathering_stalled: bool) -> bool {
        if !self.retry_open() {
            return false;
        }
        if can_start && gathering_stalled && self.recovery.round == 0 {
            return true;
        }
        if !can_start && !self.recovering() {
            return false;
        }
        // Keep a matching Dial for prepare() instead of waiting for a resend.
        self.pending_dial = self
            .rx
            .try_iter()
            .take(16)
            .find(|msg| msg.call == self.id && self.recovery.requested(msg, can_start));
        self.pending_dial.is_some()
    }
}
impl Drop for Call {
    fn drop(&mut self) {
        self.send(
            Note::End,
            Hints {
                ended: self.end_reason,
                ..Hints::default()
            },
        );
    }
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

    #[test]
    fn initial_ice_retry_shares_the_dial_window_and_cannot_repeat() {
        let start = Instant::now();
        let mut recovery = Recovery::dialing(start);
        let end = start + Duration::from_secs(35);
        assert!(!recovery.retry_open(end));
        assert!(recovery.retry_open(start));
        assert!(Recovery::dialing(start).advance(end).is_err());
        recovery.advance(start + Duration::from_secs(6)).unwrap();
        assert!(!recovery.retry_open(start + Duration::from_secs(7)));
        assert_eq!(recovery.deadline, Some(end));
        assert!(recovery.advance(start + Duration::from_secs(7)).is_err());
        recovery.presented();
        recovery.advance(end).unwrap();
        assert_eq!(recovery.deadline, Some(end + Duration::from_secs(60)));
    }

    #[test]
    fn recovery_budget_resets_only_after_presentation_without_reusing_rounds() {
        let start = Instant::now();
        let mut recovery = Recovery::default();
        for delay in [0, 750, 1500] {
            recovery.advance(start).unwrap();
            assert_eq!(recovery.backoff(), Duration::from_millis(delay));
        }
        assert!(recovery.advance(start).is_err());
        recovery.presented();
        let later = start + Duration::from_secs(120);
        recovery.advance(later).unwrap();
        assert_eq!(recovery.round, 4);
        assert!(recovery.advance(later + Duration::from_secs(60)).is_err());
    }

    #[test]
    fn only_the_immediately_following_dial_can_advance_a_pending_recovery() {
        let mut recovery = Recovery::default();
        let mut msg = Letter {
            hints: Hints::default(),
            call: "same".into(),
            round: 1,
            note: Note::Dial,
        };
        assert!(!recovery.requested(&msg, false));
        assert!(recovery.requested(&msg, true));
        recovery.advance(Instant::now()).unwrap();
        for round in [0, 1, 3, u32::MAX] {
            msg.round = round;
            assert!(!recovery.requested(&msg, false));
            assert!(!recovery.requested(&msg, true));
        }
        msg.round = 2;
        for note in [Note::End, Note::Busy, Note::Offer(String::new())] {
            msg.note = note;
            assert!(!recovery.requested(&msg, false));
            assert!(!recovery.requested(&msg, true));
        }
        msg.note = Note::Dial;
        assert!(recovery.requested(&msg, false));
        recovery.presented();
        assert!(!recovery.requested(&msg, false));
        assert!(recovery.requested(&msg, true));
    }
}
