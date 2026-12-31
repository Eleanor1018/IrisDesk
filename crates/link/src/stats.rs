//! Only authenticated media reports reach this window. A signaling reconnect
//! alone doesn't start another media transport or reset its measurements.
use crate::model::Status;
use serde::Serialize;

const CAPACITY: usize = 60;

#[derive(Clone, Copy)]
struct Path {
    relay: bool,
    detail: &'static str,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkStats {
    pub samples: usize,
    pub median_ms: u32,
    pub p95_ms: u32,
    pub path_changes: u32,
    // Survive transport replacement in the same call, without exposing the
    // old route while the next peer is still negotiating.
    #[serde(skip)]
    last: Option<Path>,
}

impl Status {
    pub(crate) fn reset_media(&mut self) {
        self.video_timing = Default::default();
        self.route.clear();
        self.path_detail = "";
        self.rtt = -1;
        self.link_stats.samples = 0;
        self.link_stats.median_ms = 0;
        self.link_stats.p95_ms = 0;
    }
}

// Keep the history with the transport, not in every cloned status snapshot.
// Insertion and eviction shift at most 59 integers each, without allocating.
pub(crate) struct RttWindow {
    recent: [u32; CAPACITY],
    ordered: [u32; CAPACITY],
    cursor: usize,
    len: usize,
}

impl Default for RttWindow {
    fn default() -> Self {
        Self {
            recent: [0; CAPACITY],
            ordered: [0; CAPACITY],
            cursor: 0,
            len: 0,
        }
    }
}

impl RttWindow {
    fn push(&mut self, value: u32) {
        let old = std::mem::replace(&mut self.recent[self.cursor], value);
        self.cursor = (self.cursor + 1) % CAPACITY;
        if self.len == CAPACITY {
            if old == value {
                return;
            }
            let index = self.ordered.partition_point(|n| *n < old);
            self.ordered.copy_within(index + 1..self.len, index);
            self.len -= 1;
        }
        let index = self.ordered[..self.len].partition_point(|n| *n <= value);
        self.ordered.copy_within(index..self.len, index + 1);
        self.ordered[index] = value;
        self.len += 1;
    }

    pub(crate) fn observe(
        &mut self,
        status: &mut Status,
        relay: bool,
        detail: &'static str,
        rtt: i32,
    ) {
        let stats = &mut status.link_stats;
        // Older libraries and remote-only TURN paths may lack detail. Learning
        // or temporarily losing that label is not evidence of a path switch.
        let changed = stats.last.is_some_and(|old| {
            old.relay != relay
                || (!old.detail.is_empty() && !detail.is_empty() && old.detail != detail)
        });
        if changed {
            stats.path_changes = stats.path_changes.saturating_add(1);
        }
        if changed || stats.last.is_none() || !detail.is_empty() {
            stats.last = Some(Path { relay, detail });
        }
        if changed || status.route.is_empty() {
            self.cursor = 0;
            self.len = 0;
            status.route.clear();
            status.route.push_str(if relay { "TURN" } else { "P2P" });
        }
        status.path_detail = detail;
        status.rtt = rtt;
        if let Ok(ms) = u32::try_from(rtt) {
            self.push(ms);
        }
        stats.samples = self.len;
        if self.len == 0 {
            stats.median_ms = 0;
            stats.p95_ms = 0;
        } else {
            // Average both middle observations, rounding a half ms up.
            let middle = self.ordered[(self.len - 1) / 2] + self.ordered[self.len / 2];
            stats.median_ms = middle.div_ceil(2);
            stats.p95_ms = self.ordered[(95 * self.len).div_ceil(100) - 1];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Phase;
    use serde_json::json;

    #[test]
    fn exported_snapshot_keeps_zero_ms_and_omits_private_history() {
        let mut status = Status::default();
        let mut window = RttWindow::default();
        for rtt in [0, 3, -1] {
            window.observe(&mut status, false, "IPv6", rtt);
        }
        let snapshot = serde_json::to_value(status).unwrap();
        assert_eq!(snapshot["route"], "P2P");
        assert_eq!(snapshot["pathDetail"], "IPv6");
        assert_eq!(snapshot["rtt"], -1);
        assert_eq!(
            snapshot["linkStats"],
            json!({"samples": 2, "medianMs": 2, "p95Ms": 3, "pathChanges": 0})
        );
    }

    #[test]
    fn incremental_window_matches_recent_valid_samples_across_wraps() {
        let mut status = Status::default();
        let mut window = RttWindow::default();
        let mut valid = Vec::new();
        for i in 0..450 {
            let rtt = match i {
                0..=70 => 0,
                71..=155 => i32::MAX,
                _ if i % 7 == 0 => -1,
                _ => (i * 13) % 43,
            };
            window.observe(&mut status, true, "TCP", rtt);
            if rtt >= 0 {
                valid.push(rtt as u32);
            }
            let mut sorted = valid[valid.len().saturating_sub(60)..].to_vec();
            sorted.sort_unstable();
            let n = sorted.len();
            let stats = &status.link_stats;
            assert_eq!(stats.samples, n);
            let center = sorted[n / 2].midpoint(sorted[(n - 1) / 2]);
            let odd_sum = (sorted[n / 2] ^ sorted[(n - 1) / 2]) & 1;
            assert_eq!(stats.median_ms, center + odd_sum);
            assert_eq!(stats.p95_ms, sorted[n - n / 20 - 1]);
        }
    }

    #[test]
    fn switches_require_evidence_and_unknown_rtt_cannot_carry_over() {
        let mut status = Status::default();
        let mut window = RttWindow::default();
        for detail in ["", "IPv4", ""] {
            window.observe(&mut status, false, detail, 35);
        }
        assert_eq!(status.link_stats.samples, 3);
        assert_eq!(status.link_stats.path_changes, 0);
        window.observe(&mut status, false, "IPv6", -1);
        assert_eq!(status.link_stats.path_changes, 1);
        assert_eq!(status.link_stats.samples, 0);
        assert_eq!(status.link_stats.median_ms, 0);
        assert_eq!(status.link_stats.p95_ms, 0);
        for detail in ["", "UDP", "", "UDP"] {
            window.observe(&mut status, true, detail, 101);
        }
        assert_eq!(status.link_stats.samples, 4);
        assert_eq!(status.link_stats.path_changes, 2);
        window.observe(&mut status, true, "TLS", 40);
        assert_eq!(status.link_stats.path_changes, 3);
        assert_eq!(status.link_stats.samples, 1);
        assert_eq!(status.link_stats.p95_ms, 40);
    }

    #[test]
    fn recovery_keeps_only_verified_path_changes_from_the_same_call() {
        let mut status = Status::default();
        let mut window = RttWindow::default();
        window.observe(&mut status, true, "UDP", 15);
        status.set(Phase::Approval, "");
        status.set(Phase::Connecting, "");
        assert_eq!(status.link_stats.samples, 1);
        status.set(Phase::Streaming, "");
        status.set(Phase::Connecting, "");
        assert!(status.route.is_empty() && status.path_detail.is_empty());
        assert_eq!(status.rtt, -1);
        assert_eq!(status.link_stats.samples, 0);
        let mut next = RttWindow::default();
        next.observe(&mut status, true, "UDP", 47);
        assert_eq!(status.link_stats.samples, 1);
        assert_eq!(status.link_stats.path_changes, 0);
        status.reset_media();
        RttWindow::default().observe(&mut status, false, "IPv4", 3);
        assert_eq!(status.link_stats.path_changes, 1);
        assert_eq!(status.link_stats.median_ms, 3);
        status.set(Phase::Error, "");
        assert!(status.route.is_empty() && status.path_detail.is_empty());
        assert_eq!(status.link_stats.samples, 0);
        assert_eq!(status.link_stats.path_changes, 0);
        RttWindow::default().observe(&mut status, true, "TCP", 0);
        assert_eq!(status.link_stats.path_changes, 0);
    }
}
