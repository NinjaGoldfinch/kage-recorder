//! What the upload queue does next, decided as data.
//!
//! [`next`] takes the queue's rows and everything that bears on them (the
//! game phase, the user's pause, the account, free disk space, the clock as a
//! number) and returns the actions to carry out. It is pure: no clock, no
//! file, no network. The caller is `cloud::queue`, which reads the rows,
//! calls it and does what it says. docs/cloud.md ("The rules `plan::next`
//! encodes") has the rules and this file has a test case for each.
//!
//! A metered connection is an input like the others (`Inputs::metered`, read
//! by the queue; this file reads no connection): with the choice to pause, it
//! blocks after a pause by the user and before a game.
//!
//! The review data sent after an upload is `done` is planned here too, in a
//! slot of its own: [`Action::SendReview`] and [`Action::StopReview`]. Which
//! recordings are due is the queue's: held in memory, so a restart forgets
//! them, except a re-send the library says is owed, which has a backoff of its
//! own.
//!
//! The champion skin sent for a VOD's cover has a slot of its own as well:
//! [`Action::SendSkin`] and [`Action::StopSkin`], under the same blockers. Which
//! rows are due, and each one's backoff, are the queue's, held in memory.
//!
//! The backoff schedule lives here too, so nothing else decides when to
//! retry.

use super::auto::MeteredChoice;
use crate::db::{UploadReason, UploadState};
use crate::lcu::GameflowPhase;
use crate::settle;

/// Failed attempts after which a row is `failed`.
pub const MAX_ATTEMPTS: u32 = 10;

const SECOND_MS: i64 = 1_000;
const MINUTE_MS: i64 = 60 * SECOND_MS;
const HOUR_MS: i64 = 60 * MINUTE_MS;

/// What the server said about a row's upload, as the queue holds it in
/// memory. Statuses appear in these comments only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// docs/cloud.md's "Already finished" row: a `403` on parts or cancel, a
    /// `ready` from `GET`, or a `200` repeat of `complete`. The row is done.
    Finished,
    /// docs/cloud.md's "Expired or failed attempt" row: a `410
    /// UPLOAD_EXPIRED`, a first `422 UPLOAD_MISMATCH`, and a `404` during a
    /// resume all arrive as this. `after_start_over` is true when the upload
    /// was already started over once; the caller keeps that, no column holds
    /// it.
    Expired { after_start_over: bool },
}

/// One row of `cloud_uploads`, with the facts about its recording the
/// decision needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub recording_id: i64,
    pub state: UploadState,
    pub reason: UploadReason,
    pub queued_at: i64,
    /// Failed attempts so far.
    pub attempts: u32,
    /// Not before this time, in milliseconds.
    pub next_attempt_at: Option<i64>,
    /// Whether the server holds an upload for this row, so a cancel must
    /// abort it.
    pub has_server_upload: bool,
    pub settle: settle::States,
    /// `recordings.finished_at IS NOT NULL`. The settle columns default to
    /// `not_needed`, so a recording still being recorded reads as settled
    /// from the states alone.
    pub finished: bool,
    /// Whether the file being sent is still where the row says.
    pub file_present: bool,
    /// Free bytes the audio upload copy asked for (the recording's size and
    /// the recording floor) that the last prepare did not find. `None` when
    /// nothing is waiting for room.
    pub copy_bytes: Option<u64>,
    pub answer: Option<Answer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountState {
    Linked,
    Unlinked,
}

/// The settings `next` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// The user paused every upload.
    pub paused: bool,
    /// What a metered connection does to the queue.
    pub on_metered: MeteredChoice,
}

#[derive(Debug, Clone)]
pub struct Inputs<'a> {
    pub rows: &'a [Row],
    /// As the supervisor publishes it: `None` is nothing watching the phase,
    /// which is not `GameflowPhase::None`.
    pub phase: Option<&'a GameflowPhase>,
    pub settings: Settings,
    /// Windows says the connection is metered. Read by the queue, never here.
    pub metered: bool,
    pub account: AccountState,
    /// The server refused this build's version.
    pub client_too_old: bool,
    pub free_disk_bytes: u64,
    /// The row the queue is working on right now.
    pub in_flight: Option<i64>,
    pub now_ms: i64,
    /// Recordings whose review data is to be sent, first to go first.
    pub reviews_due: &'a [Due],
    /// The recording whose review data is being sent right now. Its own slot:
    /// it neither takes nor waits for the upload slot.
    pub review_in_flight: Option<i64>,
    /// The server asked for a wait: no review data is sent before this time, in
    /// milliseconds.
    pub review_not_before_ms: Option<i64>,
    /// Recordings whose skin is to be sent, first to go first.
    pub skins_due: &'a [Due],
    /// The recording whose skin is being sent right now. Its own slot, like
    /// the review's.
    pub skin_in_flight: Option<i64>,
    /// The server asked for a wait: no skin is sent before this time, in
    /// milliseconds.
    pub skin_not_before_ms: Option<i64>,
}

/// A recording whose review data or skin is due, with the end of its own
/// backoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    pub recording_id: i64,
    /// A failed call is not tried again before this time, in milliseconds.
    pub not_before_ms: Option<i64>,
}

/// Why a row is not moving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitReason {
    ClientTooOld,
    Unlinked,
    PausedByUser,
    /// The connection is metered and the person chose to pause on one.
    Metered,
    Game,
    NotSettled,
    NoDiskSpace,
    Backoff {
        until: i64,
    },
    /// Another row holds the one upload slot.
    Behind(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Pre-flight, create the upload on the server and send it.
    Prepare(i64),
    /// Ask the server for the part list and send what is missing.
    Resume(i64),
    /// Stop sending and keep the upload: the row becomes `paused`.
    Pause(i64),
    /// Stop the work in flight on a row that is not `uploading`. The state
    /// stays and the work runs again.
    Interrupt(i64),
    /// Clear the parts and create a new upload under the same
    /// `client_vod_id`.
    StartOver(i64),
    MarkDone(i64),
    Fail(i64),
    Cancel {
        recording_id: i64,
        abort_server_upload: bool,
    },
    Wait {
        recording_id: i64,
        why: WaitReason,
    },
    /// Send a done recording's review data.
    SendReview(i64),
    /// Stop sending it: a blocker came up while it was in flight. It is due
    /// again afterwards.
    StopReview(i64),
    /// Send a recording's skin for its VOD's cover.
    SendSkin(i64),
    /// Stop sending it: a blocker came up while it was in flight. It is due
    /// again afterwards.
    StopSkin(i64),
    /// Plan again at this time.
    WakeAt(i64),
}

/// How long to wait after the given number of failures, in milliseconds. 30
/// seconds, 2 minutes, 10 minutes, 1 hour, then 6 hours for every failure
/// after. No failures is treated as one.
pub fn backoff_ms(failures: u32) -> i64 {
    match failures.max(1) {
        1 => 30 * SECOND_MS,
        2 => 2 * MINUTE_MS,
        3 => 10 * MINUTE_MS,
        4 => HOUR_MS,
        _ => 6 * HOUR_MS,
    }
}

/// When to try again. The server's `retryAfter` replaces the schedule. It is
/// in seconds on the wire; the caller converts it to milliseconds, so
/// nothing here knows the unit of the response.
pub fn retry_at(now_ms: i64, failures: u32, retry_after_ms: Option<i64>) -> i64 {
    let wait = retry_after_ms.map_or_else(|| backoff_ms(failures), |ms| ms.max(0));
    now_ms.saturating_add(wait)
}

/// Whether the phase is one in which nothing is sent: from champion select
/// until the end-of-game screen. Every variant is named, so a new one has to
/// be placed. A phase this build does not know counts as a game.
pub(crate) fn in_game(phase: Option<&GameflowPhase>) -> bool {
    match phase {
        None => false,
        Some(p) => match p {
            GameflowPhase::ChampSelect
            | GameflowPhase::GameStart
            | GameflowPhase::InProgress
            | GameflowPhase::Reconnect
            | GameflowPhase::WaitingForStats
            | GameflowPhase::PreEndOfGame
            | GameflowPhase::Unknown(_) => true,
            GameflowPhase::None
            | GameflowPhase::Lobby
            | GameflowPhase::Matchmaking
            | GameflowPhase::CheckedIntoTournament
            | GameflowPhase::ReadyCheck
            | GameflowPhase::FailedToLaunch
            | GameflowPhase::EndOfGame
            | GameflowPhase::TerminatedInError => false,
        },
    }
}

fn is_live(state: UploadState) -> bool {
    matches!(
        state,
        UploadState::Queued
            | UploadState::Preparing
            | UploadState::Uploading
            | UploadState::Paused
            | UploadState::Completing
    )
}

fn is_started(state: UploadState) -> bool {
    !matches!(state, UploadState::Queued)
}

/// Whether the row's upload expired and has not been started over yet.
fn starts_over(row: &Row) -> bool {
    row.answer
        == Some(Answer::Expired {
            after_start_over: false,
        })
}

/// What the queue does next. Every live row gets one action, except the row
/// in flight when it simply carries on. Rows that are done, failed, over
/// quota or cancelled get none. At most one row is told to send (`Prepare`,
/// `Resume` or `StartOver`), and none while another is in flight. Review data
/// goes one recording at a time under the same blockers: `SendReview` for the
/// first due one when none is in flight and none is blocked or asked to wait,
/// `StopReview` for the one in flight when a blocker comes up. `WakeAt` comes
/// at most once, last, and is the earliest of the backoff, the review wait and
/// the skin's waits. The skin follows the review's rules in its own slot:
/// `SendSkin` for the first due one whose own backoff and the server's wait
/// are over.
pub fn next(inputs: &Inputs) -> Vec<Action> {
    let blocker = if inputs.client_too_old {
        Some(WaitReason::ClientTooOld)
    } else if inputs.account == AccountState::Unlinked {
        Some(WaitReason::Unlinked)
    } else if inputs.settings.paused {
        Some(WaitReason::PausedByUser)
    } else if inputs.metered && inputs.settings.on_metered == MeteredChoice::Pause {
        Some(WaitReason::Metered)
    } else if in_game(inputs.phase) {
        Some(WaitReason::Game)
    } else {
        None
    };

    // One slot per live row, in the order the rows came.
    let live: Vec<&Row> = inputs.rows.iter().filter(|r| is_live(r.state)).collect();
    let mut actions: Vec<Option<Action>> = vec![None; live.len()];
    // Rows that could take the slot, with their index in `live`.
    let mut candidates: Vec<usize> = Vec::new();

    for (i, row) in live.iter().enumerate() {
        let id = row.recording_id;
        let is_in_flight = inputs.in_flight == Some(id);
        let wait = |why| Action::Wait {
            recording_id: id,
            why,
        };

        // A local write only, so nothing blocks it.
        if row.answer == Some(Answer::Finished) {
            actions[i] = Some(Action::MarkDone(id));
            continue;
        }
        if let Some(why) = blocker {
            // Whatever the row in flight is doing stops, even when its state
            // has not caught up with the work yet.
            actions[i] = Some(match row.state {
                UploadState::Uploading => Action::Pause(id),
                _ if is_in_flight => Action::Interrupt(id),
                _ => wait(why),
            });
            continue;
        }
        let before_sending = matches!(
            row.state,
            UploadState::Queued
                | UploadState::Preparing
                | UploadState::Uploading
                | UploadState::Paused
        );
        if before_sending && !row.file_present {
            actions[i] = Some(Action::Cancel {
                recording_id: id,
                abort_server_upload: row.has_server_upload,
            });
            continue;
        }
        if row.answer
            == Some(Answer::Expired {
                after_start_over: true,
            })
        {
            actions[i] = Some(Action::Fail(id));
            continue;
        }
        let start_over = starts_over(row);
        let tried = matches!(
            row.state,
            UploadState::Preparing
                | UploadState::Uploading
                | UploadState::Paused
                | UploadState::Completing
        );
        if !start_over && tried && row.attempts >= MAX_ATTEMPTS {
            actions[i] = Some(Action::Fail(id));
            continue;
        }
        if is_in_flight {
            // Carries on, or starts over in the slot it already holds.
            if start_over {
                actions[i] = Some(Action::StartOver(id));
            }
            continue;
        }
        // A row's own reason comes before another row's slot.
        if matches!(row.state, UploadState::Queued | UploadState::Preparing) {
            if !row.finished || !row.settle.is_settled() {
                actions[i] = Some(wait(WaitReason::NotSettled));
                continue;
            }
            if row.copy_bytes.is_some_and(|b| b > inputs.free_disk_bytes) {
                actions[i] = Some(wait(WaitReason::NoDiskSpace));
                continue;
            }
        }
        candidates.push(i);
    }

    let mut wake = None;
    if let Some(busy) = inputs.in_flight {
        for &i in &candidates {
            actions[i] = Some(Action::Wait {
                recording_id: live[i].recording_id,
                why: WaitReason::Behind(busy),
            });
        }
    } else {
        // Started before queued, manual before automatic, then oldest.
        candidates.sort_by_key(|&i| {
            let r = live[i];
            (
                !is_started(r.state),
                r.reason != UploadReason::Manual,
                r.queued_at,
                r.recording_id,
            )
        });
        if let Some((&first, rest)) = candidates.split_first() {
            let chosen = live[first];
            let id = chosen.recording_id;
            actions[first] = Some(match chosen.next_attempt_at {
                Some(until) if until > inputs.now_ms => {
                    wake = Some(until);
                    Action::Wait {
                        recording_id: id,
                        why: WaitReason::Backoff { until },
                    }
                }
                // Starting over sends, so it takes the slot as any send does.
                _ if starts_over(chosen) => Action::StartOver(id),
                _ => match chosen.state {
                    UploadState::Queued | UploadState::Preparing => Action::Prepare(id),
                    _ => Action::Resume(id),
                },
            });
            for &i in rest {
                actions[i] = Some(Action::Wait {
                    recording_id: live[i].recording_id,
                    why: WaitReason::Behind(id),
                });
            }
        }
    }

    let mut out: Vec<Action> = actions.into_iter().flatten().collect();
    if let Some(id) = inputs.review_in_flight {
        if blocker.is_some() {
            out.push(Action::StopReview(id));
        }
    } else if blocker.is_none() {
        match first_ready(
            inputs.reviews_due,
            inputs.review_not_before_ms,
            inputs.now_ms,
        ) {
            Some(Ok(id)) => out.push(Action::SendReview(id)),
            Some(Err(until)) => wake = Some(wake.map_or(until, |w| w.min(until))),
            None => {}
        }
    }
    if let Some(id) = inputs.skin_in_flight {
        if blocker.is_some() {
            out.push(Action::StopSkin(id));
        }
    } else if blocker.is_none() {
        match first_ready(inputs.skins_due, inputs.skin_not_before_ms, inputs.now_ms) {
            Some(Ok(id)) => out.push(Action::SendSkin(id)),
            Some(Err(until)) => wake = Some(wake.map_or(until, |w| w.min(until))),
            None => {}
        }
    }
    out.extend(wake.map(Action::WakeAt));
    out
}

/// The first of `due` that may be sent now, else the earliest time one may.
/// `not_before_ms` is the server's wait, which holds all of them.
fn first_ready(due: &[Due], not_before_ms: Option<i64>, now_ms: i64) -> Option<Result<i64, i64>> {
    let ready_at = |d: &Due| d.not_before_ms.unwrap_or(0).max(not_before_ms.unwrap_or(0));
    match due.iter().find(|d| ready_at(d) <= now_ms) {
        Some(d) => Some(Ok(d.recording_id)),
        None => due.iter().map(ready_at).min().map(Err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use UploadReason::{Auto, Manual};
    use UploadState::{
        Cancelled, Completing, Done, Failed, OverQuota, Paused, Preparing, Queued, Uploading,
    };
    use settle::{States, StepState};

    const NOW: i64 = 1_000_000;

    /// Everything `next` reads, owned, so a case is one value.
    #[derive(Clone)]
    struct World {
        rows: Vec<Row>,
        phase: Option<GameflowPhase>,
        settings: Settings,
        metered: bool,
        account: AccountState,
        client_too_old: bool,
        free_disk_bytes: u64,
        in_flight: Option<i64>,
        reviews_due: Vec<i64>,
        /// `(recording id, not before)` of the reviews with a backoff.
        review_backoff: Vec<(i64, i64)>,
        review_in_flight: Option<i64>,
        review_not_before_ms: Option<i64>,
        skins_due: Vec<Due>,
        skin_in_flight: Option<i64>,
        skin_not_before_ms: Option<i64>,
    }

    impl Default for World {
        fn default() -> Self {
            World {
                rows: Vec::new(),
                phase: None,
                settings: Settings {
                    paused: false,
                    on_metered: MeteredChoice::Pause,
                },
                metered: false,
                account: AccountState::Linked,
                client_too_old: false,
                free_disk_bytes: 1_000,
                in_flight: None,
                reviews_due: Vec::new(),
                review_backoff: Vec::new(),
                review_in_flight: None,
                review_not_before_ms: None,
                skins_due: Vec::new(),
                skin_in_flight: None,
                skin_not_before_ms: None,
            }
        }
    }

    impl World {
        fn plan(&self) -> Vec<Action> {
            let reviews_due: Vec<Due> = self
                .reviews_due
                .iter()
                .map(|&recording_id| Due {
                    recording_id,
                    not_before_ms: self
                        .review_backoff
                        .iter()
                        .find(|(id, _)| *id == recording_id)
                        .map(|&(_, until)| until),
                })
                .collect();
            next(&Inputs {
                rows: &self.rows,
                phase: self.phase.as_ref(),
                settings: self.settings,
                metered: self.metered,
                account: self.account,
                client_too_old: self.client_too_old,
                free_disk_bytes: self.free_disk_bytes,
                in_flight: self.in_flight,
                now_ms: NOW,
                reviews_due: &reviews_due,
                review_in_flight: self.review_in_flight,
                review_not_before_ms: self.review_not_before_ms,
                skins_due: &self.skins_due,
                skin_in_flight: self.skin_in_flight,
                skin_not_before_ms: self.skin_not_before_ms,
            })
        }
    }

    /// A queued, manual, settled, finished row whose file is there.
    fn row(id: i64) -> Row {
        Row {
            recording_id: id,
            state: Queued,
            reason: Manual,
            queued_at: id,
            attempts: 0,
            next_attempt_at: None,
            has_server_upload: false,
            settle: States::SETTLED,
            finished: true,
            file_present: true,
            copy_bytes: None,
            answer: None,
        }
    }

    #[test]
    fn a_review_backing_off_does_not_hold_back_a_ready_one() {
        let mut world = World {
            reviews_due: vec![7, 8],
            review_backoff: vec![(7, NOW + 500)],
            ..World::default()
        };
        assert_eq!(world.plan(), vec![Action::SendReview(8)]);

        world.review_backoff = vec![(7, NOW + 500), (8, NOW + 300)];
        assert_eq!(world.plan(), vec![Action::WakeAt(NOW + 300)]);

        // The server's wait holds all of them.
        world.review_backoff = vec![(7, NOW + 500)];
        world.review_not_before_ms = Some(NOW + 900);
        assert_eq!(world.plan(), vec![Action::WakeAt(NOW + 900)]);
    }

    fn with_state(id: i64, state: UploadState) -> Row {
        Row { state, ..row(id) }
    }

    fn wait(id: i64, why: WaitReason) -> Action {
        Action::Wait {
            recording_id: id,
            why,
        }
    }

    fn world(rows: Vec<Row>) -> World {
        World {
            rows,
            ..World::default()
        }
    }

    fn in_phase(phase: Option<GameflowPhase>, rows: Vec<Row>) -> World {
        World {
            phase,
            rows,
            ..World::default()
        }
    }

    /// The recording an action is about, if it is about one.
    fn about(action: &Action) -> Option<i64> {
        match *action {
            Action::Prepare(id)
            | Action::Resume(id)
            | Action::Pause(id)
            | Action::Interrupt(id)
            | Action::StartOver(id)
            | Action::MarkDone(id)
            | Action::Fail(id) => Some(id),
            Action::Cancel { recording_id, .. } | Action::Wait { recording_id, .. } => {
                Some(recording_id)
            }
            Action::SendReview(_)
            | Action::StopReview(_)
            | Action::SendSkin(_)
            | Action::StopSkin(_)
            | Action::WakeAt(_) => None,
        }
    }

    fn check(cases: Vec<(&str, World, Vec<Action>)>) {
        for (name, w, expected) in cases {
            assert_eq!(w.plan(), expected, "{name}");
        }
    }

    #[test]
    fn never_during_a_game() {
        use GameflowPhase as P;
        let in_a_game = [
            P::ChampSelect,
            P::GameStart,
            P::InProgress,
            P::Reconnect,
            P::WaitingForStats,
            P::PreEndOfGame,
            P::Unknown("SomethingNew".into()),
        ];
        let not_in_a_game = [
            P::None,
            P::Lobby,
            P::Matchmaking,
            P::CheckedIntoTournament,
            P::ReadyCheck,
            P::FailedToLaunch,
            P::EndOfGame,
            P::TerminatedInError,
        ];
        for phase in in_a_game {
            let name = format!("{phase:?}");
            let w = in_phase(
                Some(phase.clone()),
                vec![
                    with_state(1, Uploading),
                    row(2),
                    with_state(3, Paused),
                    with_state(4, Preparing),
                ],
            );
            let w = World {
                in_flight: Some(4),
                ..w
            };
            assert_eq!(
                w.plan(),
                vec![
                    Action::Pause(1),
                    wait(2, WaitReason::Game),
                    wait(3, WaitReason::Game),
                    Action::Interrupt(4),
                ],
                "{name}"
            );
        }
        for phase in not_in_a_game {
            let name = format!("{phase:?}");
            let w = in_phase(Some(phase), vec![row(1)]);
            assert_eq!(w.plan(), vec![Action::Prepare(1)], "{name}");
        }
        check(vec![
            (
                "no client",
                in_phase(None, vec![row(1)]),
                vec![Action::Prepare(1)],
            ),
            (
                "in-flight completing is interrupted",
                World {
                    in_flight: Some(1),
                    ..in_phase(Some(P::InProgress), vec![with_state(1, Completing)])
                },
                vec![Action::Interrupt(1)],
            ),
            (
                "in flight and still paused: the resume is interrupted",
                World {
                    in_flight: Some(1),
                    ..in_phase(Some(P::InProgress), vec![with_state(1, Paused)])
                },
                vec![Action::Interrupt(1)],
            ),
            (
                "in flight and still queued: the pre-flight is interrupted",
                World {
                    in_flight: Some(1),
                    ..in_phase(Some(P::InProgress), vec![row(1)])
                },
                vec![Action::Interrupt(1)],
            ),
        ]);
    }

    #[test]
    fn settled_first() {
        let pending = |remux, trim, summary| Row {
            settle: States {
                remux,
                trim,
                summary,
            },
            ..row(1)
        };
        let p = StepState::Pending;
        let n = StepState::NotNeeded;
        let not_settled = vec![wait(1, WaitReason::NotSettled)];
        check(vec![
            (
                "remux pending",
                world(vec![pending(p, n, n)]),
                not_settled.clone(),
            ),
            (
                "trim pending",
                world(vec![pending(n, p, n)]),
                not_settled.clone(),
            ),
            (
                "summary pending",
                world(vec![pending(n, n, p)]),
                not_settled.clone(),
            ),
            (
                "not finished, states alone read as settled",
                world(vec![Row {
                    finished: false,
                    ..row(1)
                }]),
                not_settled.clone(),
            ),
            (
                "a preparing row that is not settled",
                world(vec![Row {
                    state: Preparing,
                    finished: false,
                    ..row(1)
                }]),
                not_settled,
            ),
            (
                "failed steps are settled",
                world(vec![pending(
                    StepState::Failed,
                    StepState::Failed,
                    StepState::Failed,
                )]),
                vec![Action::Prepare(1)],
            ),
            (
                "an unsettled row does not hold the slot",
                world(vec![
                    Row {
                        finished: false,
                        ..row(1)
                    },
                    row(2),
                ]),
                vec![wait(1, WaitReason::NotSettled), Action::Prepare(2)],
            ),
            (
                "an upload in flight, an unsettled queued row",
                World {
                    in_flight: Some(1),
                    ..world(vec![
                        with_state(1, Uploading),
                        Row {
                            finished: false,
                            ..row(2)
                        },
                    ])
                },
                vec![wait(2, WaitReason::NotSettled)],
            ),
        ]);
    }

    #[test]
    fn one_upload_at_a_time() {
        let auto = |id, queued_at| Row {
            reason: Auto,
            queued_at,
            ..row(id)
        };
        let manual = |id, queued_at| Row {
            queued_at,
            ..row(id)
        };
        check(vec![
            (
                "one in flight holds the others",
                World {
                    in_flight: Some(1),
                    ..world(vec![with_state(1, Uploading), row(2), row(3)])
                },
                vec![
                    wait(2, WaitReason::Behind(1)),
                    wait(3, WaitReason::Behind(1)),
                ],
            ),
            (
                "manual ahead of auto",
                world(vec![auto(1, 1), manual(2, 5)]),
                vec![wait(1, WaitReason::Behind(2)), Action::Prepare(2)],
            ),
            (
                "oldest first",
                world(vec![manual(1, 9), manual(2, 3), manual(3, 5)]),
                vec![
                    wait(1, WaitReason::Behind(2)),
                    Action::Prepare(2),
                    wait(3, WaitReason::Behind(2)),
                ],
            ),
            (
                "same time, lower id first",
                world(vec![manual(2, 4), manual(1, 4)]),
                vec![wait(2, WaitReason::Behind(1)), Action::Prepare(1)],
            ),
            (
                "started ahead of queued, even auto ahead of manual",
                world(vec![
                    manual(1, 1),
                    Row {
                        state: Paused,
                        reason: Auto,
                        queued_at: 8,
                        ..row(2)
                    },
                ]),
                vec![wait(1, WaitReason::Behind(2)), Action::Resume(2)],
            ),
            (
                "the row in flight is left alone",
                World {
                    in_flight: Some(1),
                    ..world(vec![with_state(1, Uploading)])
                },
                vec![],
            ),
        ]);
    }

    #[test]
    fn backoff_schedule() {
        let cases = [
            (0, 30_000),
            (1, 30_000),
            (2, 120_000),
            (3, 600_000),
            (4, 3_600_000),
            (5, 21_600_000),
            (6, 21_600_000),
            (50, 21_600_000),
            (u32::MAX, 21_600_000),
        ];
        for (failures, ms) in cases {
            assert_eq!(backoff_ms(failures), ms, "failures {failures}");
        }
        let retry = [
            ("schedule", retry_at(NOW, 2, None), NOW + 120_000),
            (
                "retryAfter replaces it",
                retry_at(NOW, 2, Some(7_000)),
                NOW + 7_000,
            ),
            (
                "retryAfter longer than the schedule",
                retry_at(NOW, 1, Some(900_000)),
                NOW + 900_000,
            ),
            (
                "a negative retryAfter is now",
                retry_at(NOW, 1, Some(-5)),
                NOW,
            ),
            ("no overflow", retry_at(i64::MAX, 9, None), i64::MAX),
        ];
        for (name, got, expected) in retry {
            assert_eq!(got, expected, "{name}");
        }
    }

    #[test]
    fn backoff_holds_the_queue() {
        let waiting = |id, until| Row {
            next_attempt_at: Some(until),
            attempts: 1,
            ..row(id)
        };
        let until = NOW + 5_000;
        check(vec![
            (
                "not yet due waits and wakes",
                world(vec![waiting(1, until)]),
                vec![
                    wait(1, WaitReason::Backoff { until }),
                    Action::WakeAt(until),
                ],
            ),
            (
                "due now goes",
                world(vec![waiting(1, NOW)]),
                vec![Action::Prepare(1)],
            ),
            (
                "one backing off, one queued and ready: nothing is prepared",
                world(vec![waiting(1, until), row(2)]),
                vec![
                    wait(1, WaitReason::Backoff { until }),
                    wait(2, WaitReason::Behind(1)),
                    Action::WakeAt(until),
                ],
            ),
            (
                "a later row in backoff does not matter while the first goes",
                world(vec![row(1), waiting(2, until)]),
                vec![Action::Prepare(1), wait(2, WaitReason::Behind(1))],
            ),
            (
                "the tenth failure fails",
                world(vec![Row {
                    state: Preparing,
                    attempts: MAX_ATTEMPTS,
                    ..row(1)
                }]),
                vec![Action::Fail(1)],
            ),
            (
                "the ninth does not",
                world(vec![Row {
                    state: Preparing,
                    attempts: MAX_ATTEMPTS - 1,
                    ..row(1)
                }]),
                vec![Action::Prepare(1)],
            ),
            (
                "uploading at ten fails",
                world(vec![Row {
                    state: Uploading,
                    attempts: MAX_ATTEMPTS,
                    ..row(1)
                }]),
                vec![Action::Fail(1)],
            ),
            (
                "completing at ten fails",
                world(vec![Row {
                    state: Completing,
                    attempts: MAX_ATTEMPTS,
                    ..row(1)
                }]),
                vec![Action::Fail(1)],
            ),
            (
                "paused at ten fails, not resumed",
                world(vec![Row {
                    state: Paused,
                    attempts: MAX_ATTEMPTS,
                    ..row(1)
                }]),
                vec![Action::Fail(1)],
            ),
        ]);
    }

    #[test]
    fn resume_never_restart() {
        check(vec![
            (
                "paused",
                world(vec![with_state(1, Paused)]),
                vec![Action::Resume(1)],
            ),
            (
                "uploading after a restart",
                world(vec![with_state(1, Uploading)]),
                vec![Action::Resume(1)],
            ),
            (
                "completing after a restart",
                world(vec![with_state(1, Completing)]),
                vec![Action::Resume(1)],
            ),
            (
                "preparing is prepared again",
                world(vec![with_state(1, Preparing)]),
                vec![Action::Prepare(1)],
            ),
        ]);
    }

    #[test]
    fn already_finished() {
        let finished = |state| Row {
            state,
            answer: Some(Answer::Finished),
            ..row(1)
        };
        check(vec![
            (
                "uploading",
                world(vec![finished(Uploading)]),
                vec![Action::MarkDone(1)],
            ),
            (
                "completing",
                world(vec![finished(Completing)]),
                vec![Action::MarkDone(1)],
            ),
            (
                "whatever is blocking",
                World {
                    client_too_old: true,
                    account: AccountState::Unlinked,
                    ..world(vec![finished(Paused)])
                },
                vec![Action::MarkDone(1)],
            ),
            (
                "even with the file gone",
                world(vec![Row {
                    file_present: false,
                    ..finished(Uploading)
                }]),
                vec![Action::MarkDone(1)],
            ),
        ]);
    }

    #[test]
    fn expired_or_failed_attempt() {
        let expired = |after_start_over| Row {
            state: Uploading,
            has_server_upload: true,
            answer: Some(Answer::Expired { after_start_over }),
            ..row(1)
        };
        check(vec![
            (
                "the first time starts over",
                world(vec![expired(false)]),
                vec![Action::StartOver(1)],
            ),
            (
                "the second time fails",
                world(vec![expired(true)]),
                vec![Action::Fail(1)],
            ),
            (
                "not while a game is on",
                in_phase(Some(GameflowPhase::InProgress), vec![expired(false)]),
                vec![Action::Pause(1)],
            ),
            (
                "starting over takes the slot",
                world(vec![expired(false), row(2)]),
                vec![Action::StartOver(1), wait(2, WaitReason::Behind(1))],
            ),
            (
                "the row in flight starts over where it is",
                World {
                    in_flight: Some(1),
                    ..world(vec![expired(false), row(2)])
                },
                vec![Action::StartOver(1), wait(2, WaitReason::Behind(1))],
            ),
            (
                "not while another row is in flight",
                World {
                    in_flight: Some(2),
                    ..world(vec![expired(false), with_state(2, Uploading)])
                },
                vec![wait(1, WaitReason::Behind(2))],
            ),
            (
                "not before its backoff is over",
                world(vec![Row {
                    next_attempt_at: Some(NOW + 5_000),
                    ..expired(false)
                }]),
                vec![
                    wait(1, WaitReason::Backoff { until: NOW + 5_000 }),
                    Action::WakeAt(NOW + 5_000),
                ],
            ),
        ]);
    }

    #[test]
    fn unlinked() {
        let w = |rows| World {
            account: AccountState::Unlinked,
            ..world(rows)
        };
        check(vec![
            (
                "uploads pause and the rest wait",
                w(vec![
                    with_state(1, Uploading),
                    row(2),
                    with_state(3, Paused),
                ]),
                vec![
                    Action::Pause(1),
                    wait(2, WaitReason::Unlinked),
                    wait(3, WaitReason::Unlinked),
                ],
            ),
            (
                "an in-flight preparing row is interrupted",
                World {
                    in_flight: Some(1),
                    ..w(vec![with_state(1, Preparing)])
                },
                vec![Action::Interrupt(1)],
            ),
        ]);
    }

    #[test]
    fn client_too_old() {
        let w = |rows| World {
            client_too_old: true,
            ..world(rows)
        };
        check(vec![
            (
                "stops the queue",
                w(vec![with_state(1, Uploading), row(2)]),
                vec![Action::Pause(1), wait(2, WaitReason::ClientTooOld)],
            ),
            (
                "comes before unlinked",
                World {
                    account: AccountState::Unlinked,
                    ..w(vec![row(1)])
                },
                vec![wait(1, WaitReason::ClientTooOld)],
            ),
            (
                "paused by the user comes after",
                World {
                    settings: Settings {
                        paused: true,
                        on_metered: MeteredChoice::Pause,
                    },
                    ..w(vec![row(1)])
                },
                vec![wait(1, WaitReason::ClientTooOld)],
            ),
        ]);
        check(vec![(
            "paused by the user",
            World {
                settings: Settings {
                    paused: true,
                    on_metered: MeteredChoice::Pause,
                },
                ..world(vec![with_state(1, Uploading), row(2)])
            },
            vec![Action::Pause(1), wait(2, WaitReason::PausedByUser)],
        )]);
    }

    #[test]
    fn metered() {
        let on = |on_metered| World {
            metered: true,
            settings: Settings {
                paused: false,
                on_metered,
            },
            ..World::default()
        };
        let pause = || on(MeteredChoice::Pause);
        check(vec![
            (
                "pause choice holds a queued row and stops the one sending",
                World {
                    rows: vec![with_state(1, Uploading), row(2)],
                    in_flight: Some(1),
                    ..pause()
                },
                vec![Action::Pause(1), wait(2, WaitReason::Metered)],
            ),
            (
                "pause choice pauses an uploading row that is not in flight",
                World {
                    rows: vec![with_state(1, Uploading), row(2)],
                    ..pause()
                },
                vec![Action::Pause(1), wait(2, WaitReason::Metered)],
            ),
            (
                "the upload choice goes on a metered connection",
                World {
                    rows: vec![row(1)],
                    ..on(MeteredChoice::Upload)
                },
                vec![Action::Prepare(1)],
            ),
            (
                "pause choice, not metered, goes",
                World {
                    rows: vec![row(1)],
                    metered: false,
                    ..pause()
                },
                vec![Action::Prepare(1)],
            ),
            (
                "a person's own pause is the stronger reason",
                World {
                    rows: vec![row(1)],
                    settings: Settings {
                        paused: true,
                        on_metered: MeteredChoice::Pause,
                    },
                    ..pause()
                },
                vec![wait(1, WaitReason::PausedByUser)],
            ),
            (
                "metered comes before the game",
                World {
                    rows: vec![row(1)],
                    phase: Some(GameflowPhase::InProgress),
                    ..pause()
                },
                vec![wait(1, WaitReason::Metered)],
            ),
            (
                "unlinked and too old come first",
                World {
                    rows: vec![row(1)],
                    account: AccountState::Unlinked,
                    ..pause()
                },
                vec![wait(1, WaitReason::Unlinked)],
            ),
            (
                "the review is held",
                World {
                    reviews_due: vec![7],
                    ..pause()
                },
                vec![],
            ),
            (
                "the review in flight is stopped",
                World {
                    review_in_flight: Some(7),
                    ..pause()
                },
                vec![Action::StopReview(7)],
            ),
            (
                "the review is sent when the choice is upload",
                World {
                    reviews_due: vec![7],
                    ..on(MeteredChoice::Upload)
                },
                vec![Action::SendReview(7)],
            ),
            (
                "the row resumes once the connection is not metered",
                World {
                    rows: vec![with_state(1, Paused)],
                    metered: false,
                    ..pause()
                },
                vec![Action::Resume(1)],
            ),
        ]);
    }

    #[test]
    fn disk() {
        let copy = |bytes| Row {
            copy_bytes: bytes,
            ..row(1)
        };
        check(vec![
            (
                "no room waits",
                world(vec![copy(Some(1_001))]),
                vec![wait(1, WaitReason::NoDiskSpace)],
            ),
            (
                "exactly enough goes",
                world(vec![copy(Some(1_000))]),
                vec![Action::Prepare(1)],
            ),
            (
                "no copy never waits",
                World {
                    free_disk_bytes: 0,
                    ..world(vec![copy(None)])
                },
                vec![Action::Prepare(1)],
            ),
            (
                "an upload in flight does not hide it",
                World {
                    in_flight: Some(2),
                    ..world(vec![copy(Some(5_000)), with_state(2, Uploading)])
                },
                vec![wait(1, WaitReason::NoDiskSpace)],
            ),
            (
                "it does not hold the slot",
                world(vec![copy(Some(5_000)), row(2)]),
                vec![wait(1, WaitReason::NoDiskSpace), Action::Prepare(2)],
            ),
        ]);
    }

    #[test]
    fn file_moved_or_deleted() {
        let gone = |state, has_server_upload| Row {
            state,
            has_server_upload,
            file_present: false,
            ..row(1)
        };
        let cancel = |abort_server_upload| Action::Cancel {
            recording_id: 1,
            abort_server_upload,
        };
        check(vec![
            (
                "queued, nothing on the server",
                world(vec![gone(Queued, false)]),
                vec![cancel(false)],
            ),
            (
                "preparing",
                world(vec![gone(Preparing, false)]),
                vec![cancel(false)],
            ),
            (
                "uploading, aborts the upload",
                world(vec![gone(Uploading, true)]),
                vec![cancel(true)],
            ),
            (
                "paused, aborts the upload",
                world(vec![gone(Paused, true)]),
                vec![cancel(true)],
            ),
            (
                "in flight",
                World {
                    in_flight: Some(1),
                    ..world(vec![gone(Uploading, true)])
                },
                vec![cancel(true)],
            ),
            (
                "it does not hold the slot",
                world(vec![gone(Queued, false), row(2)]),
                vec![cancel(false), Action::Prepare(2)],
            ),
        ]);
    }

    #[test]
    fn rows_that_are_over_get_nothing() {
        for state in [Done, Failed, OverQuota, Cancelled] {
            check(vec![(
                "terminal",
                world(vec![with_state(1, state)]),
                vec![],
            )]);
        }
    }

    fn reviews(due: &[i64], in_flight: Option<i64>, w: World) -> World {
        World {
            reviews_due: due.to_vec(),
            review_in_flight: in_flight,
            ..w
        }
    }

    #[test]
    fn review_data() {
        use GameflowPhase as P;
        let clear = World::default();
        let mut cases = vec![
            (
                "due and clear sends the first",
                reviews(&[7, 8], None, clear.clone()),
                vec![Action::SendReview(7)],
            ),
            ("nothing due", reviews(&[], None, clear.clone()), vec![]),
            (
                "in flight and clear carries on",
                reviews(&[8], Some(7), clear.clone()),
                vec![],
            ),
            (
                "paused holds it",
                reviews(
                    &[7],
                    None,
                    World {
                        settings: Settings {
                            paused: true,
                            on_metered: MeteredChoice::Pause,
                        },
                        ..clear.clone()
                    },
                ),
                vec![],
            ),
            (
                "unlinked holds it",
                reviews(
                    &[7],
                    None,
                    World {
                        account: AccountState::Unlinked,
                        ..clear.clone()
                    },
                ),
                vec![],
            ),
            (
                "a client too old holds it",
                reviews(
                    &[7],
                    None,
                    World {
                        client_too_old: true,
                        ..clear.clone()
                    },
                ),
                vec![],
            ),
            (
                "in flight and paused stops",
                reviews(
                    &[],
                    Some(7),
                    World {
                        settings: Settings {
                            paused: true,
                            on_metered: MeteredChoice::Pause,
                        },
                        ..clear.clone()
                    },
                ),
                vec![Action::StopReview(7)],
            ),
            (
                "in flight and unlinked stops",
                reviews(
                    &[],
                    Some(7),
                    World {
                        account: AccountState::Unlinked,
                        ..clear.clone()
                    },
                ),
                vec![Action::StopReview(7)],
            ),
            (
                "in flight and too old stops",
                reviews(
                    &[],
                    Some(7),
                    World {
                        client_too_old: true,
                        ..clear.clone()
                    },
                ),
                vec![Action::StopReview(7)],
            ),
            (
                "a wait holds it and wakes at its end",
                reviews(
                    &[7],
                    None,
                    World {
                        review_not_before_ms: Some(NOW + 5_000),
                        ..clear.clone()
                    },
                ),
                vec![Action::WakeAt(NOW + 5_000)],
            ),
            (
                "a wait that is over sends",
                reviews(
                    &[7],
                    None,
                    World {
                        review_not_before_ms: Some(NOW - 1),
                        ..clear.clone()
                    },
                ),
                vec![Action::SendReview(7)],
            ),
            (
                "a wait with nothing due wakes nothing",
                reviews(
                    &[],
                    None,
                    World {
                        review_not_before_ms: Some(NOW + 5_000),
                        ..clear.clone()
                    },
                ),
                vec![],
            ),
            (
                "it has its own slot: a row in flight does not hold it",
                reviews(
                    &[7],
                    None,
                    World {
                        rows: vec![with_state(1, Uploading)],
                        in_flight: Some(1),
                        ..clear.clone()
                    },
                ),
                vec![Action::SendReview(7)],
            ),
        ];
        for phase in [
            P::ChampSelect,
            P::GameStart,
            P::InProgress,
            P::Reconnect,
            P::WaitingForStats,
            P::PreEndOfGame,
            P::Unknown("New".into()),
        ] {
            let w = World {
                phase: Some(phase.clone()),
                ..clear.clone()
            };
            cases.push((
                "due in a game gives nothing",
                reviews(&[7], None, w.clone()),
                vec![],
            ));
            cases.push((
                "in flight in a game stops",
                reviews(&[], Some(7), w),
                vec![Action::StopReview(7)],
            ));
        }
        check(cases);
    }

    fn skins(due: &[(i64, Option<i64>)], in_flight: Option<i64>, w: World) -> World {
        World {
            skins_due: due
                .iter()
                .map(|&(recording_id, not_before_ms)| Due {
                    recording_id,
                    not_before_ms,
                })
                .collect(),
            skin_in_flight: in_flight,
            ..w
        }
    }

    #[test]
    fn the_skin_follows_the_review_rules_in_its_own_slot() {
        let clear = World::default();
        let blockers = [
            World {
                settings: Settings {
                    paused: true,
                    on_metered: MeteredChoice::Pause,
                },
                ..clear.clone()
            },
            World {
                account: AccountState::Unlinked,
                ..clear.clone()
            },
            World {
                client_too_old: true,
                ..clear.clone()
            },
            World {
                phase: Some(GameflowPhase::InProgress),
                ..clear.clone()
            },
        ];
        let mut cases = vec![
            (
                "due and clear sends the first",
                skins(&[(7, None), (8, None)], None, clear.clone()),
                vec![Action::SendSkin(7)],
            ),
            ("nothing due", skins(&[], None, clear.clone()), vec![]),
            (
                "in flight and clear carries on",
                skins(&[(8, None)], Some(7), clear.clone()),
                vec![],
            ),
            (
                "a row whose backoff is over is first",
                skins(
                    &[(7, Some(NOW + 5_000)), (8, Some(NOW))],
                    None,
                    clear.clone(),
                ),
                vec![Action::SendSkin(8)],
            ),
            (
                "every row backing off wakes at the earliest",
                skins(
                    &[(7, Some(NOW + 5_000)), (8, Some(NOW + 2_000))],
                    None,
                    clear.clone(),
                ),
                vec![Action::WakeAt(NOW + 2_000)],
            ),
            (
                "the server's wait holds every row",
                skins(
                    &[(7, None)],
                    None,
                    World {
                        skin_not_before_ms: Some(NOW + 4_000),
                        ..clear.clone()
                    },
                ),
                vec![Action::WakeAt(NOW + 4_000)],
            ),
            (
                "its own slot: an upload in flight does not hold it",
                skins(
                    &[(7, None)],
                    None,
                    World {
                        rows: vec![with_state(1, Uploading)],
                        in_flight: Some(1),
                        ..clear.clone()
                    },
                ),
                vec![Action::SendSkin(7)],
            ),
        ];
        for blocked in blockers {
            cases.push((
                "a blocker holds it",
                skins(&[(7, None)], None, blocked.clone()),
                vec![],
            ));
            cases.push((
                "a blocker stops the one in flight",
                skins(&[], Some(7), blocked),
                vec![Action::StopSkin(7)],
            ));
        }
        check(cases);
    }

    #[test]
    fn a_skin_wait_a_review_wait_and_a_backoff_give_one_wake_at_the_earliest() {
        let mut backing_off = row(1);
        backing_off.next_attempt_at = Some(NOW + 9_000);
        let w = World {
            rows: vec![backing_off],
            reviews_due: vec![7],
            review_not_before_ms: Some(NOW + 6_000),
            ..World::default()
        };
        let w = skins(&[(8, Some(NOW + 3_000))], None, w);
        assert_eq!(w.plan().last(), Some(&Action::WakeAt(NOW + 3_000)));
        let w = skins(&[(8, Some(NOW + 30_000))], None, w);
        assert_eq!(w.plan().last(), Some(&Action::WakeAt(NOW + 6_000)));
    }

    #[test]
    fn a_review_wait_and_a_backoff_give_one_wake_at_the_earlier() {
        let mut backing_off = row(1);
        backing_off.next_attempt_at = Some(NOW + 9_000);
        let w = World {
            rows: vec![backing_off],
            reviews_due: vec![7],
            review_not_before_ms: Some(NOW + 3_000),
            ..World::default()
        };
        let actions = w.plan();
        assert_eq!(actions.last(), Some(&Action::WakeAt(NOW + 3_000)));
        assert_eq!(
            actions
                .iter()
                .filter(|a| matches!(a, Action::WakeAt(_)))
                .count(),
            1
        );
        let w = World {
            review_not_before_ms: Some(NOW + 30_000),
            ..w
        };
        assert_eq!(w.plan().last(), Some(&Action::WakeAt(NOW + 9_000)));
    }

    /// Across a grid of states and blockers, the rules of the table hold.
    #[test]
    fn the_rules_hold_across_a_grid() {
        use GameflowPhase as P;
        let states = [
            Queued, Preparing, Uploading, Paused, Completing, Done, Failed, OverQuota, Cancelled,
        ];
        let phases = [
            None,
            Some(P::Lobby),
            Some(P::EndOfGame),
            Some(P::InProgress),
            Some(P::ChampSelect),
        ];
        let answers = [
            None,
            Some(Answer::Finished),
            Some(Answer::Expired {
                after_start_over: false,
            }),
            Some(Answer::Expired {
                after_start_over: true,
            }),
        ];
        let settles = [
            States::SETTLED,
            States {
                remux: StepState::Pending,
                trim: StepState::NotNeeded,
                summary: StepState::NotNeeded,
            },
        ];
        let mut count = 0;
        for state in states {
            for phase in &phases {
                for unlinked in [false, true] {
                    for too_old in [false, true] {
                        for (paused, metered, on_metered) in [
                            (false, false, MeteredChoice::Pause),
                            (true, false, MeteredChoice::Pause),
                            (false, true, MeteredChoice::Pause),
                            (false, true, MeteredChoice::Upload),
                            (true, true, MeteredChoice::Pause),
                        ] {
                            for in_flight in [None, Some(1), Some(99)] {
                                for answer in answers {
                                    for settle in settles {
                                        for finished in [false, true] {
                                            for file_present in [false, true] {
                                                for attempts in [0, MAX_ATTEMPTS] {
                                                    count += 1;
                                                    let w = World {
                                                        rows: vec![
                                                            Row {
                                                                state,
                                                                answer,
                                                                settle,
                                                                finished,
                                                                file_present,
                                                                attempts,
                                                                ..row(1)
                                                            },
                                                            row(2),
                                                            with_state(3, Done),
                                                        ],
                                                        phase: phase.clone(),
                                                        settings: Settings { paused, on_metered },
                                                        metered,
                                                        account: if unlinked {
                                                            AccountState::Unlinked
                                                        } else {
                                                            AccountState::Linked
                                                        },
                                                        client_too_old: too_old,
                                                        in_flight,
                                                        ..World::default()
                                                    };
                                                    check_rules(&w);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(count > 1_000);
    }

    fn check_rules(w: &World) {
        let actions = w.plan();
        let ctx = format!(
            "{:?} {:?} {:?} in flight {:?}",
            w.rows[0], w.phase, w.settings, w.in_flight
        );
        let blocked = w.client_too_old
            || w.account == AccountState::Unlinked
            || w.settings.paused
            || (w.metered && w.settings.on_metered == MeteredChoice::Pause)
            || in_game(w.phase.as_ref());

        // At most one action per row, exactly one for a live row that is not
        // in flight, and none for a row that is over.
        for r in &w.rows {
            let n = actions
                .iter()
                .filter(|a| about(a) == Some(r.recording_id))
                .count();
            if !is_live(r.state) {
                assert_eq!(n, 0, "over: {ctx}");
            } else if w.in_flight == Some(r.recording_id) {
                assert!(n <= 1, "in flight: {ctx}");
            } else {
                assert_eq!(n, 1, "live: {ctx} {actions:?}");
            }
        }
        assert!(
            actions
                .iter()
                .filter(|a| matches!(a, Action::WakeAt(_)))
                .count()
                <= 1,
            "{ctx}"
        );

        let sends: Vec<&Action> = actions
            .iter()
            .filter(|a| {
                matches!(
                    a,
                    Action::Prepare(_) | Action::Resume(_) | Action::StartOver(_)
                )
            })
            .collect();
        assert!(sends.len() <= 1, "one at a time: {ctx} {actions:?}");
        if let Some(busy) = w.in_flight {
            // Only the row in flight may send, and only to start over.
            for a in &sends {
                assert_eq!(
                    **a,
                    Action::StartOver(busy),
                    "something is in flight: {ctx} {actions:?}"
                );
            }
        }
        if blocked {
            let started = actions.iter().any(|a| {
                matches!(
                    a,
                    Action::Prepare(_) | Action::Resume(_) | Action::StartOver(_)
                )
            });
            assert!(!started, "blocked: {ctx} {actions:?}");
        }
        for a in &actions {
            if let Action::Prepare(id) = a {
                let r = w.rows.iter().find(|r| r.recording_id == *id).unwrap();
                assert!(
                    r.settle.is_settled() && r.finished,
                    "unsettled prepared: {ctx}"
                );
            }
        }
    }
}
