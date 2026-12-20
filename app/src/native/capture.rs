use super::{Frame, Latest};
use std::{ffi::c_void, ptr::NonNull};

type Handle = *mut c_void;
type Sample = unsafe extern "C" fn(Handle, *const u8, i32, i32);
extern "C" {
    #[cfg(target_os = "linux")]
    fn iris_capture_view_only() -> i32;
    #[cfg(target_os = "linux")]
    fn iris_capture_start_wayland(fps: i32, callback: Sample, user: Handle, control: i32)
        -> Handle;
    #[cfg(target_os = "linux")]
    fn iris_capture_input(ctx: Handle, kind: i32, a: i32, b: i32, c: i32, d: i32) -> i32;
    fn iris_capture_start(fps: i32, callback: Sample, user: Handle) -> Handle;
    fn iris_capture_stop(ctx: Handle);
    fn iris_capture_status(ctx: Handle) -> i32;
}

pub struct Capture {
    handle: NonNull<c_void>,
    frames: Box<Latest>,
    portal_control: Option<bool>,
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
    pub fn portal_required() -> bool {
        // The original ABI identifies desktops where a direct capture is view-only.
        unsafe { iris_capture_view_only() != 0 }
    }
    #[cfg(not(target_os = "linux"))]
    pub fn portal_required() -> bool {
        false
    }

    /// None uses the direct backend. Some requests a fresh portal session,
    /// with input devices only when the local user explicitly approved control.
    pub fn start(text: bool, portal_control: Option<bool>) -> Result<Self, String> {
        if portal_control.is_some() != Self::portal_required() {
            return Err("桌面环境已变化，请重新授权".into());
        }
        let frames = Box::new(Latest::default());
        let user = std::ptr::from_ref(&*frames).cast_mut().cast();
        let fps = if text { 30 } else { 60 };
        let handle = unsafe {
            match portal_control {
                #[cfg(target_os = "linux")]
                Some(control) => iris_capture_start_wayland(fps, sample, user, control.into()),
                #[cfg(not(target_os = "linux"))]
                Some(_) => return Err("当前系统不支持 Wayland".into()),
                None => iris_capture_start(fps, sample, user),
            }
        };
        Ok(Self {
            handle: NonNull::new(handle).ok_or("无法采集屏幕，请检查系统权限和桌面状态")?,
            frames,
            portal_control,
        })
    }

    #[cfg(target_os = "linux")]
    pub fn portal_input(
        &self,
        action: crate::protocol::Action,
        remote_mac: bool,
    ) -> Result<(), String> {
        if self.portal_control != Some(true) {
            return Err("当前共享未授权远程控制".into());
        }
        self.check()?;
        // The native worker owns both held controls and the portal's lifetime.
        // Never hand its raw pointer to an independent input device.
        dispatch_portal(action, remote_mac, |[kind, a, b, c, d]| {
            if unsafe { iris_capture_input(self.handle.as_ptr(), kind, a, b, c, d) } != 0 {
                return Err("系统已停止远程控制".into());
            }
            Ok(())
        })
    }

    pub fn check(&self) -> Result<(), String> {
        if unsafe { iris_capture_status(self.handle.as_ptr()) } != 0 {
            return Err(match self.portal_control {
                Some(true) => "系统未授予或已停止屏幕与键鼠共享",
                Some(false) => "已取消共享或系统已停止屏幕采集",
                None => "桌面或权限已变化，共享已停止",
            }
            .into());
        }
        Ok(())
    }
    pub fn take(&self) -> Option<Frame> {
        self.frames.take()
    }
}

#[cfg(any(target_os = "linux", test))]
fn dispatch_portal(
    action: crate::protocol::Action,
    remote_mac: bool,
    mut send: impl FnMut([i32; 5]) -> Result<(), String>,
) -> Result<(), String> {
    use crate::protocol::Action;
    // Event kinds follow native/viewer.h. Coordinates stay normalized until
    // the portal worker maps them to the selected stream's logical size.
    match action {
        Action::Release => send([2, 0, 0, 0, 0]),
        Action::Move(x, y) => send([3, x.into(), y.into(), 0, 0]),
        Action::Button(x, y, b @ 1..=3, down) => {
            send([4, x.into(), y.into(), b.into(), down.into()])
        }
        Action::Button(..) => Err("无效的鼠标按键".into()),
        Action::Wheel(0, 0) => Ok(()),
        Action::Wheel(x, y) => send([5, x.clamp(-32, 32), y.clamp(-32, 32), 0, 0]),
        Action::Key(code, down) => {
            if let Some(key) = iris_input::portal_keycode(code, remote_mac) {
                send([6, key.into(), down.into(), 0, 0])?;
            }
            Ok(())
        }
        Action::Text(text) => {
            iris_input::validate_commit(&text)?;
            for scalar in text.chars() {
                send([7, scalar as i32, 0, 0, 0])?;
            }
            Ok(())
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // The platform adapter joins or drains its callback queue before returning.
        unsafe { iris_capture_stop(self.handle.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::dispatch_portal;
    use crate::protocol::Action;

    #[test]
    fn portal_input_preserves_click_positions_evdev_and_unicode() {
        let mut trace = Vec::new();
        for action in [
            Action::Move(0, u16::MAX),
            Action::Button(23, 42, 2, true),
            Action::Wheel(i32::MIN, i32::MAX),
            Action::Key(227, true),
            Action::Key(102, true),
            Action::Release,
            Action::Text("雪𠮷".into()),
        ] {
            dispatch_portal(action, true, |event| {
                trace.push(event);
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(
            trace,
            [
                [3, 0, 65535, 0, 0],
                [4, 23, 42, 2, 1],
                [5, -32, 32, 0, 0],
                [6, 29, 1, 0, 0],
                [2, 0, 0, 0, 0],
                [7, '雪' as i32, 0, 0, 0],
                [7, '𠮷' as i32, 0, 0, 0],
            ]
        );
    }

    #[test]
    fn portal_input_rejects_the_whole_invalid_commit_and_stops_on_revocation() {
        for action in [
            Action::Button(10, 10, 4, true),
            Action::Text("先看\n".into()),
            Action::Text("字".repeat(86)),
        ] {
            assert!(dispatch_portal(action, false, |_| panic!("unexpected portal input")).is_err());
        }
        let mut attempts = 0;
        let result = dispatch_portal(Action::Text("你好".into()), false, |_| {
            attempts += 1;
            Err("revoked".into())
        });
        assert!(result.is_err());
        assert_eq!(attempts, 1);
    }
}
