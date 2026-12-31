//! Transport bootstrap and authenticated channel. Only this session owns the peer.
use crate::{
    direct,
    model::{Options, Phase, Shared},
    native::{Event, Peer},
    protocol::{Lane, Message, Wire},
    stats::RttWindow,
};
use sha2::{Digest, Sha256};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const OFFLINE: &str = "网络连接中断，已撤销授权。请重新生成一次性邀请";

enum Deadline {
    Connection(Instant),
    Invitation(Instant),
}

impl Deadline {
    fn connecting(seconds: u64) -> Self {
        Self::Connection(Instant::now() + Duration::from_secs(seconds))
    }

    fn error(&self, now: Instant, connection: &'static str) -> Option<&'static str> {
        match *self {
            Self::Invitation(at) if now >= at => Some(iris_wan::EXPIRED),
            Self::Connection(at) if now >= at => Some(connection),
            _ => None,
        }
    }
}

// MiniRTC's JoinFailureStatus also maps throttling, unauthenticated joins
// and unknown rejections to Failed (4). Never treat those as ICE failures.
fn interrupted(code: i32, id: &str, expected: Option<&str>, ice_started: bool) -> bool {
    match code {
        3 | 4 => ice_started && (id.is_empty() || expected.is_none_or(|peer| peer == id)),
        // A previous host may disappear just as its one-use offer arrives.
        // Only NoSuchTransmissionId / RemoteUnavailable for that exact target
        // are transient. IncorrectPassword (6) always terminates the call.
        7 | 8 => !ice_started && !id.is_empty() && expected == Some(id),
        _ => false,
    }
}

// KCP data and the DTLS connected notification use different callbacks.
// Keep only the short, ordered prelude. Never select a peer from a data
// packet or deliver anything until the connection has identified its peer.
#[derive(Default)]
struct Prelude(Vec<(String, Vec<u8>)>);

impl Prelude {
    fn push(&mut self, remote: String, bytes: Vec<u8>) -> Result<(), String> {
        // The native callback also caps each packet at 32 KiB.
        if self.0.len() >= 16 || bytes.len() > 32768 {
            return Err("连接握手队列溢出，已断开".into());
        }
        self.0.push((remote, bytes));
        Ok(())
    }

    fn drain(
        &mut self,
        peer: &str,
        wire: &mut Wire,
        inbox: &mut Vec<Message>,
    ) -> Result<(), String> {
        for (remote, bytes) in self.0.drain(..) {
            if remote == peer {
                if let Some(msg) = wire.read(&bytes, Lane::Control)? {
                    inbox.push(msg);
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ice {
    Waiting,
    Starting,
    Gathering(Instant),
    Checking,
}

impl Ice {
    fn timeout_reason(self, relay_only: bool) -> &'static str {
        match (self, relay_only) {
            (Self::Waiting | Self::Starting, _) => "等待对方协商连接超时",
            (Self::Gathering(_), true) => "申请 TURN 中继地址超时",
            (Self::Gathering(_), false) => "获取可用网络地址超时",
            (Self::Checking, true) => "验证 TURN 中继线路超时",
            (Self::Checking, false) => "验证网络线路超时",
        }
    }

    // MiniRTC can emit Connecting twice, once when setting up the peer
    // and again when libnice starts checking the gathered candidates.
    fn progress(self, gathering: bool, now: Instant) -> Self {
        match (self, gathering) {
            (Self::Waiting, false) => Self::Starting,
            (Self::Waiting | Self::Starting, true) => Self::Gathering(now),
            (Self::Gathering(_), false) => Self::Checking,
            _ => self,
        }
    }
}

/// A single viewer's WSS login while its paired host creates an invitation.
/// This cannot join a room, acquire the device key or publish media.
pub struct ViewerLogin {
    peer: Peer,
    assigned: Option<String>,
    device: String,
    server: String,
    relay: bool,
    hardware: bool,
    text: bool,
}

impl ViewerLogin {
    pub fn start(o: &Options) -> Result<Self, String> {
        if o.host()
            || !o.identity
            || !iris_protocol::valid_peer_id(&o.expected_peer)
            || !o.invite.is_empty()
            || iris_wan::endpoint(&o.server)? != o.server
        {
            return Err("设备呼叫参数无效".into());
        }
        let peer = Peer::new(&o.server, false, o.hardware, o.text(), o.relay)?;
        peer.login()?;
        Ok(Self {
            peer,
            assigned: None,
            device: o.expected_peer.clone(),
            server: o.server.clone(),
            relay: o.relay,
            hardware: o.hardware,
            text: o.text(),
        })
    }

    // Drain only signaling notifications while waiting for the signed offer.
    // A reconnect invalidates an earlier success. Never join from this path.
    pub fn poll(&mut self) -> Result<(), String> {
        if !self.peer.healthy() {
            return Err("原生事件队列溢出，已断开".into());
        }
        for event in self.peer.events.try_iter().take(512) {
            match event {
                Event::Signal(0 | 4 | 7, _) => self.assigned = None,
                Event::Signal(1, id) => self.assigned = Some(id),
                Event::Signal(6, _) => return Err("信令服务器证书验证失败".into()),
                Event::Signal(_, _) => return Err("无法连接 WSS 信令服务器".into()),
                _ => return Err("收到未请求的连接事件".into()),
            }
        }
        Ok(())
    }

    fn finish(mut self, o: &Options) -> Result<(Peer, Option<String>), String> {
        if o.host()
            || !o.identity
            || o.server != self.server
            || o.expected_peer != self.device
            || o.relay != self.relay
            || o.hardware != self.hardware
            || o.text() != self.text
        {
            return Err("呼叫目标或连接设置已变更".into());
        }
        self.poll()?;
        Ok((self.peer, self.assigned))
    }
}

pub struct Transport {
    pub peer: Peer,
    pub remote: String,
    pub wire: Wire,
    link: Option<iris_lan::Link>,
    host: bool,
    status: Shared,
    target: Option<String>,
    login_id: Option<String>,
    require_relay: bool,
    prelude: Prelude,
    ice: Ice,
    connected: bool,
    secure: bool,
    latency: RttWindow,
    text_path: Option<(Instant, bool)>,
    interrupted: bool,
    private_invite: Option<String>,
    paired_host: bool,
    deadline: Deadline,
}
impl Transport {
    pub fn new(
        o: &Options,
        status: Shared,
        stop: &AtomicBool,
        identity: Option<iris_protocol::DeviceKey>,
    ) -> Result<Self, String> {
        Self::open(o, status, stop, identity, None)
    }

    pub fn open(
        o: &Options,
        status: Shared,
        stop: &AtomicBool,
        identity: Option<iris_protocol::DeviceKey>,
        login: Option<ViewerLogin>,
    ) -> Result<Self, String> {
        status.lock().unwrap().reset_media();
        let host = o.host();
        if o.identity != identity.is_some() {
            return Err("无法使用本机设备身份".into());
        }
        if stop.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        let (link, target, key) = if o.server.is_empty() {
            let link = if host {
                let listener = iris_lan::Listener::bind(iris_lan::local_ip()?)?;
                status
                    .lock()
                    .unwrap()
                    .wait_for_invite(listener.invite(), listener.expires_at());
                let link = listener.accept(stop)?;
                status
                    .lock()
                    .unwrap()
                    .set(Phase::Connecting, "共享码已使用，正在建立加密连接");
                link
            } else {
                iris_lan::connect(&o.invite, stop)?
            };
            let key = Sha256::digest(link.session().as_bytes()).into();
            (Some(link), None, key)
        } else if host {
            (None, None, rand::random())
        } else {
            let (code, key) = Wire::split(&o.invite)?;
            (None, Some(iris_wan::target(code)?), key)
        };
        if stop.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        let preconnected = login.is_some();
        let (peer, assigned) = match login {
            Some(login) => login.finish(o)?,
            None => (
                Peer::new(&o.server, host, o.hardware, o.text(), o.relay)?,
                None,
            ),
        };
        {
            let mut s = status.lock().unwrap();
            if host && link.is_none() && o.expected_peer.is_empty() {
                // Keep the manual host in the share card until the server
                // returns its one-time code. No peer is connecting yet.
                s.set(Phase::Starting, "正在生成共享码");
            } else {
                s.set(Phase::Connecting, "正在建立加密连接");
            }
            if let Some(l) = &link {
                s.peer = l.remote();
            }
        }
        if let Some(l) = &link {
            peer.direct(&l.session(), &l.local(), &l.remote(), !host)?;
        } else if !preconnected {
            peer.login()?
        }
        let mut transport = Self {
            peer,
            remote: String::new(),
            wire: Wire::new(host, key).with_identity(identity, &o.expected_peer)?,
            link,
            host,
            status,
            target,
            login_id: None,
            require_relay: o.relay,
            prelude: Prelude::default(),
            ice: Ice::Waiting,
            connected: false,
            secure: false,
            latency: RttWindow::default(),
            text_path: None,
            interrupted: false,
            private_invite: None,
            paired_host: host && !o.expected_peer.is_empty(),
            deadline: Deadline::connecting(45),
        };
        if let Some(id) = assigned {
            if stop.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            transport.login(1, &id)?;
        }
        Ok(transport)
    }

    /// Both the per-transport deadline and the shorter paired-call deadline
    /// can expire. Describe the last observed phase, never a guessed cause,
    /// remote ID, private server URL or one-time invitation.
    pub fn timeout_reason(&self) -> &'static str {
        if self.connected {
            "确认媒体加密状态超时"
        } else if self.link.is_some() {
            "局域网连接协商超时"
        } else if self.login_id.is_none() {
            "登录信令服务器超时"
        } else {
            self.ice.timeout_reason(self.require_relay)
        }
    }

    /// A network interruption is distinct from authentication, peer rejection,
    /// a deliberate close, or a protocol error. The call owns the retry policy.
    pub fn interrupted(&self) -> bool {
        self.interrupted
    }

    /// The WSS peer has started ICE but has never opened a media channel.
    pub fn checking_ice(&self) -> bool {
        self.login_id.is_some() && !matches!(self.ice, Ice::Waiting) && !self.connected
    }

    /// Some TURN/TCP sockets disappear without an ICE failure callback.
    /// Once the candidate checklist starts, leave its timers alone.
    pub fn gathering_stalled(&self) -> bool {
        self.checking_ice()
            && matches!(self.ice, Ice::Gathering(t) if t.elapsed() >= Duration::from_secs(12))
    }

    pub fn take_private_invite(&mut self) -> Option<String> {
        self.private_invite.take()
    }

    pub fn resume(&self) -> Result<(), String> {
        if self.link.is_none() {
            self.peer.resume()?
        }
        Ok(())
    }
    pub fn ready(&self) -> bool {
        self.connected && self.secure
    }
    /// Some(true) uses the smaller relay budget. Never infer good conditions
    /// from stale stats, a requested route or an older native bridge.
    pub fn text_relay(&self, now: Instant) -> Option<bool> {
        let (at, relay) = self.text_path?;
        (now.saturating_duration_since(at) < Duration::from_secs(2)).then_some(relay)
    }
    pub fn send(&mut self, m: Message) -> Result<(), String> {
        self.wire.enqueue(m)
    }
    pub fn goodbye(&mut self) {
        self.close_with(None);
    }

    pub fn close_with(&mut self, reason: Option<iris_protocol::EndReason>) {
        // Never drain stale inputs after the local user has revoked access.
        self.wire.cancel();
        if self
            .send(reason.map_or(Message::Bye, Message::End))
            .is_err()
            || self.flush().is_err()
            || reason.is_none()
        {
            return;
        }
        // A typed close is negotiated only with newer desktop viewers.
        // Give their Bye a bounded trip back before destroying the signaling
        // socket. No queued input or clipboard action is ever dispatched here.
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline {
            let timeout = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(15));
            match self.peer.events.recv_timeout(timeout) {
                Ok(Event::Data {
                    remote,
                    lane: Lane::Control,
                    bytes,
                }) if remote == self.remote => match self.wire.read(&bytes, Lane::Control) {
                    Ok(Some(Message::Bye)) | Err(_) => break,
                    _ => {}
                },
                Ok(Event::Failed | Event::Connection(3.., _)) => break,
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
            if self.flush().is_err() {
                break;
            }
        }
    }
    pub fn flush(&mut self) -> Result<(), String> {
        self.wire
            .flush(|bytes, lane| self.peer.send(&self.remote, bytes, lane))
    }
    fn login(&mut self, code: i32, id: &str) -> Result<(), String> {
        if code == 1 {
            self.status.lock().unwrap().reconnecting = false;
        }
        match code {
            1 if self.login_id.is_none() => {
                self.login_id = Some(id.to_owned());
                if self.host {
                    self.peer.issue(id)?
                } else {
                    self.peer.join(self.target.as_deref().ok_or(OFFLINE)?)?
                }
            }
            1 => {
                if self.login_id.as_deref() != Some(id) {
                    return Err("重连后设备身份已变化，请重新邀请".into());
                }
                if self.ready() {
                    self.status.lock().unwrap().message = "信令已恢复，媒体连接保持加密".into()
                }
            }
            0 => {}
            4 | 7 => {
                let mut status = self.status.lock().unwrap();
                status.reconnecting = true;
                status.message = "信令重连中，正在检查媒体连接".into();
            }
            6 => return Err("信令服务器证书验证失败".into()),
            _ => return Err("无法连接 WSS 信令服务器".into()),
        }
        Ok(())
    }
    fn connected(&mut self, id: String) -> Result<(), String> {
        if id.is_empty()
            || id.len() > 128
            || id.contains('@')
            || (!self.remote.is_empty() && self.remote != id)
        {
            return Err("远端身份发生变化".into());
        }
        if let Some(target) = &self.target {
            if target.split('@').next() != Some(id.as_str()) {
                return Err("接入的设备与邀请不匹配".into());
            }
        }
        if !self.connected {
            self.connected = true;
            self.remote = id;
            let mut s = self.status.lock().unwrap();
            if self.link.is_none() {
                s.peer = self.remote.clone();
            }
            s.set(Phase::Connecting, "正在确认媒体加密状态");
            self.deadline = Deadline::connecting(15);
        }
        Ok(())
    }
    pub fn poll(&mut self) -> Result<Vec<Message>, String> {
        self.poll_events().inspect_err(|_| {
            self.status.lock().unwrap().reset_media();
        })
    }

    fn poll_events(&mut self) -> Result<Vec<Message>, String> {
        if !self.peer.healthy() {
            return Err("原生事件队列溢出，已断开".into());
        }
        if !self.ready() {
            if let Some(reason) = self.deadline.error(Instant::now(), self.timeout_reason()) {
                self.interrupted = matches!(self.deadline, Deadline::Connection(_))
                    && self.login_id.is_some()
                    && !self.connected;
                return Err(reason.into());
            }
        }
        let mut inbox = Vec::new();
        for _ in 0..128 {
            let Ok(event) = self.peer.events.try_recv() else {
                break;
            };
            match event {
                Event::Failed => return Err("直连协商失败".into()),
                Event::Signal(code, id) => self.login(code, &id)?,
                Event::Message(msg) if self.host && !self.connected => {
                    match self.peer.receive(&msg)? {
                        Some(iris_wan::InviteUpdate::Issued { invite, expires }) => {
                            let issued = self.wire.invitation(&invite);
                            if self.paired_host {
                                self.private_invite = Some(issued);
                                self.deadline = Deadline::connecting(35);
                            } else {
                                self.status.lock().unwrap().wait_for_invite(issued, expires);
                                self.deadline = Deadline::Invitation(expires);
                            }
                        }
                        Some(iris_wan::InviteUpdate::Used) if !self.paired_host => {
                            // A consumed code cannot expire while ICE is still negotiating.
                            self.status
                                .lock()
                                .unwrap()
                                .set(Phase::Connecting, "共享码已使用，正在建立加密连接");
                            self.deadline = Deadline::connecting(45);
                        }
                        _ => {}
                    }
                }
                Event::Outbound(msg) => {
                    let link = self.link.as_mut().ok_or(OFFLINE)?;
                    link.send(&direct::translate(&msg, &link.session(), !self.host)?)?;
                }
                Event::Connection(1, id) => {
                    self.connected(id)?;
                    self.prelude
                        .drain(&self.remote, &mut self.wire, &mut inbox)?;
                }
                Event::Connection(code @ (0 | 2), _) => {
                    self.ice = self.ice.progress(code == 2, Instant::now());
                }
                Event::Connection(code, ref id) => {
                    let expected = if self.connected {
                        Some(self.remote.as_str())
                    } else {
                        self.target
                            .as_deref()
                            .and_then(|t| t.split_once('@'))
                            .map(|(id, _)| id)
                    };
                    if inbox.iter().any(|msg| msg.end_reason().is_some()) {
                        return Ok(inbox);
                    }
                    self.interrupted = self.login_id.is_some()
                        && interrupted(
                            code,
                            id,
                            expected,
                            self.connected || !matches!(self.ice, Ice::Waiting),
                        );
                    return Err(match code {
                        6..=8 => "邀请无效或设备离线，请重新邀请",
                        9 => "TURN 不可用，请检查自托管中继配置",
                        _ => OFFLINE,
                    }
                    .into());
                }
                Event::Stats {
                    remote,
                    relay,
                    secure,
                    file_stream,
                    text_path,
                    path_detail,
                    rtt,
                    backend,
                    codec,
                } if self.connected && remote == self.remote => {
                    if self.require_relay && !relay {
                        return Err("当前连接未使用指定的 TURN 中继".into());
                    }
                    if self.secure && !secure {
                        return Err("加密状态异常，已断开".into());
                    }
                    if !secure {
                        continue;
                    }
                    self.text_path = text_path.then(|| (Instant::now(), relay));
                    let mut s = self.status.lock().unwrap();
                    if !self.secure {
                        if file_stream {
                            self.wire.enable_file_stream();
                        }
                        self.secure = true;
                        s.message = "加密通道已建立，等待对方确认".into();
                    }
                    self.latency.observe(&mut s, relay, path_detail, rtt);
                    // A selected-pair change can report only the route, without timings.
                    if let Some(timing) = codec {
                        s.video_timing.codec = *timing;
                    }
                    if !backend.is_empty() {
                        s.hardware = backend
                    }
                }
                Event::Data {
                    remote,
                    lane: Lane::Control,
                    bytes,
                } if !self.connected => {
                    self.prelude.push(remote, bytes)?;
                }
                // Connected is emitted only after DTLS is ready. The first signed
                // request can precede the receiver's first network stats sample.
                Event::Data {
                    remote,
                    lane,
                    bytes,
                } if self.connected && remote == self.remote => {
                    if let Some(msg) = self.wire.read(&bytes, lane)? {
                        let ended = msg.end_reason().is_some();
                        inbox.push(msg);
                        if ended {
                            // A teardown callback in this batch must not turn a
                            // verified shutdown into a spurious reconnect.
                            return Ok(inbox);
                        }
                    }
                }
                _ => {}
            }
        }
        // Process authenticated end messages already queued by MiniRTC
        // before interpreting a simultaneous LAN signaling EOF as failure.
        if let Some(link) = &mut self.link {
            for _ in 0..32 {
                let Some(msg) = link.poll()? else { break };
                self.peer.signal(&msg)?;
            }
        }
        Ok(inbox)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Quality, Role};
    use crate::native::Frame;
    use std::{sync::Arc, thread};

    #[test]
    fn failed_negotiation_cannot_display_the_previous_media_path() {
        let status = Shared::default();
        RttWindow::default().observe(&mut status.lock().unwrap(), false, "IPv6", 12);
        let mut o = options(true, String::new(), "", false);
        o.identity = true;
        assert!(Transport::new(&o, status.clone(), &AtomicBool::new(false), None).is_err());
        let snapshot = status.lock().unwrap();
        assert!(snapshot.route.is_empty() && snapshot.path_detail.is_empty());
        assert_eq!(snapshot.link_stats.samples, 0);
        assert_eq!(snapshot.rtt, -1);
    }

    #[test]
    fn new_attempt_clears_all_video_stages_before_login() {
        let state = Shared::default();
        {
            let mut previous = state.lock().unwrap();
            previous.video_timing.codec.encode.samples = 17;
            previous.video_timing.capture.samples = 19;
            previous.video_timing.present.samples = 11;
        }
        // Wire::split rejects this locally, before peer creation or network I/O.
        let viewer = options(false, "no-key".into(), "wss://unused.invalid", false);
        assert!(Transport::new(&viewer, state.clone(), &AtomicBool::new(false), None).is_err());
        let current = state.lock().unwrap();
        assert_eq!(current.video_timing.capture.samples, 0);
        assert_eq!(current.video_timing.codec.encode.samples, 0);
        assert_eq!(current.video_timing.present.samples, 0);
    }

    #[test]
    fn unused_code_expiry_is_not_a_network_timeout() {
        let expires = Instant::now() + Duration::from_secs(600);
        let waiting = Deadline::Invitation(expires);
        let detail = Ice::Checking.timeout_reason(true);
        assert_eq!(
            waiting.error(expires - Duration::from_secs(300), detail),
            None
        );
        assert_eq!(waiting.error(expires, detail), Some(iris_wan::EXPIRED));
        assert_eq!(
            Deadline::Connection(expires).error(expires, detail),
            Some(detail)
        );
    }

    #[test]
    fn early_request_precedes_the_next_reliable_packet() -> Result<(), String> {
        let mut viewer = Wire::new(false, [1; 32]);
        let mut host = Wire::new(true, [1; 32]);
        viewer.enqueue(Message::request(false, false, 123456))?;
        viewer.enqueue(Message::Alive)?;
        let mut packets = Vec::new();
        viewer.flush(|packet, _| {
            packets.push(packet.to_vec());
            Ok(true)
        })?;

        let mut early = Prelude::default();
        early.push("other".into(), vec![0])?;
        early.push("viewer".into(), packets[0].clone())?;
        let mut inbox = Vec::new();
        early.drain("viewer", &mut host, &mut inbox)?;
        assert!(matches!(
            inbox.as_slice(),
            [Message::Request {
                check: 123456,
                nonce: Some(_),
                ..
            }]
        ));
        assert_eq!(host.read(&packets[1], Lane::Control)?, Some(Message::Alive));
        assert!(early.0.is_empty());

        // No relaxed sequencing and no bypass for unauthenticated data.
        let mut fresh = Wire::new(true, [1; 32]);
        assert!(fresh.read(&packets[1], Lane::Control).is_err());
        early.push("viewer".into(), vec![0; 64])?;
        assert!(early.drain("viewer", &mut fresh, &mut inbox).is_err());
        Ok(())
    }

    #[test]
    fn early_handshake_is_bounded() {
        let mut early = Prelude::default();
        assert!(early.push("peer".into(), vec![0; 32769]).is_err());
        for _ in 0..16 {
            early.push("peer".into(), vec![0; 64]).unwrap();
        }
        assert!(early.push("peer".into(), vec![0; 64]).is_err());
    }

    fn options(host: bool, invite: String, server: &str, relay: bool) -> Options {
        Options {
            role: if host { Role::Host } else { Role::Viewer },
            invite,
            identity: false,
            expected_peer: String::new(),
            server: server.into(),
            quality: Quality::Text,
            hardware: true,
            relay,
            pixel_perfect: false,
            clipboard: false,
        }
    }
    #[test]
    #[ignore = "uses the selected private LAN interface for one local invitation"]
    fn encrypted_lan_roundtrip() -> Result<(), String> {
        roundtrip("", false, Scene::Solid)
    }

    #[test]
    #[ignore = "requires IRIS_WSS_URL of a dedicated test server"]
    fn wss_roundtrip() -> Result<(), String> {
        let url = std::env::var("IRIS_WSS_URL").map_err(|_| "missing IRIS_WSS_URL")?;
        roundtrip(
            &iris_wan::endpoint(&url)?,
            std::env::var_os("IRIS_FORCE_TURN").is_some(),
            Scene::Solid,
        )
    }

    #[test]
    #[ignore = "local dense desktop through private LAN or the isolated WSS fixture"]
    fn dense_desktop_roundtrip() -> Result<(), String> {
        let server = std::env::var("IRIS_WSS_URL")
            .ok()
            .map(|url| iris_wan::endpoint(&url))
            .transpose()?
            .unwrap_or_default();
        roundtrip(
            &server,
            std::env::var_os("IRIS_FORCE_TURN").is_some(),
            Scene::Dense,
        )
    }

    #[derive(Clone, Copy)]
    enum Scene {
        Solid,
        Dense,
    }

    impl Scene {
        fn frame(self) -> Frame {
            let (width, height) = match self {
                Self::Solid => (640, 384),
                Self::Dense => (1920, 1080),
            };
            let mut pixels = vec![128; width * height * 3 / 2];
            pixels[..width * height].fill(220);
            if matches!(self, Self::Dense) {
                // One-pixel strokes make a large IDR without requiring a font or real desktop.
                for y in 40..height - 32 {
                    for x in 32..width - 64 {
                        let (i, j) = (x % 68, y % 33);
                        if i < 48
                            && j < 15
                            && i % 8 != 0
                            && (i % 8 == 1 || j == 1 || j == 6 || (j + i) % 13 == 2)
                        {
                            pixels[y * width + x] = 55;
                        }
                    }
                }
            }
            Frame {
                width: width as i32,
                height: height as i32,
                bytes: pixels.into(),
            }
        }
    }

    #[test]
    #[ignore = "requires an isolated WSS server with a mismatched certificate"]
    fn wss_wrong_hostname() -> Result<(), String> {
        let url = std::env::var("IRIS_WSS_URL").map_err(|_| "missing IRIS_WSS_URL")?;
        let peer = Peer::new(&iris_wan::endpoint(&url)?, true, false, true, false)?;
        peer.login()?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(12) {
            if let Ok(Event::Signal(code, _)) = peer.events.recv_timeout(Duration::from_millis(100))
            {
                if code == 1 {
                    return Err("mismatched hostname accepted".into());
                }
                if code == 6 {
                    return Ok(());
                }
            }
        }
        Err("expected explicit TLS certificate error".into())
    }

    fn roundtrip(server: &str, relay: bool, scene: Scene) -> Result<(), String> {
        let host_options = options(true, String::new(), server, relay);
        let halt = Arc::new(AtomicBool::new(false));
        let flag = halt.clone();
        let state = Shared::default();
        let host_state = state.clone();
        let start = Instant::now();
        let deadline = start + Duration::from_secs(35);
        let host = thread::spawn(move || -> Result<(), String> {
            let mut t = Transport::new(&host_options, host_state, &flag, None)?;
            let mut authorized = false;
            let mut presented = false;
            let mut next = start;
            let frame = scene.frame();
            while Instant::now() < deadline {
                for msg in t.poll()? {
                    match msg {
                        Message::Request {
                            clipboard: false,
                            check: 123456,
                            ..
                        } => {
                            assert!(!authorized);
                            t.peer.text_quality(&t.remote)?;
                            t.send(Message::grant(false, false, 42))?;
                            authorized = true;
                        }
                        Message::Presented(42) if authorized && !presented => presented = true,
                        Message::Decoded(42, w, h) if presented && w > 0 && h > 0 => return Ok(()),
                        _ => return Err("unexpected message".into()),
                    }
                }
                if t.ready() && authorized {
                    t.flush()?;
                    if Instant::now() >= next {
                        t.peer.frame(&t.remote, &frame)?;
                        next = Instant::now() + Duration::from_millis(35);
                    }
                }
                thread::sleep(Duration::from_millis(4))
            }
            Err("no presentation acknowledgement and decoder size".into())
        });
        let invite = loop {
            let value = state.lock().unwrap().invite.clone();
            if !value.is_empty() {
                break value;
            }
            if host.is_finished() {
                return host.join().unwrap();
            }
            if start.elapsed() > Duration::from_secs(15) {
                halt.store(true, Ordering::Release);
                return Err("listener timeout".into());
            }
            thread::sleep(Duration::from_millis(10));
        };
        let viewer = Shared::default();
        let mut t = Transport::new(
            &options(false, invite, server, relay),
            viewer.clone(),
            &halt,
            None,
        )?;
        let mut requested = false;
        let mut shown = false;
        while Instant::now() < deadline && !host.is_finished() {
            for msg in t.poll()? {
                if let Message::Grant {
                    control: false,
                    clipboard: false,
                    screen: 42,
                    report_size: true,
                    ..
                } = msg
                {
                    t.peer.accept_frames(&t.remote);
                } else {
                    return Err("expected view-only grant".into());
                }
            }
            if t.ready() && !requested {
                t.send(Message::request(true, false, 123456))?;
                requested = true;
            }
            if !shown {
                if let Some(frame) = t.peer.take() {
                    assert!(frame.bytes[32] > 165);
                    match scene {
                        Scene::Solid => assert_eq!((frame.width, frame.height), (640, 384)),
                        Scene::Dense => {
                            assert!(frame.width >= 300 && frame.height >= 168);
                            let luma = &frame.bytes[..(frame.width * frame.height) as usize];
                            assert!(luma.iter().any(|&value| value < 180));
                        }
                    }
                    t.send(Message::Presented(42))?;
                    t.send(Message::Decoded(42, frame.width, frame.height))?;
                    shown = true;
                    eprintln!("Encrypted invite to first frame: {:?}", start.elapsed());
                }
            }
            if t.ready() {
                t.flush()?
            }
            thread::sleep(Duration::from_millis(5));
        }
        host.join().unwrap()?;
        assert!(shown);
        for s in [state, viewer] {
            let s = s.lock().unwrap();
            assert!(s.invite.is_empty());
            assert_eq!(s.route, if relay { "TURN" } else { "P2P" });
            if relay {
                assert!(matches!(s.path_detail, "UDP" | "TCP" | "TLS"));
            } else {
                assert!(matches!(s.path_detail, "IPv4" | "IPv6"));
            }
            eprintln!("Media backend: {}, path: {}", s.hardware, s.path_detail);
        }
        Ok(())
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::{interrupted, Duration, Ice, Instant};

    #[test]
    fn timeout_distinguishes_address_gathering_from_pair_checks() {
        let now = Instant::now();
        let gathering = Ice::Waiting.progress(true, now);
        let checking = gathering.progress(false, now);
        for relay_only in [true, false] {
            let first = gathering.timeout_reason(relay_only);
            let second = checking.timeout_reason(relay_only);
            assert_ne!(first, second);
            assert_eq!(first.contains("TURN"), relay_only);
            assert_eq!(second.contains("TURN"), relay_only);
        }
    }

    #[test]
    fn repeated_gathering_neither_resets_the_timer_nor_reopens_the_checklist() {
        let now = Instant::now();
        let later = now + Duration::from_secs(12);
        let ice = Ice::Waiting.progress(false, now).progress(true, now);
        assert_eq!(ice.progress(true, later), Ice::Gathering(now));
        let checking = ice.progress(false, now);
        assert_eq!(checking.progress(true, later), Ice::Checking);
    }

    #[test]
    fn only_a_matching_stale_join_target_can_retry_before_ice() {
        let target = Some("host");
        for code in [7, 8] {
            assert!(interrupted(code, "host", target, false));
            assert!(!interrupted(code, "other", target, false));
            assert!(!interrupted(code, "", target, false));
            assert!(!interrupted(code, "host", None, false));
            assert!(!interrupted(code, "host", target, true));
        }
        for code in [3, 4] {
            assert!(!interrupted(code, "host", target, false));
            assert!(interrupted(code, "host", target, true));
            assert!(!interrupted(code, "other", target, true));
        }
        for code in [5, 6, 9, 99] {
            assert!(!interrupted(code, "host", target, false));
            assert!(!interrupted(code, "host", target, true));
        }
    }
}
