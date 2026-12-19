use super::{Frame, Latest};
use std::{ffi::c_void, ptr::NonNull};

type Handle = *mut c_void;
extern "C" {
    #[cfg(target_os = "linux")]
    fn iris_capture_view_only() -> i32;
    fn iris_capture_start(
        fps: i32,
        callback: unsafe extern "C" fn(Handle, *const u8, i32, i32),
        user: Handle,
    ) -> Handle;
    fn iris_capture_stop(ctx: Handle);
    fn iris_capture_status(ctx: Handle) -> i32;
}

pub struct Capture {
    handle: NonNull<c_void>,
    frames: Box<Latest>,
}

unsafe extern "C" fn sample(user: Handle, bytes: *const u8, w: i32, h: i32) {
    if bytes.is_null() {
        return;
    }
    let Some(len) = Frame::size(w, h) else { return };
    let _ = std::panic::catch_unwind(|| {
        let raw = std::slice::from_raw_parts(bytes, len);
        (*user.cast::<Latest>()).put(Frame {
            width: w,
            height: h,
            bytes: raw.into(),
        });
    });
}

impl Capture {
    // Request permission on its own thread: a user may take much longer to
    // answer a system sheet than the heartbeat grace period.
    #[cfg(target_os = "macos")]
    pub fn request_permission() -> Result<Option<crossbeam_channel::Receiver<bool>>, String> {
        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGPreflightScreenCaptureAccess() -> bool;
            fn CGRequestScreenCaptureAccess() -> bool;
        }
        if unsafe { CGPreflightScreenCaptureAccess() } {
            return Ok(None);
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("iris-screen-permission".into())
            .spawn(move || {
                let granted =
                    unsafe { CGRequestScreenCaptureAccess() && CGPreflightScreenCaptureAccess() };
                let _ = tx.send(granted);
            })
            .map_err(|_| "无法请求屏幕录制授权")?;
        Ok(Some(rx))
    }

    #[cfg(target_os = "linux")]
    pub fn view_only() -> bool {
        unsafe { iris_capture_view_only() != 0 }
    }
    #[cfg(not(target_os = "linux"))]
    pub fn view_only() -> bool {
        false
    }

    pub fn start(text: bool) -> Result<Self, String> {
        let frames = Box::new(Latest::default());
        let handle = unsafe {
            iris_capture_start(
                if text { 30 } else { 60 },
                sample,
                std::ptr::from_ref(&*frames).cast_mut().cast(),
            )
        };
        Ok(Self {
            handle: NonNull::new(handle).ok_or("无法采集主屏幕，请检查录屏权限和桌面状态")?,
            frames,
        })
    }
    pub fn check(&self) -> Result<(), String> {
        if unsafe { iris_capture_status(self.handle.as_ptr()) } != 0 {
            return Err(if Self::view_only() {
                "已取消共享或系统已停止屏幕采集"
            } else {
                "桌面或权限已变化，共享已停止"
            }
            .into());
        }
        Ok(())
    }
    pub fn take(&self) -> Option<Frame> {
        self.frames.take()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // The platform adapter joins or drains its callback queue before returning.
        unsafe { iris_capture_stop(self.handle.as_ptr()) }
    }
}
