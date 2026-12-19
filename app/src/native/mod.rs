//! All native callbacks copy borrowed data before returning. No pointers cross IPC.
mod capture;
mod view;
pub use capture::Capture;
pub use view::{Feedback, View};
mod rtc;
pub use rtc::{Event, Peer};

use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub bytes: Arc<[u8]>,
}

impl Frame {
    pub(crate) fn size(w: i32, h: i32) -> Option<usize> {
        if !(2..=16384).contains(&w)
            || !(2..=16384).contains(&h)
            || w % 2 != 0
            || h % 2 != 0
            || w * h > 40_000_000
        {
            return None;
        }
        Some((w * h * 3 / 2) as usize)
    }
    fn copy(w: i32, h: i32, bytes: &[u8]) -> Option<Self> {
        Some(Self {
            width: w,
            height: h,
            bytes: bytes.get(..Self::size(w, h)?)?.into(),
        })
    }
}

#[derive(Default, Clone)]
pub struct Latest(Arc<Mutex<Option<Frame>>>);
impl Latest {
    pub fn put(&self, frame: Frame) {
        *self.0.lock().unwrap() = Some(frame);
    }
    pub fn take(&self) -> Option<Frame> {
        self.0.lock().unwrap().take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_bounds_and_latest_only() {
        assert!(Frame::copy(2, 2, &[1; 5]).is_none());
        assert!(Frame::copy(3, 2, &[1; 12]).is_none());
        assert!(Frame::size(i32::MAX, i32::MAX).is_none());
        let latest = Latest::default();
        let mut bytes = [0; 6];
        for n in 1..=100 {
            bytes.fill(n);
            latest.put(Frame::copy(2, 2, &bytes).unwrap());
        }
        bytes.fill(0);
        assert_eq!(latest.take().unwrap().bytes[0], 100);
        assert!(latest.take().is_none());
    }
}
