use super::{capture::Storage, CapturedFrame, Frame, Latest};
use crate::model::CodecTiming;
use crossbeam_channel::{bounded, Receiver, Select, Sender};
use iris_protocol::Lane;
use iris_wan::Login;
use std::{
    ffi::{c_char, c_void, CString},
    ptr::NonNull,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};

type Handle = *mut c_void;
type Notify =
    unsafe extern "C" fn(Handle, i32, i32, *const u8, usize, *const u8, usize, i32, i32) -> i32;
type Exchange = unsafe extern "C" fn(i32, *const u8, usize, *mut u8, usize, Handle) -> i32;

extern "C" {
    fn iris_create(
        user: Handle,
        notify: Notify,
        exchange: Option<Exchange>,
        server: *const c_char,
        login: *const c_char,
        hardware: i32,
        text: i32,
        relay: i32,
    ) -> Handle;
    fn iris_destroy(p: Handle);
    fn iris_resume(p: Handle) -> i32;
    fn iris_login(p: Handle) -> i32;
    fn iris_join(p: Handle, id: *const c_char) -> i32;
    fn iris_direct(
        p: Handle,
        session: *const c_char,
        local: *const c_char,
        remote: *const c_char,
        offer: i32,
    ) -> i32;
    fn iris_signal(p: Handle, msg: *const u8, n: usize) -> i32;
    fn iris_send(p: Handle, id: *const u8, n: usize, msg: *const u8, len: usize, lane: i32) -> i32;
    fn iris_reset_video(p: Handle, id: *const u8, n: usize) -> i32;
    #[cfg(any(target_os = "macos", windows))]
    fn iris_native_frame(p: Handle, id: *const u8, n: usize, handle: Handle) -> i32;
    fn iris_frame(
        p: Handle,
        id: *const u8,
        n: usize,
        data: *const u8,
        len: usize,
        w: i32,
        h: i32,
    ) -> i32;
    fn iris_minimums(p: Handle, id: *const u8, n: usize) -> i32;
}

#[derive(Debug)]
pub enum Event {
    Connection(i32, String),
    Signal(i32, String),
    Message(Vec<u8>),
    Outbound(Vec<u8>),
    Data {
        remote: String,
        lane: Lane,
        bytes: Vec<u8>,
    },
    Stats {
        remote: String,
        relay: bool,
        secure: bool,
        file_stream: bool,
        text_path: bool,
        path_detail: &'static str,
        rtt: i32,
        backend: String,
        codec: Option<Box<CodecTiming>>,
    },
    Failed,
}

struct Context {
    login: Mutex<Login>,
    events: Sender<Event>,
    failed: AtomicBool,
    // Only accept decoded frames from the authenticated peer after approval.
    remote: Mutex<Option<String>>,
    latest: Latest,
}

unsafe fn borrow<'a>(p: *const u8, n: usize) -> &'a [u8] {
    if p.is_null() || n == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(p, n)
    }
}

// native/rtc.cpp emits only a coarse path tag, never a peer address.
// Unknown (including older native libraries) and remote-only relays stay blank.
fn path_detail(relay: bool, flags: i32) -> &'static str {
    match (relay, flags) {
        (false, 3) => "IPv4",
        (false, 5) => "IPv6",
        (true, 7) => "UDP",
        (true, 9) => "TCP",
        (true, 11) => "TLS",
        _ => "",
    }
}

fn codec_report(bytes: &[u8]) -> Option<(Box<CodecTiming>, &[u8])> {
    const SIZE: usize = std::mem::size_of::<CodecTiming>();
    const _: () = assert!(SIZE == 12 * std::mem::size_of::<u64>());
    let (prefix, name) = bytes.split_at_checked(SIZE)?;
    if name.len() > 128 {
        return None;
    }
    // SAFETY: repr(C) with only u64 fields, every bit pattern valid. The
    // native callback lends us a byte array without alignment guarantees.
    let timing = unsafe { prefix.as_ptr().cast::<CodecTiming>().read_unaligned() };
    Some((Box::new(timing), name))
}

unsafe extern "C" fn notify(
    user: Handle,
    kind: i32,
    code: i32,
    id: *const u8,
    n: usize,
    ptr: *const u8,
    len: usize,
    w: i32,
    h: i32,
) -> i32 {
    let ctx = &*user.cast::<Context>();
    let result = std::panic::catch_unwind(|| -> Option<()> {
        if n > 256 || (kind != 1 && len > 262144) || (kind == 2 && len > 32768) {
            return None;
        }
        let remote = std::str::from_utf8(borrow(id, n)).ok()?;
        let bytes = borrow(ptr, len);
        let event = match kind {
            1 => {
                if ctx.remote.lock().ok()?.as_deref() == Some(remote) {
                    ctx.latest.put(Frame::copy(w, h, bytes)?);
                }
                return Some(());
            }
            2 => Event::Data {
                remote: remote.into(),
                lane: match code {
                    0 => Lane::Control,
                    1 => Lane::Motion,
                    2 => Lane::File,
                    _ => return None,
                },
                bytes: bytes.into(),
            },
            3 | 9 => {
                let (codec, backend) = if kind == 9 {
                    let (timing, backend) = codec_report(bytes)?;
                    (Some(timing), backend)
                } else {
                    (None, bytes)
                };
                Event::Stats {
                    remote: remote.into(),
                    relay: code == 1,
                    secure: h & 1 != 0,
                    file_stream: h & 0x10 != 0,
                    text_path: h & 0x20 != 0,
                    path_detail: path_detail(code == 1, h & 0xf),
                    rtt: w,
                    backend: String::from_utf8_lossy(backend).into_owned(),
                    codec,
                }
            }
            4 => Event::Connection(code, remote.into()),
            5 => Event::Signal(code, remote.into()),
            6 => Event::Message(bytes.into()),
            7 => Event::Outbound(bytes.into()),
            _ => Event::Failed,
        };
        ctx.events.try_send(event).ok()
    });
    if matches!(result, Ok(Some(()))) {
        0
    } else {
        ctx.failed.store(true, Ordering::Release);
        -1
    }
}

unsafe extern "C" fn exchange(
    stage: i32,
    p: *const u8,
    n: usize,
    out: *mut u8,
    cap: usize,
    user: Handle,
) -> i32 {
    let ctx = &*user.cast::<Context>();
    std::panic::catch_unwind(|| -> Option<i32> {
        if n > 1024 * 1024 {
            return None;
        }
        let reply = ctx.login.lock().ok()?.exchange(stage, borrow(p, n)).ok()?;
        if reply.len() > cap {
            return None;
        }
        if !reply.is_empty() {
            if out.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(reply.as_ptr(), out, reply.len());
        }
        i32::try_from(reply.len()).ok()
    })
    .ok()
    .flatten()
    .unwrap_or(-1)
}

fn check(code: i32) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!("MiniRTC 调用失败（{code}）"))
    }
}
fn c(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| "地址格式有误".into())
}

/// Owned solely by the session thread. The pinned callback allocation outlives DestroyPeer.
pub struct Peer {
    ptr: NonNull<c_void>,
    ctx: Box<Context>,
    pub events: Receiver<Event>,
}
impl Drop for Peer {
    fn drop(&mut self) {
        unsafe { iris_destroy(self.ptr.as_ptr()) }
    }
}

impl Peer {
    pub fn new(
        server: &str,
        host: bool,
        hardware: bool,
        text: bool,
        relay: bool,
    ) -> Result<Self, String> {
        let (events, rx) = bounded(512);
        let login = Login::new(host)?;
        let id = c(login.user_id())?;
        let ctx = Box::new(Context {
            login: Mutex::new(login),
            events,
            failed: AtomicBool::new(false),
            remote: Mutex::new(None),
            latest: Latest::notifying(),
        });
        let hook = if host && !server.is_empty() {
            Some(exchange as Exchange)
        } else {
            None
        };
        let raw = unsafe {
            iris_create(
                std::ptr::from_ref(&*ctx).cast_mut().cast(),
                notify,
                hook,
                c(server)?.as_ptr(),
                id.as_ptr(),
                hardware.into(),
                text.into(),
                relay.into(),
            )
        };
        Ok(Self {
            ptr: NonNull::new(raw).ok_or("无法创建 MiniRTC 实例")?,
            ctx,
            events: rx,
        })
    }
    fn raw(&self) -> Handle {
        self.ptr.as_ptr()
    }
    pub fn healthy(&self) -> bool {
        !self.ctx.failed.load(Ordering::Acquire)
    }
    pub fn accept_frames(&self, id: &str) {
        *self.ctx.remote.lock().unwrap() = Some(id.into())
    }
    /// Wait without consuming events. Only watch frames when the caller can
    /// drain them. Keep the viewer sender alive for the duration of the wait
    /// because a disconnected channel also reports readiness.
    pub fn wait_for_activity<T>(&self, viewer: Option<&Receiver<T>>, timeout: Duration) -> bool {
        let mut activity = Select::new();
        activity.recv(&self.events);
        if let Some(feedback) = viewer {
            activity.recv(feedback);
            if let Some((_, ready)) = &self.ctx.latest.ready {
                activity.recv(ready);
            }
        }
        activity.ready_timeout(timeout).is_ok()
    }
    pub fn take(&self) -> Option<Frame> {
        self.ctx.latest.take()
    }
    pub fn direct(&self, sid: &str, local: &str, remote: &str, offer: bool) -> Result<(), String> {
        check(unsafe {
            iris_direct(
                self.raw(),
                c(sid)?.as_ptr(),
                c(local)?.as_ptr(),
                c(remote)?.as_ptr(),
                offer.into(),
            )
        })
    }
    pub fn resume(&self) -> Result<(), String> {
        check(unsafe { iris_resume(self.raw()) })
    }
    pub fn login(&self) -> Result<(), String> {
        check(unsafe { iris_login(self.raw()) })
    }
    pub fn issue(&self, id: &str) -> Result<(), String> {
        let msg = self.ctx.login.lock().unwrap().issue(id)?;
        self.signal(&msg)
    }
    pub fn receive(&self, msg: &[u8]) -> Result<Option<iris_wan::InviteUpdate>, String> {
        self.ctx.login.lock().unwrap().receive_update(msg)
    }
    pub fn join(&self, target: &str) -> Result<(), String> {
        check(unsafe { iris_join(self.raw(), c(target)?.as_ptr()) })
    }
    pub fn signal(&self, msg: &[u8]) -> Result<(), String> {
        check(unsafe { iris_signal(self.raw(), msg.as_ptr(), msg.len()) })
    }
    pub fn text_quality(&self, id: &str) -> Result<(), String> {
        check(unsafe { iris_minimums(self.raw(), id.as_ptr(), id.len()) })
    }
    pub fn send(&self, id: &str, msg: &[u8], lane: Lane) -> Result<bool, String> {
        let rc = unsafe {
            iris_send(
                self.raw(),
                id.as_ptr(),
                id.len(),
                msg.as_ptr(),
                msg.len(),
                lane as i32,
            )
        };
        if rc == -3 {
            return Ok(false);
        }
        check(rc)?;
        Ok(true)
    }
    /// Call between dropping the old source's refresh and submitting the new
    /// display. A failed resume may leave video paused, so end the session on
    /// error. Already transmitted frames still need a receiver-side barrier.
    pub fn reset_video(&self, id: &str) -> Result<(), String> {
        check(unsafe { iris_reset_video(self.raw(), id.as_ptr(), id.len()) })
    }
    pub fn captured_frame(&self, id: &str, frame: &CapturedFrame) -> Result<(), String> {
        match &frame.storage {
            Storage::Packed(f) => self.frame(id, f),
            #[cfg(any(target_os = "macos", windows))]
            Storage::Native(f) => {
                check(unsafe { iris_native_frame(self.raw(), id.as_ptr(), id.len(), f.0.as_ptr()) })
            }
        }
    }
    pub fn frame(&self, id: &str, f: &Frame) -> Result<(), String> {
        check(unsafe {
            iris_frame(
                self.raw(),
                id.as_ptr(),
                id.len(),
                f.bytes.as_ptr(),
                f.bytes.len(),
                f.width,
                f.height,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codec_prefix_is_bounded_and_does_not_pollute_the_backend_name() {
        let mut report = vec![0u8];
        for field in 1u64..=12 {
            report.extend_from_slice(&field.to_ne_bytes());
        }
        report.extend_from_slice(b"VideoToolbox");
        let (timing, name) = codec_report(&report[1..]).unwrap();
        assert_eq!(name, b"VideoToolbox");
        assert_eq!(timing.prepare.samples, 1);
        assert_eq!(timing.encode.total_us, 5);
        assert_eq!(timing.decode.max_us, 9);
        assert_eq!(timing.pixel_buffer_frames, 10);
        assert_eq!(timing.scaled_pixel_buffer_frames, 11);
        assert_eq!(timing.materialized_frames, 12);
        assert!(codec_report(&report[1..96]).is_none());
        assert!(codec_report(&[0; 96 + 129]).is_none());
    }

    #[test]
    fn timed_and_route_only_stats_keep_the_same_flags_and_backend() {
        let peer = Peer::new("", false, false, true, false).unwrap();
        let ctx = std::ptr::from_ref(&*peer.ctx).cast_mut().cast();
        for kind in [9, 3] {
            let mut data = Vec::new();
            if kind == 9 {
                for field in 1u64..=12 {
                    data.extend_from_slice(&field.to_ne_bytes());
                }
            }
            data.extend_from_slice(b"VideoToolbox");
            let result = unsafe {
                notify(
                    ctx,
                    kind,
                    1,
                    b"id".as_ptr(),
                    2,
                    data.as_ptr(),
                    data.len(),
                    8,
                    0x17,
                )
            };
            assert_eq!(result, 0);
            let Event::Stats {
                remote,
                relay,
                secure,
                file_stream,
                path_detail,
                rtt,
                backend,
                codec,
                ..
            } = peer.events.try_recv().unwrap()
            else {
                panic!("expected network stats")
            };
            assert!(secure && relay && file_stream);
            assert_eq!(remote, "id");
            assert_eq!(path_detail, "UDP");
            assert_eq!(rtt, 8);
            assert_eq!(backend, "VideoToolbox");
            assert_eq!(codec.map(|c| c.encode.samples), (kind == 9).then_some(4));
        }
    }

    #[test]
    fn path_requires_a_matching_selected_pair() {
        for (flags, relay, detail) in [
            (3, false, "IPv4"),
            (5, false, "IPv6"),
            (7, true, "UDP"),
            (9, true, "TCP"),
            (11, true, "TLS"),
        ] {
            assert_eq!(path_detail(relay, flags), detail);
            assert_eq!(path_detail(!relay, flags), "");
            assert_eq!(path_detail(relay, flags & !1), "");
        }
        for flags in [0, 1, 13] {
            assert_eq!(path_detail(true, flags), "");
            assert_eq!(path_detail(false, flags), "");
        }
    }

    #[test]
    fn waiting_preserves_input_and_transport_order() {
        let peer = Peer::new("", false, false, true, false).unwrap();
        let (tx, feedback) = bounded(2);
        let timeout = Duration::from_secs(1);
        assert!(!peer.wait_for_activity(Some(&feedback), Duration::from_millis(2)));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                tx.send("down").unwrap();
                tx.send("up").unwrap();
            });
            assert!(peer.wait_for_activity(Some(&feedback), timeout));
        });
        assert_eq!(feedback.try_iter().collect::<Vec<_>>(), ["down", "up"]);
        for code in [1, 2] {
            peer.ctx
                .events
                .send(Event::Connection(code, "id".into()))
                .unwrap();
        }
        for code in [1, 2] {
            assert!(peer.wait_for_activity::<()>(None, timeout));
            assert!(matches!(peer.events.try_recv(), Ok(Event::Connection(n, _)) if n == code));
        }
        assert!(!peer.wait_for_activity::<()>(None, Duration::ZERO));
    }

    #[test]
    fn many_decodes_trigger_one_wake_until_the_latest_frame_is_taken() {
        let peer = Peer::new("", false, false, true, false).unwrap();
        let (_tx, feedback) = bounded::<()>(1);
        let frame = |n| Frame::copy(2, 2, &[n; 6]).unwrap();
        for n in 1..=100 {
            peer.ctx.latest.put(frame(n));
        }
        assert!(peer.events.is_empty());
        assert!(!peer.wait_for_activity::<()>(None, Duration::ZERO));
        assert!(peer.wait_for_activity(Some(&feedback), Duration::ZERO));
        assert_eq!(peer.take().unwrap().bytes[0], 100);
        assert!(!peer.wait_for_activity(Some(&feedback), Duration::ZERO));
        peer.ctx.latest.put(frame(101));
        assert!(peer.wait_for_activity(Some(&feedback), Duration::ZERO));
        assert_eq!(peer.take().unwrap().bytes[0], 101);
        assert!(!peer.wait_for_activity(Some(&feedback), Duration::ZERO));
    }

    #[test]
    fn reset_video_rejects_missing_peer() {
        let peer = Peer::new("", false, false, true, false).unwrap();
        assert!(peer.reset_video("").is_err());
        assert!(peer.reset_video("absent").is_err());
        assert!(peer.healthy());
    }

    #[test]
    fn create_destroy_without_connecting() {
        for i in 0..100 {
            let peer = Peer::new("", i % 2 == 0, false, true, false).unwrap();
            assert!(peer.healthy());
        }
    }
}
