//! What a recording still owes after its row is written, decided as data.
//!
//! A recording passes through three steps once it is a row: the faststart
//! remux of its file, the cut of its loading screen, and the LCU's post-game
//! summary. Each has a stored state. [`next`] is the whole decision of what to
//! do with those states, and is pure: no clock, no client, no file. The I/O
//! half is `run::Settler`.
//!
//! **The remux is recorded where it runs, and is never pending.** It runs
//! inside the recorder's stop and inside startup recovery, before the row
//! exists, so the finalize and recovery write `done`, `failed` or
//! `not_needed`. `Run(Remux)` is still handled, for a row set to pending by
//! hand, so `next` stays total.

pub mod run;

/// Where one step stands.
///
/// `Pending` is the only state a pass acts on. For the remux and the trim,
/// every other state is final: the file does not change after a recording
/// settles. **The summary's `Failed` is the one state that can still change**:
/// it means the first pass ended without a complete summary, and the connect
/// sweep may turn it into `Done` within `match_summary::RESUME_WINDOW`. A
/// custom game ends there every time, because match history never answers for
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Pending,
    Done,
    Failed,
    NotNeeded,
}

impl StepState {
    /// The text the column stores.
    pub fn as_str(self) -> &'static str {
        match self {
            StepState::Pending => "pending",
            StepState::Done => "done",
            StepState::Failed => "failed",
            StepState::NotNeeded => "not_needed",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "pending" => Some(StepState::Pending),
            "done" => Some(StepState::Done),
            "failed" => Some(StepState::Failed),
            "not_needed" => Some(StepState::NotNeeded),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Remux,
    Trim,
    Summary,
}

impl Step {
    /// The column that holds this step's state.
    pub fn column(self) -> &'static str {
        match self {
            Step::Remux => "remux_state",
            Step::Trim => "trim_state",
            Step::Summary => "summary_state",
        }
    }

    /// Whether running this step renames a new file onto the recording's path.
    pub fn replaces_file(self) -> bool {
        matches!(self, Step::Remux | Step::Trim)
    }
}

/// Whether a recording's file may still be replaced: a remux or a trim is owed.
///
/// Both steps swap a new file onto the same path by renaming, and the asset
/// protocol opens the path again for every range request, so a player that
/// opened the file before the swap reads the new file's bytes at the old
/// file's offsets. The summary never touches the file.
pub fn file_may_change(remux: StepState, trim: StepState) -> bool {
    remux == StepState::Pending || trim == StepState::Pending
}

/// The three states of one recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct States {
    pub remux: StepState,
    pub trim: StepState,
    pub summary: StepState,
}

impl States {
    /// What a row with nothing owed reads as, and what the migration gives
    /// every row that exists before it.
    pub const SETTLED: States = States {
        remux: StepState::NotNeeded,
        trim: StepState::NotNeeded,
        summary: StepState::NotNeeded,
    };

    /// Whether no step is pending, which is `next` returning `Settled`. A row
    /// still being recorded also reads as settled here, because the columns
    /// default to `not_needed`; the caller checks `finished_at` as well.
    pub fn is_settled(&self) -> bool {
        [self.remux, self.trim, self.summary]
            .iter()
            .all(|s| *s != StepState::Pending)
    }
}

/// What the decision needs to know that the states do not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    /// Whether this build has an ffmpeg to run the remux and the trim with.
    pub ffmpeg: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Run this step now.
    Run(Step),
    /// Write this state without running anything: the step cannot run.
    Record(Step, StepState),
    /// No step is pending.
    Settled,
}

/// The first pending step, in the order remux, trim, summary.
pub fn next(states: &States, facts: &Facts) -> Next {
    let order = [
        (Step::Remux, states.remux),
        (Step::Trim, states.trim),
        (Step::Summary, states.summary),
    ];
    for (step, state) in order {
        if state != StepState::Pending {
            continue;
        }
        let needs_ffmpeg = matches!(step, Step::Remux | Step::Trim);
        return if needs_ffmpeg && !facts.ffmpeg {
            Next::Record(step, StepState::Failed)
        } else {
            Next::Run(step)
        };
    }
    Next::Settled
}

/// The remux's outcome as a state. `None` is no ffmpeg to run it with.
pub fn remux_result(result: Option<&Result<(), String>>) -> StepState {
    match result {
        Some(Ok(())) => StepState::Done,
        Some(Err(_)) | None => StepState::Failed,
    }
}

/// The trim's outcome as a state. Nothing to cut is not a failure.
pub fn trim_result(result: &Result<crate::trim::Trimmed, String>) -> StepState {
    match result {
        Ok(crate::trim::Trimmed::Cut(_)) => StepState::Done,
        Ok(crate::trim::Trimmed::NothingToCut(_)) => StepState::NotNeeded,
        Err(_) => StepState::Failed,
    }
}

/// The summary's outcome as a state: whether the row now has everything the
/// summary fills in. An incomplete one is `Failed`, which the sweep may still
/// turn into `Done`.
pub fn summary_result(complete: bool) -> StepState {
    if complete {
        StepState::Done
    } else {
        StepState::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use StepState::{Done, Failed, NotNeeded, Pending};

    fn states(remux: StepState, trim: StepState, summary: StepState) -> States {
        States {
            remux,
            trim,
            summary,
        }
    }

    #[test]
    fn the_first_pending_step_runs_in_order() {
        let with = Facts { ffmpeg: true };
        let cases = [
            (
                "all pending",
                states(Pending, Pending, Pending),
                Next::Run(Step::Remux),
            ),
            (
                "remux settled",
                states(Done, Pending, Pending),
                Next::Run(Step::Trim),
            ),
            (
                "remux failed",
                states(Failed, Pending, Pending),
                Next::Run(Step::Trim),
            ),
            (
                "trim not needed",
                states(Done, NotNeeded, Pending),
                Next::Run(Step::Summary),
            ),
            (
                "only the summary",
                states(NotNeeded, NotNeeded, Pending),
                Next::Run(Step::Summary),
            ),
            (
                "trim before summary",
                states(NotNeeded, Pending, Pending),
                Next::Run(Step::Trim),
            ),
        ];
        for (name, s, expected) in cases {
            assert_eq!(next(&s, &with), expected, "{name}");
        }
    }

    #[test]
    fn no_ffmpeg_fails_the_steps_that_need_one_and_not_the_summary() {
        let without = Facts { ffmpeg: false };
        let cases = [
            (
                "remux",
                states(Pending, Pending, Pending),
                Next::Record(Step::Remux, Failed),
            ),
            (
                "trim",
                states(Done, Pending, Pending),
                Next::Record(Step::Trim, Failed),
            ),
            (
                "summary",
                states(Done, Done, Pending),
                Next::Run(Step::Summary),
            ),
        ];
        for (name, s, expected) in cases {
            assert_eq!(next(&s, &without), expected, "{name}");
        }
    }

    #[test]
    fn the_file_may_change_while_a_remux_or_a_trim_is_owed() {
        let all = [Pending, Done, Failed, NotNeeded];
        for remux in all {
            for trim in all {
                let owed = remux == Pending || trim == Pending;
                assert_eq!(file_may_change(remux, trim), owed, "{remux:?} {trim:?}");
            }
        }
    }

    #[test]
    fn only_the_remux_and_the_trim_replace_the_file() {
        assert!(Step::Remux.replaces_file());
        assert!(Step::Trim.replaces_file());
        assert!(!Step::Summary.replaces_file());
    }

    #[test]
    fn is_settled_agrees_with_next_for_every_combination() {
        let all = [Pending, Done, Failed, NotNeeded];
        for ffmpeg in [true, false] {
            for remux in all {
                for trim in all {
                    for summary in all {
                        let s = states(remux, trim, summary);
                        let settled = next(&s, &Facts { ffmpeg }) == Next::Settled;
                        assert_eq!(s.is_settled(), settled, "{s:?} ffmpeg={ffmpeg}");
                    }
                }
            }
        }
    }

    #[test]
    fn nothing_pending_is_settled_whatever_the_other_states_are() {
        let all = [Done, Failed, NotNeeded];
        for ffmpeg in [true, false] {
            for remux in all {
                for trim in all {
                    for summary in all {
                        let s = states(remux, trim, summary);
                        assert_eq!(next(&s, &Facts { ffmpeg }), Next::Settled, "{s:?}");
                    }
                }
            }
        }
        assert_eq!(
            next(&States::SETTLED, &Facts { ffmpeg: false }),
            Next::Settled
        );
    }

    #[test]
    fn the_states_round_trip_through_the_column_text() {
        for state in [Pending, Done, Failed, NotNeeded] {
            assert_eq!(StepState::parse(state.as_str()), Some(state));
        }
        assert_eq!(StepState::parse("running"), None);
    }

    #[test]
    fn the_results_map_to_states() {
        assert_eq!(remux_result(Some(&Ok(()))), Done);
        assert_eq!(remux_result(Some(&Err("ffmpeg died".into()))), Failed);
        assert_eq!(remux_result(None), Failed, "no ffmpeg");

        let report = crate::trim::TrimReport {
            game_starts_at_s: 20.0,
            requested_s: 19.0,
            removed_s: 19.0,
            head_removed_s: 19.0,
            tail_removed_s: 0.0,
            duration_before_s: 100.0,
            duration_after_s: 81.0,
            size_before_bytes: 10,
            size_after_bytes: 8,
        };
        assert_eq!(trim_result(&Ok(crate::trim::Trimmed::Cut(report))), Done);
        assert_eq!(
            trim_result(&Ok(crate::trim::Trimmed::NothingToCut("short".into()))),
            NotNeeded
        );
        assert_eq!(trim_result(&Err("ffmpeg died".into())), Failed);

        assert_eq!(summary_result(true), Done);
        assert_eq!(summary_result(false), Failed);
    }
}
