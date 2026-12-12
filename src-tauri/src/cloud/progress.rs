//! How fast an upload is going, and when to say so: the pure half of
//! `uploadProgress`. docs/cloud.md ("Contract additions").
//!
//! A [`Meter`] is given the clock on every call and reads none. It counts only
//! what transfer has stored: bytes inside a part in flight are not counted, so
//! the figures move in steps of a part.
//!
//! [`WINDOW_MS`] and [`MIN_GAP_MS`] are chosen values, not measurements. With
//! 16 MiB parts a slow link may show no rate for a while, which is the honest
//! answer.

use std::collections::VecDeque;

/// The span the rate is read over.
pub const WINDOW_MS: i64 = 60_000;
/// Two reports are at least this far apart: at most two a second.
pub const MIN_GAP_MS: i64 = 500;
/// A rate needs a span of at least this much.
const MIN_SPAN_MS: i64 = 1_000;

/// One report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub bytes_sent: i64,
    pub source_bytes: i64,
    pub bytes_per_second: Option<i64>,
    pub seconds_remaining: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Meter {
    /// `(time, bytes sent)`, oldest first. The first is the base the rate runs
    /// from: the newest sample at or before the start of the window, or the
    /// oldest inside it.
    samples: VecDeque<(i64, i64)>,
    /// Parts stored since the samples began. A rate needs two.
    stored: usize,
    /// When something was last reported. Not cleared between uploads: the
    /// limit is on the event, not on one upload.
    last_sent: Option<i64>,
    /// A figure the limit held back, sent when the gap is over.
    held: Option<Progress>,
}

impl Meter {
    /// Forgets the samples and any held figure; the limit stays.
    pub fn reset(&mut self) {
        self.samples.clear();
        self.stored = 0;
        self.held = None;
    }

    /// Starts the samples again from `bytes`, which were not sent by this
    /// run (the row was just written, or the server already held them). No
    /// report is made.
    pub fn seed(&mut self, now_ms: i64, bytes: i64) {
        self.reset();
        self.samples.push_back((now_ms, bytes));
    }

    /// [`Meter::seed`], and a report with no rate if the limit allows.
    pub fn restart(&mut self, now_ms: i64, bytes: i64, source_bytes: i64) -> Option<Progress> {
        self.seed(now_ms, bytes);
        let figure = self.figure(bytes, source_bytes);
        self.gate(now_ms, figure)
    }

    /// A part was stored: `bytes` is the row's count after it.
    pub fn stored(&mut self, now_ms: i64, bytes: i64, source_bytes: i64) -> Option<Progress> {
        if self.samples.back().is_some_and(|&(_, last)| bytes < last) {
            // The part list was replaced by a shorter one.
            self.seed(now_ms, bytes);
        } else {
            self.samples.push_back((now_ms, bytes));
            self.stored += 1;
            // The base is the newest sample at or before the window's start.
            let start = now_ms.saturating_sub(WINDOW_MS);
            while self.samples.len() >= 2 && self.samples[1].0 <= start {
                self.samples.pop_front();
            }
        }
        let figure = self.figure(bytes, source_bytes);
        self.gate(now_ms, figure)
    }

    /// The figure the limit held back, if its gap is over at `now_ms`.
    pub fn due(&mut self, now_ms: i64) -> Option<Progress> {
        let held = self.held?;
        if self.open(now_ms) {
            self.held = None;
            self.last_sent = Some(now_ms);
            Some(held)
        } else {
            None
        }
    }

    /// How long until a held figure may go, or `None` with none held. Zero
    /// when it may go now.
    pub fn due_in(&self, now_ms: i64) -> Option<i64> {
        self.held?;
        Some(match self.last_sent {
            Some(sent) if now_ms >= sent => (sent + MIN_GAP_MS - now_ms).max(0),
            _ => 0,
        })
    }

    fn open(&self, now_ms: i64) -> bool {
        match self.last_sent {
            None => true,
            Some(sent) => now_ms < sent || now_ms - sent >= MIN_GAP_MS,
        }
    }

    fn gate(&mut self, now_ms: i64, figure: Progress) -> Option<Progress> {
        if self.open(now_ms) {
            self.held = None;
            self.last_sent = Some(now_ms);
            Some(figure)
        } else {
            self.held = Some(figure);
            None
        }
    }

    fn figure(&self, bytes: i64, source_bytes: i64) -> Progress {
        let rate = self.rate();
        let remaining = rate.map(|rate| {
            let left = (source_bytes - bytes).max(0);
            (left + rate - 1) / rate
        });
        Progress {
            bytes_sent: bytes,
            source_bytes,
            bytes_per_second: rate,
            seconds_remaining: remaining,
        }
    }

    fn rate(&self) -> Option<i64> {
        if self.stored < 2 {
            return None;
        }
        let (t0, b0) = *self.samples.front()?;
        let (t1, b1) = *self.samples.back()?;
        let span = t1 - t0;
        if self.samples.len() < 2 || span < MIN_SPAN_MS {
            return None;
        }
        let rate = (b1 - b0).max(0).saturating_mul(1000) / span;
        (rate > 0).then_some(rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: i64 = 1 << 20;

    fn meter_at_zero() -> Meter {
        let mut m = Meter::default();
        m.seed(0, 0);
        m
    }

    #[test]
    fn at_most_one_report_in_any_gap_and_one_again_at_exactly_the_gap() {
        let mut m = meter_at_zero();
        assert!(m.stored(0, MIB, 100 * MIB).is_some());
        assert!(m.stored(100, 2 * MIB, 100 * MIB).is_none());
        assert!(m.stored(499, 3 * MIB, 100 * MIB).is_none());
        assert!(m.stored(500, 4 * MIB, 100 * MIB).is_some());
        assert!(m.stored(999, 5 * MIB, 100 * MIB).is_none());
        assert!(m.stored(1000, 6 * MIB, 100 * MIB).is_some());
    }

    #[test]
    fn the_limit_is_not_started_again_by_a_new_upload() {
        let mut m = meter_at_zero();
        assert!(m.stored(0, MIB, 10 * MIB).is_some());
        m.seed(100, 0);
        assert!(m.stored(200, MIB, 10 * MIB).is_none());
        m.reset();
        m.seed(300, 0);
        assert!(m.stored(400, MIB, 10 * MIB).is_none());
    }

    #[test]
    fn four_observations_within_a_gap_give_the_first_at_once_and_the_last_at_the_gap() {
        let mut m = meter_at_zero();
        assert_eq!(m.stored(0, MIB, 10 * MIB).map(|p| p.bytes_sent), Some(MIB));
        assert!(m.stored(30, 2 * MIB, 10 * MIB).is_none());
        assert!(m.stored(60, 3 * MIB, 10 * MIB).is_none());
        assert!(m.stored(100, 4 * MIB, 10 * MIB).is_none());
        assert_eq!(m.due_in(100), Some(400));
        assert!(m.due(499).is_none());
        assert_eq!(m.due(500).map(|p| p.bytes_sent), Some(4 * MIB));
        assert!(m.due(1000).is_none());
        assert_eq!(m.due_in(1000), None);
    }

    #[test]
    fn a_newer_report_replaces_the_held_one() {
        let mut m = meter_at_zero();
        m.stored(0, MIB, 10 * MIB);
        m.stored(10, 2 * MIB, 10 * MIB);
        // Gap over: this goes at once and nothing stays held.
        assert!(m.stored(600, 3 * MIB, 10 * MIB).is_some());
        assert_eq!(m.due_in(600), None);
    }

    #[test]
    fn a_state_change_drops_the_held_figure() {
        let mut m = meter_at_zero();
        m.stored(0, MIB, 10 * MIB);
        m.stored(10, 2 * MIB, 10 * MIB);
        m.reset();
        assert_eq!(m.due_in(10), None);
        assert!(m.due(10_000).is_none());
    }

    #[test]
    fn no_rate_from_one_part_or_a_short_span() {
        let mut m = meter_at_zero();
        assert_eq!(
            m.stored(5_000, 16 * MIB, 100 * MIB)
                .unwrap()
                .bytes_per_second,
            None
        );
        // Two parts, but 900 ms apart: the span from the base is longer, the
        // base is still the seed.
        let mut m = Meter::default();
        m.seed(1_000, 0);
        m.stored(1_100, MIB, 100 * MIB);
        assert_eq!(
            m.stored(1_900, 2 * MIB, 100 * MIB)
                .and_then(|p| p.bytes_per_second),
            None
        );
    }

    #[test]
    fn the_rate_and_the_time_remaining() {
        let mut m = meter_at_zero();
        m.stored(1_000, 10 * MIB, 100 * MIB);
        let p = m.stored(2_000, 20 * MIB, 100 * MIB).unwrap();
        assert_eq!(p.bytes_per_second, Some(10 * MIB));
        assert_eq!(p.seconds_remaining, Some(8));
        // Rounds up.
        let mut m = meter_at_zero();
        m.stored(1_000, 3, 10);
        let p = m.stored(2_000, 6, 10).unwrap();
        assert_eq!(p.bytes_per_second, Some(3));
        assert_eq!(p.seconds_remaining, Some(2));
    }

    #[test]
    fn nothing_left_is_zero_seconds_and_no_rate_is_no_division() {
        let mut m = meter_at_zero();
        m.stored(1_000, 50, 100);
        let p = m.stored(2_000, 100, 100).unwrap();
        assert_eq!(p.seconds_remaining, Some(0));
        // No progress between two samples: no rate, no time.
        let mut m = meter_at_zero();
        m.stored(1_000, 0, 100);
        let p = m.stored(3_000, 0, 100).unwrap();
        assert_eq!((p.bytes_per_second, p.seconds_remaining), (None, None));
    }

    #[test]
    fn the_rate_is_over_the_window_and_old_samples_are_dropped() {
        let mut m = meter_at_zero();
        m.stored(0, 100 * MIB, 1000 * MIB);
        // Long idle, then a slow stretch: only the window counts.
        m.stored(200_000, 100 * MIB + 6 * MIB, 1000 * MIB);
        m.stored(230_000, 100 * MIB + 9 * MIB, 1000 * MIB);
        let p = m.stored(260_000, 100 * MIB + 12 * MIB, 1000 * MIB).unwrap();
        // The base is the sample at 200 s, 60 s back: 6 MiB over 60 s.
        assert_eq!(p.bytes_per_second, Some(6 * MIB / 60));
        assert!(m.samples.len() <= 3);
    }

    #[test]
    fn parts_stored_far_apart_still_give_a_rate() {
        let mut m = meter_at_zero();
        assert_eq!(
            m.stored(90_000, 16 * MIB, 1000 * MIB)
                .unwrap()
                .bytes_per_second,
            None
        );
        let p = m.stored(180_000, 32 * MIB, 1000 * MIB).unwrap();
        assert_eq!(p.bytes_per_second, Some(16 * MIB / 90));
    }

    #[test]
    fn parts_the_server_held_are_not_progress() {
        let mut m = Meter::default();
        m.seed(0, 0);
        // A resume: the server held 8 parts, learnt a few seconds in.
        let p = m.restart(3_000, 128 * MIB, 500 * MIB).unwrap();
        assert_eq!(p.bytes_per_second, None);
        assert_eq!(
            m.stored(4_000, 144 * MIB, 500 * MIB)
                .and_then(|p| p.bytes_per_second),
            None
        );
        let p = m.stored(5_000, 160 * MIB, 500 * MIB).unwrap();
        assert_eq!(p.bytes_per_second, Some(16 * MIB));
    }

    #[test]
    fn a_count_that_goes_down_starts_the_samples_again() {
        let mut m = meter_at_zero();
        m.stored(1_000, 50 * MIB, 100 * MIB);
        m.stored(2_000, 60 * MIB, 100 * MIB);
        let p = m.stored(3_000, 10 * MIB, 100 * MIB).unwrap();
        assert_eq!(p.bytes_per_second, None);
        assert_eq!(p.bytes_sent, 10 * MIB);
    }

    #[test]
    fn a_clock_that_goes_backwards_reports_at_once() {
        let mut m = meter_at_zero();
        m.stored(10_000, MIB, 10 * MIB);
        assert!(m.stored(9_000, 2 * MIB, 10 * MIB).is_some());
        assert_eq!(m.due_in(5_000), None);
    }
}
