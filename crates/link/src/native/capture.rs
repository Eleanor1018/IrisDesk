//! Send-side storage. A captured surface may outlive its stream (a queued
//! encode or a bounded refresh), but never borrows the capture callback.
use super::Frame;
#[cfg(any(target_os = "macos", windows))]
use std::{ffi::c_void, ptr::NonNull, sync::Arc};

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
    fn iris_frame_copy_nv12(
        handle: *const c_void,
        dst: *mut u8,
        size: usize,
        width: i32,
        height: i32,
    ) -> i32;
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

impl CapturedFrame {
    /// Borrow already-packed pixels without reading back a native surface.
    pub fn as_cpu(&self) -> Option<&Frame> {
        match &self.storage {
            Storage::Packed(frame) => Some(frame),
            #[cfg(any(target_os = "macos", windows))]
            Storage::Native(_) => None,
        }
    }
}

impl TryFrom<CapturedFrame> for Frame {
    type Error = ();

    /// Explicit snapshot for a settled frame. Normal sends and idle retries
    /// use the original storage and never enter this conversion.
    fn try_from(source: CapturedFrame) -> Result<Self, Self::Error> {
        match source.storage {
            Storage::Packed(frame) => Ok(frame),
            #[cfg(any(target_os = "macos", windows))]
            Storage::Native(native) => {
                let (width, height) = (source.width, source.height);
                let size = Frame::size(width, height).ok_or(())?;
                let mut bytes = Arc::<[u8]>::new_uninit_slice(size);
                let dst = Arc::get_mut(&mut bytes).ok_or(())?.as_mut_ptr().cast();
                // SAFETY: the retained descriptor stays alive for the call.
                // Both native adapters validate geometry and write the full
                // packed buffer on success. No partial write is published.
                let bytes = unsafe {
                    if iris_frame_copy_nv12(native.0.as_ptr(), dst, size, width, height) != 0 {
                        return Err(());
                    }
                    bytes.assume_init()
                };
                Ok(Frame {
                    width,
                    height,
                    bytes,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn packed_snapshot_reuses_original_pixels() {
        let frame = Frame::copy(2, 2, &[72; 6]).unwrap();
        let original = frame.bytes.clone();
        let captured = CapturedFrame::from(frame);
        assert!(Arc::ptr_eq(&original, &captured.as_cpu().unwrap().bytes));
        let snapshot = Frame::try_from(captured).unwrap();
        assert!(Arc::ptr_eq(&original, &snapshot.bytes));
    }
}
