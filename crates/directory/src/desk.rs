//! Temporary assistance via a device number and a single-use, locally generated PIN.
//! Each authenticated socket owns its requests, reply channels and publications.
use super::{read, retry_delay, socket, write, Socket};
use futures_util::{stream::FuturesUnordered, SinkExt, StreamExt};
use iris_protocol::{valid_peer_id, DeviceKey, Wire};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{mpsc as std_mpsc, Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    sync::{mpsc, oneshot, Notify},
    time::{sleep_until, timeout, Instant, MissedTickBehavior},
};
use tokio_tungstenite::tungstenite::Message;

const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const LIFETIME: Duration = Duration::from_secs(300);
const RESOLVE: Duration = Duration::from_secs(10);
const OFFER: Duration = Duration::from_secs(45);
const CAPACITY: usize = 8;
const UNAVAILABLE: &str = "设备不可用或协助码已失效，请核对后重试";
const OFFLINE: &str = "暂时无法连接协助服务，请稍后重试";

fn valid_number(number: &str) -> bool {
    number.len() == 9 && number.bytes().all(|b| b.is_ascii_digit())
}

fn valid_pin(pin: &str) -> bool {
    pin.len() == 10 && pin.bytes().all(|b| ALPHABET.contains(&b))
}

fn valid_invite(invite: &str) -> bool {
    Wire::split(invite).is_ok_and(|(code, _)| iris_wan::target(code).is_ok())
}

// The public lookup digest must never be usable as the Noise PSK. Bind the
// secret to this attempt and require it in both directions (including the offer).
fn secret(number: &str, pin: &str, request: &str) -> [u8; 32] {
    Sha256::digest(format!("IrisDesk/desk/noise/v1/{number}/{pin}/{request}")).into()
}

fn digest(number: &str, pin: &str) -> String {
    hex::encode(Sha256::digest(format!(
        "IrisDesk/desk/pin/v1/{number}/{pin}"
    )))
}

#[derive(Default, Clone)]
pub struct Snapshot {
    pub number: String,
    pub pin: String,
    pub remaining: u64,
    pub connected: bool,
    pub failed: bool,
}

pub struct Reply {
    pub peer: String,
    pub invite: String,
}

/// Pairs a dial with the exact authenticated WebSocket that introduced it.
/// A later login (even with the same token) cannot confirm that invitation.
pub struct TrackedDial {
    request: String,
    started: Instant,
    pub reply: std_mpsc::Receiver<Result<Reply, String>>,
    socket: mpsc::WeakSender<Command>,
}

impl TrackedDial {
    /// A reconnect never restores the original dial's validity.
    pub fn connected(&self) -> bool {
        self.socket
            .upgrade()
            .is_some_and(|queue| !queue.is_closed())
    }

    /// Call only after presenting the first authenticated frame. Upgraded
    /// gateways confirm both endpoints on this exact dial. Older gateways
    /// can only prove transport liveness during their pairing window.
    pub fn confirm(&self, peer: &str) -> Option<std_mpsc::Receiver<()>> {
        if !valid_peer_id(peer) {
            return None;
        }
        let (receipt, received) = std_mpsc::channel();
        self.socket
            .upgrade()?
            .try_send(Command::Confirm {
                request: self.request.clone(),
                started: self.started,
                peer: peer.to_owned(),
                receipt,
            })
            .ok()?;
        Some(received)
    }
}

/// Dropping this handle without an offer sends a refusal to the waiting viewer.
pub struct Incoming {
    pub peer: String,
    reply: oneshot::Sender<String>,
}

impl Incoming {
    pub fn offer(self, invite: String) -> Result<(), String> {
        if !valid_invite(&invite) {
            return Err("一次性邀请无效，请重新发起共享".into());
        }
        self.reply.send(invite).map_err(|_| UNAVAILABLE.into())
    }
}

struct Code {
    pin: String,
    expires: Instant,
    confirmed: bool,
}

#[derive(Default)]
struct State {
    number: String,
    calls: Option<mpsc::Sender<Command>>,
    failed: bool,
    enabled: bool,
    code: Option<Code>,
    paired: Option<String>,
}

impl State {
    fn current(&self) -> Option<&Code> {
        self.code
            .as_ref()
            .filter(|c| c.confirmed && c.expires > Instant::now())
    }

    // There is at most one unacknowledged publish on the socket. A UI change
    // clears even an unconfirmed code, so a late ack can never resurrect it.
    fn publication(&mut self, published: bool) -> Option<String> {
        if !self.enabled {
            return published.then(String::new);
        }
        if self.current().is_some() {
            return None;
        }
        let pin: String = (0..10)
            .map(|_| ALPHABET[rand::random_range(0..ALPHABET.len())] as char)
            .collect();
        let hash = digest(&self.number, &pin);
        self.code = Some(Code {
            pin,
            expires: Instant::now() + LIFETIME,
            confirmed: false,
        });
        Some(hash)
    }

    fn consume(&mut self, request: &str, packet: Option<Packet>) -> bool {
        // The gateway consumes the publication before forwarding even a
        // malformed dial. Retire that generation locally on rejection too.
        let Some(code) = self.code.take_if(|c| c.confirmed) else {
            return false;
        };
        let Some(Packet::DeskDialV1 {
            request: id,
            number,
            pin,
        }) = packet
        else {
            return false;
        };
        code.expires > Instant::now()
            && id == request
            && number == self.number
            && bool::from(code.pin.as_bytes().ct_eq(pin.as_bytes()))
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Notify,
    retry: Notify,
}

impl Shared {
    async fn backoff(&self, failures: u32) {
        // Register before exposing the failure. A manual retry shortens only
        // this delay and still respects the usual minimum urgent retry interval.
        let retry = self.retry.notified();
        let earliest = Instant::now() + retry_delay(0, true);
        {
            let mut state = self.state.lock().unwrap();
            state.failed = true;
            state.calls = None;
            state.paired = None;
            state.code = None;
        }
        if timeout(retry_delay(failures, false), retry).await.is_ok() {
            sleep_until(earliest).await;
        }
    }
}

pub struct Desk {
    shared: Arc<Shared>,
    // Dropping the sender cancels even an in-progress connection or write.
    _shutdown: oneshot::Sender<()>,
}

impl Desk {
    pub fn connect(
        base: &str,
        key: DeviceKey,
        ready: impl Fn(&str) -> bool + Send + 'static,
        incoming: impl Fn(Incoming) + Send + 'static,
    ) -> Result<Self, String> {
        let base = super::endpoint(base)?;
        if base["wss://".len()..].contains('/') || base.len() + "/d/".len() + 64 > 250 {
            return Err("请填写不含路径的协助服务地址".into());
        }
        Self::start(base, key, ready, incoming)
    }

    fn start(
        base: String,
        key: DeviceKey,
        ready: impl Fn(&str) -> bool + Send + 'static,
        incoming: impl Fn(Incoming) + Send + 'static,
    ) -> Result<Self, String> {
        let shared = Arc::<Shared>::default();
        let (shutdown, closed) = oneshot::channel();
        let mut worker = Worker {
            key,
            shared: shared.clone(),
            ready: Box::new(ready),
            incoming: Box::new(incoming),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| OFFLINE)?;
        std::thread::Builder::new()
            .name("iris-desk".into())
            .spawn(move || {
                runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = closed => (),
                        _ = worker.drive(&base) => (),
                    }
                });
                runtime.shutdown_background();
            })
            .map_err(|_| OFFLINE)?;
        Ok(Self {
            shared,
            _shutdown: shutdown,
        })
    }

    pub fn enabled(&self, enabled: bool) {
        let mut state = self.shared.state.lock().unwrap();
        if state.enabled != enabled {
            state.enabled = enabled;
            state.code = None;
            self.shared.changed.notify_one();
        }
    }

    /// Confirm only after this endpoint displayed its first authenticated frame.
    /// This cannot enable unattended access to either desktop.
    pub fn paired(&self, peer: &str) {
        let mut state = self.shared.state.lock().unwrap();
        if state.calls.is_some() && valid_peer_id(peer) {
            state.paired = Some(peer.to_owned());
            self.shared.changed.notify_one();
        }
    }

    pub fn rotate(&self) {
        self.shared.state.lock().unwrap().code = None;
        self.shared.changed.notify_one();
    }

    /// Wake an existing backoff without queuing permits across login attempts.
    pub fn retry(&self) {
        self.shared.retry.notify_waiters();
    }

    pub fn snapshot(&self) -> Snapshot {
        let state = self.shared.state.lock().unwrap();
        let mut snapshot = Snapshot {
            number: state.number.clone(),
            connected: state.calls.is_some(),
            failed: state.failed,
            ..Snapshot::default()
        };
        if let Some(code) = state.current() {
            snapshot.remaining = code
                .expires
                .saturating_duration_since(Instant::now())
                .as_millis()
                .div_ceil(1000) as u64;
            if snapshot.remaining > 0 {
                snapshot.pin.clone_from(&code.pin);
            }
        }
        snapshot
    }

    pub fn dial(
        &self,
        number: &str,
        pin: &str,
    ) -> Result<std_mpsc::Receiver<Result<Reply, String>>, String> {
        Ok(self.dial_tracked(number, pin)?.reply)
    }

    /// Like dial, with a connection-bound confirmation for viewers that
    /// want to save their private route after presentation.
    pub fn dial_tracked(&self, number: &str, pin: &str) -> Result<TrackedDial, String> {
        let pin = pin.to_ascii_uppercase();
        if !valid_number(number) || !valid_pin(&pin) {
            return Err("请输入 9 位设备号和 10 位协助码".into());
        }
        let state = self.shared.state.lock().unwrap();
        let calls = state.calls.as_ref().ok_or(OFFLINE)?;
        if number == state.number {
            return Err("不能连接本机".into());
        }
        let (reply, receive) = std_mpsc::channel();
        let request = hex::encode(rand::random::<[u8; 16]>());
        let started = Instant::now();
        calls
            .try_send(Command::Dial(
                request.clone(),
                Call {
                    stage: Stage::Resolve {
                        number: number.into(),
                        pin,
                    },
                    until: Instant::now() + RESOLVE,
                    reply: Some(reply),
                },
            ))
            .map_err(|_| OFFLINE)?;
        Ok(TrackedDial {
            request,
            started,
            reply: receive,
            socket: calls.downgrade(),
        })
    }
}

enum Command {
    Dial(String, Call),
    Confirm {
        request: String,
        started: Instant,
        peer: String,
        receipt: std_mpsc::Sender<()>,
    },
}

enum Stage {
    Resolve { number: String, pin: String },
    Offer { peer: String, secret: [u8; 32] },
}

struct Call {
    stage: Stage,
    until: Instant,
    reply: Option<std_mpsc::Sender<Result<Reply, String>>>,
}

impl Drop for Call {
    fn drop(&mut self) {
        // Explicitly fail all unresolved calls, including those still queued
        // at disconnect. A reconnect creates an entirely new queue.
        if let Some(tx) = self.reply.take() {
            let _ = tx.send(Err(UNAVAILABLE.into()));
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    Ready {
        number: String,
        token: String,
        #[serde(default)]
        pair_receipt: bool,
    },
    PairConfirmed {
        request: String,
    },
    Published {
        digest: String,
    },
    Resolved {
        request: String,
        peer: String,
    },
    Failed {
        request: String,
    },
    Dial {
        request: String,
        peer: String,
        body: String,
    },
    Offer {
        request: String,
        peer: String,
        body: String,
    },
}

// Noise K binds the sender and recipient device keys in its prologue.
// The encrypted packet also binds the operation, protocol version and request.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Packet {
    DeskDialV1 {
        request: String,
        number: String,
        pin: String,
    },
    DeskOfferV1 {
        request: String,
        invite: String,
    },
}

impl Packet {
    fn seal(&self, key: &DeviceKey, peer: &str, psk: &[u8; 32]) -> Option<String> {
        key.seal_introduction(peer, &serde_json::to_vec(self).ok()?, psk)
    }

    fn open(key: &DeviceKey, peer: &str, body: &str, psk: &[u8; 32]) -> Option<Self> {
        serde_json::from_slice(&key.open_introduction(peer, body, psk)?).ok()
    }
}

struct Worker {
    key: DeviceKey,
    shared: Arc<Shared>,
    ready: Box<dyn Fn(&str) -> bool + Send>,
    incoming: Box<dyn Fn(Incoming) + Send>,
}

impl Worker {
    async fn login(&self, base: &str) -> Option<(Socket, String, bool)> {
        let (mut socket, nonce) = socket::connect(&format!("{base}/desk-v1")).await?;
        let signature = self.key.desk_signature(&nonce)?;
        write(
            &mut socket,
            json!({"type":"login","key":self.key.id(),"signature":signature}),
        )
        .await?;
        let Event::Ready {
            number,
            token,
            pair_receipt,
        } = read(&mut socket).await?
        else {
            return None;
        };
        if !valid_number(&number)
            || !valid_peer_id(&token)
            || !(self.ready)(&format!("{base}/d/{token}"))
        {
            return None;
        }
        Some((socket, number, pair_receipt))
    }

    async fn drive(&mut self, base: &str) {
        let mut failures = 0;
        loop {
            if let Ok(Some((socket, number, pair_receipt))) =
                timeout(RESOLVE, self.login(base)).await
            {
                failures = 0;
                let (calls, queue) = mpsc::channel(CAPACITY);
                {
                    let mut state = self.shared.state.lock().unwrap();
                    state.number = number;
                    state.calls = Some(calls);
                    state.failed = false;
                }
                self.pump(socket, queue, pair_receipt).await;
            }
            self.shared.backoff(failures).await;
            failures = (failures + 1).min(3);
        }
    }

    async fn pump(
        &self,
        mut socket: Socket,
        mut queue: mpsc::Receiver<Command>,
        pair_receipt: bool,
    ) -> Option<()> {
        let mut calls = HashMap::<String, Call>::new();
        let mut confirmation: Option<(String, std_mpsc::Sender<()>)> = None;
        let mut answers = FuturesUnordered::new();
        let mut published = false;
        let mut publishing = None;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut pong = Instant::now();
        let mut ping = Instant::now();
        loop {
            let paired = self.shared.state.lock().unwrap().paired.take();
            if let Some(peer) = paired {
                write(&mut socket, json!({"type":"paired","peer":peer})).await?;
            }
            if publishing.is_none() {
                let next = self.shared.state.lock().unwrap().publication(published);
                if let Some(hash) = next {
                    write(&mut socket, json!({"type":"publish","digest":hash})).await?;
                    publishing = Some((hash, Instant::now() + RESOLVE));
                }
            }
            tokio::select! {
                _ = self.shared.changed.notified() => (),
                _ = tick.tick() => {
                    let now = Instant::now();
                    if pong.elapsed() > Duration::from_secs(15)
                        || publishing.as_ref().is_some_and(|(_, until)| *until <= now) {
                        return None;
                    }
                    calls.retain(|_, call| call.until > now);
                    if ping.elapsed() >= Duration::from_secs(6) {
                        timeout(Duration::from_secs(3), socket.send(Message::Ping(Vec::new().into())))
                            .await.ok()?.ok()?;
                        ping = now;
                    }
                }
                command = queue.recv() => {
                    let (request, call) = match command? {
                        Command::Dial(request, call) => (request, call),
                        Command::Confirm { request, started, peer, receipt } => {
                            if confirmation.is_some() { continue }
                            let expected = if pair_receipt {
                                write(&mut socket, json!({"type":"paired","peer":peer,"request":request})).await?;
                                request
                            } else {
                                // A legacy gateway silently ignores confirmations
                                // after 180s. Never save a route past that limit.
                                if started.elapsed() >= Duration::from_secs(180) { continue }
                                write(&mut socket, json!({"type":"paired","peer":peer})).await?;
                                let nonce = hex::encode(rand::random::<[u8; 16]>());
                                timeout(Duration::from_secs(3), socket.send(Message::Ping(nonce.as_bytes().to_vec().into())))
                                    .await.ok()?.ok()?;
                                nonce
                            };
                            confirmation = Some((expected, receipt));
                            continue;
                        }
                    };
                    if calls.len() >= CAPACITY || call.until <= Instant::now() { continue }
                    let Stage::Resolve { number, pin } = &call.stage else { continue };
                    write(&mut socket, json!({
                        "type":"resolve","number":number,"request":request,"digest":digest(number,pin)
                    })).await?;
                    calls.insert(request, call);
                }
                frame = socket.next() => {
                    let event = match frame?.ok()? {
                        Message::Pong(payload) => {
                            pong = Instant::now();
                            if !pair_receipt {
                                if let Some((_, tx)) = confirmation.take_if(|(id, _)| payload.as_ref() == id.as_bytes()) {
                                    let _ = tx.send(());
                                }
                            }
                            continue;
                        }
                        Message::Ping(_) => continue,
                        Message::Text(t) => serde_json::from_str::<Event>(&t).ok()?,
                        _ => return None,
                    };
                    match event {
                        Event::PairConfirmed { request } if pair_receipt => {
                            if let Some((_, tx)) = confirmation.take_if(|(id, _)| *id == request) {
                                let _ = tx.send(());
                            }
                        }
                        Event::Published { digest } => {
                            if publishing.take()?.0 != digest { return None }
                            published = !digest.is_empty();
                            if let Some(code) = &mut self.shared.state.lock().unwrap().code {
                                code.confirmed = true;
                            }
                        }
                        Event::Resolved { request, peer } => {
                            let Some(mut call) = calls.remove(&request) else { continue };
                            if call.until <= Instant::now() { continue }
                            let Stage::Resolve { number, pin } = &call.stage else { continue };
                            let psk = secret(number,pin,&request);
                            let Some(body) = (Packet::DeskDialV1 {
                                request: request.clone(), number: number.clone(), pin: pin.clone()
                            }).seal(&self.key, &peer, &psk) else { continue };
                            write(&mut socket, json!({"type":"dial","request":request,"body":body})).await?;
                            call.stage = Stage::Offer { peer, secret:psk };
                            call.until = Instant::now() + OFFER;
                            calls.insert(request, call);
                        }
                        Event::Failed { request } => { calls.remove(&request); }
                        Event::Offer { request, peer, body } => {
                            if let Some(call) = calls.remove(&request) {
                                call.complete(&self.key, request, peer, body);
                            }
                        }
                        Event::Dial { request, peer, body } => {
                            if request.len() != 32 || !request.bytes().all(|b| b.is_ascii_hexdigit()) {
                                return None;
                            }
                            let psk = {
                                let state = self.shared.state.lock().unwrap();
                                state.current().map(|c| secret(&state.number, &c.pin, &request))
                            };
                            let Some(psk) = psk else {
                                write(&mut socket, json!({"type":"offer","request":request,"body":""})).await?;
                                continue;
                            };
                            let packet = Packet::open(&self.key, &peer, &body, &psk);
                            let accepted = self.shared.state.lock().unwrap().consume(&request, packet);
                            if !accepted || answers.len() >= CAPACITY {
                                write(&mut socket, json!({"type":"offer","request":request,"body":""})).await?;
                                continue;
                            }
                            let (reply, receive) = oneshot::channel();
                            (self.incoming)(Incoming { peer: peer.clone(), reply });
                            answers.push(wait_for_offer(request, peer, receive, psk));
                        }
                        _ => return None,
                    }
                }
                Some((request, peer, invite, psk)) = answers.next(), if !answers.is_empty() => {
                    let body = invite.and_then(|invite| Packet::DeskOfferV1 {
                        request: request.clone(), invite
                    }.seal(&self.key, &peer, &psk)).unwrap_or_default();
                    write(&mut socket, json!({"type":"offer","request":request,"body":body})).await?;
                }
            }
        }
    }
}

impl Call {
    fn complete(mut self, key: &DeviceKey, request: String, peer: String, body: String) {
        let Stage::Offer {
            peer: expected,
            secret: psk,
        } = &self.stage
        else {
            return;
        };
        if self.until <= Instant::now() || *expected != peer {
            return;
        }
        let Some(Packet::DeskOfferV1 {
            request: id,
            invite,
        }) = Packet::open(key, &peer, &body, psk)
        else {
            return;
        };
        if id == request && valid_invite(&invite) {
            let _ = self.reply.take().unwrap().send(Ok(Reply { peer, invite }));
        }
    }
}

async fn wait_for_offer(
    request: String,
    peer: String,
    receive: oneshot::Receiver<String>,
    psk: [u8; 32],
) -> (String, String, Option<String>, [u8; 32]) {
    let invite = timeout(OFFER, receive).await.ok().and_then(Result::ok);
    (request, peer, invite, psk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use serde_json::Value;
    use tokio::{
        net::{TcpListener, TcpStream},
        time::sleep,
    };
    use tokio_tungstenite::{accept_async, WebSocketStream};

    const HOST: &str = "123456789";
    const VIEWER: &str = "987654321";
    const PIN: &str = "ABC234DEFG";
    const REQUEST: &str = "0123456789abcdef0123456789abcdef";
    const WAIT: Duration = Duration::from_secs(4);
    type Mock = WebSocketStream<TcpStream>;

    fn key(seed: u8) -> DeviceKey {
        DeviceKey::from_seed(&[seed; 32])
    }

    fn invite() -> String {
        Wire::new(true, [5; 32]).invitation("WAN1-123456789-ABCDEFGH")
    }

    fn dial(pin: &str) -> Packet {
        Packet::DeskDialV1 {
            request: REQUEST.into(),
            number: HOST.into(),
            pin: pin.into(),
        }
    }

    #[test]
    fn invalid_inputs_are_rejected_before_connecting() {
        for base in ["ws://localhost", "wss://host/d/token", "wss://host?a=b"] {
            assert!(Desk::connect(base, key(1), |_| true, drop).is_err());
        }
        assert!(valid_pin(PIN));
        for pin in ["", "ABCDEFGH", "0123456789", "ABCDEFGHIO", "中文ABCD"] {
            assert!(!valid_pin(pin));
        }
        assert!(!valid_number("12345678a"));
        assert!(!valid_invite("WAN1-123456789-ABCDEFGH"));
        assert!(!valid_invite(
            &Wire::new(true, [5; 32]).invitation("invalid")
        ));
        assert!(valid_invite(&invite()));
    }

    #[test]
    fn code_requires_confirmation_and_expires_locally() {
        let mut state = State {
            number: HOST.into(),
            ..State::default()
        };
        assert!(state.publication(false).is_none());
        state.enabled = true;
        let hash = state.publication(false).unwrap();
        let pin = state.code.as_ref().unwrap().pin.clone();
        assert!(valid_pin(&pin));
        assert_ne!(hash, digest(VIEWER, &pin));
        assert!(!state.consume(REQUEST, Some(dial(&pin))));
        let code = state.code.as_mut().unwrap();
        code.confirmed = true;
        code.expires = Instant::now();
        assert!(state.current().is_none());
        assert!(!state.consume(REQUEST, Some(dial(&pin))));
        assert_ne!(state.publication(true).unwrap(), hash);
    }

    #[test]
    fn authenticated_dial_requires_the_pin_number_and_request_and_is_single_use() {
        let (host, viewer) = (key(1), key(2));
        let body = dial(PIN).seal(&viewer, &host.id(), &[3; 32]).unwrap();
        let packet = || Packet::open(&host, &viewer.id(), &body, &[3; 32]);
        let state = || State {
            number: HOST.into(),
            enabled: true,
            code: Some(Code {
                pin: PIN.into(),
                expires: Instant::now() + LIFETIME,
                confirmed: true,
            }),
            ..State::default()
        };
        assert!(Packet::open(&host, &key(3).id(), &body, &[3; 32]).is_none());
        assert!(Packet::open(&key(3), &viewer.id(), &body, &[3; 32]).is_none());
        assert!(!state().consume(REQUEST, Some(dial("ZZZ234DEFG"))));
        assert!(!state().consume(&"a".repeat(32), packet()));
        let mut wrong = state();
        wrong.number = VIEWER.into();
        assert!(!wrong.consume(REQUEST, packet()));
        let mut valid = state();
        assert!(valid.consume(REQUEST, packet()));
        assert!(!valid.consume(REQUEST, packet()));
    }

    #[test]
    fn offers_cannot_be_substituted_between_requests_or_devices() {
        let (host, viewer) = (key(1), key(2));
        let offer = Packet::DeskOfferV1 {
            request: REQUEST.into(),
            invite: invite(),
        };
        let body = offer.seal(&host, &viewer.id(), &[3; 32]).unwrap();
        let wrong = offer.seal(&key(3), &viewer.id(), &[3; 32]).unwrap();
        for (request, peer, body) in [
            ("a".repeat(32), host.id(), body),
            (REQUEST.into(), key(3).id(), wrong),
            (REQUEST.into(), host.id(), String::new()),
        ] {
            let (tx, rx) = std_mpsc::channel();
            let call = Call {
                stage: Stage::Offer {
                    peer: host.id(),
                    secret: [3; 32],
                },
                until: Instant::now() + OFFER,
                reply: Some(tx),
            };
            call.complete(&viewer, request, peer, body);
            assert!(rx.try_recv().unwrap().is_err());
        }
    }

    async fn listen() -> (TcpListener, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("ws://{}", listener.local_addr().unwrap());
        (listener, base)
    }

    async fn send(socket: &mut Mock, data: Value) {
        socket
            .send(Message::Text(data.to_string().into()))
            .await
            .unwrap();
    }

    async fn read_json(socket: &mut Mock) -> Value {
        let msg = timeout(WAIT, socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(msg.to_text().unwrap()).unwrap()
    }

    async fn login(listener: &TcpListener, id: u8, number: &str) -> Mock {
        login_with_receipt(listener, id, number, false).await
    }

    async fn login_with_receipt(
        listener: &TcpListener,
        id: u8,
        number: &str,
        receipts: bool,
    ) -> Mock {
        let (stream, _) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        let nonce = "fa".repeat(32);
        send(&mut socket, json!({"type":"challenge","nonce":nonce})).await;
        let auth = read_json(&mut socket).await;
        assert!(
            auth == json!({"type":"login","key":key(id).id(),"signature":key(id).desk_signature(&nonce)})
        );
        let mut ready = json!({"type":"ready","number":number,"token":"bc".repeat(32)});
        if receipts {
            ready["pair_receipt"] = json!(true);
        }
        send(&mut socket, ready).await;
        socket
    }

    async fn wait_for(test: impl Fn() -> bool) {
        timeout(WAIT, async {
            while !test() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }

    async fn publish(desk: &Desk, socket: &mut Mock) -> Snapshot {
        let msg = read_json(socket).await;
        assert_eq!(msg["type"], "publish");
        assert!(desk.snapshot().pin.is_empty());
        send(socket, json!({"type":"published","digest":msg["digest"]})).await;
        wait_for(|| !desk.snapshot().pin.is_empty()).await;
        let snap = desk.snapshot();
        assert!(msg == json!({"type":"publish","digest":digest(HOST,&snap.pin)}));
        assert!((1..=300).contains(&snap.remaining));
        snap
    }

    #[tokio::test]
    async fn manual_retry_only_shortens_the_current_backoff() {
        let desk = Desk {
            shared: Arc::default(),
            _shutdown: oneshot::channel().0,
        };
        assert!(!desk.snapshot().failed);
        let start = Instant::now();
        desk.retry();
        assert!(desk.shared.retry.notified().now_or_never().is_none());
        let mut delay = std::pin::pin!(desk.shared.backoff(3));
        assert!(delay.as_mut().now_or_never().is_none());
        assert!(desk.snapshot().failed);
        for _ in 0..10 {
            desk.retry();
        }
        timeout(WAIT, delay).await.unwrap();
        assert!(start.elapsed() >= Duration::from_millis(600));
        assert!(desk.shared.retry.notified().now_or_never().is_none());
    }

    #[tokio::test]
    async fn ready_must_accept_the_authorized_url_before_publication() {
        let (listener, base) = listen().await;
        let expected = format!("{base}/d/{}", "bc".repeat(32));
        let (tx, rx) = std_mpsc::channel();
        let desk = Desk::start(
            base,
            key(1),
            move |url| {
                tx.send(url == expected).unwrap();
                false
            },
            drop,
        )
        .unwrap();
        desk.enabled(true);
        let mut socket = login(&listener, 1, HOST).await;
        assert!(rx.recv_timeout(WAIT).unwrap());
        wait_for(|| desk.snapshot().failed).await;
        assert!(!desk.snapshot().connected);
        assert!(!matches!(
            timeout(WAIT, socket.next()).await.unwrap(),
            Some(Ok(Message::Text(_)))
        ));
    }

    #[tokio::test]
    async fn rotation_disconnect_and_late_ack_invalidate_the_old_code() {
        let (listener, base) = listen().await;
        let desk = Desk::start(base, key(1), |_| true, drop).unwrap();
        desk.enabled(true);
        let mut socket = login(&listener, 1, HOST).await;
        let first = read_json(&mut socket).await;
        desk.rotate();
        send(
            &mut socket,
            json!({"type":"published","digest":first["digest"]}),
        )
        .await;
        let active = publish(&desk, &mut socket).await;
        assert_ne!(digest(HOST, &active.pin), first["digest"]);
        desk.retry();
        let pending = desk.dial(VIEWER, PIN).unwrap();
        assert_eq!(read_json(&mut socket).await["type"], "resolve");
        drop(socket);
        wait_for(|| !desk.snapshot().connected).await;
        assert!(desk.snapshot().failed);
        assert!(desk.snapshot().pin.is_empty());
        assert!(pending.recv_timeout(WAIT).unwrap().is_err());
        let mut socket = login(&listener, 1, HOST).await;
        assert_ne!(publish(&desk, &mut socket).await.pin, active.pin);
        assert!(!desk.snapshot().failed);
        desk.enabled(false);
        assert!(desk.snapshot().pin.is_empty());
        assert_eq!(
            read_json(&mut socket).await,
            json!({"type":"publish","digest":""})
        );
        drop(desk);
        assert!(!matches!(
            timeout(WAIT, socket.next()).await.unwrap(),
            Some(Ok(Message::Text(_)))
        ));
    }

    #[tokio::test]
    async fn only_a_matching_durable_receipt_can_publish_the_route_when_negotiated() {
        let (listener, base) = listen().await;
        let viewer = Desk::start(base, key(2), |_| true, drop).unwrap();
        let mut v = login_with_receipt(&listener, 2, VIEWER, true).await;
        wait_for(|| viewer.snapshot().connected).await;
        let tracked = viewer.dial_tracked(HOST, PIN).unwrap();
        let request = read_json(&mut v).await["request"]
            .as_str()
            .unwrap()
            .to_owned();
        let peer = key(1).id();
        let receipt = tracked.confirm(&peer).unwrap();
        assert_eq!(
            read_json(&mut v).await,
            json!({"type":"paired","peer":peer,"request":request})
        );
        v.send(Message::Pong(request.as_bytes().to_vec().into()))
            .await
            .unwrap();
        send(&mut v, json!({"type":"pair_confirmed","request":"other"})).await;
        let _barrier = viewer.dial(HOST, PIN).unwrap();
        assert_eq!(read_json(&mut v).await["type"], "resolve");
        assert!(matches!(
            receipt.try_recv(),
            Err(std_mpsc::TryRecvError::Empty)
        ));
        send(&mut v, json!({"type":"pair_confirmed","request":request})).await;
        receipt.recv_timeout(WAIT).unwrap();
    }

    #[tokio::test]
    async fn tracked_pairing_never_survives_a_broken_or_replaced_socket() {
        let (listener, base) = listen().await;
        let viewer = Desk::start(base, key(2), |_| true, drop).unwrap();
        let mut v = login(&listener, 2, VIEWER).await;
        wait_for(|| viewer.snapshot().connected).await;
        let tracked = viewer.dial_tracked(HOST, PIN).unwrap();
        assert!(tracked.connected());
        assert_eq!(read_json(&mut v).await["type"], "resolve");
        let peer = key(1).id();
        assert!(tracked.confirm("not a peer").is_none());
        let receipt = tracked.confirm(&peer).unwrap();
        assert_eq!(
            read_json(&mut v).await,
            json!({"type":"paired","peer":peer})
        );
        // The write succeeded, but this heartbeat isn't the matching pong.
        v.send(Message::Pong(Vec::new().into())).await.unwrap();
        drop(v);
        assert_eq!(
            receipt.recv_timeout(WAIT),
            Err(std_mpsc::RecvTimeoutError::Disconnected)
        );
        wait_for(|| !viewer.snapshot().connected).await;
        assert!(!tracked.connected());
        assert!(tracked.confirm(&peer).is_none());
        // Reconnecting with the same key, number and token still cannot
        // transfer a pending confirmation from the previous socket.
        let _next = login(&listener, 2, VIEWER).await;
        wait_for(|| viewer.snapshot().connected).await;
        assert!(!tracked.connected());
        assert!(tracked.confirm(&peer).is_none());
    }

    #[tokio::test]
    async fn two_clients_exchange_a_complete_encrypted_invitation() {
        let (listener, base) = listen().await;
        let (tx, rx) = std_mpsc::channel();
        let host = Desk::start(
            base.clone(),
            key(1),
            |_| true,
            move |call| {
                tx.send(call).unwrap();
            },
        )
        .unwrap();
        host.enabled(true);
        let mut h = login(&listener, 1, HOST).await;
        let snap = publish(&host, &mut h).await;

        let viewer = Desk::start(base, key(2), |_| true, drop).unwrap();
        let mut v = login(&listener, 2, VIEWER).await;
        wait_for(|| viewer.snapshot().connected).await;
        assert!(viewer.dial(VIEWER, PIN).is_err());
        let tracked = viewer
            .dial_tracked(HOST, &snap.pin.to_ascii_lowercase())
            .unwrap();
        let resolve = read_json(&mut v).await;
        let request = &resolve["request"];
        assert_eq!(request.as_str().unwrap().len(), 32);
        assert!(
            resolve
                == json!({"type":"resolve","request":request,"number":HOST,"digest":digest(HOST,&snap.pin)})
        );
        send(
            &mut v,
            json!({"type":"resolved","request":request,"peer":key(1).id()}),
        )
        .await;
        let mut dial = read_json(&mut v).await;
        assert_eq!(dial["type"], "dial");
        assert_eq!(dial["request"], *request);
        assert!(!dial.to_string().contains(&snap.pin));
        dial["peer"] = json!(key(2).id());
        send(&mut h, dial).await;
        let incoming = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(incoming.peer, key(2).id());
        assert!(host.snapshot().pin.is_empty());
        let fresh = publish(&host, &mut h).await;
        assert_ne!(snap.pin, fresh.pin);
        incoming.offer(invite()).unwrap();
        let mut offer = read_json(&mut h).await;
        assert_eq!(offer["type"], "offer");
        assert_eq!(offer["request"], *request);
        assert!(!offer.to_string().contains("WAN1-"));
        offer["peer"] = json!(key(1).id());
        send(&mut v, offer).await;
        let reply = tracked.reply.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(reply.peer, key(1).id());
        assert!(reply.invite == invite());

        let receipt = tracked.confirm(&reply.peer).unwrap();
        assert_eq!(
            read_json(&mut v).await,
            json!({"type":"paired","peer":reply.peer})
        );
        assert!(matches!(
            timeout(WAIT, v.next()).await.unwrap(),
            Some(Ok(Message::Ping(_)))
        ));
        assert_eq!(receipt.try_recv(), Err(std_mpsc::TryRecvError::Empty));
        // Flush tungstenite's automatic pong after checking the receipt.
        v.flush().await.unwrap();
        receipt.recv_timeout(WAIT).unwrap();

        let rejected = viewer.dial(HOST, &snap.pin).unwrap();
        let retry = read_json(&mut v).await;
        send(&mut v, json!({"type":"failed","request":retry["request"]})).await;
        assert!(rejected.recv_timeout(WAIT).unwrap().is_err());
    }

    #[tokio::test]
    async fn dropped_incoming_refuses_and_reconnect_cancels_unsent_offers() {
        let (listener, base) = listen().await;
        let (tx, rx) = std_mpsc::channel();
        let host = Desk::start(
            base,
            key(1),
            |_| true,
            move |call| {
                tx.send(call).unwrap();
            },
        )
        .unwrap();
        host.enabled(true);
        let mut h = login(&listener, 1, HOST).await;
        let mut snap = publish(&host, &mut h).await;
        for decline in [true, false] {
            let body = dial(&snap.pin)
                .seal(&key(2), &key(1).id(), &secret(HOST, &snap.pin, REQUEST))
                .unwrap();
            send(
                &mut h,
                json!({"type":"dial","peer":key(2).id(),"request":REQUEST,"body":body}),
            )
            .await;
            let call = rx.recv_timeout(WAIT).unwrap();
            snap = publish(&host, &mut h).await;
            if decline {
                drop(call);
                assert_eq!(
                    read_json(&mut h).await,
                    json!({"type":"offer","request":REQUEST,"body":""})
                );
            } else {
                h.close(None).await.unwrap();
                wait_for(|| !host.snapshot().connected).await;
                assert!(call.offer(invite()).is_err());
            }
        }
    }
}
