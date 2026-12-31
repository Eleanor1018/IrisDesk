//! Per-transport, one-shot refinement of a settled, full-size H.264 frame.
//! A fresh capture cancels the host offer. A fresh decode cancels the pull.
//! No shared timestamps, additional media streams or persistent overlays.
mod tiles;

use crate::native::Frame;
use iris_protocol::{transfer::Chunk, Detail};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_millis(1500);
const RESPONSE: Duration = Duration::from_millis(750);
const KEEP_DECODE: Duration = Duration::from_secs(4);

fn budget(width: u16, height: u16, relay: bool) -> usize {
    let large = u32::from(width) * u32::from(height) > 1920 * 1080;
    let kib = if relay { 4 } else { 12 };
    kib * if large { 1024 } else { 512 }
}

enum Stage {
    Scan(tiles::Scan),
    Offered { bytes: Vec<u8>, pulled: bool },
}

struct Job {
    screen: u64,
    sample: u64,
    expires: Instant,
    width: u16,
    height: u16,
    stage: Stage,
}

#[derive(Default)]
pub struct Source {
    history: tiles::History,
    job: Option<Job>,
}

impl Source {
    /// Transfer the existing refresh buffer, preserving its absolute expiry.
    /// Native capture implementations can defer NV12 readback to this
    /// boundary. Failure only skips the optional pass.
    pub fn begin(
        &mut self,
        screen: u64,
        frame: impl TryInto<Frame>,
        now: Instant,
        expires: Instant,
    ) {
        self.cancel();
        if now >= expires {
            return;
        }
        let Ok(frame) = frame.try_into() else {
            return;
        };
        let (width, height) = (frame.width as u16, frame.height as u16);
        self.job = tiles::Scan::new(frame).map(|scan| Job {
            screen,
            sample: rand::random(),
            expires: expires.min(now + WINDOW),
            width,
            height,
            stage: Stage::Scan(scan),
        });
    }

    pub fn pending(&self) -> bool {
        self.job.is_some()
    }

    pub fn cancel(&mut self) {
        self.job = None;
    }

    pub fn pull(&mut self, screen: u64, sample: u64) {
        if let Some(job) = &mut self.job {
            if (job.screen, job.sample) == (screen, sample) {
                if let Stage::Offered { pulled, .. } = &mut job.stage {
                    *pulled = true;
                }
            }
        }
    }

    /// Drain fresh captures first. Brief transport pressure pauses the work,
    /// never its deadline. The caller rechecks expiry after OS permission checks.
    pub fn poll(&mut self, now: Instant, relay: Option<bool>) -> Option<(Detail, Instant)> {
        if now >= self.job.as_ref()?.expires {
            self.cancel();
            return None;
        }
        let relay = relay?;
        let mut job = self.job.take()?;
        let limit = budget(job.width, job.height, relay);
        let mut outgoing = None;
        match &mut job.stage {
            Stage::Scan(scan) => {
                if scan.advance(&mut self.history) {
                    let bytes = scan.encode(limit)?;
                    job.stage = Stage::Offered {
                        bytes,
                        pulled: false,
                    };
                    job.expires = job.expires.min(now + RESPONSE);
                    outgoing = Some(Detail::Ready {
                        screen: job.screen,
                        sample: job.sample,
                    });
                }
            }
            Stage::Offered { bytes, pulled } => {
                if bytes.len() > limit {
                    return None;
                }
                if *pulled {
                    return Some((
                        Detail::Tiles {
                            screen: job.screen,
                            sample: job.sample,
                            width: job.width,
                            height: job.height,
                            size: bytes.len() as u16,
                            pixels: Chunk::encode(bytes),
                        },
                        job.expires,
                    ));
                }
            }
        }
        let expires = job.expires;
        self.job = Some(job);
        outgoing.map(|message| (message, expires))
    }
}

#[derive(Default)]
pub struct Viewer {
    frame: Option<Frame>,
    expires: Option<Instant>,
    requested: Option<(u64, u64)>,
    pending: Option<Vec<u8>>,
}

impl Viewer {
    pub fn receive(&mut self, msg: Detail, now: Instant, relay: bool) -> Option<Detail> {
        let expires = self.expires?;
        if now >= expires {
            return None;
        }
        match msg {
            Detail::Ready { screen, sample }
                if self.requested.is_none() && self.frame.is_some() =>
            {
                self.requested = Some((screen, sample));
                self.expires = Some(expires.min(now + RESPONSE));
                Some(Detail::Pull { screen, sample })
            }
            Detail::Tiles {
                screen,
                sample,
                width,
                height,
                size,
                pixels,
            } if self.requested == Some((screen, sample)) && self.pending.is_none() => {
                // Consume the anchor even on invalid data. Retain only the
                // bounded compressed payload until video has had priority.
                let frame = self.frame.take()?;
                if (frame.width, frame.height) != (width.into(), height.into())
                    || usize::from(size) > budget(width, height, relay)
                {
                    return None;
                }
                self.pending = Some(pixels.decode(size.into())?);
                self.frame = Some(frame);
                None
            }
            _ => None,
        }
    }

    /// Always prefer real video, including when a patch arrived earlier in
    /// the same poll. The caller counts only decoded video in fps feedback.
    pub fn present(&mut self, decoded: Option<Frame>, now: Instant) -> Option<Frame> {
        if let Some(frame) = decoded {
            *self = Self {
                frame: Some(frame.clone()),
                expires: Some(now + KEEP_DECODE),
                ..Self::default()
            };
            return Some(frame);
        }
        if self.expires.is_some_and(|end| now >= end) {
            *self = Self::default();
        }
        // The main thread borrows the Arc until its SDL upload completes.
        // Wait within the original pull deadline; never copy an entire desktop
        // or repeatedly decompress a rejected packet to work around contention.
        if self.pending.is_none() || Arc::strong_count(&self.frame.as_ref()?.bytes) != 1 {
            return None;
        }
        let mut frame = self.frame.take()?;
        tiles::apply(&mut frame, &self.pending.take()?)?;
        Some(frame)
    }
}

#[cfg(test)]
mod tests;
