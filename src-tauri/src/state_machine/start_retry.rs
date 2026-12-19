//! Whether a failed start is tried again, and when. Pure: no clock is read and
//! no lock is taken here. The supervisor passes in what it knows and acts on
//! the answer.
//!
//! A start that fails because the game window is not ready (the player has the
//! game minimised or alt-tabbed through the loading screen, say) says nothing
//! about the game: the window may well be ready a moment later. Every other
//! failure is final, as it always was.

use std::time::Duration;

use super::machine::GameState;
use crate::recorder::RecorderError;

/// How long after the end of one attempt the next is due. A choice, not a
/// measurement.
///
/// An attempt can hold the recorder lock, and the Live Client poll that
/// drives it, for up to the worker's start wait (about 3 s). Counting from the
/// end of the last attempt leaves the poll at least 2 s in every 5, and a
/// recording starts within about 6 s of the window being ready.
pub(super) const RETRY_EVERY: Duration = Duration::from_secs(5);

/// How often a failed attempt is logged above debug level: the first, and
/// every this many after it, which is about once a minute at [`RETRY_EVERY`].
const LOG_EVERY: u32 = 12;

/// What to do after a start failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AfterFailure {
    /// Try again while the game is in progress.
    Wait,
    /// Final: tell the user and leave it.
    GiveUp,
}

/// Only a window that is not ready is waited for.
pub(super) fn after_failure(error: &RecorderError) -> AfterFailure {
    match error {
        RecorderError::NotReady(_) => AfterFailure::Wait,
        _ => AfterFailure::GiveUp,
    }
}

/// Whether to try the start again now. Only while the game is being recorded
/// as far as the state machine knows, with no session open, once
/// `since_last_attempt` (counted from the end of the last attempt) reaches
/// [`RETRY_EVERY`]. There is no cap: retries end with the game.
pub(super) fn retry_due(
    state: &GameState,
    session_open: bool,
    since_last_attempt: Duration,
) -> bool {
    matches!(state, GameState::Recording) && !session_open && since_last_attempt >= RETRY_EVERY
}

/// Whether the `attempts`th failed attempt (the first is 1) is logged above
/// debug level.
pub(super) fn worth_logging(attempts: u32) -> bool {
    attempts % LOG_EVERY == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    const JUST_UNDER: Duration = Duration::from_millis(4999);

    #[test]
    fn only_not_ready_waits() {
        assert_eq!(
            after_failure(&RecorderError::NotReady("2x2".into())),
            AfterFailure::Wait
        );
        for error in [
            RecorderError::Backend("no encoder".into()),
            RecorderError::AlreadyRecording,
            RecorderError::Io(std::io::Error::other("disk")),
        ] {
            assert_eq!(after_failure(&error), AfterFailure::GiveUp, "{error}");
        }
    }

    #[test]
    fn a_retry_is_due_only_while_recording_with_no_session_after_the_interval() {
        assert!(retry_due(&GameState::Recording, false, RETRY_EVERY));
        assert!(retry_due(
            &GameState::Recording,
            false,
            RETRY_EVERY + Duration::from_secs(1)
        ));
        assert!(!retry_due(&GameState::Recording, false, JUST_UNDER));
        assert!(!retry_due(&GameState::Recording, false, Duration::ZERO));
        assert!(!retry_due(&GameState::Recording, true, RETRY_EVERY));
        for state in [
            GameState::Idle,
            GameState::ClientRunning,
            GameState::WaitingForGame,
            GameState::Finalizing,
        ] {
            assert!(!retry_due(&state, false, RETRY_EVERY * 10), "{state:?}");
        }
    }

    #[test]
    fn the_first_attempt_and_about_one_a_minute_are_logged() {
        assert!(worth_logging(1));
        for attempts in 2..=12 {
            assert!(!worth_logging(attempts), "{attempts}");
        }
        assert!(worth_logging(13));
        assert!(!worth_logging(14));
        assert!(worth_logging(25));
    }
}
