//! Native mobile controller. One worker owns the transport. The platform
//! pulls the latest NV12 frame and acknowledges presentation separately.
#![deny(unsafe_op_in_unsafe_fn)]
mod desk;
pub use desk::iris_mobile_desk_endpoint;
mod directory;
pub use directory::*;
mod input;
pub use input::iris_mobile_text_at;
mod session;
use iris_link::{
    model::{Options, Phase, Quality, Role, Shared},
    native::Frame,
};
use iris_protocol::{Action, EndReason};
use zeroize::Zeroizing;

type Seed = Zeroizing<[u8; 32]>;
use serde_json::json;
use std::{
    ffi::{c_char, c_void, CStr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread::JoinHandle,
};

#[derive(Default)]
struct State {
    status: Shared,
    input: Mutex<input::Queue>,
    display: Mutex<Display>,
    remote_end: Mutex<Option<EndReason>>,
    stop: AtomicBool,
    desk_endpoint: OnceLock<Zeroizing<String>>,
}

// Frame handoff and its presentation token change atomically on reconnect.
// Never hold this mutex through a platform callback or a GPU submission.
#[derive(Default)]
struct Display {
    epoch: u32,
    pending: Option<Frame>,
    // Android may replace its Surface while the remote desktop is still.
    // Retain one Arc to the delivered sample, not another NV12 allocation.
    redraw: Option<Frame>,
    delivered: Option<(i32, i32)>,
    presented: bool,
}

impl Display {
    fn take(&mut self, surface: Option<bool>) -> Option<Frame> {
        if let Some(f) = self.pending.take() {
            self.delivered = Some((f.width, f.height));
            self.redraw = surface.map(|_| f.clone());
            Some(f)
        } else if surface == Some(true) {
            self.redraw.clone()
        } else {
            None
        }
    }
}

impl State {
    fn begin(&self, epoch: u32) {
        let mut status = self.status.lock().unwrap();
        status.set(
            Phase::Connecting,
            if epoch == 1 {
                "正在连接"
            } else {
                "正在重新连接"
            },
        );
        self.input.lock().unwrap().clear();
        status.peer_id.clear();
        status.route.clear();
        status.rtt = 0;
        *self.display.lock().unwrap() = Display {
            epoch,
            ..Display::default()
        };
    }
}

pub struct IrisMobile {
    state: Arc<State>,
    worker: JoinHandle<()>,
}

// A desktop can report a generic failure before sending its grant. The
// protocol does not expose whether capture, permissions or input failed.
fn remote_failure(pairing: bool, phase: Phase) -> &'static str {
    if pairing && matches!(phase, Phase::Waiting | Phase::Approval) {
        "电脑未能开始共享。请在电脑上检查录屏和控制权限，再用新的验证码连接。"
    } else {
        "对方的会话发生错误"
    }
}

fn end_message(reason: EndReason, pairing: bool, phase: Phase) -> &'static str {
    match reason {
        EndReason::Declined => "对方拒绝了连接请求",
        EndReason::Stopped => "对方已结束会话",
        EndReason::Failed => remote_failure(pairing, phase),
    }
}

fn open(
    mut options: Options,
    seed: Option<Seed>,
    directory: Option<&directory::IrisDirectory>,
) -> Result<IrisMobile, String> {
    let state = Arc::new(State::default());
    let call = if let Some(dir) = directory {
        Some(dir.call(&options.expected_peer, &state)?)
    } else {
        options.validate()?;
        None
    };
    let desk = desk::Dial::take(&mut options)?;
    let pairing = desk.is_some();
    state.begin(1);
    let client = state.clone();
    let worker = std::thread::Builder::new()
        .name("iris-mobile".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                session::run(&client, options, seed, call, desk)
            }))
            .unwrap_or_else(|_| Err("会话异常结束".into()));
            let mut s = client.status.lock().unwrap_or_else(|e| e.into_inner());
            let reason = *client.remote_end.lock().unwrap_or_else(|e| e.into_inner());
            match reason {
                Some(reason) => {
                    let message = end_message(reason, pairing, s.phase);
                    s.set(Phase::Error, message);
                }
                None => match result {
                    Err(e) if !client.stop.load(Ordering::Acquire) => s.set(Phase::Error, &e),
                    _ => s.set(Phase::Idle, ""),
                },
            }
            client.stop.store(true, Ordering::Release);
            let mut d = client.display.lock().unwrap_or_else(|e| e.into_inner());
            d.pending = None;
            d.redraw = None;
        })
        .map_err(|_| "无法启动会话")?;
    Ok(IrisMobile { state, worker })
}

unsafe fn string(p: *const c_char, max: usize) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let bytes = unsafe { CStr::from_ptr(p) }.to_bytes();
    (bytes.len() <= max)
        .then(|| std::str::from_utf8(bytes).ok().map(str::to_owned))
        .flatten()
}

/// # Safety
/// The three arguments must be valid, NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_open(
    server: *const c_char,
    invite: *const c_char,
    expected_peer: *const c_char,
    hardware: i32,
    relay: i32,
) -> *mut IrisMobile {
    let Some(server) = (unsafe { string(server, 250) }) else {
        return std::ptr::null_mut();
    };
    let Some(invite) = (unsafe { string(invite, 256) }) else {
        return std::ptr::null_mut();
    };
    let Some(peer) = (unsafe { string(expected_peer, 64) }) else {
        return std::ptr::null_mut();
    };
    start(viewer(server, invite, peer, hardware, relay), None, None)
}

fn viewer(
    server: String,
    invite: String,
    expected_peer: String,
    hardware: i32,
    relay: i32,
) -> Options {
    Options {
        role: Role::Viewer,
        identity: false,
        expected_peer,
        invite,
        server,
        quality: Quality::Text,
        hardware: hardware != 0,
        relay: relay != 0,
        pixel_perfect: false,
        clipboard: false,
    }
}

fn start(
    mut options: Options,
    seed: Option<Seed>,
    dir: Option<&directory::IrisDirectory>,
) -> *mut IrisMobile {
    options.identity = seed.is_some();
    open(options, seed, dir).map_or(std::ptr::null_mut(), |h| Box::into_raw(Box::new(h)))
}

/// # Safety
/// Handle must be live and out must point at capacity writable bytes.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_status(
    handle: Option<&IrisMobile>,
    out: *mut c_char,
    capacity: usize,
) -> i32 {
    let Some(h) = handle else { return -1 };
    let s = h.state.status.lock().unwrap_or_else(|e| e.into_inner());
    let phase = match s.phase {
        Phase::Idle => "ended",
        Phase::Streaming => "streaming",
        Phase::Error => "error",
        Phase::Waiting => "waiting",
        Phase::Approval => "granted",
        _ => "connecting",
    };
    let epoch = h
        .state
        .display
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .epoch;
    // A directory End sets stop before the worker has finished closing
    // the transport. A concurrent input failure must see the remote reason.
    let mut message = s.message.as_str();
    let mut phase = phase;
    if s.phase == Phase::Streaming && h.state.stop.load(Ordering::Acquire) {
        if let Some(reason) = *h.state.remote_end.lock().unwrap_or_else(|e| e.into_inner()) {
            phase = "error";
            message = end_message(reason, false, s.phase);
        }
    }
    let text = json!({"epoch":epoch,"phase":phase,"message":message,
        "control":s.control_granted && phase == "streaming",
        "checkCode":s.check_code,"route":s.route,"peerId":s.peer_id,"rtt":s.rtt})
    .to_string();
    unsafe { write_out(out, capacity, &text) }
}

unsafe fn write_out(out: *mut c_char, capacity: usize, text: &str) -> i32 {
    if out.is_null() || capacity <= text.len() {
        return -1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), out.cast(), text.len());
        *out.add(text.len()) = 0;
    }
    text.len() as i32
}

type FrameCallback = unsafe extern "C" fn(*mut c_void, *const u8, i32, i32);
/// # Safety
/// Callback is synchronous. It cannot retain the buffer or close the live handle.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_frame(
    handle: Option<&IrisMobile>,
    callback: Option<FrameCallback>,
    context: *mut c_void,
) -> i32 {
    unsafe { iris_mobile_frame_at(handle, 1, callback, context) }
}

/// # Safety
/// Same obligations as iris_mobile_frame. The callback belongs to epoch.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_frame_at(
    handle: Option<&IrisMobile>,
    epoch: u32,
    callback: Option<FrameCallback>,
    context: *mut c_void,
) -> i32 {
    unsafe { draw(handle, epoch, None, callback, context) }
}

/// # Safety
/// Same obligations as iris_mobile_frame_at. A replacement native surface
/// can redisplay the last delivered sample, but never from an earlier epoch.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_surface_at(
    handle: Option<&IrisMobile>,
    epoch: u32,
    redraw: i32,
    callback: Option<FrameCallback>,
    context: *mut c_void,
) -> i32 {
    unsafe { draw(handle, epoch, Some(redraw != 0), callback, context) }
}

unsafe fn draw(
    handle: Option<&IrisMobile>,
    epoch: u32,
    surface: Option<bool>,
    callback: Option<FrameCallback>,
    context: *mut c_void,
) -> i32 {
    let (Some(h), Some(cb)) = (handle, callback) else {
        return -1;
    };
    let Ok(mut d) = h.state.display.lock() else {
        return -1;
    };
    if d.epoch != epoch || h.state.stop.load(Ordering::Acquire) {
        return 0;
    }
    let Some(f) = d.take(surface) else { return 0 };
    drop(d);
    unsafe { cb(context, f.bytes.as_ptr(), f.width, f.height) };
    1
}

#[no_mangle]
pub extern "C" fn iris_mobile_presented(handle: Option<&IrisMobile>) -> i32 {
    iris_mobile_presented_at(handle, 1)
}

#[no_mangle]
pub extern "C" fn iris_mobile_presented_at(handle: Option<&IrisMobile>, epoch: u32) -> i32 {
    let Some(h) = handle else { return -1 };
    let Ok(mut d) = h.state.display.lock() else {
        return -1;
    };
    if d.epoch != epoch {
        return -2;
    }
    if h.state.stop.load(Ordering::Acquire) || d.delivered.is_none() {
        return -1;
    }
    d.presented = true;
    0
}

fn allowed(a: &Action) -> bool {
    match a {
        Action::Button(_, _, b, _) => (1..=3).contains(b),
        Action::Text(s) => !s.is_empty() && s.len() <= 255 && !s.chars().any(char::is_control),
        _ => true,
    }
}

/// # Safety
/// Handle must be live and action must be a NUL-terminated UTF-8 JSON value.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_input(
    handle: Option<&IrisMobile>,
    action: *const c_char,
) -> i32 {
    unsafe { iris_mobile_input_at(handle, 1, action) }
}

/// # Safety
/// Same obligations as iris_mobile_input. Do not relabel queued input on retries.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_input_at(
    handle: Option<&IrisMobile>,
    epoch: u32,
    action: *const c_char,
) -> i32 {
    let Some(h) = handle else { return -1 };
    let Some(a) = unsafe { string(action, 2048) }
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(allowed)
    else {
        return -1;
    };
    h.enqueue(epoch, |queue| {
        let motion = matches!(a, Action::Move(..));
        if !queue.push(a) {
            // Never lose a key-up and keep injecting with an unknown modifier state.
            if !motion {
                h.state.stop.store(true, Ordering::Release);
            }
            return Err(-1);
        }
        Ok(())
    })
}

#[no_mangle]
pub extern "C" fn iris_mobile_stop(handle: Option<&IrisMobile>) {
    if let Some(h) = handle {
        h.state.stop.store(true, Ordering::Release);
    }
}

/// # Safety
/// Call exactly once, after every polling, renderer and input call has returned.
#[no_mangle]
pub unsafe extern "C" fn iris_mobile_close(handle: *mut IrisMobile) {
    if !handle.is_null() {
        let h = unsafe { Box::from_raw(handle) };
        iris_mobile_stop(Some(&h));
        let _ = h.worker.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_initial_desktop_pairing_suggests_checking_host_permissions() {
        for phase in [Phase::Waiting, Phase::Approval] {
            assert!(remote_failure(true, phase).contains("新的验证码"));
            assert!(!remote_failure(false, phase).contains("验证码"));
        }
        assert!(!remote_failure(true, Phase::Streaming).contains("验证码"));
    }

    #[test]
    fn reject_oversize_text_and_invalid_button() {
        assert!(allowed(&Action::Text("字".repeat(85))));
        assert!(!allowed(&Action::Text("字".repeat(86))));
        assert!(!allowed(&Action::Text("line\nfeed".into())));
        assert!(!allowed(&Action::Text("tab\t".into())));
        assert!(!allowed(&Action::Button(100, 500, 0, true)));
    }
}

#[cfg(test)]
mod epochs {
    use super::*;

    #[test]
    fn replacement_surface_borrows_the_same_sample_without_replaying_motion() {
        let mut display = Display::default();
        let frame = Frame {
            width: 2,
            height: 2,
            bytes: vec![11; 6].into(),
        };
        display.pending = Some(frame.clone());
        let first = display.take(Some(false)).unwrap();
        assert!(Arc::ptr_eq(&first.bytes, &frame.bytes));
        assert!(display.take(Some(false)).is_none());
        let redraw = display.take(Some(true)).unwrap();
        assert!(Arc::ptr_eq(&redraw.bytes, &frame.bytes));
        display.pending = Some(frame.clone());
        assert!(display.take(None).is_some());
        assert!(display.redraw.is_none());
    }

    #[test]
    fn a_directory_end_wins_over_input_while_transport_is_closing() {
        let h = IrisMobile {
            state: Arc::new(State::default()),
            worker: std::thread::spawn(|| {}),
        };
        h.state.begin(1);
        {
            let mut s = h.state.status.lock().unwrap();
            s.set(Phase::Streaming, "已连接");
            s.control_granted = true;
        }
        *h.state.remote_end.lock().unwrap() = Some(EndReason::Stopped);
        h.state.stop.store(true, Ordering::Release);
        assert_eq!(
            unsafe { iris_mobile_input_at(Some(&h), 1, c"\"Release\"".as_ptr()) },
            -1
        );
        let mut bytes = [0u8; 2048];
        let n = unsafe { iris_mobile_status(Some(&h), bytes.as_mut_ptr().cast(), bytes.len()) };
        let value: serde_json::Value = serde_json::from_slice(&bytes[..n as usize]).unwrap();
        assert_eq!(value["phase"], "error");
        assert_eq!(value["control"], false);
        assert_eq!(value["message"], "对方已结束会话");
        h.worker.join().unwrap();
    }

    #[test]
    fn stale_ack_and_actions_cannot_escape_a_replaced_transport() {
        let state = Arc::new(State::default());
        let handle = IrisMobile {
            state,
            worker: std::thread::spawn(|| {}),
        };
        let h = Some(&handle);
        handle.state.begin(1);
        let command = c"\"Release\"".as_ptr();
        assert_eq!(iris_mobile_presented_at(h, 1), -1);
        assert_eq!(unsafe { iris_mobile_input_at(h, 1, command) }, -1);
        handle.state.display.lock().unwrap().delivered = Some((2, 2));
        assert_eq!(iris_mobile_presented_at(h, 1), 0);
        {
            let mut s = handle.state.status.lock().unwrap();
            s.show_check(123456).unwrap();
            s.control_granted = true;
        }
        handle.state.begin(2);
        {
            let s = handle.state.status.lock().unwrap();
            assert!(s.check_code.is_empty() && !s.control_granted);
        }
        assert_eq!(iris_mobile_presented_at(h, 1), -2);
        assert_eq!(iris_mobile_presented_at(h, 2), -1);
        {
            let mut d = handle.state.display.lock().unwrap();
            assert!(!d.presented && d.delivered.is_none());
            d.delivered = Some((4, 4));
        }
        assert_eq!(iris_mobile_presented_at(h, 2), 0);
        {
            let mut s = handle.state.status.lock().unwrap();
            s.set(Phase::Streaming, "");
            s.control_granted = true;
        }
        assert_eq!(unsafe { iris_mobile_input_at(h, 1, command) }, -2);
        assert_eq!(unsafe { iris_mobile_input_at(h, 2, command) }, 0);
        assert_eq!(handle.state.input.lock().unwrap().take(), [Action::Release]);
        handle.worker.join().unwrap();
    }
}
