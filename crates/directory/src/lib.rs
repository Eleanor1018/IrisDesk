//! Mutually pinned devices discover each other on a separately authenticated
//! socket. The broker only relays sealed messages. It never grants desktop access.
#![forbid(unsafe_code)]

pub mod desk;

use futures_util::{SinkExt, StreamExt};
use iris_protocol::{valid_peer_id, DeviceKey, EndReason};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, oneshot, watch, Notify},
    time::{sleep, timeout, Instant},
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message},
    MaybeTlsStream, WebSocketStream,
};

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
type Contacts = BTreeSet<String>;
type Outgoing = (String, Letter, Instant);
type Handler = Box<dyn Fn(&str, Letter) + Send>;
const MAX: usize = 128;
const LIMIT: usize = 16384;

#[derive(Default, Clone)]
pub struct Snapshot {
    pub connected: bool,
    pub online: Contacts,
    disconnected_at: Option<std::time::Instant>,
}

impl Snapshot {
    fn disconnect(&mut self, now: std::time::Instant) {
        if self.connected {
            self.disconnected_at = Some(now);
        }
        self.connected = false;
        self.online.clear();
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Note {
    Dial,
    Offer(String),
    // A saved peer ID, never a MAC, destination address or port.
    Wake(String),
    WakeResult(bool),
    End,
    Busy,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Letter {
    pub call: String,
    pub round: u32,
    pub note: Note,
    // Letter is strict in deployed clients. Carry optional hints outside it
    // in the existing sealed packet, whose unknown fields they ignore.
    #[serde(skip)]
    pub hints: Hints,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default)]
pub struct Hints {
    pub smooth: bool,
    pub ended: Option<EndReason>,
    // Offer capability only. The authenticated Request and Grant must still
    // agree on clipboard access for this specific transport.
    #[serde(default)]
    pub supports_clipboard: bool,
}

#[derive(Serialize, Deserialize)]
struct Packet {
    when: u64,
    letter: Letter,
    #[serde(default)]
    hints: Hints,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn contacts(ids: Vec<String>, own: &str) -> Result<Contacts, String> {
    if ids.len() > MAX || !ids.iter().all(|id| valid_peer_id(id)) {
        return Err("设备列表无效或超过 128 台".into());
    }
    Ok(ids.into_iter().filter(|id| id != own).collect())
}

#[derive(Clone)]
pub struct Sender {
    state: Arc<Mutex<Snapshot>>,
    queue: mpsc::Sender<Outgoing>,
    probe: Arc<Notify>,
}
impl Sender {
    /// A broken media path can leave the old TCP socket apparently writable.
    /// Recheck this authenticated connection before waiting for the next Dial.
    pub fn recheck(&self) {
        self.probe.notify_one();
    }

    /// Only loss of an authenticated socket counts. Preserve this evidence
    /// across a quick login, without cloning the roster on the media thread.
    pub fn disconnected_since(&self, last_seen: std::time::Instant) -> bool {
        self.state
            .lock()
            .unwrap()
            .disconnected_at
            .is_some_and(|at| at > last_seen)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state.lock().unwrap().clone()
    }
    pub fn send(&self, peer: &str, letter: Letter) -> bool {
        if !self.state.lock().unwrap().online.contains(peer) {
            return false;
        }
        self.queue
            .try_send((peer.to_owned(), letter, Instant::now()))
            .is_ok()
    }
}

pub struct Directory {
    pub sender: Sender,
    pub endpoint: String,
    pub id: String,
    roster: watch::Sender<Contacts>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl Drop for Directory {
    fn drop(&mut self) {
        if let Some(stop) = self.shutdown.take() {
            let _ = stop.send(());
        }
        *self.sender.state.lock().unwrap() = Snapshot::default();
    }
}

pub fn endpoint(input: &str) -> Result<String, String> {
    let base = iris_wan::endpoint(input.trim_end_matches('/'))?;
    if base.contains("/iris/presence") {
        return Err("请填写基础信令地址".into());
    }
    Ok(base)
}

impl Directory {
    pub fn connect(
        base: &str,
        key: DeviceKey,
        ids: Vec<String>,
        handler: impl Fn(&str, Letter) + Send + 'static,
    ) -> Result<Self, String> {
        let base = endpoint(base)?;
        let url = format!("{base}/iris/presence");
        Self::start(base, url, key, ids, Box::new(handler))
    }

    fn start(
        base: String,
        url: String,
        key: DeviceKey,
        ids: Vec<String>,
        handler: Handler,
    ) -> Result<Self, String> {
        let id = key.id();
        let (roster, contacts) = watch::channel(contacts(ids, &id)?);
        let (queue, mail) = mpsc::channel(32);
        let (stop, closed) = oneshot::channel();
        let state = Arc::<Mutex<Snapshot>>::default();
        let probe = Arc::new(Notify::new());
        let mut client = Client {
            probe: probe.clone(),
            key,
            contacts,
            mail,
            state: state.clone(),
            handler,
            seen: HashMap::new(),
            last_end: None,
        };
        std::thread::Builder::new()
            .name("iris-presence".into())
            .spawn(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    rt.block_on(async {
                        tokio::select! {biased; _=closed=>(),_=client.drive(&url)=>()}
                    });
                    rt.shutdown_background();
                }
                *client.state.lock().unwrap() = Snapshot::default();
            })
            .map_err(|_| "无法启动在线目录")?;
        Ok(Self {
            endpoint: base,
            id,
            sender: Sender {
                state,
                queue,
                probe,
            },
            roster,
            shutdown: Some(stop),
        })
    }

    pub fn watch(&self, ids: Vec<String>) -> Result<(), String> {
        let next = contacts(ids, &self.id)?;
        self.sender
            .state
            .lock()
            .unwrap()
            .online
            .retain(|p| next.contains(p));
        self.roster
            .send(next)
            .map_err(|_| "在线目录服务已停止".into())
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Event {
    Challenge { nonce: String },
    Ready { online: Contacts },
    Online { online: Contacts },
    Message { from: String, body: String },
    Unavailable { id: String },
    Pong,
}

struct Client {
    probe: Arc<Notify>,
    key: DeviceKey,
    contacts: watch::Receiver<Contacts>,
    mail: mpsc::Receiver<Outgoing>,
    state: Arc<Mutex<Snapshot>>,
    handler: Handler,
    seen: HashMap<String, HashMap<String, u64>>,
    last_end: Option<(String, Instant)>,
}

async fn write(socket: &mut Socket, json: serde_json::Value) -> Option<()> {
    timeout(
        Duration::from_secs(3),
        socket.send(Message::Text(json.to_string().into())),
    )
    .await
    .ok()?
    .ok()
}
async fn read(socket: &mut Socket) -> Option<Event> {
    loop {
        match socket.next().await?.ok()? {
            Message::Text(t) => return serde_json::from_str(&t).ok(),
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => return None,
        }
    }
}
impl Client {
    fn publish(&self, mut online: Contacts) {
        let contacts = self.contacts.borrow();
        online.retain(|p| contacts.contains(p));
        let mut state = self.state.lock().unwrap();
        state.connected = true;
        state.online = online;
    }
    async fn login(&mut self, url: &str) -> Option<Socket> {
        let config = WebSocketConfig::default()
            .max_frame_size(Some(LIMIT))
            .max_message_size(Some(LIMIT));
        let (mut socket, _) = connect_async_with_config(url, Some(config), true)
            .await
            .ok()?;
        let Event::Challenge { nonce } = read(&mut socket).await? else {
            return None;
        };
        let signature = self.key.directory_signature(&nonce)?;
        let peers = self.contacts.borrow_and_update().clone();
        write(
            &mut socket,
            json!({"type":"login","id":self.key.id(),"signature":signature,"peers":peers}),
        )
        .await?;
        let Event::Ready { online } = read(&mut socket).await? else {
            return None;
        };
        self.publish(online);
        Some(socket)
    }

    fn receive(&mut self, from: &str, body: String) {
        if !self.contacts.borrow().contains(from) {
            return;
        }
        let current = now();
        // One chatty peer must not crowd out another peer's End.
        self.seen
            .retain(|id, _| self.contacts.borrow().contains(id));
        let seen = self.seen.entry(from.to_owned()).or_default();
        seen.retain(|_, expires| *expires >= current);
        if seen.contains_key(&body) || seen.len() >= 128 {
            return;
        }
        let Some(bytes) = self.key.open_packet(from, &body) else {
            return;
        };
        let Ok(Packet {
            when,
            mut letter,
            hints,
        }) = serde_json::from_slice(&bytes)
        else {
            return;
        };
        if current.abs_diff(when) > 60 || !valid_peer_id(&letter.call) {
            return;
        }
        seen.insert(body, when + 60);
        letter.hints = hints;
        (self.handler)(from, letter);
    }

    async fn deliver(&mut self, socket: &mut Socket, (to, letter, queued): Outgoing) -> Option<()> {
        // After removal, only a terminal message may leave the queue.
        if queued.elapsed() > Duration::from_secs(5)
            || (letter.note != Note::End && !self.contacts.borrow().contains(&to))
        {
            return Some(());
        }
        let ending = letter.note == Note::End;
        let packet = serde_json::to_vec(&Packet {
            when: now(),
            hints: letter.hints,
            letter,
        })
        .ok()?;
        let Some(body) = self.key.seal_packet(&to, &packet) else {
            return Some(());
        };
        write(socket, json!({"type":"send", "to":to, "body":body})).await?;
        if ending {
            self.last_end = Some((to, Instant::now()));
        }
        Some(())
    }

    async fn pump(&mut self, mut socket: Socket) -> Option<()> {
        let mut tick = tokio::time::interval(Duration::from_secs(6));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut seen = Instant::now();
        let mut announce = None;
        let mut probe_until = None;
        loop {
            tokio::select! {
                _ = self.probe.notified(), if probe_until.is_none() => {
                    write(&mut socket, json!({"type":"ping"})).await?;
                    probe_until = Some(Instant::now() + Duration::from_secs(2));
                }
                _ = tokio::time::sleep_until(probe_until.unwrap_or(seen)), if probe_until.is_some() => {
                    return None;
                }
                _ = tick.tick() => {
                    if seen.elapsed() > Duration::from_secs(15) { return None }
                    write(&mut socket, json!({"type":"ping"})).await?;
                }
                changed = self.contacts.changed() => {
                    changed.ok()?;
                    // The broker checks mutual subscriptions on every send.
                    // Flush the bounded pre-change queue before unsubscribing.
                    for _ in 0..self.mail.len() {
                        let item = self.mail.try_recv().ok()?;
                        self.deliver(&mut socket, item).await?;
                    }
                    // The broker also checks mutual visibility when the *other*
                    // socket drains its queue. Allow that writer one short
                    // grace period. Local permission and filtering are already
                    // revoked, and other peers and heartbeats remain live.
                    announce = Some(self.last_end.as_ref()
                        .filter(|(to, _)| !self.contacts.borrow().contains(to))
                        .map(|(_, at)| *at + Duration::from_millis(500))
                        .unwrap_or_else(Instant::now));
                }
                _ = tokio::time::sleep_until(announce.unwrap_or(seen)), if announce.is_some() => {
                    announce = None;
                    let peers = self.contacts.borrow_and_update().clone();
                    write(&mut socket, json!({"type":"watch", "peers":peers})).await?;
                }
                item = self.mail.recv() => self.deliver(&mut socket, item?).await?,
                event = read(&mut socket) => {
                    match event? {
                        Event::Pong => {
                            seen = Instant::now();
                            probe_until = None;
                        }
                        Event::Online { online } => self.publish(online),
                        Event::Message { from, body } => self.receive(&from, body),
                        Event::Unavailable { id } => { self.state.lock().unwrap().online.remove(&id); }
                        _ => return None,
                    }
                }
            }
        }
    }
    async fn drive(&mut self, url: &str) {
        let mut failures = 0;
        let mut fast_until = Instant::now();
        loop {
            if let Ok(Some(socket)) = timeout(Duration::from_secs(10), self.login(url)).await {
                failures = 0;
                self.pump(socket).await;
            }
            self.state
                .lock()
                .unwrap()
                .disconnect(std::time::Instant::now());
            while self.mail.try_recv().is_ok() {}
            let backoff = retry_delay(failures, Instant::now() < fast_until);
            tokio::select! {
                _ = sleep(backoff) => (),
                _ = self.probe.notified() => {
                    fast_until = Instant::now() + Duration::from_secs(5);
                }
            }
            failures = (failures + 1).min(8);
        }
    }
}

// Seven 600+ ms waits after the immediate wake-up leave room for six
// more 8 s backoffs in the first minute. Including the original login,
// two clients behind one NAT fit the broker's 30/minute admission window.
fn retry_delay(failures: u32, urgent: bool) -> Duration {
    let millis = if urgent && failures < 8 {
        600 + rand::random_range(0..160u64)
    } else {
        (1000 << failures.min(3)) + rand::random_range(0..400u64)
    };
    Duration::from_millis(millis)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_offers_do_not_support_clipboard_requests() {
        let mut packet = json!({
            "when": 1,
            "letter": {"call": "ab", "round": 0, "note": {"offer": "invite"}},
        });
        for hints in [None, Some(json!({"smooth": true, "ended": null}))] {
            if let Some(old) = hints {
                packet["hints"] = old;
            }
            let offer: Packet = serde_json::from_value(packet.clone()).unwrap();
            assert!(!offer.hints.supports_clipboard);
        }
    }

    #[test]
    fn only_authenticated_disconnects_count_as_handover_evidence() {
        let mut snapshot = Snapshot::default();
        let start = std::time::Instant::now();
        snapshot.disconnect(start);
        assert!(snapshot.disconnected_at.is_none());
        snapshot.connected = true;
        snapshot.online.insert("peer".into());
        snapshot.disconnect(start);
        snapshot.disconnect(start + Duration::from_secs(1));
        assert!(snapshot.online.is_empty());
        assert_eq!(snapshot.disconnected_at, Some(start));
    }

    #[test]
    fn accelerated_reconnect_is_a_bounded_burst() {
        assert!(retry_delay(0, false) >= Duration::from_secs(1));
        for failures in 1..8 {
            let delay = retry_delay(failures, true);
            assert!((Duration::from_millis(600)..Duration::from_millis(760)).contains(&delay));
        }
        assert!(retry_delay(8, true) >= Duration::from_secs(8));
    }

    #[test]
    fn broker_url_must_be_a_secure_base() {
        assert!(endpoint("ws://localhost").is_err());
        assert!(endpoint("wss://host.test/iris/presence").is_err());
        assert_eq!(
            endpoint("wss://host.test/service/").unwrap(),
            "wss://host.test:443/service"
        );
    }

    #[test]
    #[ignore = "requires IRIS_BROKER_BIN pointing to the local test broker"]
    fn mutual_presence_encrypted_handoff_and_reconnect() {
        use std::{
            io::{BufRead, BufReader},
            process::{Command, Stdio},
            sync::mpsc,
        };
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let spawn = |addr: &str| {
            let mut p = Child(
                Command::new(std::env::var("IRIS_BROKER_BIN").unwrap())
                    .env("IRIS_BIND", addr)
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let mut line = String::new();
            BufReader::new(p.0.stdout.take().unwrap())
                .read_line(&mut line)
                .unwrap();
            let bind = line.split_whitespace().last().unwrap().to_owned();
            assert!(bind.starts_with("127.0.0.1:"));
            (p, bind)
        };
        let wait = |ready: &dyn Fn() -> bool| {
            let until = Instant::now() + Duration::from_secs(15);
            while !ready() {
                assert!(Instant::now() < until, "presence timed out");
                std::thread::sleep(Duration::from_millis(30));
            }
        };
        let (server, bind) = spawn("127.0.0.1:0");
        let url = format!("ws://{bind}/iris/presence");
        let a = DeviceKey::from_seed(&[2; 32]);
        let b = DeviceKey::from_seed(&[4; 32]);
        let (aid, bid) = (a.id(), b.id());
        let (tx, rx) = mpsc::channel();
        let a = Directory::start(
            String::new(),
            url.clone(),
            a,
            vec![bid.clone()],
            Box::new(|_, _| {}),
        )
        .unwrap();
        let b = Directory::start(
            String::new(),
            url,
            b,
            vec![],
            Box::new(move |_, msg| {
                let _ = tx.send(msg);
            }),
        )
        .unwrap();
        wait(&|| a.sender.snapshot().connected && b.sender.snapshot().connected);
        assert!(a.sender.snapshot().online.is_empty());
        b.watch(vec![aid]).unwrap();
        wait(&|| a.sender.snapshot().online.contains(&bid));
        assert!(a.sender.send(
            &bid,
            Letter {
                call: "ab".repeat(32),
                round: 1,
                hints: Hints {
                    supports_clipboard: true,
                    ..Hints::default()
                },
                note: Note::Offer("one-use".into())
            }
        ));
        let offer = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(offer.note,Note::Offer(v) if v=="one-use"));
        assert!(offer.hints.supports_clipboard);
        drop(server);
        wait(&|| !a.sender.snapshot().connected);
        let (_restarted, _) = spawn(&bind);
        wait(&|| a.sender.snapshot().online.contains(&bid));
        assert!(a.sender.send(
            &bid,
            Letter {
                call: "ab".repeat(32),
                round: 0,
                hints: Hints {
                    ended: Some(EndReason::Declined),
                    ..Hints::default()
                },
                note: Note::End,
            }
        ));
        a.watch(vec![]).unwrap();
        let last = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(last.note, Note::End));
        assert_eq!(last.hints.ended, Some(EndReason::Declined));
        wait(&|| b.sender.snapshot().online.is_empty());
        b.watch(vec![]).unwrap();
        wait(&|| a.sender.snapshot().online.is_empty());
    }
}
