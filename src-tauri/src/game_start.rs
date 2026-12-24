//! Where the game starts in a recording: the offset, video time minus game
//! time, read from a game clock that is seen to run.
//!
//! One rise of `gameTime` does not prove a running clock. The likely cause of
//! starts measured near 0 s on recordings with a long loading screen is a
//! single tick while the game loads (0, about 0.1, then frozen). That is read
//! from the code and was seen in no log. So the start is taken only from three
//! readings in a row whose clock advances at about real speed.
//!
//! Pure: no I/O and no clock read. `src/lib/timeline/window.ts`
//! (`measuredStart`) keeps a copy for the player, and both are tested on
//! `fixtures/game-start/cases.json`.

/// How many readings make a run.
pub const RUN_LEN: usize = 3;

/// How far apart the offsets of a run may lie.
pub const RUN_SPREAD_S: f64 = 1.0;

/// The bounds on game time over video time for each step of a run. Proposed,
/// not measured. A run they reject only moves the measurement to a later
/// reading.
pub const MIN_SPEED: f64 = 0.5;
pub const MAX_SPEED: f64 = 1.5;

/// The start these `(game_time_s, video_time_s)` readings show, taken in the
/// order given, or `None` where they are not a clock running at about real
/// speed.
///
/// The speed is checked step by step: a clock that creeps 0.1 s a poll keeps
/// its offsets close together and is not running.
///
/// The **median** of the three offsets, so that rows placed through the start
/// measure back to the same value.
pub fn run_start(run: [(f64, f64); RUN_LEN]) -> Option<f64> {
    for step in run.windows(2) {
        let game = step[1].0 - step[0].0;
        let video = step[1].1 - step[0].1;
        let real_speed = game > 0.0 && video > 0.0 && {
            let speed = game / video;
            (MIN_SPEED..=MAX_SPEED).contains(&speed)
        };
        if !real_speed {
            return None;
        }
    }
    let mut offsets = run.map(|(game, video)| video - game);
    offsets.sort_by(f64::total_cmp);
    (offsets[RUN_LEN - 1] - offsets[0] <= RUN_SPREAD_S).then_some(offsets[RUN_LEN / 2])
}

/// The first run among a recording's readings, by game time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Run {
    /// The start it shows: video time minus game time.
    pub start_s: f64,
    /// The game time of its first reading. Readings before it are not from a
    /// clock seen to run.
    pub from_game_s: f64,
}

/// The first run by game time, or `None` where there is none.
///
/// The rows must be live samples. A gold-only row was placed through an earlier
/// offset and a marker's time is not a reading of the clock.
pub fn find_run(points: &[(f64, f64)]) -> Option<Run> {
    let mut points: Vec<(f64, f64)> = points
        .iter()
        .copied()
        .filter(|(game, video)| game.is_finite() && video.is_finite())
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points.windows(RUN_LEN).find_map(|w| {
        run_start([w[0], w[1], w[2]]).map(|start_s| Run {
            start_s,
            from_game_s: w[0].0,
        })
    })
}

/// The measured start of a recording from its live samples ([`find_run`]).
/// `None` is "not measured", which is not zero.
pub fn measure(points: &[(f64, f64)]) -> Option<f64> {
    find_run(points).map(|run| run.start_s)
}

/// The measured start in words, for the log. `samples` is how many live samples
/// it was measured from, which tells a recording the poller never reached from
/// one whose clock was never seen to run.
pub fn words(start: Option<f64>, samples: usize) -> String {
    match start {
        Some(s) if s >= 0.0 => format!("the game starts {s:.1}s into the video"),
        Some(s) => format!("the video starts {:.1}s into the game", -s),
        None => {
            let why = match samples {
                0 => "no samples".to_string(),
                1 => "1 sample, no three in a row from a running clock".to_string(),
                n => format!("{n} samples, no three in a row from a running clock"),
            };
            format!("the game's start was not measured: {why}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, NewRecording, NewSample};

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        /// `(game_time_s, video_time_s, gold_only)`.
        rows: Vec<(f64, f64, bool)>,
        start: Option<f64>,
    }

    /// The same cases `window.test.ts` holds `measuredStart` to, read back
    /// through the database so the gold-only predicate is covered.
    #[test]
    fn the_shared_cases_measure_as_written() {
        let cases: Vec<Case> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/game-start/cases.json"
        )))
        .unwrap();
        let db = Db::open_temporary().unwrap();
        for (i, case) in cases.iter().enumerate() {
            let id = db
                .insert_recording(&NewRecording {
                    path: format!("{i}.mp4"),
                    started_at: 1,
                    ..Default::default()
                })
                .unwrap();
            let rows: Vec<NewSample> = case
                .rows
                .iter()
                .map(|&(game_time_s, video_time_s, gold_only)| NewSample {
                    game_time_s,
                    video_time_s,
                    gold_diff: gold_only.then_some(100.0),
                    ..Default::default()
                })
                .collect();
            db.insert_samples(id, &rows).unwrap();

            let measured = db.sample_alignment_offset(id).unwrap();
            let run = find_run(&db.live_points(id).unwrap());
            assert_eq!(run.map(|r| r.start_s), measured, "{}", case.name);

            match (measured, case.start) {
                (Some(got), Some(want)) => {
                    assert!((got - want).abs() < 1e-6, "{}: {got} != {want}", case.name)
                }
                (got, want) => assert_eq!(got, want, "{}", case.name),
            }
        }
    }

    #[test]
    fn a_run_says_where_it_begins() {
        // A tick while loading, then the running clock.
        let points = [
            (0.0, 0.9),
            (0.1, 1.0),
            (0.1, 10.0),
            (1.0, 20.9),
            (2.0, 21.9),
            (3.0, 22.9),
        ];
        let run = find_run(&points).unwrap();
        assert_eq!(run.from_game_s, 1.0);
        assert!((run.start_s - 19.9).abs() < 1e-9, "{run:?}");
        assert_eq!(find_run(&points[..3]), None);
    }

    #[test]
    fn each_step_must_run_at_about_real_speed() {
        let run = |second: f64| run_start([(0.0, 10.0), (second, 11.0), (second + 1.0, 12.0)]);
        assert!(run(1.0).is_some());
        assert!(run(0.5).is_some());
        assert_eq!(run(0.4), None, "too slow");
        assert_eq!(run(1.6), None, "too fast");
        assert_eq!(run(0.0), None, "frozen");
    }

    #[test]
    fn the_median_of_the_three_offsets_is_the_start() {
        let start = run_start([(0.1, 20.0), (0.7, 21.0), (1.7, 22.0)]).unwrap();
        assert!((start - 20.3).abs() < 1e-9, "{start}");
    }

    #[test]
    fn the_log_words_tell_the_cases_apart() {
        assert_eq!(
            words(Some(19.9), 30),
            "the game starts 19.9s into the video"
        );
        assert_eq!(
            words(Some(-599.8), 30),
            "the video starts 599.8s into the game"
        );
        assert_eq!(
            words(None, 0),
            "the game's start was not measured: no samples"
        );
        assert_eq!(
            words(None, 2),
            "the game's start was not measured: 2 samples, no three in a row from a running clock"
        );
    }
}
