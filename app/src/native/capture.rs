use super::{CapturedFrame, Frame};
use iris_link::model::StageTiming;
use std::{
    collections::hash_map::DefaultHasher,
    ffi::c_void,
    hash::{Hash, Hasher},
    ptr::NonNull,
    sync::Mutex,
};

type Handle = *mut c_void;
#[cfg(not(any(target_os = "macos", windows)))]
type Sample = unsafe extern "C" fn(Handle, *const u8, i32, i32);
#[cfg(any(target_os = "macos", windows))]
type Sample = unsafe extern "C" fn(Handle, *const c_void, i32, i32);
extern "C" {
    #[cfg(target_os = "linux")]
    fn iris_capture_view_only() -> i32;
    #[cfg(target_os = "linux")]
    fn iris_capture_start_wayland(fps: i32, callback: Sample, user: Handle, control: i32)
        -> Handle;
    #[cfg(target_os = "linux")]
    fn iris_capture_input(ctx: Handle, kind: i32, a: i32, b: i32, c: i32, d: i32) -> i32;
    fn iris_capture_displays(output: *mut NativeDisplay, capacity: i32) -> i32;
    #[cfg_attr(
        any(target_os = "macos", windows),
        link_name = "iris_capture_start_native_on"
    )]
    fn iris_capture_start_on(
        fps: i32,
        callback: Sample,
        user: Handle,
        display: u64,
        selected: *mut NativeDisplay,
    ) -> Handle;
    fn iris_capture_stop(ctx: Handle);
    fn iris_capture_status(ctx: Handle) -> i32;
    fn iris_capture_timing(ctx: Handle, result: *mut StageTiming);
}

/// Opaque local identifier. Only expose session-scoped ordinals to a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Display {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Hash)]
struct NativeDisplay {
    id: u64,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    pixel_width: i32,
    pixel_height: i32,
    primary: i32,
}

impl NativeDisplay {
    fn replacement(output: u64, displays: &[Self]) -> Result<Option<u64>, String> {
        let mut matches = displays.iter().filter(|d| d.id == output);
        match (matches.next(), matches.next()) {
            (None, None) if output != 0 => Ok(None),
            (Some(display), None) if display.usable() => Ok(Some(display.key())),
            _ => Err("无法确认原显示器，已停止共享，请重新选择屏幕".into()),
        }
    }

    // A platform can recycle a monitor handle after a topology change.
    // Bind each local choice to its original desktop and pixel geometry.
    // This process-local lookup key is never an authorization credential.
    fn key(&self) -> u64 {
        if self.id == 0 {
            return 0;
        }
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish().max(1)
    }

    fn usable(&self) -> bool {
        self.id != 0
            && self.width >= 2
            && self.height >= 2
            && Frame::size(self.pixel_width & !1, self.pixel_height & !1).is_some()
    }

    fn enumerate() -> Result<Vec<Self>, String> {
        let mut displays = [Self::default(); 32];
        // SAFETY: enumeration writes at most capacity entries and retains no pointers.
        let n = unsafe { iris_capture_displays(displays.as_mut_ptr(), displays.len() as i32) };
        let entries = displays
            .get(..n as usize)
            .ok_or("桌面或权限已变化，共享已停止")?;
        Ok(entries.to_vec())
    }
}

// NV12 crops one trailing pixel on odd-sized displays. The pointer may
// only reach logical points that overlap the transmitted image.
fn visible_extent(logical: i32, pixels: i32) -> i32 {
    let extent = i64::from(logical) * i64::from(pixels & !1);
    ((extent + i64::from(pixels) - 1) / i64::from(pixels)) as i32
}

fn display_list(native: &[NativeDisplay]) -> Vec<Display> {
    let mut list = Vec::new();
    for d in native {
        if d.usable() {
            list.push(Display {
                id: d.key(),
                width: d.pixel_width as u32,
                height: d.pixel_height as u32,
                primary: d.primary != 0,
            });
        }
    }
    // Give displays stable session ordinals even when OS enumeration order varies.
    list.sort_unstable_by_key(|d| (!d.primary, d.id));
    list
}

pub struct Capture {
    selected: NativeDisplay,
    handle: NonNull<c_void>,
    frames: Box<Frames>,
    portal_control: Option<bool>,
}

// Capture has one producer and a single latest slot, including during
// permission prompts. A new sample releases the displaced reference.
type Frames = Mutex<Option<CapturedFrame>>;

#[cfg(any(target_os = "macos", windows))]
unsafe extern "C" fn sample(user: Handle, descriptor: *const c_void, w: i32, h: i32) {
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: called synchronously with a borrowed native descriptor.
        if let Some(frame) = CapturedFrame::retain(descriptor, w, h) {
            (*user.cast::<Frames>()).lock().unwrap().replace(frame);
        }
    });
}

#[cfg(not(any(target_os = "macos", windows)))]
unsafe extern "C" fn sample(user: Handle, bytes: *const u8, w: i32, h: i32) {
    if bytes.is_null() {
        return;
    }
    let Some(len) = Frame::size(w, h) else { return };
    let _ = std::panic::catch_unwind(|| {
        let frame = Frame {
            width: w,
            height: h,
            bytes: std::slice::from_raw_parts(bytes, len).into(),
        };
        (*user.cast::<Frames>())
            .lock()
            .unwrap()
            .replace(frame.into());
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

    pub fn displays() -> Vec<Display> {
        display_list(&NativeDisplay::enumerate().unwrap_or_default())
    }

    pub fn display_id(&self) -> u64 {
        self.selected.key()
    }

    // Unlike the layout-specific display_id, this tag follows only the
    // original output across coordinate / pixel changes. Never expose it.
    pub fn output_id(&self) -> u64 {
        self.selected.id
    }

    pub fn reopen(text: bool, output: u64) -> Result<Option<Self>, String> {
        let Some(key) = NativeDisplay::replacement(output, &NativeDisplay::enumerate()?)? else {
            return Ok(None);
        };
        Self::open(text, None, key, output)
    }

    pub fn configure_input(&self, input: &mut iris_input::Input) -> Result<(), String> {
        self.check()?;
        let d = self.selected;
        if self.portal_control.is_some() || d.id == 0 {
            return Err("当前共享仅支持系统授权的输入".into());
        }
        input.select_display(
            d.x,
            d.y,
            visible_extent(d.width, d.pixel_width),
            visible_extent(d.height, d.pixel_height),
        )
    }

    /// None uses the direct backend. Some requests a fresh portal session,
    /// with input devices only when the local user explicitly approved control.
    pub fn start(text: bool, portal_control: Option<bool>) -> Result<Self, String> {
        Self::start_on(text, portal_control, 0)
    }

    pub fn start_on(
        text: bool,
        portal_control: Option<bool>,
        display: u64,
    ) -> Result<Self, String> {
        if portal_control.is_some() && display != 0 {
            return Err("请使用系统选择器切换显示器".into());
        }
        let requested = if display == 0 {
            0
        } else {
            NativeDisplay::enumerate()?
                .into_iter()
                .find(|d| d.usable() && d.key() == display)
                .ok_or("显示器布局已变化，请重新连接")?
                .id
        };
        Self::open(text, portal_control, display, requested)?
            .ok_or_else(|| "无法采集屏幕，请检查系统权限和桌面状态".into())
    }

    // None means the output is between modes. A denial is terminal even
    // when a new enumeration could immediately see the display again.
    fn open(
        text: bool,
        portal_control: Option<bool>,
        display: u64,
        requested: u64,
    ) -> Result<Option<Self>, String> {
        if portal_control.is_some() != Self::portal_required() {
            return Err("桌面环境已变化，请重新授权".into());
        }
        let frames = Box::<Frames>::default();
        let user = std::ptr::from_ref(&*frames).cast_mut().cast();
        let fps = if text { 30 } else { 60 };
        let mut selected = NativeDisplay::default();
        let handle = unsafe {
            match portal_control {
                #[cfg(target_os = "linux")]
                Some(control) => iris_capture_start_wayland(fps, sample, user, control.into()),
                #[cfg(not(target_os = "linux"))]
                Some(_) => return Err("当前系统不支持 Wayland".into()),
                None => iris_capture_start_on(fps, sample, user, requested, &mut selected),
            }
        };
        let Some(handle) = NonNull::new(handle) else {
            if selected.primary < 0 {
                return Err("桌面或权限已变化，共享已停止".into());
            }
            return Ok(None);
        };
        let capture = Self {
            handle,
            selected,
            frames,
            portal_control,
        };
        // Recheck after opening. A display could have moved while the OS
        // initialized capture. Drop the handle and its unpublished frames.
        if portal_control.is_none()
            && (!selected.usable() || (display != 0 && capture.display_id() != display))
        {
            return Ok(None);
        }
        Ok(Some(capture))
    }

    /// Called after gating remote input and before showing a local dialog.
    /// A normal Release only enqueues work and cannot authorize a dialog.
    #[cfg(target_os = "linux")]
    pub fn pause_portal_input(&self) -> Result<(), String> {
        const PAUSE_INPUT: i32 = -1;
        if self.portal_control != Some(true) {
            return Err("当前共享未授权远程控制".into());
        }
        // SAFETY: the session retains the capture handle for this bounded wait.
        // Only the local consent path can issue this private control operation.
        if unsafe { iris_capture_input(self.handle.as_ptr(), PAUSE_INPUT, 0, 0, 0, 0) } != 0 {
            return Err("无法确认系统已暂停远程输入".into());
        }
        Ok(())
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

    // The portal worker stops admitting events before reporting overload.
    // Video remains healthy, and the session uses its normal release barrier.
    #[cfg(target_os = "linux")]
    pub fn portal_input_blocked(&self) -> bool {
        self.portal_control == Some(true)
            && unsafe { iris_capture_status(self.handle.as_ptr()) } == 2
    }

    pub fn layout_changed(&self) -> Result<bool, String> {
        match unsafe { iris_capture_status(self.handle.as_ptr()) } {
            0 => Ok(false),
            1 if self.portal_control.is_none() => Ok(true),
            2 if self.portal_control == Some(true) => Ok(false),
            _ => Err(match self.portal_control {
                Some(true) => "系统未授予或已停止屏幕与键鼠共享",
                Some(false) => "已取消共享或系统已停止屏幕采集",
                None => "桌面或权限已变化，共享已停止",
            }
            .into()),
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if self.layout_changed()? {
            return Err("显示器布局已变化，请重新选择屏幕".into());
        }
        Ok(())
    }
    pub fn timing(&self) -> StageTiming {
        let mut timing = StageTiming::default();
        // SAFETY: capture stays open for the call. The native side only
        // writes the three u64 fields of the repr(C) snapshot.
        unsafe { iris_capture_timing(self.handle.as_ptr(), &mut timing) };
        timing
    }

    pub fn take(&self) -> Option<CapturedFrame> {
        self.frames.lock().unwrap().take()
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
    fn display_list_reports_pixels_without_exposing_event_coordinates() {
        use super::{display_list, Display, NativeDisplay};
        let retina = NativeDisplay {
            id: 55,
            x: -1440,
            width: 1440,
            height: 900,
            pixel_width: 2880,
            pixel_height: 1800,
            primary: 1,
            ..Default::default()
        };
        let other = NativeDisplay {
            id: 1,
            primary: 0,
            ..retina
        };
        let list = display_list(&[other, NativeDisplay::default(), retina]);
        assert_eq!(list.len(), 2);
        assert_eq!(
            list[0],
            Display {
                id: retina.key(),
                width: 2880,
                height: 1800,
                primary: true
            }
        );
        assert_eq!(list[1].id, other.key());
        let moved = NativeDisplay { x: 0, ..retina };
        assert_ne!(retina.key(), moved.key());
        assert_eq!(NativeDisplay::default().key(), 0);
    }

    #[test]
    fn recovery_requires_the_original_unique_output_even_if_the_primary_looks_identical() {
        use super::NativeDisplay;
        let original = NativeDisplay {
            id: 31,
            width: 1440,
            height: 900,
            pixel_width: 2880,
            pixel_height: 1800,
            ..Default::default()
        };
        let primary = NativeDisplay {
            id: 57,
            primary: 1,
            ..original
        };
        let resized = NativeDisplay {
            x: -1440,
            pixel_width: 1440,
            pixel_height: 900,
            ..original
        };
        let replacement = |list: &[NativeDisplay]| NativeDisplay::replacement(original.id, list);
        assert_ne!(original.key(), resized.key());
        assert_eq!(
            replacement(&[primary, resized]).unwrap(),
            Some(resized.key())
        );
        assert_eq!(replacement(&[primary]).unwrap(), None);
        assert_eq!(replacement(&[]).unwrap(), None);
        assert!(replacement(&[original, resized]).is_err());
        assert!(replacement(&[NativeDisplay {
            width: 0,
            ..original
        }])
        .is_err());
        assert!(NativeDisplay::replacement(0, &[NativeDisplay::default()]).is_err());
    }

    #[test]
    fn pointer_excludes_the_unsent_nv12_edge() {
        assert_eq!(super::visible_extent(1921, 1921), 1920);
        assert_eq!(super::visible_extent(1440, 2880), 1440);
        assert_eq!(super::visible_extent(1440, 2879), 1440);
    }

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
