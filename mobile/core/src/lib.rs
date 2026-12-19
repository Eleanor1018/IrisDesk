//! Native mobile controller. One worker owns the transport. The platform
//! pulls the latest NV12 frame and acknowledges presentation separately.
#![deny(unsafe_op_in_unsafe_fn)]
mod session;
use crossbeam_channel::{bounded, Sender};
use iris_link::{
    model::{Options, Phase, Quality, Role, Shared},
    native::Latest,
};
use iris_protocol::Action;
use serde_json::json;
use std::{
    ffi::{c_char, c_void, CStr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
};

#[derive(Default)]
struct State {
    status: Shared,
    frames: Latest,
    delivered: Mutex<Option<(i32, i32)>>,
    presented: AtomicBool,
    stop: AtomicBool,
}

pub struct IrisMobile {
    state: Arc<State>,
    input: Sender<Action>,
    worker: JoinHandle<()>,
}

fn open(mut options: Options) -> Result<IrisMobile, String> {
    options.validate()?;
    let state = Arc::new(State::default());
    state
        .status
        .lock()
        .unwrap()
        .set(Phase::Connecting, "正在连接");
    let client = state.clone();
    let (input, rx) = bounded(256);
    let worker = std::thread::Builder::new()
        .name("iris-mobile".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                session::run(&client, options, rx)
            }))
            .unwrap_or_else(|_| Err("会话异常结束".into()));
            let mut s = client.status.lock().unwrap_or_else(|e| e.into_inner());
            match result {
                Err(e) if !client.stop.load(Ordering::Acquire) => s.set(Phase::Error, &e),
                _ => s.set(Phase::Idle, ""),
            }
            client.stop.store(true, Ordering::Release);
            client.frames.take();
        })
        .map_err(|_| "无法启动会话")?;
    Ok(IrisMobile {
        state,
        input,
        worker,
    })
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
    let start = || {
        Some(Options {
            role: Role::Viewer,
            identity: false,
            expected_peer: unsafe { string(expected_peer, 64) }?,
            invite: unsafe { string(invite, 256) }?,
            server: unsafe { string(server, 250) }?,
            quality: Quality::Text,
            hardware: hardware != 0,
            relay: relay != 0,
            pixel_perfect: false,
            clipboard: false,
        })
    };
    start()
        .and_then(|o| open(o).ok())
        .map_or(std::ptr::null_mut(), |h| Box::into_raw(Box::new(h)))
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
    let text = json!({"phase":phase,"message":s.message,"control":s.control_granted,
        "checkCode":s.check_code,"route":s.route,"peerId":s.peer_id,"rtt":s.rtt})
    .to_string();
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
    let (Some(h), Some(cb)) = (handle, callback) else {
        return -1;
    };
    let Some(f) = h.state.frames.take() else {
        return 0;
    };
    if h.state.stop.load(Ordering::Acquire) {
        return 0;
    }
    let Ok(mut delivered) = h.state.delivered.lock() else {
        return -1;
    };
    *delivered = Some((f.width, f.height));
    drop(delivered);
    unsafe { cb(context, f.bytes.as_ptr(), f.width, f.height) };
    1
}

#[no_mangle]
pub extern "C" fn iris_mobile_presented(handle: Option<&IrisMobile>) -> i32 {
    let Some(h) = handle else { return -1 };
    if h.state.stop.load(Ordering::Acquire) || !h.state.delivered.lock().is_ok_and(|d| d.is_some())
    {
        return -1;
    }
    h.state.presented.store(true, Ordering::Release);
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
    let Some(h) = handle else { return -1 };
    if h.state.stop.load(Ordering::Acquire)
        || !h
            .state
            .status
            .lock()
            .is_ok_and(|s| s.phase == Phase::Streaming && s.control_granted)
    {
        return -1;
    }
    let Some(a) = unsafe { string(action, 2048) }
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(allowed)
    else {
        return -1;
    };
    let motion = matches!(a, Action::Move(..));
    if h.input.try_send(a).is_err() {
        // Never lose a key-up and keep injecting with an unknown modifier state.
        if !motion {
            h.state.stop.store(true, Ordering::Release);
        }
        return -1;
    }
    0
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
    fn reject_oversize_text_and_invalid_button() {
        assert!(allowed(&Action::Text("字".repeat(85))));
        assert!(!allowed(&Action::Text("字".repeat(86))));
        assert!(!allowed(&Action::Text("line\nfeed".into())));
        assert!(!allowed(&Action::Text("tab\t".into())));
        assert!(!allowed(&Action::Button(100, 500, 0, true)));
    }
}
