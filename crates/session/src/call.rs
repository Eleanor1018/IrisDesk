//! A paired call outlives any single transport. Only the viewer may start
//! the next round. An authenticated directory offer never grants control.
use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender};
use iris_directory::{Directory, Hints, Letter, Note};
use iris_link::{
    model::{Access, Options, Phase, Shared},
    transport::ViewerLogin,
};
use iris_protocol::EndReason;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::{Duration, Instant};

/// One random identifier per outgoing call. All its transports share the ID.
pub fn random_id() -> String {
    format!(
        "{:032x}{:032x}",
        rand::random::<u128>(),
        rand::random::<u128>()
    )
}

pub struct Route {
    pub server: String,
    endpoint: String,
    local: String,
    pub peer: String,
    pub sender: iris_directory::Sender,
    generation: Arc<()>,
}

impl Route {
    /// Bind a call to a live registration. The display name may be an opaque
    /// alias for the private signaling URL. Keep a new generation per login.
    pub fn online(
        directory: &Directory,
        server: &str,
        peer: &str,
        generation: Arc<()>,
    ) -> Result<Self, String> {
        if !directory.sender.snapshot().online.contains(peer) {
            return Err("该设备已离线".into());
        }
        Ok(Self {
            server: server.into(),
            endpoint: directory.endpoint.clone(),
            local: directory.id.clone(),
            peer: peer.into(),
            sender: directory.sender.clone(),
            generation,
        })
    }

    pub fn current(&self, generation: &Arc<()>) -> bool {
        Arc::ptr_eq(&self.generation, generation)
    }
}

// A restarted viewer may encounter its own abandoned transport. A Busy
// never cancels a host session. It only permits one fresh dial, subject to
// all the same replay, identity, occupancy and approval checks.
struct Redial {
    inbox_id: Arc<Mutex<String>>,
    ended_stale: mpsc::Receiver<()>,
}

pub struct Inbox {
    pub peer: String,
    id: Arc<Mutex<String>>,
    tx: Sender<Letter>,
    sender: iris_directory::Sender,
    generation: Arc<()>,
}

impl Inbox {
    /// Consume letters for this exact registration, contact and call. Return
    /// anything unrelated to the caller (e.g. an incoming call while busy).
    /// End is call-wide and bypasses both the round check and the bounded
    /// queue, so a full inbox cannot postpone cancellation.
    pub fn deliver(
        &self,
        source: &Arc<()>,
        peer: &str,
        letter: Letter,
        stop: &AtomicBool,
        remote_end: &Mutex<Option<EndReason>>,
    ) -> Option<Letter> {
        // Serialize replacement with terminal delivery so an End for the
        // retired ID cannot leak across to the next call.
        let id = self.id.lock().unwrap();
        if !Arc::ptr_eq(source, &self.generation)
            || self.peer != peer
            || *id != letter.call
            || matches!(letter.note, Note::Wake(_) | Note::WakeResult(_))
        {
            return Some(letter);
        }
        if letter.note == Note::End {
            let mut remote = remote_end.lock().unwrap();
            if !stop.swap(true, Ordering::AcqRel) {
                *remote = Some(letter.hints.ended.unwrap_or(EndReason::Stopped));
            }
        } else {
            let _ = self.tx.try_send(letter);
        }
        None
    }

    // End is call-wide. Enqueue it before removing mutual visibility,
    // without waiting for the media thread to finish teardown.
    pub fn end(&self) {
        self.sender.send(
            &self.peer,
            Letter {
                hints: Hints::default(),
                call: self.id.lock().unwrap().clone(),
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
const BUSY_RECHECK: Duration = crate::GRACE.saturating_add(Duration::from_secs(3));
const HOST_TEARDOWN: Duration = Duration::from_millis(500);

impl Recovery {
    fn dialing(now: Instant) -> Self {
        Self {
            first_dial: Some(now),
            ..Self::default()
        }
    }

    // Consult the same limit before discarding a transport and when actually
    // advancing. A peer may have replenished its own budget before we have.
    fn next_round(&self, now: Instant) -> Result<u32, &'static str> {
        // An ICE failure before either side can ask for permission gets
        // one fresh offer within the original dial window.
        if let Some(start) = self.first_dial {
            if self.attempts != 0 || now >= start + FIRST_DIAL_WINDOW {
                return Err("首次连接未成功，请重新连接");
            }
        } else if self.attempts >= 3 || self.deadline.is_some_and(|end| now >= end) {
            return Err(RECOVERY_LIMIT);
        }
        self.round.checked_add(1).ok_or(RECOVERY_LIMIT)
    }

    fn retry_open(&self, now: Instant) -> bool {
        self.next_round(now).is_ok()
    }

    fn advance(&mut self, now: Instant) -> Result<(), String> {
        self.round = self.next_round(now)?;
        self.deadline.get_or_insert_with(|| {
            self.first_dial
                .map_or(now + Duration::from_secs(60), |start| {
                    start + FIRST_DIAL_WINDOW
                })
        });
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
    redial: Option<Redial>,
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
            id: Arc::new(Mutex::new(id.clone())),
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
                redial: None,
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

    pub fn mobile_viewer(route: Route, ended_stale: mpsc::Receiver<()>) -> (Inbox, Self) {
        let (inbox, mut call) = Self::new(route, random_id(), Access::Ask);
        call.redial = Some(Redial {
            inbox_id: inbox.id.clone(),
            ended_stale,
        });
        (inbox, call)
    }

    // A streaming paired host sends a recovery Dial after heartbeat expiry.
    // An abandoned approval or short-code session just expires, with no Dial.
    // Wait for the stale signal or one grace period plus scheduling slack.
    fn retry_busy(&mut self, status: &Shared, stop: &AtomicBool, end: Instant) -> bool {
        let Some(redial) = self.redial.take().filter(|_| self.recovery.round == 0) else {
            return false;
        };
        let Some(start) = self.recovery.first_dial else {
            return false;
        };
        status
            .lock()
            .unwrap()
            .set(Phase::Connecting, "设备正忙，正在检查上一次连接");
        let until = end.min(start + BUSY_RECHECK);
        while !stop.load(Ordering::Acquire) {
            let wait = until
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(100));
            match redial.ended_stale.recv_timeout(wait) {
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < until => continue,
                _ => break,
            }
        }
        // Keep cancellation and the original deadline authoritative. The
        // host's replay cache consumed the previous ID even on Busy.
        let mut id = redial.inbox_id.lock().unwrap();
        if stop.load(Ordering::Acquire) || Instant::now() + HOST_TEARDOWN >= end {
            return false;
        }
        self.id = random_id();
        id.clone_from(&self.id);
        drop(id);
        status
            .lock()
            .unwrap()
            .set(Phase::Connecting, "正在重新联系设备");
        true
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

    pub fn route(&self) -> &Route {
        &self.route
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
        // A signed offer cannot authorize switching identities, contacts or
        // endpoints. Only the newly matched offer may set a private invite.
        options.invite.clear();
        self.peer_accepts_clipboard = false;
        if !options.identity
            || options.expected_peer != self.route.peer
            || options.server != self.route.endpoint
        {
            return Err("呼叫目标或连接设置已变更".into());
        }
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
        let mut end = self
            .recovery
            .first_dial
            .map_or(now + Duration::from_secs(45), |start| {
                start + FIRST_DIAL_WINDOW
            });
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
            let mut msg = if let Some(dial) = self.pending_dial.take() {
                dial
            } else {
                let wake = (Instant::now() + Duration::from_millis(100)).min(end);
                match self.rx.recv_deadline(wake) {
                    Ok(msg) => msg,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return Err("设备呼叫已结束".into()),
                }
            };
            if stop.load(Ordering::Acquire) || Instant::now() >= end {
                break;
            }
            if msg.call != self.id {
                continue;
            }
            // A host can fail before it has published any offer. The viewer
            // still owns the next Dial and must never reuse the old invite.
            if !options.host() && self.recovery.requested(&msg, false) {
                if let Err(limit) = self.advance() {
                    // The host has moved on. Honor a current reply already
                    // in flight, but don't wait for a now impossible offer.
                    msg = self
                        .rx
                        .try_iter()
                        .take(self.rx.len())
                        .find(|reply| {
                            reply.call == self.id
                                && reply.round == self.recovery.round
                                && matches!(reply.note, Note::Offer(_) | Note::Busy)
                        })
                        .ok_or(limit)?;
                } else {
                    login = None;
                    dialed = false;
                    dial = Instant::now() + self.recovery.backoff();
                    continue;
                }
            }
            if msg.round != self.recovery.round {
                continue;
            }
            match msg.note {
                Note::Busy if !options.host() && self.retry_busy(status, stop, end) => {
                    // Allow the host to finish releasing its previous media
                    // resources before starting a completely new approval.
                    dial = Instant::now() + HOST_TEARDOWN;
                }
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
        Err("设备未响应，请检查网络后重新连接".into())
    }

    pub fn advance(&mut self) -> Result<(), String> {
        self.recovery.advance(Instant::now())?;
        self.offer = None;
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
        if !can_start && !self.recovering() {
            return false;
        }
        // A silent TURN socket can stall after a network switch just as on
        // the first dial. Leave the final attempt its full remaining time.
        let open = self.retry_open();
        if open && can_start && gathering_stalled {
            return true;
        }
        // Keep an eligible Dial for prepare(). Drain ineligible hints even on
        // the last attempt so they cannot restart a newly presented stream.
        self.pending_dial = self
            .rx
            .try_iter()
            .take(16)
            .find(|msg| open && msg.call == self.id && self.recovery.requested(msg, can_start));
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

    use iris_link::model::{Quality, Role};
    use iris_protocol::DeviceKey;

    // Reserve a loopback port so the directory cannot reach any real
    // signaling service. Keep only the offline sender, never a live login.
    fn offline_call() -> (Inbox, Call, Options) {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("wss://{}", socket.local_addr().unwrap());
        let directory =
            Directory::connect(&endpoint, DeviceKey::from_seed(&[1; 32]), vec![], |_, _| {})
                .unwrap();
        let peer = DeviceKey::from_seed(&[2; 32]).id();
        let route = Route {
            local: directory.id.clone(),
            peer: peer.clone(),
            sender: directory.sender.clone(),
            endpoint: endpoint.clone(),
            server: "opaque-alias".into(),
            generation: Arc::new(()),
        };
        let (inbox, call) = Call::new(route, random_id(), Access::Ask);
        let options = Options {
            identity: true,
            role: Role::Viewer,
            expected_peer: peer,
            server: endpoint,
            invite: String::new(),
            quality: Quality::Text,
            hardware: false,
            relay: false,
            pixel_perfect: false,
            clipboard: true,
        };
        (inbox, call, options)
    }

    #[test]
    fn only_a_matching_registration_contact_and_call_can_cancel_even_when_full() {
        let (inbox, _call, _) = offline_call();
        let stop = AtomicBool::new(false);
        let remote = Mutex::default();
        let mut end = Letter {
            call: inbox.id.lock().unwrap().clone(),
            round: 0,
            note: Note::End,
            hints: Hints {
                ended: Some(EndReason::Declined),
                ..Default::default()
            },
        };
        let send =
            |source: &Arc<()>, peer: &str, msg| inbox.deliver(source, peer, msg, &stop, &remote);
        let generation = &inbox.generation;
        assert!(send(&Arc::new(()), &inbox.peer, end.clone()).is_some());
        assert!(send(generation, "other", end.clone()).is_some());
        let mut other = end.clone();
        other.call = random_id();
        assert!(send(generation, &inbox.peer, other).is_some());
        assert!(!stop.load(Ordering::Acquire));
        for _ in 0..16 {
            assert!(send(
                generation,
                &inbox.peer,
                Letter {
                    note: Note::Dial,
                    ..end.clone()
                }
            )
            .is_none());
        }
        assert!(inbox.tx.is_full());
        assert!(send(generation, &inbox.peer, end.clone()).is_none());
        assert!(stop.load(Ordering::Acquire));
        end.hints.ended = None;
        assert!(send(generation, &inbox.peer, end).is_none());
        assert_eq!(*remote.lock().unwrap(), Some(EndReason::Declined));
    }

    fn arm_mobile_dial(inbox: &Inbox, call: &mut Call) -> mpsc::SyncSender<()> {
        let (tx, ended_stale) = mpsc::sync_channel(1);
        call.redial = Some(Redial {
            inbox_id: inbox.id.clone(),
            ended_stale,
        });
        tx
    }

    #[test]
    fn mobile_busy_retries_early_on_stale_evidence_with_a_fresh_call_id() {
        let (inbox, mut call, _) = offline_call();
        let old = call.id.clone();
        let start = call.recovery.first_dial;
        let stop = AtomicBool::new(false);
        let remote = Mutex::default();
        let status = Shared::default();
        let deadline = Instant::now() + Duration::from_secs(1);
        assert!(!call.retry_busy(&status, &stop, deadline)); // Desktop
        drop(arm_mobile_dial(&inbox, &mut call));
        assert!(!call.retry_busy(&status, &stop, deadline)); // Directory closed
        let signal = arm_mobile_dial(&inbox, &mut call);
        assert!(!call.retry_busy(&status, &stop, Instant::now())); // Expired
        assert!(signal.try_send(()).is_err());
        assert_eq!(call.id, old);

        let signal = arm_mobile_dial(&inbox, &mut call);
        signal.try_send(()).unwrap();
        assert!(call.retry_busy(&status, &stop, deadline));
        assert_ne!(call.id, old);
        assert_eq!(call.recovery.first_dial, start);
        assert!(!call.retry_busy(&status, &stop, deadline)); // At most once
        let end = |id| {
            inbox.deliver(
                &inbox.generation,
                &inbox.peer,
                Letter {
                    call: id,
                    note: Note::End,
                    round: 0,
                    hints: Hints::default(),
                },
                &stop,
                &remote,
            )
        };
        assert!(end(old).is_some());
        assert!(!stop.load(Ordering::Acquire));
        assert!(end(call.id.clone()).is_none());
        assert!(stop.load(Ordering::Acquire));
    }

    #[test]
    fn silent_host_expiry_permits_one_fresh_attempt_and_real_busy_still_wins() {
        let (inbox, mut call, mut options) = offline_call();
        let old = call.id.clone();
        let start = Instant::now() - BUSY_RECHECK;
        call.recovery = Recovery::dialing(start);
        let _signal = arm_mobile_dial(&inbox, &mut call);
        let stop = AtomicBool::new(false);
        let status = Shared::default();
        assert!(call.retry_busy(&status, &stop, start + FIRST_DIAL_WINDOW));
        assert_ne!(call.id, old);
        assert_eq!(call.recovery.first_dial, Some(start));

        inbox
            .tx
            .try_send(Letter {
                call: call.id.clone(),
                round: 0,
                note: Note::Busy,
                hints: Hints::default(),
            })
            .unwrap();
        assert_eq!(
            call.prepare(&mut options, &status, &stop).err().as_deref(),
            Some("设备忙，请稍后再试")
        );
    }

    #[test]
    fn cancellation_and_decline_never_issue_another_call() {
        let (inbox, mut call, _) = offline_call();
        let old = call.id.clone();
        let status = Shared::default();
        let start = Instant::now() - BUSY_RECHECK;
        call.recovery = Recovery::dialing(start);
        let deadline = start + FIRST_DIAL_WINDOW;
        let _signal = arm_mobile_dial(&inbox, &mut call);
        assert!(!call.retry_busy(&status, &AtomicBool::new(true), deadline));
        let stop = AtomicBool::new(false);
        let remote = Mutex::default();
        let _signal = arm_mobile_dial(&inbox, &mut call);
        let end = Letter {
            call: old.clone(),
            note: Note::End,
            round: 0,
            hints: Hints {
                ended: Some(EndReason::Declined),
                ..Default::default()
            },
        };
        assert!(inbox
            .deliver(&inbox.generation, &inbox.peer, end, &stop, &remote)
            .is_none());
        assert!(!call.retry_busy(&status, &stop, deadline));
        assert_eq!(call.id, old);
        assert_eq!(*remote.lock().unwrap(), Some(EndReason::Declined));
    }

    #[test]
    fn retries_ignore_stale_or_future_offers_and_do_not_inherit_clipboard() {
        let (inbox, mut call, mut options) = offline_call();
        let stop = AtomicBool::new(false);
        let status = Shared::default();
        let offer = |round, token: &str| {
            inbox
                .tx
                .try_send(Letter {
                    call: inbox.id.lock().unwrap().clone(),
                    round,
                    note: Note::Offer(token.into()),
                    hints: Hints {
                        supports_clipboard: true,
                        ..Default::default()
                    },
                })
                .unwrap()
        };
        offer(0, "first");
        call.prepare(&mut options, &status, &stop).unwrap();
        assert!(call.peer_accepts_clipboard);
        call.presented();
        call.advance().unwrap();
        offer(0, "stale");
        offer(2, "future");
        offer(1, "current");
        call.prepare(&mut options, &status, &stop).unwrap();
        assert_eq!(options.invite, "current");
        assert!(!call.peer_accepts_clipboard);
        assert!(!call.accepts_clipboard());
    }

    #[test]
    fn changed_destination_or_closed_inbox_cannot_reuse_an_invite() {
        let (inbox, mut call, mut options) = offline_call();
        let stop = AtomicBool::new(false);
        let status = Shared::default();
        let mut wrong = options.clone();
        wrong.server = "wss://other.test:443".into();
        wrong.invite = "old".into();
        assert!(call.prepare(&mut wrong, &status, &stop).is_err());
        assert!(wrong.invite.is_empty());
        assert!(call.check_key(None).is_err());
        assert!(call
            .check_key(Some(&DeviceKey::from_seed(&[2; 32])))
            .is_err());
        drop(inbox);
        assert!(matches!(call.prepare(&mut options, &status, &stop),
            Err(reason) if reason == "设备呼叫已结束"));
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
    fn stalled_gathering_can_replace_a_recovery_transport_but_not_the_last_one() {
        let (_inbox, mut call, _) = offline_call();
        call.presented();
        for _ in 0..2 {
            call.advance().unwrap();
            assert!(!call.retry_requested(false, true));
            assert!(!call.retry_requested(true, false));
            assert!(call.retry_requested(true, true));
        }
        call.advance().unwrap();
        assert!(!call.retry_requested(true, true));
        call.presented();
        call.advance().unwrap();
        assert!(call.retry_requested(true, true));
    }

    #[test]
    fn exhausted_redial_without_a_queued_offer_reports_the_limit_immediately() {
        for (attempts, reason) in [(1, "首次连接未成功，请重新连接"), (3, RECOVERY_LIMIT)]
        {
            let (inbox, mut call, mut options) = offline_call();
            if attempts == 3 {
                call.presented();
            }
            for _ in 0..attempts {
                call.advance().unwrap();
            }
            inbox
                .tx
                .try_send(Letter {
                    call: inbox.id.lock().unwrap().clone(),
                    round: attempts + 1,
                    note: Note::Dial,
                    hints: Hints::default(),
                })
                .unwrap();
            // A further wait would now return a disconnected-inbox error.
            drop(inbox);
            let result = call.prepare(&mut options, &Shared::default(), &AtomicBool::new(false));
            assert_eq!(result.err().as_deref(), Some(reason));
            assert!(options.invite.is_empty());
        }
    }

    #[test]
    fn a_next_dial_cannot_displace_the_last_eligible_offer() {
        let (inbox, mut call, mut options) = offline_call();
        call.presented();
        for _ in 0..3 {
            call.advance().unwrap();
        }
        let dial = Letter {
            call: inbox.id.lock().unwrap().clone(),
            round: 4,
            note: Note::Dial,
            hints: Hints::default(),
        };
        inbox.tx.try_send(dial.clone()).unwrap();
        inbox
            .tx
            .try_send(Letter {
                round: 3,
                note: Note::Offer("current".into()),
                ..dial.clone()
            })
            .unwrap();
        call.prepare(&mut options, &Shared::default(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(options.invite, "current");
        assert!(!call.retry_open());
        inbox.tx.try_send(dial.clone()).unwrap();
        assert!(!call.retry_requested(true, false));
        call.presented();
        assert!(!call.retry_requested(true, false));
        inbox.tx.try_send(dial).unwrap();
        assert!(call.retry_requested(true, false));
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
        assert!(recovery.retry_open(later + Duration::from_secs(59)));
        assert!(!recovery.retry_open(later + Duration::from_secs(60)));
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
