//! Send-side storage. A captured surface may outlive its stream (a queued
//! encode or a bounded refresh), but never borrows the capture callback.
use super::Frame;
#[cfg(any(target_os = "macos", windows))]
use std::{ffi::c_void, ptr::NonNull};

pub struct CapturedFrame {
    pub width: i32,
    pub height: i32,
    pub(super) storage: Storage,
}

pub(super) enum Storage {
    Packed(Frame),
    #[cfg(any(target_os = "macos", windows))]
    Native(Native),
}

impl From<Frame> for CapturedFrame {
    fn from(frame: Frame) -> Self {
        Self {
            width: frame.width,
            height: frame.height,
            storage: Storage::Packed(frame),
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
extern "C" {
    fn iris_frame_retain(descriptor: *const c_void, width: i32, height: i32) -> *mut c_void;
    fn iris_frame_release(handle: *mut c_void);
}

#[cfg(any(target_os = "macos", windows))]
pub(super) struct Native(pub(super) NonNull<c_void>);

// SAFETY: CoreVideo and MiniRTC's NV12 pool allow release on any thread.
// The retained storage is immutable. Only the session thread sends it.
#[cfg(any(target_os = "macos", windows))]
unsafe impl Send for Native {}

#[cfg(any(target_os = "macos", windows))]
impl Drop for Native {
    fn drop(&mut self) {
        unsafe { iris_frame_release(self.0.as_ptr()) }
    }
}

#[cfg(any(target_os = "macos", windows))]
impl CapturedFrame {
    /// # Safety
    /// Call only with the borrowed descriptor supplied by iris_capture_start_native_on,
    /// before its callback returns. The bridge validates dimensions and copies
    /// the descriptor, retaining its owner independently of the capture queue.
    pub unsafe fn retain(descriptor: *const c_void, width: i32, height: i32) -> Option<Self> {
        Frame::size(width, height)?;
        let handle = NonNull::new(unsafe { iris_frame_retain(descriptor, width, height) })?;
        Some(Self {
            width,
            height,
            storage: Storage::Native(Native(handle)),
        })
    }
}
