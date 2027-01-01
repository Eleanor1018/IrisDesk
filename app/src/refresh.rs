//! Bounded retries for a desktop that goes idle after a single damage event.
//! The session still owns the source, its permissions and the send decision.
use crate::native::CapturedFrame;
#[cfg(any(target_os = "linux", test))]
use crate::native::Frame;
use std::time::{Duration, Instant};

const DETAIL_WINDOW: Duration = Duration::from_secs(24);
// Match MiniRTC's initial resolution recovery window when a large desktop
// has made progress but has not yet crossed the 1080p bootstrap size.
const LARGE_DETAIL_WINDOW: Duration = Duration::from_secs(30);
const PROGRESS_WINDOW: Duration = Duration::from_secs(8);
// Above MiniRTC's 1080p bootstrap size a resize can need a complete
// bandwidth probe, a three-second confirmation window and a fresh IDR.
const LARGE_PROGRESS_WINDOW: Duration = Duration::from_secs(15);
const HARD_LIMIT: Duration = Duration::from_secs(36);
const REFINE_WINDOW: Duration = Duration::from_secs(2);

pub(crate) struct Refresh {
    frame: CapturedFrame,
    expires: Instant,
    acknowledged: Option<Instant>,
    sent: Instant,
    best_pixels: i64,
    progress: Instant,
    native_since: Option<Instant>,
}

impl Refresh {
    pub(crate) fn new(frame: CapturedFrame, now: Instant) -> Self {
        Self {
            frame,
            expires: now + HARD_LIMIT,
            acknowledged: None,
            sent: now,
            best_pixels: 0,
            progress: now,
            native_since: None,
        }
    }

    // A late upgrade just before the normal cut-off needs another measurement
    // window. A stalled route or repeated oscillation must not retain a sample.
    fn schedule(&mut self, now: Instant, decoded: Option<(i32, i32)>) -> (Instant, u64) {
        // Time spent negotiating the initial IDR should not consume the
        // measurement window. The absolute expiry still starts at capture.
        let acknowledged = *self.acknowledged.get_or_insert(now);
        match decoded {
            Some(size) if size == (self.frame.width, self.frame.height) => {
                // Start the sparse refinements when the decoder reaches source
                // size. Measuring from capture loses all passes on a slow relay.
                let restored = *self.native_since.get_or_insert(now);
                (restored + REFINE_WINDOW, 400)
            }
            Some((w, h)) => {
                // A display can briefly hit native size, then roll back.
                // Refine the next successful upgrade, still within the cap.
                self.native_since = None;
                let pixels = i64::from(w) * i64::from(h);
                if pixels > self.best_pixels && w <= self.frame.width && h <= self.frame.height {
                    self.best_pixels = pixels;
                    self.progress = now;
                }
                // Price the source, not the downscaled preview. Otherwise the
                // large-display grace period is unreachable on a slow ramp.
                let large = i64::from(self.frame.width) * i64::from(self.frame.height)
                    > 1920 * 1080
                    && self.best_pixels > 0;
                let (window, grace) = if large {
                    (LARGE_DETAIL_WINDOW, LARGE_PROGRESS_WINDOW)
                } else {
                    (DETAIL_WINDOW, PROGRESS_WINDOW)
                };
                let end = (acknowledged + window).max(self.progress + grace);
                (
                    end,
                    if now < acknowledged + DETAIL_WINDOW {
                        100
                    } else {
                        125
                    },
                )
            }
            None => (acknowledged + Duration::from_secs(6), 400),
        }
    }

    // Move the final sample into the optional lossless pass. Never shorten
    // H.264 recovery, extend its absolute expiry or rely on a past resize.
    pub(crate) fn settled(
        slot: &mut Option<Self>,
        now: Instant,
        decoded: Option<(i32, i32)>,
    ) -> Option<(CapturedFrame, Instant)> {
        let sample = slot.as_ref()?;
        if decoded? != (sample.frame.width, sample.frame.height)
            || now < sample.native_since? + REFINE_WINDOW
            || now >= sample.expires
        {
            return None;
        }
        let sample = slot.take()?;
        Some((sample.frame, sample.expires))
    }

    pub(crate) fn next(
        slot: &mut Option<Self>,
        now: Instant,
        awaiting_ack: bool,
        decoded: Option<(i32, i32)>,
    ) -> Option<&CapturedFrame> {
        let sample = slot.as_mut()?;
        let limit = sample.expires;
        let (end, interval_ms) = if awaiting_ack {
            (limit, 140)
        } else {
            sample.schedule(now, decoded)
        };
        if now >= end.min(limit) {
            *slot = None;
            return None;
        }
        let sample = slot.as_mut()?;
        if now.duration_since(sample.sent) < Duration::from_millis(interval_ms) {
            return None;
        }
        sample.sent = now;
        Some(&sample.frame)
    }
}

// X11 polls even when there is no damage. Keep a shared reference only
// while those callbacks continue, so duplicates don't restart the idle timer.
// Damage-driven captures on macOS and Windows never enter this comparison.
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
pub(crate) struct Repeats(Option<(Frame, Instant)>);

#[cfg(any(target_os = "linux", test))]
impl Repeats {
    pub fn duplicate(&mut self, frame: Option<&Frame>, now: Instant) -> bool {
        if self
            .0
            .as_ref()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) >= Duration::from_millis(250))
        {
            self.0 = None;
        }
        let Some(next) = frame else { return false };
        let same = self.0.as_ref().is_some_and(|(last, _)| {
            (last.width, last.height) == (next.width, next.height) && last.bytes == next.bytes
        });
        self.0 = Some((next.clone(), now));
        same
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(start: Instant) -> Refresh {
        Refresh::new(
            Frame {
                width: 16,
                height: 16,
                bytes: vec![128; 16 * 16 * 3 / 2].into(),
            }
            .into(),
            start,
        )
    }

    #[test]
    fn handoff_waits_for_full_size_and_preserves_the_hard_limit() {
        let start = Instant::now();
        let native = Some((16, 16));
        let mut slot = Some(source(start));
        assert!(Refresh::settled(&mut slot, start, native).is_none());
        Refresh::next(&mut slot, start, false, native);
        assert!(Refresh::settled(&mut slot, start + REFINE_WINDOW, Some((8, 8))).is_none());
        assert!(Refresh::settled(
            &mut slot,
            start + REFINE_WINDOW - Duration::from_millis(1),
            native
        )
        .is_none());
        let (_, end) = Refresh::settled(&mut slot, start + REFINE_WINDOW, native).unwrap();
        assert!(slot.is_none());
        assert_eq!(end, start + HARD_LIMIT);
        let mut slot = Some(source(start));
        Refresh::next(&mut slot, start, false, native);
        assert!(Refresh::settled(&mut slot, start + HARD_LIMIT, native).is_none());
    }

    #[test]
    fn optional_handoff_never_preempts_a_video_retry_or_resize_recovery() {
        let start = Instant::now();
        let native = Some((16, 16));
        for rollback in [false, true] {
            let mut original = Some(source(start));
            let mut enhanced = Some(source(start));
            let mut sent = Vec::new();
            let mut handoff = None;
            for ms in (0..=4500).step_by(4) {
                let now = start + Duration::from_millis(ms);
                // Recover exactly when the original native window would end.
                let decoded = if rollback && (2000..2400).contains(&ms) {
                    Some((8, 8))
                } else {
                    native
                };
                let baseline = Refresh::next(&mut original, now, false, decoded).is_some();
                // Even if the handoff fails immediately, every scheduled
                // H.264 retry must already have been submitted.
                if Refresh::settled(&mut enhanced, now, decoded).is_some() {
                    assert!(handoff.replace(ms).is_none());
                    assert!(original.is_none());
                }
                let retried = Refresh::next(&mut enhanced, now, false, decoded).is_some();
                assert_eq!(baseline, retried, "time {ms} ms");
                if retried {
                    sent.push(ms);
                }
            }
            if rollback {
                assert_eq!(handoff, Some(4400));
                assert_eq!(
                    sent,
                    [400, 800, 1200, 1600, 2000, 2100, 2200, 2300, 2700, 3100, 3500, 3900, 4300]
                );
            } else {
                assert_eq!(handoff, Some(2000));
                assert_eq!(sent, [400, 800, 1200, 1600]);
            }
        }
    }

    #[test]
    fn continuous_polling_only_resets_idle_on_real_pixel_changes() {
        let start = Instant::now();
        let mut repeats = Repeats::default();
        let image = || Frame {
            width: 16,
            height: 16,
            bytes: vec![128; 384].into(),
        };
        assert!(!repeats.duplicate(Some(&image()), start));
        for i in 1..100 {
            assert!(repeats.duplicate(Some(&image()), start + Duration::from_millis(i * 33)));
        }
        let now = start + Duration::from_millis(3300);
        let mut next = image();
        *std::sync::Arc::get_mut(&mut next.bytes)
            .unwrap()
            .last_mut()
            .unwrap() += 1;
        assert!(!repeats.duplicate(Some(&next), now));
        repeats.duplicate(None, now + Duration::from_millis(250));
        assert!(repeats.0.is_none());
    }

    #[test]
    fn decoder_feedback_sets_the_bounded_retry_window() {
        let start = Instant::now();
        for (size, limit, delay) in [((16, 16), 2, 400), ((2, 2), 24, 100)] {
            let mut sample = Some(source(start));
            let first = start + Duration::from_millis(delay);
            assert!(Refresh::next(&mut sample, start, false, Some(size)).is_none());
            assert!(Refresh::next(
                &mut sample,
                first - Duration::from_millis(1),
                false,
                Some(size)
            )
            .is_none());
            assert!(Refresh::next(&mut sample, first, false, Some(size)).is_some());
            let end = start + Duration::from_secs(limit);
            assert!(
                Refresh::next(&mut sample, end - Duration::from_secs(1), false, Some(size))
                    .is_some()
            );
            assert!(Refresh::next(&mut sample, end, false, Some(size)).is_none());
            assert!(sample.is_none());
        }
    }

    #[test]
    fn late_recovery_refines_the_native_frame_after_capture_went_idle() {
        let start = Instant::now();
        let mut sample = Some(source(start));
        let mut due = |ms, edge| {
            Refresh::next(
                &mut sample,
                start + Duration::from_millis(ms),
                false,
                Some((edge, edge)),
            )
            .is_some()
        };
        assert!(!due(0, 4));
        assert!(due(500, 4));
        assert!(due(22_000, 8));
        assert!(due(24_000, 8));
        assert!(!due(24_124, 8));
        assert!(due(24_125, 8));
        assert!(due(26_000, 16));
        assert!(!due(26_399, 16));
        assert!(due(26_400, 16));
        assert!(due(27_600, 16));
        assert!(!due(28_000, 16));
        assert!(sample.is_none());
    }

    #[test]
    fn oscillations_do_not_extend_retries_and_progress_has_a_hard_limit() {
        let start = Instant::now();
        for (updates, end) in [
            ([(1, 8), (17, 4), (21, 8), (23, 18)], 24),
            ([(1, 2), (22, 4), (28, 6), (34, 8)], 36),
        ] {
            let mut sample = Some(source(start));
            assert!(Refresh::next(&mut sample, start, false, Some((2, 2))).is_none());
            for (seconds, edge) in updates {
                assert!(Refresh::next(
                    &mut sample,
                    start + Duration::from_secs(seconds),
                    false,
                    Some((edge, edge))
                )
                .is_some());
            }
            assert!(Refresh::next(
                &mut sample,
                start + Duration::from_secs(end),
                false,
                Some((8, 8))
            )
            .is_none());
            assert!(sample.is_none());
        }
    }

    fn large_source(start: Instant) -> Refresh {
        let size = (2940, 1912);
        Refresh::new(
            Frame {
                width: size.0,
                height: size.1,
                bytes: vec![0; Frame::size(size.0, size.1).unwrap()].into(),
            }
            .into(),
            start,
        )
    }

    #[test]
    fn relay_preview_below_1080p_can_still_reach_native_and_handoff() {
        let start = Instant::now();
        let mut sample = Some(large_source(start));
        for (ms, size) in [
            (750, (420, 274)),
            (2975, (1032, 672)),
            (5248, (1196, 778)),
            (14923, (1386, 902)),
            (26000, (1386, 902)),
            (29500, (2940, 1912)),
        ] {
            assert!(Refresh::next(
                &mut sample,
                start + Duration::from_millis(ms),
                false,
                Some(size)
            )
            .is_some());
        }
        let ready = start + Duration::from_millis(31500);
        assert!(Refresh::settled(&mut sample, ready, Some((2940, 1912))).is_some());
    }

    #[test]
    fn high_dpi_waits_for_a_late_probe_without_refreshing_a_stalled_deadline() {
        let start = Instant::now();
        let mut sample = Some(large_source(start));
        let mut tick = |seconds, decoded| {
            Refresh::next(
                &mut sample,
                start + Duration::from_secs(seconds),
                false,
                Some(decoded),
            )
            .is_some()
        };
        assert!(!tick(0, (420, 274)));
        assert!(tick(17, (1936, 1260)));
        // The old window ended at 25s, just before the next probe.
        assert!(tick(26, (1936, 1260)));
        assert!(tick(28, (1470, 956)));
        assert!(tick(31, (1936, 1260)));
        assert!(!tick(32, (1936, 1260)));
        assert!(sample.is_none());
    }

    #[test]
    fn slow_first_frame_preserves_detail_time_without_moving_absolute_expiry() {
        let start = Instant::now();
        for (ack, end) in [(5, 29), (18, 36)] {
            let mut sample = Some(source(start));
            for sec in [1, ack, end - 1, end] {
                let tick = start + Duration::from_secs(sec);
                let frame = Refresh::next(&mut sample, tick, sec < ack, Some((8, 8)));
                assert_eq!(frame.is_some(), sec < end);
            }
            assert!(sample.is_none());
        }
    }

    #[test]
    fn rollback_does_not_spend_the_next_native_refinement_window() {
        let start = Instant::now();
        let mut sample = Some(source(start));
        let mut due = |seconds, edge| {
            Refresh::next(
                &mut sample,
                start + Duration::from_secs(seconds),
                false,
                Some((edge, edge)),
            )
            .is_some()
        };
        assert!(!due(0, 16));
        assert!(due(1, 8));
        assert!(due(4, 16));
        assert!(due(5, 16));
        assert!(!due(6, 16));
        assert!(sample.is_none());
    }

    #[test]
    fn still_frame_retries_slow_after_ack_and_release_the_sample() {
        let start = Instant::now();
        let mut sample = Some(source(start));
        let mut due = |ms, pending| {
            Refresh::next(
                &mut sample,
                start + Duration::from_millis(ms),
                pending,
                None,
            )
            .is_some()
        };
        assert!(!due(139, true));
        assert!(due(140, true));
        assert!(!due(539, false));
        assert!(due(540, false));
        assert!(!due(6539, false));
        assert!(sample.is_none());
    }
}
