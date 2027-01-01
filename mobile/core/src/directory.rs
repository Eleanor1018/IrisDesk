//! Foreground directory adapter. The OS owns the credential store. The Rust
//! handle owns one authenticated registration and at most one outgoing call.
use super::{start, string, viewer, write_out, IrisMobile, Seed, State};
use iris_directory::{Directory, Note};
use iris_link::model::Access;
use iris_protocol::DeviceKey;
use iris_session::call::{random_id, Call, Inbox, Route};
use std::{
    ffi::c_char,
    ptr::null_mut,
    sync::{atomic::Ordering, Arc, Mutex, OnceLock, Weak},
};
use zeroize::Zeroizing;

struct Active {
    inbox: Inbox,
    state: Weak<State>,
}

pub struct IrisDirectory {
    directory: Directory,
    generation: Arc<()>,
    seed: Seed,
    active: Arc<Mutex<Option<Active>>>,
}

impl IrisDirectory {
    fn new(seed: Seed, server: String, peers: String) -> Result<Self, String> {
        let generation = Arc::new(());
        let source = generation.clone();
        let active = Arc::new(Mutex::new(None::<Active>));
        let sink = active.clone();
        let replies = Arc::new(OnceLock::<iris_directory::Sender>::new());
        let out = replies.clone();
        let directory = Directory::connect(
            &server,
            DeviceKey::from_seed(&seed),
            peers.split(',').map(str::to_owned).collect(),
            move |from, mut letter| {
                let guard = sink.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(active) = guard.as_ref() {
                    if let Some(state) = active.state.upgrade() {
                        let Some(unmatched) = active.inbox.deliver(
                            &source,
                            from,
                            letter,
                            &state.stop,
                            &state.remote_end,
                        ) else {
                            return;
                        };
                        letter = unmatched;
                    }
                }
                drop(guard);
                // A phone is a viewer only. End unsolicited new dials
                // promptly without opening a session or sending an offer.
                if letter.note == Note::Dial && letter.round == 0 {
                    if let Some(sender) = out.get() {
                        letter.note = Note::Busy;
                        letter.hints = Default::default();
                        sender.send(from, letter);
                    }
                }
            },
        )?;
        let _ = replies.set(directory.sender.clone());
        Ok(Self {
            directory,
            generation,
            seed,
            active,
        })
    }

    pub(super) fn call(&self, peer: &str, state: &Arc<State>) -> Result<Call, String> {
        let route = Route::online(
            &self.directory,
            &self.directory.endpoint,
            peer,
            self.generation.clone(),
        )?;
        let mut slot = self.active.lock().map_err(|_| "设备目录不可用")?;
        if slot
            .as_ref()
            .and_then(|a| a.state.upgrade())
            .is_some_and(|s| !s.stop.load(Ordering::Acquire))
        {
            return Err("请先结束当前会话".into());
        }
        let (inbox, call) = Call::new(route, random_id(), Access::Ask);
        *slot = Some(Active {
            inbox,
            state: Arc::downgrade(state),
        });
        Ok(call)
    }
}

impl Drop for IrisDirectory {
    fn drop(&mut self) {
        if let Some(s) = self
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .and_then(|a| a.state.upgrade())
        {
            s.stop.store(true, Ordering::Release);
        }
    }
}

/// # Safety
/// Server is a NUL-terminated string. out is writable for capacity bytes.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_endpoint(
    server: *const c_char,
    out: *mut c_char,
    capacity: usize,
) -> i32 {
    let Some(address) =
        (unsafe { string(server, 250) }).and_then(|s| iris_directory::endpoint(&s).ok())
    else {
        return -1;
    };
    unsafe { write_out(out, capacity, &address) }
}

/// # Safety
/// Seed points to 32 bytes. Both strings are NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_directory(
    seed: Option<&[u8; 32]>,
    server: *const c_char,
    peers: *const c_char,
) -> *mut IrisDirectory {
    let (Some(seed), Some(server), Some(peers)) = (seed, unsafe { string(server, 250) }, unsafe {
        string(peers, 128 * 65)
    }) else {
        return null_mut();
    };
    IrisDirectory::new(Zeroizing::new(*seed), server, peers)
        .map_or(null_mut(), |d| Box::into_raw(Box::new(d)))
}

/// # Safety
/// Directory is live. out is writable for capacity bytes.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_snapshot(
    dir: Option<&IrisDirectory>,
    out: *mut c_char,
    capacity: usize,
) -> i32 {
    let Some(dir) = dir else { return -1 };
    let snapshot = dir.directory.sender.snapshot();
    let json =
        serde_json::json!({"connected":snapshot.connected, "online":snapshot.online}).to_string();
    unsafe { write_out(out, capacity, &json) }
}

/// # Safety
/// Called once, with no further borrows of the handle.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_sign_out(dir: *mut IrisDirectory) {
    if !dir.is_null() {
        drop(unsafe { Box::from_raw(dir) });
    }
}

/// # Safety
/// Seed points to 32 bytes and both strings are NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_pair(
    seed: Option<&[u8; 32]>,
    server: *const c_char,
    invite: *const c_char,
    hardware: i32,
    relay: i32,
) -> *mut IrisMobile {
    let (Some(seed), Some(server), Some(invite)) = (seed, unsafe { string(server, 250) }, unsafe {
        string(invite, 256)
    }) else {
        return null_mut();
    };
    if invite.starts_with("IRIS1-") && !crate::desk::valid_path(&server) {
        return null_mut();
    }
    let Ok(server) = iris_directory::endpoint(&server) else {
        return null_mut();
    };
    start(
        viewer(server, invite, String::new(), hardware, relay),
        Some(Zeroizing::new(*seed)),
        None,
    )
}

/// # Safety
/// Directory is live and peer is a NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_dial(
    dir: Option<&IrisDirectory>,
    peer: *const c_char,
    hardware: i32,
    relay: i32,
) -> *mut IrisMobile {
    let (Some(dir), Some(peer)) = (dir, unsafe { string(peer, 64) }) else {
        return null_mut();
    };
    let options = viewer(
        dir.directory.endpoint.clone(),
        String::new(),
        peer,
        hardware,
        relay,
    );
    start(options, Some(dir.seed.clone()), Some(dir))
}
