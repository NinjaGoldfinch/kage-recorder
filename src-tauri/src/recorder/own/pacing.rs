//! What happens to frames between WGC and the file, counted per window of
//! 10 s, and which windows are worth a line in the log.
//!
//! Plain data and a few rules; the session thread feeds it as it works
//! (`win/session.rs`) and logs what it returns. Nothing here reads a clock:
//! every time is a 100 ns count from the recording's origin, passed in.
//!
//! A window is logged when more than [`REPEAT_LINE_PERCENT`] of its ticks
//! repeated the tick before, not counting ticks written while the game window
//! was gone (every game ends with seconds of those). One line per such window,
//! and one when a run of them ends. A recording with none logs nothing.
//!
//! The 5 % and the line cap are proposals, not measurements.

use crate::recorder::own::clock::{self, HNS_PER_SECOND};

/// The length of a window, in 100 ns units.
pub const WINDOW_HNS: i64 = 10 * HNS_PER_SECOND;

/// A window is logged when more than this share of its ticks repeated.
pub const REPEAT_LINE_PERCENT: u64 = 5;

/// How many window lines one recording logs: an hour of windows, so a long
/// bad stretch at the start cannot silence a fight later on.
pub const WINDOW_LINES: u32 = 360;

/// The fewest ticks a partial last window needs to be judged at all.
const PARTIAL_MIN_TICKS: u64 = 60;

/// One window's counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Window {
    /// Frames WGC delivered, including ones a newer frame replaced.
    pub delivered: u64,
    /// The longest gap between two delivered frames' `SystemRelativeTime`s.
    pub longest_gap: i64,
    /// Frames put into a slot.
    pub placed: u64,
    /// Frames dropped because no slot was free.
    pub no_slot: u64,
    /// Frames the fitter skipped.
    pub skipped: u64,
    /// Ticks written, and those that repeated the tick before while the game
    /// window was there; `gone` counts the ticks written while it was not.
    pub ticks: u64,
    pub repeated: u64,
    pub gone: u64,
    /// The most any tick was written after its own time.
    pub worst_late: i64,
    /// The most slots busy at once, and the deepest encoder queue.
    pub busy_max: usize,
    pub queue_max: usize,
    /// The pool's size at the window's end.
    pub pool: usize,
}

impl Window {
    /// More than [`REPEAT_LINE_PERCENT`] of the window's ticks repeated.
    fn bad(&self) -> bool {
        self.ticks > 0 && self.repeated * 100 > REPEAT_LINE_PERCENT * self.ticks
    }
}

/// What the stop line sums up over the whole recording.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub delivered: u64,
    pub no_slot: u64,
    pub skipped: u64,
    /// The largest the pool grew to.
    pub largest_pool: usize,
    /// The most slots busy at once.
    pub busy_max: usize,
}

/// A run of consecutive logged-bad windows.
struct Run {
    windows: u32,
    hns: i64,
    /// Whether the run's first line was logged, so its end is.
    first_logged: bool,
}

pub struct Pacing {
    fps: u32,
    window: Window,
    /// Which window is open: it covers `index * WINDOW_HNS` onwards.
    index: i64,
    last_time: Option<i64>,
    totals: Totals,
    pool: usize,
    run: Option<Run>,
    lines: u32,
}

impl Pacing {
    pub fn new(fps: u32, pool: usize) -> Pacing {
        Pacing {
            fps,
            window: Window::default(),
            index: 0,
            last_time: None,
            totals: Totals {
                largest_pool: pool,
                ..Totals::default()
            },
            pool,
            run: None,
            lines: 0,
        }
    }

    /// A frame came from WGC, stamped `time` (`SystemRelativeTime`) when it
    /// has one. Counted, and its gap to the one before. A frame with no time
    /// leaves the gap alone.
    pub fn delivered(&mut self, time: Option<i64>) {
        self.window.delivered += 1;
        self.totals.delivered += 1;
        if let Some(t) = time {
            if let Some(last) = self.last_time {
                self.window.longest_gap = self.window.longest_gap.max(t - last);
            }
            self.last_time = Some(t);
        }
    }

    /// A new capture (after a reattach): its times are not comparable with
    /// the old one's.
    pub fn reset_gap(&mut self) {
        self.last_time = None;
    }

    pub fn placed(&mut self) {
        self.window.placed += 1;
    }

    pub fn no_slot(&mut self) {
        self.window.no_slot += 1;
        self.totals.no_slot += 1;
    }

    pub fn skipped(&mut self) {
        self.window.skipped += 1;
        self.totals.skipped += 1;
    }

    /// One tick written, `late` after its own time. `repeated` is whether it
    /// repeated the tick before, and `gone` whether the game window was gone.
    pub fn tick(&mut self, repeated: bool, gone: bool, late: i64) {
        self.window.ticks += 1;
        if gone {
            self.window.gone += 1;
        } else {
            self.window.repeated += u64::from(repeated);
        }
        self.window.worst_late = self.window.worst_late.max(late);
    }

    /// Slots busy now.
    pub fn busy(&mut self, n: usize) {
        self.window.busy_max = self.window.busy_max.max(n);
        self.totals.busy_max = self.totals.busy_max.max(n);
    }

    /// The encoder's queue now.
    pub fn queue(&mut self, n: usize) {
        self.window.queue_max = self.window.queue_max.max(n);
    }

    /// The pool is now `n` slots.
    pub fn pool(&mut self, n: usize) {
        self.pool = n;
        self.totals.largest_pool = self.totals.largest_pool.max(n);
    }

    pub fn totals(&self) -> Totals {
        self.totals.clone()
    }

    /// Closes every window boundary `now` (100 ns since the origin) has
    /// passed, and returns the lines to log.
    pub fn roll(&mut self, now: i64) -> Vec<String> {
        let mut lines = Vec::new();
        while now >= (self.index + 1) * WINDOW_HNS {
            let start = self.index * WINDOW_HNS;
            self.close(start, start + WINDOW_HNS, &mut lines);
            self.index += 1;
        }
        lines
    }

    /// The recording ends at `now`: the windows passed, then the partial one
    /// if it has [`PARTIAL_MIN_TICKS`] ticks, then any open run, which the
    /// stop closed and did not end.
    pub fn finish(&mut self, now: i64) -> Vec<String> {
        let mut lines = self.roll(now);
        if self.window.ticks >= PARTIAL_MIN_TICKS {
            let start = self.index * WINDOW_HNS;
            self.close(start, now.max(start), &mut lines);
        }
        if let Some(run) = self.run.take()
            && run.first_logged
        {
            lines.push(format!(
                "own: frames: the recording ended during a run of {} (more than \
                 {REPEAT_LINE_PERCENT}% of ticks repeated)",
                describe_run(&run)
            ));
        }
        lines
    }

    fn close(&mut self, start: i64, end: i64, lines: &mut Vec<String>) {
        let mut window = std::mem::take(&mut self.window);
        window.pool = self.pool;
        if window.bad() {
            let run = self.run.get_or_insert(Run {
                windows: 0,
                hns: 0,
                first_logged: false,
            });
            run.windows += 1;
            run.hns += end - start;
            if self.lines < WINDOW_LINES {
                self.lines += 1;
                run.first_logged |= run.windows == 1;
                let mut line = self.window_line(&window, start, end);
                if self.lines == WINDOW_LINES {
                    line.push_str("; further windows are not logged");
                }
                lines.push(line);
            }
        } else if let Some(run) = self.run.take()
            && run.first_logged
        {
            lines.push(format!(
                "own: frames back to normal at {} s: {} had more than {REPEAT_LINE_PERCENT}% of \
                 ticks repeated",
                seconds(start),
                describe_run(&run)
            ));
        }
    }

    fn window_line(&self, w: &Window, start: i64, end: i64) -> String {
        let delivered = match w.delivered {
            0 => "WGC delivered no frame".to_string(),
            1 => "WGC delivered 1".to_string(),
            n => format!(
                "WGC delivered {n} (longest gap {:.1} ms)",
                w.longest_gap as f64 / 10_000.0
            ),
        };
        let gone = if w.gone > 0 {
            format!(
                ", and {} ticks with the game window gone, not counted",
                w.gone
            )
        } else {
            String::new()
        };
        format!(
            "own: frames {}-{} s: {delivered}, placed {}, no free slot {}, skipped {}; ticks {}, \
             repeated {} ({:.1}%){gone}; worst tick {:.2} f late; slots busy at most {} of {}, \
             encoder queue at most {}",
            seconds(start),
            seconds(end),
            w.placed,
            w.no_slot,
            w.skipped,
            w.ticks,
            w.repeated,
            w.repeated as f64 * 100.0 / w.ticks as f64,
            clock::hns_to_frames(w.worst_late, self.fps),
            w.busy_max,
            w.pool,
            w.queue_max
        )
    }
}

fn describe_run(run: &Run) -> String {
    format!(
        "{} window{} ({} s)",
        run.windows,
        if run.windows == 1 { "" } else { "s" },
        seconds(run.hns)
    )
}

/// Whole seconds, rounded.
fn seconds(hns: i64) -> i64 {
    (hns + HNS_PER_SECOND / 2) / HNS_PER_SECOND
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = HNS_PER_SECOND;

    /// One whole window's ticks at 60 fps: 600, `repeated` of them repeating.
    fn ticks(p: &mut Pacing, repeated: u64, gone: u64) {
        for i in 0..600u64 {
            let g = i < gone;
            p.tick(!g && i >= 600 - repeated, g, 0);
        }
    }

    #[test]
    fn a_clean_recording_logs_nothing() {
        let mut p = Pacing::new(60, 8);
        for w in 0..30 {
            ticks(&mut p, 12, 0); // 2%, the background
            assert!(p.roll((w + 1) * 10 * S).is_empty());
        }
        assert!(p.finish(300 * S).is_empty());
    }

    #[test]
    fn a_burst_window_logs_one_line_and_the_next_clean_one_the_end() {
        let mut p = Pacing::new(60, 8);
        ticks(&mut p, 0, 0);
        assert!(p.roll(10 * S).is_empty());
        p.delivered(Some(0));
        p.delivered(Some(412_000));
        p.placed();
        p.no_slot();
        p.busy(7);
        p.queue(3);
        ticks(&mut p, 102, 0);
        let lines = p.roll(20 * S);
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0],
            "own: frames 10-20 s: WGC delivered 2 (longest gap 41.2 ms), placed 1, no free slot \
             1, skipped 0; ticks 600, repeated 102 (17.0%); worst tick 0.00 f late; slots busy \
             at most 7 of 8, encoder queue at most 3"
        );
        ticks(&mut p, 0, 0);
        let lines = p.roll(30 * S);
        assert_eq!(
            lines,
            vec![
                "own: frames back to normal at 20 s: 1 window (10 s) had more than 5% of ticks \
                 repeated"
            ]
        );
        ticks(&mut p, 0, 0);
        assert!(p.roll(40 * S).is_empty(), "the end is said once");
    }

    #[test]
    fn consecutive_bad_windows_give_a_line_each_and_one_end() {
        let mut p = Pacing::new(60, 8);
        for w in 1..=4 {
            ticks(&mut p, 100, 0);
            assert_eq!(p.roll(w * 10 * S).len(), 1);
        }
        ticks(&mut p, 0, 0);
        let lines = p.roll(50 * S);
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].contains("back to normal at 40 s: 4 windows (40 s)"),
            "{lines:?}"
        );
    }

    #[test]
    fn a_run_the_stop_closes_does_not_say_back_to_normal() {
        let mut p = Pacing::new(60, 8);
        ticks(&mut p, 100, 0);
        assert_eq!(p.roll(10 * S).len(), 1);
        let lines = p.finish(10 * S);
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].contains("back to normal"), "{lines:?}");
        assert!(lines[0].contains("recording ended during a run of 1 window (10 s)"));
    }

    #[test]
    fn the_ticks_of_a_gone_window_are_not_judged() {
        // Five seconds of black at the end of an otherwise clean recording.
        let mut p = Pacing::new(60, 8);
        ticks(&mut p, 0, 0);
        assert!(p.roll(10 * S).is_empty());
        for i in 0..360 {
            p.tick(i > 0, true, 0);
        }
        assert!(p.finish(16 * S).is_empty());
        // A window half black and otherwise clean.
        let mut p = Pacing::new(60, 8);
        ticks(&mut p, 0, 300);
        assert!(p.roll(10 * S).is_empty());
    }

    #[test]
    fn a_line_names_the_ticks_of_a_gone_window_when_there_are_any() {
        let mut p = Pacing::new(60, 8);
        ticks(&mut p, 100, 100);
        let lines = p.roll(10 * S);
        assert!(
            lines[0].contains(
                "repeated 100 (16.7%), and 100 ticks with the game window gone, not counted"
            ),
            "{lines:?}"
        );
    }

    #[test]
    fn the_line_cap_ends_the_lines_not_the_ends_of_runs() {
        let mut p = Pacing::new(60, 8);
        let mut lines = Vec::new();
        for w in 1..=(i64::from(WINDOW_LINES) + 40) {
            ticks(&mut p, 100, 0);
            lines.extend(p.roll(w * 10 * S));
        }
        assert_eq!(lines.len(), WINDOW_LINES as usize);
        assert!(
            lines
                .last()
                .unwrap()
                .ends_with("; further windows are not logged")
        );
        assert_eq!(
            lines
                .iter()
                .filter(|l| l.contains("further windows"))
                .count(),
            1
        );
        let end = i64::from(WINDOW_LINES) + 41;
        ticks(&mut p, 0, 0);
        let ended = p.roll(end * 10 * S);
        assert_eq!(ended.len(), 1);
        assert!(ended[0].contains("back to normal"));
    }

    #[test]
    fn gaps_are_between_delivered_frames_and_not_across_a_new_capture() {
        let mut p = Pacing::new(60, 8);
        p.delivered(Some(100));
        p.delivered(Some(300));
        p.delivered(None); // counted, gap untouched
        p.delivered(Some(350));
        assert_eq!(p.window.longest_gap, 200);
        assert_eq!(p.window.delivered, 4);
        p.reset_gap();
        p.delivered(Some(9_000_000));
        assert_eq!(p.window.longest_gap, 200);
        assert_eq!(p.totals().delivered, 5);
    }

    #[test]
    fn a_partial_last_window_is_judged_only_with_enough_ticks() {
        let mut p = Pacing::new(60, 8);
        for _ in 0..59 {
            p.tick(true, false, 0);
        }
        assert!(p.finish(3 * S).is_empty(), "too short to judge");
        let mut p = Pacing::new(60, 8);
        for _ in 0..120 {
            p.tick(true, false, 0);
        }
        let lines = p.finish(2 * S);
        assert!(lines[0].starts_with("own: frames 0-2 s:"), "{lines:?}");
        assert!(lines[0].contains("repeated 120 (100.0%)"));
    }

    #[test]
    fn several_boundaries_in_one_roll_close_each_window() {
        let mut p = Pacing::new(60, 8);
        ticks(&mut p, 100, 0);
        let lines = p.roll(35 * S);
        // Window 0 was bad; windows 1 and 2 passed empty and ended the run.
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("own: frames 0-10 s:"));
        assert!(lines[1].contains("back to normal at 10 s"));
    }

    #[test]
    fn a_window_with_no_frame_says_so_and_prints_no_gap() {
        let mut p = Pacing::new(60, 8);
        ticks(&mut p, 600, 0);
        let lines = p.roll(10 * S);
        assert!(
            lines[0].contains("WGC delivered no frame, placed 0"),
            "{lines:?}"
        );
        assert!(!lines[0].contains("longest gap"));
    }

    #[test]
    fn the_totals_follow_the_recording_and_the_pool_only_grows() {
        let mut p = Pacing::new(60, 8);
        p.delivered(None);
        p.no_slot();
        p.skipped();
        p.busy(8);
        p.busy(3);
        p.pool(12);
        p.pool(12);
        assert_eq!(
            p.totals(),
            Totals {
                delivered: 1,
                no_slot: 1,
                skipped: 1,
                largest_pool: 12,
                busy_max: 8
            }
        );
    }
}
