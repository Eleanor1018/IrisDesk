//! Own callback data before returning to MiniRTC.
mod capture;
pub use capture::CapturedFrame;
mod rtc;
use crossbeam_channel::{bounded, Receiver, Sender};
pub use rtc::{Event, Peer};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub bytes: Arc<[u8]>,
}

impl Frame {
    pub fn size(w: i32, h: i32) -> Option<usize> {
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
pub struct Latest {
    frame: Arc<Mutex<Option<Frame>>>,
    // Only the decoder wakes a waiter. Replacing a pending frame keeps a
    // single outstanding hint and never adds frames to the event queue.
    ready: Option<(Sender<()>, Receiver<()>)>,
}

impl Latest {
    fn notifying() -> Self {
        Self {
            ready: Some(bounded(1)),
            ..Self::default()
        }
    }

    pub fn put(&self, frame: Frame) {
        let mut slot = self.frame.lock().unwrap();
        if slot.replace(frame).is_none() {
            if let Some((send, _)) = &self.ready {
                let _ = send.try_send(());
            }
        }
    }
    pub fn take(&self) -> Option<Frame> {
        // Keep the readiness bit and the frame in sync across racing callbacks.
        let mut slot = self.frame.lock().unwrap();
        let frame = slot.take()?;
        if let Some((_, recv)) = &self.ready {
            let _ = recv.try_recv();
        }
        Some(frame)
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
