//! Viewer-only introduction via the public device service. A short code
//! resolves to a signed peer and a fresh WAN invitation, never to a grant.
use crate::{write_out, IrisMobile, Options, Phase, State};
use iris_directory::desk::{Desk, Reply, TrackedDial};
use iris_protocol::{valid_peer_id, DeviceKey};
use std::{
    ffi::c_char,
    sync::{
        atomic::Ordering,
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
        Arc, OnceLock,
    },
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const RETRY: &str =
    "请确认电脑在线，核对设备 ID 并输入「共享本机」当前的验证码。用过的验证码不能再用。";
const INVALID: &str = "请检查九位设备 ID 和十位验证码";
const OFFLINE: &str = "暂时无法连接设备服务，请稍后重试";
const CHANGED: &str = "设备服务或本机凭据已变更，请检查配对信息";
pub(crate) const REPAIR: &str = "配对确认失败，请使用新的验证码重新配对";
const POLL: Duration = Duration::from_millis(50);

pub(crate) struct Dial {
    origin: String,
    number: String,
    pin: Zeroizing<String>,
}

/// A route from login is provisional until the original desk connection
/// has responded after our first-frame confirmation.
pub(crate) struct Introduction {
    _desk: Desk,
    dial: TrackedDial,
    route: Zeroizing<String>,
}

impl Introduction {
    pub(crate) fn connected(&self) -> bool {
        self.dial.connected()
    }

    pub(crate) fn confirm(&self, peer: &str) -> Result<Confirmation, String> {
        Ok(Confirmation {
            received: self.dial.confirm(peer).ok_or(REPAIR)?,
            deadline: Instant::now() + Duration::from_secs(8),
            route: self.route.clone(),
        })
    }
}

pub(crate) struct Confirmation {
    received: Receiver<()>,
    pub(crate) deadline: Instant,
    route: Zeroizing<String>,
}

impl Confirmation {
    /// Poll on the session worker without blocking heartbeats or cancellation.
    pub(crate) fn publish_if_ready(&self, state: &State) -> Result<bool, String> {
        match self.received.try_recv() {
            Ok(()) => {
                state
                    .desk_endpoint
                    .set(self.route.clone())
                    .map_err(|_| REPAIR)?;
                Ok(true)
            }
            Err(TryRecvError::Empty) if Instant::now() < self.deadline => Ok(false),
            Err(_) => Err(REPAIR.into()),
        }
    }
}

// Validate the original path before URL normalization can collapse a segment
// such as /other/.. into an apparent bare service origin.
pub(crate) fn valid_path(server: &str) -> bool {
    let Some((_, authority)) = server.split_once("://") else {
        return false;
    };
    let path = authority.split_once('/').map_or("", |(_, path)| path);
    path.is_empty() || path.strip_prefix("d/").is_some_and(valid_peer_id)
}

fn accepts_route(origin: &str, saved: &str, issued: &str) -> bool {
    // The same device key can receive a rotated token on a fresh signed
    // login. Never carry a credential to or from another authority.
    let same_origin = |route: &str| {
        route
            .strip_prefix(origin)
            .and_then(|path| path.strip_prefix("/d/"))
            .is_some_and(valid_peer_id)
    };
    (saved == origin || same_origin(saved)) && same_origin(issued)
}

impl Dial {
    /// Called before spawning the session. Invalid input must never enroll
    /// an identity, and anonymous opens cannot consume registration slots.
    pub(crate) fn take(options: &mut Options) -> Result<Option<Self>, String> {
        let Some(code) = options.invite.strip_prefix("IRIS1-") else {
            return Ok(None);
        };
        let (number, pin) = code.split_once('-').ok_or(INVALID)?;
        if !options.identity
            || number.len() != 9
            || !number.bytes().all(|b| b.is_ascii_digit())
            || pin.len() != 10
            || !pin
                .bytes()
                .all(|b| b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ".contains(&b))
        {
            return Err(INVALID.into());
        }
        let origin = options
            .server
            .split_once("/d/")
            .map_or(options.server.as_str(), |(base, _)| base);
        if !valid_path(&options.server) || origin.len() + "/d/".len() + 64 > 250 {
            return Err(CHANGED.into());
        }
        let dial = Self {
            origin: origin.to_owned(),
            number: number.to_owned(),
            pin: Zeroizing::new(pin.to_owned()),
        };
        options.invite.zeroize();
        Ok(Some(dial))
    }

    /// The desk socket must remain alive through both peers' first-frame
    /// acknowledgements. This viewer never publishes a code or accepts calls.
    pub(crate) fn resolve(
        self,
        options: &mut Options,
        seed: &[u8; 32],
        state: &State,
    ) -> Result<Introduction, String> {
        let until = Instant::now() + Duration::from_secs(60);
        let check = || {
            if state.stop.load(Ordering::Acquire) || Instant::now() >= until {
                return Err("等待对方响应超时，请使用新的验证码".to_owned());
            }
            Ok(())
        };
        check()?;
        let route = Arc::<OnceLock<Zeroizing<String>>>::default();
        let issued = route.clone();
        let desk = Desk::connect(
            &self.origin,
            DeviceKey::from_seed(seed),
            move |url| {
                issued
                    .get_or_init(|| Zeroizing::new(url.to_owned()))
                    .as_str()
                    == url
            },
            drop,
        )?;
        loop {
            check()?;
            let snapshot = desk.snapshot();
            if snapshot.connected {
                break;
            }
            if snapshot.failed {
                return Err(OFFLINE.into());
            }
            std::thread::sleep(POLL);
        }
        let endpoint = route.get().ok_or(OFFLINE)?;
        if !accepts_route(&self.origin, &options.server, endpoint) {
            return Err(CHANGED.into());
        }
        let dial = desk.dial_tracked(&self.number, &self.pin)?;
        drop(self);
        loop {
            check()?;
            match dial.reply.recv_timeout(POLL) {
                // The gateway deliberately does not distinguish an unknown
                // ID, an offline host and a consumed PIN. Never replay a dial.
                Ok(Err(_)) if !dial.connected() => return Err(OFFLINE.into()),
                Ok(Err(_)) => return Err(RETRY.into()),
                Ok(Ok(reply)) => {
                    bind(options, endpoint, reply)?;
                    return Ok(Introduction {
                        _desk: desk,
                        dial,
                        route: endpoint.clone(),
                    });
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(OFFLINE.into()),
            }
        }
    }
}

fn bind(options: &mut Options, endpoint: &str, reply: Reply) -> Result<(), String> {
    if !valid_peer_id(&reply.peer)
        || (!options.expected_peer.is_empty() && options.expected_peer != reply.peer)
    {
        return Err("对方身份与所选设备不符".into());
    }
    options.server = endpoint.to_owned();
    options.expected_peer = reply.peer;
    options.invite = reply.invite;
    options.validate()
}

/// Return only the viewer's own private route after an authenticated frame.
/// Never put this bearer credential in the UI, logs or public status JSON.
///
/// # Safety
/// Handle is live and out is writable for capacity bytes.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_desk_endpoint(
    handle: Option<&IrisMobile>,
    out: *mut c_char,
    capacity: usize,
) -> i32 {
    let Some(handle) = handle else { return -1 };
    let state = &handle.state;
    let Some(route) = state.desk_endpoint.get() else {
        return -1;
    };
    let Ok(status) = state.status.lock() else {
        return -1;
    };
    if state.stop.load(Ordering::Acquire) || status.phase != Phase::Streaming {
        return -1;
    }
    unsafe { write_out(out, capacity, route) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{iris_mobile_open, iris_mobile_pair, iris_mobile_status, viewer};
    use std::{ffi::CStr, sync::mpsc};

    const ORIGIN: &str = "wss://desk.example:443";
    const CODE: &str = "IRIS1-123456789-ABCDEFGHJK";

    fn options(server: &str) -> Options {
        let mut options = viewer(server.into(), CODE.into(), String::new(), 1, 0);
        options.identity = true;
        options.validate().unwrap();
        options
    }

    #[test]
    fn reject_invalid_credentials_before_any_registration() {
        let addr = c"wss://desk.example".as_ptr();
        let invite = c"IRIS1-123456789-ABCDEFGHJK".as_ptr();
        assert!(unsafe { iris_mobile_open(addr, invite, c"".as_ptr(), 1, 0) }.is_null());
        assert!(unsafe { iris_mobile_pair(None, addr, invite, 1, 0) }.is_null());
        for url in [
            c"wss://desk.example/d/bad",
            c"wss://desk.example/d/../",
            c"wss://desk.example/private",
            c"ws://desk.example",
        ] {
            assert!(
                unsafe { iris_mobile_pair(Some(&[9; 32]), url.as_ptr(), invite, 1, 0) }.is_null()
            );
        }
        for invalid in [
            c"IRIS1-12345678-ABCDEFGHJK",
            c"IRIS1-12345678x-ABCDEFGHJK",
            c"IRIS1-123456789-ABCDEFGHJK-",
            c"IRIS1-123456789-ABCDEFGHJI",
            c"IRIS1-123456789-ABCDEFGH01",
        ] {
            assert!(
                unsafe { iris_mobile_pair(Some(&[9; 32]), addr, invalid.as_ptr(), 1, 0) }.is_null()
            );
        }
    }

    #[test]
    fn signed_login_can_rotate_a_route_only_on_the_same_origin() {
        let issued = format!("{ORIGIN}/d/{}", "ab".repeat(32));
        for server in ["wss://DESK.example/", &issued] {
            let mut opts = options(server);
            let dial = Dial::take(&mut opts).unwrap().unwrap();
            assert_eq!(dial.origin, ORIGIN);
            assert!(opts.invite.is_empty());
            assert!(accepts_route(&dial.origin, &opts.server, &issued));
        }
        for bad in [
            format!("{ORIGIN}3/d/{}", "ab".repeat(32)),
            format!("{ORIGIN}/other/d/{}", "ab".repeat(32)),
            format!("{issued}/"),
            format!("{ORIGIN}/d/{}", "ab".repeat(31)),
        ] {
            assert!(!accepts_route(ORIGIN, ORIGIN, &bad));
            assert!(!accepts_route(ORIGIN, &issued, &bad));
            assert!(!accepts_route(ORIGIN, &bad, &issued));
        }
        assert!(accepts_route(ORIGIN, &issued, &issued.replace("ab", "cd")));
    }

    #[test]
    fn dropped_or_timed_out_confirmation_never_publishes_a_route() {
        let state = State::default();
        for disconnected in [true, false] {
            let (tx, received) = mpsc::channel();
            let mut confirmation = Confirmation {
                received,
                deadline: Instant::now() + Duration::from_secs(8),
                route: Zeroizing::new(format!("{ORIGIN}/d/{}", "cd".repeat(32))),
            };
            assert!(!confirmation.publish_if_ready(&state).unwrap());
            if disconnected {
                drop(tx);
            } else {
                confirmation.deadline = Instant::now();
            }
            assert_eq!(confirmation.publish_if_ready(&state).unwrap_err(), REPAIR);
            assert!(state.desk_endpoint.get().is_none());
        }
    }

    #[test]
    fn cancelled_attempt_never_opens_or_discloses_a_route() {
        let state = State::default();
        state.stop.store(true, Ordering::Release);
        let mut opts = options(ORIGIN);
        let dial = Dial::take(&mut opts).unwrap().unwrap();
        assert!(dial.resolve(&mut opts, &[1; 32], &state).is_err());
        assert!(state.desk_endpoint.get().is_none());
    }

    #[test]
    fn introduction_pins_the_authenticated_host_but_does_not_grant_control() {
        let mut opts = options(ORIGIN);
        let _ = Dial::take(&mut opts).unwrap().unwrap();
        let server = format!("{ORIGIN}/d/{}", "ab".repeat(32));
        let reply = || Reply {
            peer: "cd".repeat(32),
            invite: "WAN1-example".into(),
        };
        opts.expected_peer = "01".repeat(32);
        assert!(bind(&mut opts, &server, reply()).is_err());
        assert!(opts.invite.is_empty());
        opts.expected_peer.clear();
        bind(&mut opts, &server, reply()).unwrap();
        assert_eq!(opts.expected_peer, reply().peer);
        assert_eq!(opts.invite, reply().invite);
        assert_eq!(opts.server, server);
        assert!(opts.identity && !opts.host() && !opts.clipboard);
    }

    #[test]
    fn private_route_is_exported_only_while_streaming_and_never_in_status() {
        let state = Arc::new(State::default());
        let handle = IrisMobile {
            state: state.clone(),
            input: crossbeam_channel::bounded(1).0,
            worker: std::thread::spawn(|| {}),
        };
        let route = format!("{ORIGIN}/d/{}", "ab".repeat(32));
        let mut out = [0; 2048];
        let get = |out: &mut [c_char]| unsafe {
            iris_mobile_desk_endpoint(Some(&handle), out.as_mut_ptr(), out.len())
        };
        state.begin(1);
        let (tx, received) = mpsc::channel();
        let confirmation = Confirmation {
            received,
            deadline: Instant::now() + Duration::from_secs(8),
            route: Zeroizing::new(route.clone()),
        };
        assert!(!confirmation.publish_if_ready(&state).unwrap());
        assert_eq!(get(&mut out), -1);
        tx.send(()).unwrap();
        assert!(confirmation.publish_if_ready(&state).unwrap());
        assert_eq!(get(&mut out), -1);
        state.status.lock().unwrap().set(Phase::Approval, "");
        assert_eq!(get(&mut out), -1);
        state.status.lock().unwrap().set(Phase::Streaming, "");
        assert_eq!(get(&mut out[..route.len()]), -1);
        assert_eq!(get(&mut out[..256]), route.len() as i32);
        assert_eq!(
            unsafe { CStr::from_ptr(out.as_ptr()) }.to_bytes(),
            route.as_bytes()
        );
        let n = unsafe { iris_mobile_status(Some(&handle), out.as_mut_ptr(), out.len()) };
        assert!(n > 0);
        assert!(!unsafe { CStr::from_ptr(out.as_ptr()) }
            .to_str()
            .unwrap()
            .contains("/d/"));
        state.stop.store(true, Ordering::Release);
        assert_eq!(get(&mut out), -1);
        handle.worker.join().unwrap();
    }
}
