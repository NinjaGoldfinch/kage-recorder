//! Async orchestration around the pure `StateMachine`: spawns/aborts the
//! lockfile, gameflow, and Live Client Data watchers per `Action`, and
//! drives the `Recorder` and the marker pipeline (`live_client`).
//! DEVELOPMENT.md §3.4.
//!
//! Unlike `machine.rs`, most of this glue can't be meaningfully unit-tested
//! without a real LCU/Live Client Data connection — no League client is
//! installed on the machine this was written on. It's kept as thin as
//! possible over the well-tested pure transition function specifically so
//! the untested surface is small: `execute` mostly just spawns/aborts
//! tasks and calls the already-tested `Recorder` trait methods.
//!
//! The exceptions are the two pieces that hold real logic, and both are
//! shaped so they can be driven directly: `start_recording`/`stop_recording`
//! (stub `Recorder` + in-memory DB) and `RecordingSession::ingest`, which
//! takes elapsed time as an argument rather than reading the clock so a
//! whole game's poll sequence can be replayed in a test.

use super::finalize;
use super::machine::{Action, GameState, StateEvent, StateMachine};
use super::start_retry::{self, AfterFailure};
use crate::db::{self, Db};
use crate::game_start;
use crate::lcu;
use crate::live_client::team_diff;
use crate::live_client::{
    self, AlignmentTracker, AllGameData, LiveSummary, Marker, MarkerTracker, TimeAlignment,
};
use crate::recorder::{RecordConfig, Recorder, RecorderError};
use crate::{debug, error, info, warn};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError, Weak};
use std::time::{Duration, Instant};
use tauri::async_runtime::JoinHandle;

// `Deserialize` too: WS3.4 reads these back off the pipe in the UI process.
#[derive(Debug, Clone, Serialize, ts_rs::TS, serde::Deserialize)]
pub struct SessionMarker {
    #[serde(flatten)]
    pub marker: Marker,
    pub video_time_s: f64,
}

/// One 1 Hz sample of the team-advantage series, time-aligned to the video
/// the same way markers are. Kept in memory for the duration of the
/// recording and flushed to the DB in one transaction at finalize.
// `Deserialize` too: WS3.4 reads these back off the pipe in the UI process.
#[derive(Debug, Clone, Serialize, ts_rs::TS, serde::Deserialize)]
pub struct SessionSample {
    pub game_time_s: f64,
    pub video_time_s: f64,
    /// `None` when the active player couldn't be matched in `allPlayers` —
    /// see `live_client::events::team_diff` for why that isn't guessed.
    pub diff: Option<live_client::TeamDiff>,
    pub our_gold: f64,
    pub our_level: i64,
}

/// A marker as observed, before it has a position in the video.
///
/// `video_time_s` is deliberately *not* computed at ingest. The offset
/// between game time and video time is not knowable on the first poll (the
/// loading screen's clock is frozen) and does not stay constant afterwards
/// (pauses, dropped frames) — see `AlignmentTracker`. So each marker carries
/// the alignment that was in force when it arrived, and the mapping happens
/// once, at finalize. `AlignmentTracker::settle` decides then whether that
/// stamp stands or the measured start replaces it. A marker seen before the
/// clock ever moved has `None` here; it is never dropped.
#[derive(Debug, Clone)]
struct PendingMarker {
    marker: Marker,
    alignment: Option<TimeAlignment>,
}

impl PendingMarker {
    fn resolve(&self, align: &AlignmentTracker) -> SessionMarker {
        let alignment = align.settle(self.alignment);
        SessionMarker {
            video_time_s: alignment.video_time_s(self.marker.game_time_s),
            marker: self.marker.clone(),
        }
    }
}

/// One resolved marker as the `markers` table stores it.
///
/// A free function with two callers, which is the reason it exists: markers
/// are written twice now, once as they arrive during the game and once at
/// finalize against the final alignment (#150). Two copies of this mapping
/// would be two places for a column to be forgotten.
pub(super) fn marker_row(m: &SessionMarker) -> db::NewMarker {
    db::NewMarker {
        game_time_s: m.marker.game_time_s,
        video_time_s: m.video_time_s,
        kind: m.marker.kind.as_str().to_string(),
        payload_json: m.marker.payload.to_string(),
    }
}

pub(super) fn sample_row(s: &SessionSample) -> db::NewSample {
    db::NewSample {
        game_time_s: s.game_time_s,
        video_time_s: s.video_time_s,
        our_team: s.diff.as_ref().map(|d| d.our_team.clone()),
        // Left NULL on purpose. Gold is Riot's number now and arrives with
        // the summary patch, as its own sparser rows: nothing during the game
        // knows it (`lcu::timeline`).
        gold_diff: None,
        kill_diff: s.diff.as_ref().map(|d| d.kill_diff),
        cs_diff: s.diff.as_ref().map(|d| d.cs_diff),
        our_gold: Some(s.our_gold),
        our_level: Some(s.our_level),
    }
}

/// An advantage-curve sample before its video position is known. See
/// `PendingMarker` for why the mapping is deferred.
#[derive(Debug, Clone)]
struct PendingSample {
    game_time_s: f64,
    diff: Option<live_client::TeamDiff>,
    our_gold: f64,
    our_level: i64,
    alignment: Option<TimeAlignment>,
}

impl PendingSample {
    fn resolve(&self, align: &AlignmentTracker) -> SessionSample {
        let alignment = align.settle(self.alignment);
        SessionSample {
            game_time_s: self.game_time_s,
            video_time_s: alignment.video_time_s(self.game_time_s),
            diff: self.diff.clone(),
            our_gold: self.our_gold,
            our_level: self.our_level,
        }
    }
}

/// The one seam between the supervisor and whatever is listening. Named so
/// the `Option<Box<dyn ...>>` stack stays readable, and so the process split
/// has one type to change.
pub type EventNotifier = Box<dyn Fn(SupervisorEvent) + Send + Sync>;

/// Where contract events go — WS2.3's `EventSink`.
///
/// Separate from `EventNotifier` on purpose, and the two are not redundant.
/// `SupervisorEvent` is *internal*: it triggers desktop notifications and the
/// frontend's `library-changed` push, it carries whatever the toast needs to
/// describe itself, and it is deliberately absent from
/// `contract::types`' boundary list because it never crosses the IPC boundary.
/// `contract::events::Event` is the wire surface. One declaration of what
/// crosses, one internal callback for what does not — the thing WS2 exists to
/// prevent is two declarations of the *wire*, which this is not.
///
/// WS3 folds these together when notifications move into the daemon and this
/// seam becomes a socket write.
///
/// Type-erased for exactly the reason `Callbacks::on_event` is.
pub type EventSink = Box<dyn Fn(crate::contract::events::Event) + Send + Sync>;

/// What the supervisor asks of whoever settles recordings (`crate::settle`).
pub enum SettleRequest {
    /// A recording was written. Carries the request for its post-game summary
    /// when the game and the client are both known, so the first attempt can
    /// use the finalize's own data and the retry schedule. `None` when there
    /// is nothing to ask the client by.
    Finalized {
        recording_id: i64,
        summary: Option<Box<crate::match_summary::SummaryRequest>>,
    },
    /// A client became reachable, which is the only moment an interrupted
    /// patch can be finished.
    ClientConnected(lcu::LockfileInfo),
}

/// The seam for "this recording is written, or a client is here: settle what
/// is owed".
///
/// Type-erased for exactly the reason `Callbacks::on_event` is, and it matters more
/// here: `stop_recording` is one of the few pieces of this file's async
/// glue that is directly unit-tested, and a bare
/// `tauri::async_runtime::spawn` in it would drag the Tauri runtime into a
/// code path `cargo test` executes. The tests leave this `None` or collect the
/// requests, so nothing spawns. Whatever is given **must return
/// immediately**: a finalize calls it from `stop_recording`, under the recorder
/// lock, so the work behind it is spawned through a runtime handle.
pub type SettleRequester = Box<dyn Fn(SettleRequest) + Send + Sync>;

/// Something the supervisor wants the rest of the app to know about.
///
/// A single enum behind a single notifier, rather than one callback per
/// signal: when the recorder moves into its own process this seam becomes a
/// socket write, and there should be exactly one place to change.
#[derive(Debug, Clone)]
pub enum SupervisorEvent {
    /// The VOD library changed behind the frontend's back.
    LibraryChanged,
    /// Capture began.
    RecordingStarted,
    /// A recording was finalized. Carries what was written so a notification
    /// can describe it without going back to the database, and what it lost
    /// to a failure (`RecordingOutput::problems`), so that one notification
    /// can say both.
    Finalized(FinalizedRecording, Vec<crate::recorder::CaptureProblem>),
    /// A recording could not be started or could not be finished. Carries a
    /// message fit to show the user — they are in a game and cannot see the
    /// window.
    RecordingFailed(String),
}

/// What the supervisor learned about the most recently finished recording,
/// surfaced to the frontend via `game_state_status`. Also written to the
/// SQLite VOD library (`db`) — `recording_id` is `None` only if that write
/// itself failed, so the in-memory copy still isn't lost.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
pub struct FinalizedRecording {
    pub recording_id: Option<i64>,
    pub path: String,
    pub markers: Vec<SessionMarker>,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
pub struct SupervisorStatus {
    pub state: GameState,
    pub last_finalized: Option<FinalizedRecording>,
    /// Seconds since capture actually started, or `None` when nothing is
    /// recording. Read from the session rather than timed by the UI: the
    /// window can be opened part-way through a game, and a counter that
    /// starts at zero when the UI first looks would misreport how much has
    /// been captured.
    pub recording_elapsed_s: Option<f64>,
}

/// What the app *observed* while making a recording, as against what the
/// recording contains.
///
/// Written to `recordings.diagnostics_json` at finalize (migration 7).
/// None of it survives the game otherwise: Live Client Data is gone the
/// moment the game ends, and a recording whose champion came out NULL, or
/// whose markers landed twenty seconds out, leaves nothing behind that
/// says why. `DevSessionView` carries some of the same numbers and is gone
/// on restart.
///
/// Deliberately not a copy of the row. Everything here is something the
/// columns cannot say.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize, ts_rs::TS)]
pub struct RecordingDiagnostics {
    /// What the gameflow session said, and `game_id: None` is itself the
    /// answer to "why is queue NULL".
    pub game_id: Option<i64>,
    pub queue_id: Option<i64>,
    pub is_custom: bool,

    /// Successful Live Client Data polls. Not the same as `samples`, which
    /// only grow when the game clock advances — a gap between the two is a
    /// loading screen, a pause, or a stalled clock.
    pub polls: usize,
    pub first_game_time_s: Option<f64>,
    pub last_game_time_s: Option<f64>,
    /// Whether we were ever found in `allPlayers`. `false` is the whole
    /// explanation for a NULL champion, a NULL KDA and an empty advantage
    /// curve, and it is otherwise invisible — see `find_us`.
    pub ever_matched: bool,

    /// The game-time-to-video-time offset in force at the end, or `None`
    /// if the clock was never seen to advance. A marker that seeks to the
    /// wrong moment is this number being wrong.
    pub alignment_offset_s: Option<f64>,

    /// Which capture backend was actually live, which on Windows may be
    /// `FailedRecorder` carrying its init error.
    pub backend: String,

    /// What the finalize wrote. The row and its markers and samples are
    /// written in one transaction, so these are the counts it stored; a later
    /// difference from the tables is something written afterwards, such as
    /// the gold series.
    pub markers: usize,
    pub samples: usize,

    /// What the recording lost to a failure (#10): a source that should have
    /// opened and did not, one that stopped part-way, an early end. The
    /// library row and the review page show it as "Recorded without …".
    /// Left out when empty, so a clean recording's JSON is what it always
    /// was, and read as empty from a row written before it existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capture_problems: Vec<crate::recorder::CaptureProblem>,
    /// The Windows build this was recorded on, which a capture problem is
    /// not diagnosable without. `None` off Windows, and on older rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_build: Option<u32>,

    /// Polls the endpoint answered but that could not be read as a snapshot
    /// (#305). Not counted in `polls`. Left out when zero, so a clean
    /// recording's JSON is what it always was.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unreadable_polls: usize,
    /// Whether an unreadable poll came **after the last sample** (#305):
    /// whether the stretch from the last sample to the end of the file was
    /// still game, rather than the post-game screen it otherwise looks like.
    ///
    /// The trim cuts a post-game tail only on `Some(false)`
    /// (`trim::TailEvidence`), and the player does not clip one on
    /// `Some(true)`. `None` is a row from before this existed, or a recording
    /// that never polled at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable_at_end: Option<bool>,

    /// The video bitrate the encoder was asked for, in bits per second: the
    /// daemon's figure, sent in `Start`. Not a measurement of the file, and an
    /// encoder can refuse the `ICodecAPI` property, which the worker's start
    /// line in `worker.log` then names. `None` is unknown, never 8 Mbps: a
    /// row from before this existed, or a backend that wrote no video. Left
    /// out when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_bitrate_bps: Option<u32>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// How often a game in progress archives its latest live snapshot (#349).
///
/// Finalize archives the last one regardless; this is for the recording a
/// killed daemon never finalizes, which still keeps a snapshot at most this
/// old. A ~50 KB compress and one row write a minute.
const LIVE_DOCUMENT_EVERY: Duration = Duration::from_secs(60);

struct RecordingSession {
    /// The `recordings` row opened when capture started, if it could be.
    ///
    /// `Some` is the normal case and is what lets markers be written as they
    /// arrive rather than at finalize (#150). `None` means the start-insert
    /// failed, which costs this recording the crash-safety and nothing else:
    /// the finalize falls back to `insert_recording` and behaves exactly as
    /// it did before this existed.
    recording_id: Option<i64>,
    /// The `games` row opened beside it (WS9): the game this recording is
    /// of, placed in its block and snapshotted against the objectives active
    /// as it started. `None` if that write failed, in which case finalize
    /// makes the game from the recording instead and it has no snapshot.
    game_id: Option<i64>,
    tracker: MarkerTracker,
    markers: Vec<PendingMarker>,
    samples: Vec<PendingSample>,
    align: AlignmentTracker,
    /// Champion, KDA, game mode and outcome, accumulated across polls
    /// rather than read off the final one. `LiveSummary::absorb` explains
    /// why the last snapshot alone isn't enough — the poll carrying
    /// `GameEnd` is often the last one that ever succeeds.
    live: LiveSummary,
    /// The last poll that carried a player list, reduced to what the row
    /// draws.
    ///
    /// Last-good rather than last, for the same reason `LiveSummary`
    /// absorbs instead of replacing: the poll carrying `GameEnd` is often
    /// the last one that succeeds, and the ones after it — during the
    /// end-of-game screen, or as the process exits — come back with no
    /// `allPlayers` at all. Overwriting with one of those would trade a
    /// real scoreboard for the absence of one.
    scoreboard: Option<live_client::Scoreboard>,
    /// Whether the endpoint answered with something unreadable after the
    /// last sample was taken (#305).
    ///
    /// Set by every unreadable response and cleared by every new sample, so
    /// at finalize it says whether the stretch between the last sample and
    /// the end of the file was *game*. Stored as
    /// `RecordingDiagnostics::unreadable_at_end`, which the trim reads:
    /// without it, that stretch looks exactly like the post-game screen and
    /// is cut off.
    unreadable_since_sample: bool,
    /// Every unreadable poll while recording, for the diagnostics.
    unreadable_polls: usize,
    /// Diagnostic counters, for `RecordingDiagnostics` at finalize.
    polls: usize,
    first_game_time_s: Option<f64>,
    last_game_time_s: Option<f64>,
    ever_matched: bool,
    /// The gameflow session's answer, absorbed rather than re-read, so a
    /// client that goes away mid-game cannot take the identity back with it.
    game: lcu::GameIdentity,
    /// The last `LiveMatch` written to the open row, so a poll that
    /// establishes nothing new costs no write. Most polls do not: a KDA moves
    /// on a kill, not on a tick.
    last_live_written: Option<db::LiveMatch>,
    /// The last poll that carried a player list, as the text it arrived as
    /// (#349): the live half of the document archive. Last-good for the same
    /// reason `scoreboard` is.
    live_document: Option<Arc<str>>,
    /// When `live_document` was last archived, so a game's polls archive it
    /// once a minute rather than once a second (`LIVE_DOCUMENT_EVERY`).
    live_document_archived_at: Option<Instant>,
    record_started_at: Instant,
    /// The stem `Recorder::start` was given. Kept rather than re-derived from
    /// `started_at_millis`: the format lives at the one call site that builds
    /// the `RecordConfig`, and a second copy of it here would be a second
    /// place to change when the naming does.
    #[cfg_attr(not(test), allow(dead_code))]
    file_stem: String,
    /// Wall-clock capture alongside `record_started_at` — `Instant` is
    /// monotonic only, not convertible to a real timestamp, but the DB's
    /// `recordings.started_at` column needs one.
    started_at_millis: i64,
}

impl RecordingSession {
    /// Folds one Live Client Data poll into the session: updates the match
    /// summary the finalize writes, updates the game-time-to-video-time
    /// alignment, collects any markers new since the last poll, and appends
    /// an advantage-curve sample. On the first poll it also sets aside every
    /// event from before capture began, so a recording started mid-game does
    /// not take the whole game's history as its own (#199).
    ///
    /// Samples need no such thing. A sample is the state *at* the poll that
    /// produced it, not an entry in a history the endpoint replays, so the
    /// first poll of a mid-game recording yields one sample, for the moment
    /// capture began, and nothing earlier. Its live position is the 1:1
    /// fallback and the finalize corrects it, as it does for any sample taken
    /// before the clock was seen to move.
    ///
    /// `elapsed_s` is how long capture had been running when this poll
    /// landed, passed in rather than read from `record_started_at` so tests
    /// can drive a whole game — loading screen, pauses and all — without
    /// waiting for one.
    /// Returns the markers this poll produced, already resolved against the
    /// alignment known *now*.
    ///
    /// **Provisional, and deliberately so.** `video_time_s` is computed from
    /// the current alignment or its fallback, and a later poll can improve
    /// that — so a marker published live may sit a fraction of a second from
    /// where the same marker lands in the database at finalize, which resolves
    /// every marker with what the whole game proved. The live value is for drawing
    /// a timeline while the game runs; the row is what the library reads.
    fn ingest(&mut self, snapshot: &AllGameData, elapsed_s: f64) -> Vec<SessionMarker> {
        // Before the early-exit-free alignment work below, because it has no
        // preconditions: champion and mode are readable on the very first
        // poll, and the outcome on whichever poll happens to carry `GameEnd`.
        let summary = live_client::self_summary(snapshot);
        // `kda` is `Some` exactly when we were found in `allPlayers`, which
        // is the one thing about a poll that is otherwise unrecoverable
        // afterwards.
        self.ever_matched |= summary.kda.is_some();
        self.live.absorb(summary);
        if let Some(scoreboard) = live_client::scoreboard(snapshot) {
            self.scoreboard = Some(scoreboard);
        }

        self.polls += 1;
        self.first_game_time_s
            .get_or_insert(snapshot.game_data.game_time);
        self.last_game_time_s = Some(snapshot.game_data.game_time);

        let game_time_s = snapshot.game_data.game_time;
        // `None` until the clock is first seen to advance. Markers stamped
        // with it are resolved against the fallback at finalize rather than
        // being discarded — bailing out early here would also skip
        // `tracker.ingest`, so those events would never be deduped and would
        // reappear as duplicates on the next poll.
        let alignment = self.align.observe(game_time_s, elapsed_s);

        // A recording carries the events that happened while it was running,
        // and nothing from before it (#199). Only the first poll's list can
        // hold anything older, so only the first call does anything; see
        // `disown_earlier_events` for why this is measured in game time rather
        // than filtered on a resolved video time.
        //
        // `game_time_s - elapsed_s` is the game clock at video time 0, taken
        // as if the clock ran the whole time capture did. On the loading
        // screen it did not, which puts the estimate below 0 and disowns
        // nothing: the normal recording is untouched.
        let disowned = self
            .tracker
            .disown_earlier_events(snapshot, game_time_s - elapsed_s);
        if disowned > 0 {
            // Info, not debug: once per recording at most, and it is the
            // line that explains a recording with fewer markers than the
            // game had.
            info!(
                "state_machine",
                "recording began mid-game (game time {game_time_s:.1}, {elapsed_s:.1}s \
                 captured); {disowned} earlier event(s) belong to whatever was recording \
                 then, not to this recording"
            );
        }

        let fresh = self.tracker.ingest(snapshot);
        // One line per poll, at debug: 1 Hz would bury the log at any
        // higher level, but it is the only record of what the app was
        // seeing when a game went wrong (#70).
        debug!(
            "live-poll",
            "{}",
            live_client::poll_trace(snapshot, elapsed_s, alignment, fresh.len())
        );
        let first_new = self.markers.len();
        self.markers.extend(
            fresh
                .into_iter()
                .map(|marker| PendingMarker { marker, alignment }),
        );
        let added: Vec<SessionMarker> = self.markers[first_new..]
            .iter()
            .map(|m| m.resolve(&self.align))
            .collect();

        // Advantage-curve sample. Skipped unless game time actually moved:
        // the poller re-fetches the same payload during loading screens and
        // pauses, and a flat run of identical timestamps would draw a
        // vertical artefact through the graph.
        let moved = self
            .samples
            .last()
            .is_none_or(|last| game_time_s > last.game_time_s);
        if moved {
            let active = snapshot.active_player.as_ref();
            self.samples.push(PendingSample {
                game_time_s,
                diff: team_diff(snapshot),
                our_gold: active.map(|p| p.current_gold).unwrap_or(0.0),
                our_level: active.map(|p| p.level).unwrap_or(0),
                alignment,
            });
        }

        added
    }

    /// What the finalize decides from, with the video positions resolved.
    fn into_record(self) -> finalize::SessionRecord {
        let markers = self.resolved_markers();
        let samples = self.resolved_samples();
        finalize::SessionRecord {
            recording_id: self.recording_id,
            game_id: self.game_id,
            started_at_millis: self.started_at_millis,
            markers,
            samples,
            live: self.live,
            scoreboard: self.scoreboard,
            game: self.game,
            polls: self.polls,
            first_game_time_s: self.first_game_time_s,
            last_game_time_s: self.last_game_time_s,
            ever_matched: self.ever_matched,
            alignment_offset_s: self.align.current_offset_s(),
            unreadable_polls: self.unreadable_polls,
            unreadable_at_end: self.unreadable_since_sample,
            live_document: self.live_document,
        }
    }

    /// Markers with their video positions resolved. Called at finalize, and
    /// by the dev portal's live readout.
    fn resolved_markers(&self) -> Vec<SessionMarker> {
        self.markers
            .iter()
            .map(|m| m.resolve(&self.align))
            .collect()
    }

    /// Samples with their video positions resolved. See `resolved_markers`.
    fn resolved_samples(&self) -> Vec<SessionSample> {
        self.samples
            .iter()
            .map(|s| s.resolve(&self.align))
            .collect()
    }

    /// What the polls have established so far, shaped for the row.
    ///
    /// `cs` comes from the scoreboard rather than from `LiveSummary`, which
    /// is the one field here that does: it is the only part of the scoreboard
    /// with a column of its own, because it is shown on the card and sorted
    /// by.
    ///
    /// The scoreboard itself rides along (#200): items, spells and runes are
    /// on the card too, and a killed daemon lost them while keeping the rest.
    /// It is serialized here so the "anything new?" comparison sees what the
    /// column would. That makes this poll-rate while the game runs, because
    /// ten players' CS moves most seconds, which is about as often as the
    /// curve already writes a sample; the loading screen, a pause and the end-of-game screen
    /// still cost nothing. Serialization failing costs the scoreboard and
    /// nothing else, as it does at finalize.
    fn live_row(&self) -> db::LiveMatch {
        db::LiveMatch {
            champion: self.live.champion.clone(),
            role: self.live.role.clone(),
            win: self.live.win,
            kda_k: self.live.kda.map(|k| k.kills),
            kda_d: self.live.kda.map(|k| k.deaths),
            kda_a: self.live.kda.map(|k| k.assists),
            game_mode: self.live.game_mode.clone(),
            cs: self
                .scoreboard
                .as_ref()
                .and_then(|s| s.players.iter().find(|p| p.is_us))
                .map(|p| p.cs),
            scoreboard_json: self
                .scoreboard
                .as_ref()
                .and_then(|s| serde_json::to_string(s).ok()),
            game_id: self.game.game_id,
            queue: self.game.queue_id,
            skin_num: self.live.skin,
        }
    }

    /// The sample this poll produced, if it produced one.
    ///
    /// `ingest` pushes at most one and already has fifteen call sites, so the
    /// count taken before it is what says whether it did, rather than a
    /// changed return type.
    fn sample_added_since(&self, count_before: usize) -> Option<SessionSample> {
        self.samples
            .get(count_before)
            .map(|s| s.resolve(&self.align))
    }
}

/// The state machine and when it last moved, under one lock: they change
/// together in `dispatch_one`, and nothing reads one without wanting the other
/// to agree.
struct Machine {
    machine: StateMachine,
    /// Epoch milliseconds at which the current state was entered, so
    /// `Event::StateChanged` can carry `since_ms` without a client timing it
    /// itself. Set by `dispatch_one` on every transition that actually moves.
    since_ms: i64,
}

/// The three callbacks a `Supervisor` calls out through, given when it is
/// built (`Supervisor::with_callbacks`). Each is `None` by default, which is
/// what every unit test that does not care gets: nothing is emitted, nothing
/// is spawned.
///
/// **The rule for all three:** return at once; may be called with the recorder
/// lock held; must not take the recorder lock, or call a supervisor method
/// that does. The lock is not re-entrant, so a callback that did would wait
/// for itself. See the lock order on `Supervisor`.
#[derive(Default)]
pub struct Callbacks {
    /// Type-erased, and a closure rather than an `AppHandle`, on purpose:
    /// holding the handle and calling `Emitter::emit` on it made Tauri's Wry
    /// window machinery reachable from this module, and this module has unit
    /// tests, so the linker could no longer discard it from the test harness.
    /// That dragged the Win32 GUI stack into the test executable, which has no
    /// application manifest, and it died at load with
    /// STATUS_ENTRYPOINT_NOT_FOUND before running a test.
    pub on_event: Option<EventNotifier>,
    /// Where contract events go. Type-erased for the same reason.
    pub on_contract_event: Option<EventSink>,
    /// Where a finalize and a client connection send what they ask for. `None`
    /// means a finalized recording keeps whatever Live Client Data established
    /// and is never revisited, no file is touched and no process is spawned.
    pub settle_requester: Option<SettleRequester>,
}

/// # Locks
///
/// Ten mutexes, and **one total order** to take them in:
///
/// `recorder` → `machine` → `last_finalized` → `session` → `pending_game` →
/// { `lockfile`, `rank_before`, `gameflow_task`, `live_client_task`, `waiting_start` }
///
/// The last five are leaves: nothing is acquired while one is held. A thread
/// only ever waits for a lock that comes later than every lock it holds, so
/// there is no cycle and no deadlock. `try_lock` sites cannot wait at all.
///
/// - `stop_recording` takes `recorder` first, then `session` (released at
///   once), and holds `recorder` across `pending_game`, `last_finalized`,
///   `lockfile`, `rank_before`, `waiting_start`, the database and the
///   callbacks.
/// - `start_recording` holds `recorder` from its first line to its last,
///   taking `machine`, `session`, `waiting_start`, the database and the
///   callbacks under it, so a stop sees the outcome of a start whole, and a
///   retry is refused before anything is read or said.
/// - `status` holds `machine`, `last_finalized` and `session` at once, as
///   temporaries of one expression, in that order.
/// - `on_snapshot` holds `session` while taking `pending_game`, and drops
///   `session` before it `try_lock`s the recorder.
/// - `start_recording`, `sync_capture_backend` and `check_capture_lost` take
///   `recorder` with nothing else held, and `dispatch_one` releases `machine`
///   before it executes an action.
/// - `with_recorder_and_state` holds `recorder` and takes `machine` for each
///   state read, which is the order above. It is held for the length of a
///   capture check, so `sync_capture_backend` and the rest wait for it.
///
/// **The database.** A database call is made under the recorder lock (a
/// start, the finalize, retention) or under no supervisor lock. It is never
/// made under `machine`, `session`, `last_finalized` or `pending_game`, and
/// nothing in `db` calls back into the supervisor.
///
/// **The callbacks** (`Callbacks`) run with at most the recorder lock held
/// (`publish_finalized` clones what it needs and lets go of `last_finalized`
/// first), and none takes a supervisor lock synchronously. The sink is
/// `snapshot::Stream::publish`, atomics and a `try_lock` and then a broadcast
/// send. The notifier is `notify::on_supervisor_event`, which upgrades a
/// `Weak<Ctx>`, reads preferences from the database and shows a toast. The
/// settle requester only spawns through a runtime handle; its quiet check
/// calls `status()` later, on a task that holds no supervisor lock.
///
/// **Outside this file.** The recorder is shared with the daemon's `Ctx`. At
/// present no code outside holds that lock across a call into the supervisor:
/// `core/mod.rs` (`is_recording`, `start_recording`, `stop_recording`,
/// `get_capture_status`, and `capture_check` through
/// `with_recorder_and_state`), `dev/info.rs`, `daemon/update.rs`, `lib.rs` and
/// `release_before_exit` each take it alone. It must stay so: `dispatch`,
/// `finalize_for_shutdown` and anything that starts or stops a recording take
/// the recorder themselves, and the lock is not re-entrant.
///
/// # A panic while a lock is held
///
/// A lock a panic poisoned is recovered, not propagated: the guard is taken
/// from the poison error and used, and the supervisor logs it once for that
/// lock (`note_poisoned`). A lock that panicked on poison instead would turn
/// one panic into a panic on every later call, and the daemon would stop
/// recording until it was restarted.
///
/// - **The flag is left set.** Nothing calls `clear_poison`, so
///   `Mutex::is_poisoned` stays true. For the recorder, which the daemon shares,
///   that means until the daemon restarts: `is_recording`, `start_recording`,
///   `stop_recording`, `get_capture_status` and the dev health view return an
///   error; the update gate and `quit_recorder` count it as recording, so an
///   update does not install and a quit needs `force`; and the release at exit
///   and before an install is skipped with a warning. The log line for the
///   recorder says the rest of the daemon still sees it as poisoned.
/// - **Recovery does not retry.** The call that panicked is not run again, and
///   the task it ran on has ended. A panic inside a dispatch on the lockfile
///   watch's task ends that watch, and nothing restarts it.
/// - What the lock holds may be half-updated; that is accepted, as the
///   alternative was to stop for good.
pub struct Supervisor {
    machine: Mutex<Machine>,
    recorder: Arc<Mutex<Box<dyn Recorder>>>,
    recordings_dir: PathBuf,
    db: Arc<Db>,
    gameflow_task: Mutex<Option<JoinHandle<()>>>,
    live_client_task: Mutex<Option<JoinHandle<()>>>,
    session: Mutex<Option<RecordingSession>>,
    /// The lockfile behind the gameflow watch currently running, so an LCU
    /// request can be made from outside that watcher's task. Stashed when
    /// the watch starts rather than rediscovered on demand: the client can
    /// restart mid-session and `discover` would then answer about a
    /// different process than the one we are tracking.
    lockfile: Mutex<Option<lcu::LockfileInfo>>,
    /// Which game the client says is running, read once per game from
    /// `/lol-gameflow/v1/session`.
    ///
    /// Deliberately on the supervisor rather than on `RecordingSession`:
    /// the read happens when gameflow reaches `InProgress`, and recording
    /// does not begin until Live Client Data answers a loading screen
    /// later, so there is no session to put it in yet. Reading it at
    /// finalize also sidesteps the race entirely — by then the request has
    /// long since resolved either way.
    pending_game: Mutex<lcu::GameIdentity>,
    /// The ladder as it stood when this game started (#164).
    ///
    /// Read here rather than at finalize because that is the only moment it
    /// is true: it is the *before* half of a measurement, and by the time the
    /// game ends the number has already moved. Held beside `pending_game`
    /// because it is resolved from the same session read and has the same
    /// lifetime — one game's worth.
    rank_before: Mutex<Option<lcu::ranked::Standing>>,
    last_finalized: Mutex<Option<FinalizedRecording>>,
    /// A start the game window was not ready for, while it is being retried.
    /// `None` when nothing is waiting. A leaf: taken briefly, never across
    /// another lock. Written by an attempt, and taken by a stop, with the recorder
    /// lock held, so a stop sees the outcome of an attempt whole or not at all.
    /// The disk-space refusal and a final failure also clear it, which a stop
    /// then finds already gone.
    waiting_start: Mutex<Option<WaitingStart>>,
    callbacks: Callbacks,
    /// One bit per `Lock` that has been logged as poisoned.
    poison_noted: AtomicU16,
}

/// A start that failed because the game window was not ready, and is being
/// tried again until the game ends (`start_retry`).
struct WaitingStart {
    /// When the first attempt failed.
    first_failed_at: Instant,
    /// When the latest attempt ended, which the next is counted from.
    last_attempt_at: Instant,
    /// How many attempts have failed.
    attempts: u32,
    /// What the latest attempt said, for the notice if the game ends first.
    last_reason: String,
}

/// Which mutex a lock call is for: names it in the log, and picks its bit in
/// `Supervisor::poison_noted`.
#[derive(Debug, Clone, Copy)]
enum Lock {
    Machine,
    Recorder,
    GameflowTask,
    LiveClientTask,
    Session,
    Lockfile,
    PendingGame,
    RankBefore,
    LastFinalized,
    WaitingStart,
}

impl Lock {
    fn name(self) -> &'static str {
        match self {
            Lock::Machine => "machine",
            Lock::Recorder => "recorder",
            Lock::GameflowTask => "gameflow_task",
            Lock::LiveClientTask => "live_client_task",
            Lock::Session => "session",
            Lock::Lockfile => "lockfile",
            Lock::PendingGame => "pending_game",
            Lock::RankBefore => "rank_before",
            Lock::LastFinalized => "last_finalized",
            Lock::WaitingStart => "waiting_start",
        }
    }
}

impl Supervisor {
    pub fn new(
        recorder: Arc<Mutex<Box<dyn Recorder>>>,
        recordings_dir: PathBuf,
        db: Arc<Db>,
    ) -> Arc<Self> {
        Self::with_callbacks(recorder, recordings_dir, db, |_| Callbacks::default())
    }

    /// Builds a supervisor with its callbacks in place. `callbacks` is given a
    /// `Weak` to the supervisor being built, for a callback that has to call
    /// back into it later (the settle requester asks it whether it is quiet);
    /// the `Weak` cannot be upgraded until this returns.
    pub fn with_callbacks(
        recorder: Arc<Mutex<Box<dyn Recorder>>>,
        recordings_dir: PathBuf,
        db: Arc<Db>,
        callbacks: impl FnOnce(&Weak<Supervisor>) -> Callbacks,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            machine: Mutex::new(Machine {
                machine: StateMachine::new(),
                since_ms: timestamp_millis(),
            }),
            recorder,
            recordings_dir,
            db,
            rank_before: Mutex::new(None),
            gameflow_task: Mutex::new(None),
            live_client_task: Mutex::new(None),
            session: Mutex::new(None),
            lockfile: Mutex::new(None),
            pending_game: Mutex::new(lcu::GameIdentity::default()),
            last_finalized: Mutex::new(None),
            waiting_start: Mutex::new(None),
            callbacks: callbacks(me),
            poison_noted: AtomicU16::new(0),
        })
    }

    /// Takes `m`, recovering it if a panic poisoned it. The only place a
    /// supervisor mutex is locked blockingly. See "A panic while a lock is held"
    /// on `Supervisor`.
    fn lock<'a, T>(&self, which: Lock, m: &'a Mutex<T>) -> MutexGuard<'a, T> {
        match m.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                self.note_poisoned(which);
                poisoned.into_inner()
            }
        }
    }

    /// `lock` that does not wait: `None` only when another thread holds `m`.
    /// A poisoned lock nobody holds is recovered, not treated as busy.
    fn try_lock<'a, T>(&self, which: Lock, m: &'a Mutex<T>) -> Option<MutexGuard<'a, T>> {
        match m.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::WouldBlock) => None,
            Err(TryLockError::Poisoned(poisoned)) => {
                self.note_poisoned(which);
                Some(poisoned.into_inner())
            }
        }
    }

    /// Logs that `which` was found poisoned, the first time only. Returns
    /// whether it logged. The flag itself is left set: the recorder lock is
    /// shared, and the rest of the daemon reads it.
    fn note_poisoned(&self, which: Lock) -> bool {
        let bit = 1u16 << (which as u16);
        let first = self.poison_noted.fetch_or(bit, Ordering::Relaxed) & bit == 0;
        if first {
            let also = if matches!(which, Lock::Recorder) {
                "; the rest of the daemon still sees it as poisoned"
            } else {
                ""
            };
            error!(
                "state_machine",
                "the {} lock was poisoned by a panic; carrying on with what it holds{also}",
                which.name()
            );
        }
        first
    }

    fn request_settle_work(&self, request: SettleRequest) {
        if let Some(requester) = self.callbacks.settle_requester.as_ref() {
            requester(request);
        }
    }

    fn emit(&self, event: SupervisorEvent) {
        if let Some(notify) = self.callbacks.on_event.as_ref() {
            notify(event);
        }
    }

    /// Publishes one contract event. A no-op when no sink is installed, which
    /// is what every unit test that does not care about events gets.
    ///
    /// The sink runs **under whatever lock the caller holds**, as `emit` runs
    /// its notifier, so it must obey the rule on `Callbacks`.
    fn publish(&self, event: crate::contract::events::Event) {
        if let Some(publish) = self.callbacks.on_contract_event.as_ref() {
            publish(event);
        }
    }

    /// Tells the frontend the VOD library changed on disk. Until this
    /// existed the app had no backend-to-frontend push at all, so a
    /// recording finalized by the supervisor stayed invisible until the
    /// user happened to press Refresh.
    fn emit_library_changed(&self, reason: crate::contract::events::LibraryChangeReason) {
        self.emit(SupervisorEvent::LibraryChanged);
        self.publish(crate::contract::events::Event::LibraryChanged { reason });
    }

    /// Runs `f` with the recorder held and a way to read the machine's state
    /// under that hold. For the capture check, which must decide that no game
    /// is starting and then keep the recorder for its whole length, so a game
    /// that starts meanwhile waits for it rather than racing it.
    ///
    /// The order is `recorder` then `machine`, as everywhere (see the lock
    /// notes on `Supervisor`); the state is read through `state` and the
    /// machine lock is let go of before it returns. `f` should do nothing but
    /// read the state and call the recorder: a panic in it poisons the lock
    /// the whole daemon shares.
    pub fn with_recorder_and_state<R>(
        &self,
        f: impl FnOnce(&mut dyn Recorder, &dyn Fn() -> GameState) -> R,
    ) -> R {
        let mut recorder = self.lock(Lock::Recorder, &self.recorder);
        let state = || {
            self.lock(Lock::Machine, &self.machine)
                .machine
                .state
                .clone()
        };
        f(recorder.as_mut(), &state)
    }

    pub fn status(&self) -> SupervisorStatus {
        SupervisorStatus {
            state: self
                .lock(Lock::Machine, &self.machine)
                .machine
                .state
                .clone(),
            last_finalized: self.lock(Lock::LastFinalized, &self.last_finalized).clone(),
            recording_elapsed_s: self
                .lock(Lock::Session, &self.session)
                .as_ref()
                .map(|s| s.record_started_at.elapsed().as_secs_f64()),
        }
    }

    /// The recording in flight, reduced to what a fresh client needs to
    /// render one.
    ///
    /// Shares its numbers with `dev_session_view` but is not behind
    /// `devtools`: a snapshot has to describe an in-progress game in a shipped
    /// build, which is exactly the case a UI killed mid-game comes back to.
    /// `None` is the resting state, not a failure.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn current_recording(&self) -> Option<crate::contract::snapshot::CurrentRecording> {
        let guard = self.lock(Lock::Session, &self.session);
        let session = guard.as_ref()?;
        Some(crate::contract::snapshot::CurrentRecording {
            file_stem: session.file_stem.clone(),
            started_at_millis: session.started_at_millis,
            elapsed_s: session.record_started_at.elapsed().as_secs_f64(),
            marker_count: session.markers.len(),
            sample_count: session.samples.len(),
            alignment_offset_s: session.align.current_offset_s(),
        })
    }

    /// Starts the always-on lockfile watch. Everything else (gameflow
    /// watch, Live Client Data polling, recording) is started/stopped by
    /// state transitions from here on. Runs for the app's lifetime.
    /// Finalizes an in-flight recording so the process can exit without
    /// losing the game, returning whether there was one.
    ///
    /// The tray's Quit needs this: quitting mid-match would otherwise leave a
    /// fragmented MP4 on disk with no `recordings` row, recoverable only by
    /// the next startup's `reconcile` and stripped of its markers.
    ///
    /// **Blocking.** This is the same finalize the state machine runs — the
    /// recorder stop, the ffmpeg remux, the DB write and a retention sweep —
    /// so it must not be called from the main thread, which on the tray path
    /// would freeze the menu and the whole event loop for seconds.
    pub fn finalize_for_shutdown(&self) -> bool {
        if self.lock(Lock::Session, &self.session).is_none() {
            return false;
        }
        self.stop_recording();
        true
    }

    pub fn start(self: &Arc<Self>) {
        let sup = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            lcu::lockfile::watch(Duration::from_secs(2), move |state| {
                sup.dispatch(StateEvent::LockfileChanged(state));
            })
            .await;
        });
    }

    /// Feeds one event through the state machine and executes whatever
    /// actions it returns, then always tries `FinalizeComplete` as a
    /// follow-up. That's only a real transition when we just entered
    /// `Finalizing` (whose finalize actions — stop recorder, stop
    /// pollers — run synchronously above, so completing immediately is
    /// correct); in every other state it hits the state machine's
    /// wildcard arm and is a no-op. This blanket approach means callers
    /// never need to remember to send `FinalizeComplete` themselves, and
    /// avoids re-entrant locking that a nested `dispatch` call from
    /// inside `execute` would cause.
    fn dispatch(self: &Arc<Self>, event: StateEvent) {
        self.dispatch_one(event);
        self.dispatch_one(StateEvent::FinalizeComplete);
    }

    fn dispatch_one(self: &Arc<Self>, event: StateEvent) {
        let (actions, state, since_ms) = {
            let mut guard = self.lock(Lock::Machine, &self.machine);
            let before = guard.machine.state.clone();
            let actions = guard.machine.handle(event);
            let after = guard.machine.state.clone();
            // Stamped under the same lock as the transition, so a reader of
            // both sees a state with the moment it was entered.
            let moved = before != after;
            if moved {
                guard.since_ms = timestamp_millis();
            }
            (actions, after, moved.then_some(guard.since_ms))
        };
        // **One event per transition, not per handled event.** `dispatch` runs
        // this twice: the caller's event, then a blanket `FinalizeComplete`
        // that no-ops everywhere but `Finalizing`. Gameflow also re-reports the
        // phase it is already in, so emitting on every `handle` would push a
        // redraw at 1 Hz for a state nobody moved out of.
        if let Some(since_ms) = since_ms {
            self.publish(crate::contract::events::Event::StateChanged {
                state: state.clone(),
                since_ms,
            });
        }
        for action in actions {
            self.execute(action);
        }
        // Idle means the client is gone, so the stashed lockfile now
        // describes a dead process and any request through it would be
        // refused. Dropping it makes "is there a client" answerable
        // without making one.
        if matches!(state, GameState::Idle) {
            *self.lock(Lock::Lockfile, &self.lockfile) = None;
        }
        self.sync_capture_backend(&state);
    }

    /// Keeps the capture backend's resident cost tied to whether a game is
    /// plausible: warm from the moment the League client is running, cold
    /// once it isn't (DEVELOPMENT.md §1.2).
    ///
    /// Driven off the resulting *state* rather than off `Action`s, because
    /// the actions don't say it. A client restart emits a stop and a start
    /// of the gameflow watch while staying in `ClientRunning`, so acting on
    /// those would tear the backend down and bring it straight back up for
    /// nothing. Reading the state makes that a no-op, and makes this
    /// idempotent — which matters because `dispatch` runs us twice.
    fn sync_capture_backend(&self, state: &GameState) {
        // Blocks on the recorder mutex, which `stop_recording` holds for the
        // whole finalize. So a lockfile-watch dispatch landing mid-finalize
        // waits a few seconds here. Deliberate: `try_lock` would be
        // non-blocking but could silently skip the `release` at `Idle`, and
        // nothing would dispatch again until the client came back, leaving
        // the backend warm indefinitely — the exact thing this exists to
        // prevent. Delaying a background poll is the cheaper trade.
        let mut recorder = self.lock(Lock::Recorder, &self.recorder);
        if matches!(state, GameState::Idle) {
            recorder.release();
        } else if let Err(e) = recorder.prepare() {
            // Not fatal: `start` retries the bring-up itself, and a warning
            // now is more useful than silence until someone tries to record.
            warn!("state_machine", "capture backend not ready: {e}");
        }
    }

    fn execute(self: &Arc<Self>, action: Action) {
        match action {
            Action::StartGameflowWatch(info) => self.start_gameflow_watch(info),
            Action::StopGameflowWatch => self.stop_gameflow_watch(),
            Action::StartLiveClientPoll => self.start_live_client_poll(),
            Action::StopLiveClientPoll => self.stop_live_client_poll(),
            Action::StartRecording => self.start_recording(),
            Action::StopRecording => self.stop_recording(),
        }
    }

    fn start_gameflow_watch(self: &Arc<Self>, lockfile: lcu::LockfileInfo) {
        *self.lock(Lock::Lockfile, &self.lockfile) = Some(lockfile.clone());

        // A client just became reachable, which is the only moment an
        // interrupted patch can be finished. Deliberately here rather than at
        // startup: the app can start long before League does, and a sweep
        // that ran with no client would find nothing and never run again.
        self.request_settle_work(SettleRequest::ClientConnected(lockfile.clone()));

        let sup = Arc::clone(self);
        let handle = tauri::async_runtime::spawn(async move {
            let client = match lcu::LcuHttpClient::new(&lockfile) {
                Ok(c) => c,
                Err(e) => {
                    warn!("state_machine", "failed to build LCU client: {e}");
                    return;
                }
            };
            lcu::gameflow::watch(&lockfile, &client, Duration::from_secs(1), {
                let sup = Arc::clone(&sup);
                move |update| {
                    // Published before dispatching, so a client sees the phase
                    // that *caused* a transition ahead of the transition
                    // itself. The watcher already de-duplicates, so this is one
                    // event per actual phase change rather than one per poll.
                    sup.publish(crate::contract::events::Event::LcuPhase {
                        phase: Some(update.phase.clone()),
                        client_present: true,
                    });
                    sup.dispatch(StateEvent::GameflowPhase(update.phase))
                }
            })
            .await;
        });
        *self.lock(Lock::GameflowTask, &self.gameflow_task) = Some(handle);
    }

    fn stop_gameflow_watch(&self) {
        if let Some(handle) = self.lock(Lock::GameflowTask, &self.gameflow_task).take() {
            handle.abort();
        }
        // The other half of `LcuPhase`, and the reason `phase` is an `Option`:
        // with no client there is no phase, which is a different statement from
        // `GameflowPhase::None` — a client sitting at the front page.
        self.publish(crate::contract::events::Event::LcuPhase {
            phase: None,
            client_present: false,
        });
        // The lockfile is deliberately *not* cleared here. Finalize stops
        // the watch before the recording row is written, and the client is
        // usually still running — dropping it would take the LCU out of
        // reach exactly when the post-game summary needs it.
    }

    /// Asks the client which game is starting and remembers the answer for
    /// the finalize.
    ///
    /// Best-effort by design: a game we cannot identify still records, it
    /// just lands without a `game_id` or `queue`. Failing here must never
    /// stop a recording — losing the footage over a missing queue label
    /// would be an absurd trade.
    async fn fetch_game_identity(&self) {
        let lockfile = { self.lock(Lock::Lockfile, &self.lockfile).clone() };
        let Some(lockfile) = lockfile else {
            // No gameflow watch is running, so nothing told us a game
            // started — the dev portal's manual start does this.
            return;
        };

        let client = match lcu::LcuHttpClient::new(&lockfile) {
            Ok(c) => c,
            Err(e) => {
                warn!(
                    "state_machine",
                    "could not build an LCU client to identify the game: {e}"
                );
                return;
            }
        };

        match lcu::fetch_session(&client).await {
            Ok(identity) => {
                // Logged rather than silent: this is the one line that
                // tells a Windows tester the id resolution works, and
                // `is_custom` is why a later summary fetch may find
                // nothing (custom games never reach match history).
                info!(
                    "state_machine",
                    "game identified: id={:?} queue={:?} custom={}",
                    identity.game_id,
                    identity.queue_id,
                    identity.is_custom
                );
                // The ladder this game starts from, if it has one. Best
                // effort and after the identity is stored: a standing that
                // cannot be read costs a delta, while the identity it is
                // keyed by is what the whole row depends on.
                if let Some(queue_type) = identity.queue_id.and_then(lcu::ranked::queue_type_for) {
                    match client
                        .get_json::<lcu::ranked::RankedStats>("/lol-ranked/v1/current-ranked-stats")
                        .await
                    {
                        Ok(stats) => {
                            let standing = stats.standing(queue_type);
                            info!(
                                "state_machine",
                                "starting from {}",
                                match &standing {
                                    Some(s) => format!(
                                        "{} {} ({} LP)",
                                        s.tier,
                                        s.division.as_deref().unwrap_or(""),
                                        s.league_points
                                    ),
                                    None =>
                                        "no standing in this queue — unranked, or placements".into(),
                                }
                            );
                            *self.lock(Lock::RankBefore, &self.rank_before) = standing;
                        }
                        Err(e) => warn!(
                            "state_machine",
                            "could not read the ladder this game starts from: {e}"
                        ),
                    }
                }
                *self.lock(Lock::PendingGame, &self.pending_game) = identity;
            }
            Err(e) => warn!("state_machine", "could not identify the game: {e}"),
        }
    }

    fn start_live_client_poll(self: &Arc<Self>) {
        let sup = Arc::clone(self);
        let handle = tauri::async_runtime::spawn(async move {
            // A new game starts here, so whatever the last one resolved to
            // must not leak into this recording's row.
            *sup.lock(Lock::PendingGame, &sup.pending_game) = lcu::GameIdentity::default();
            // Same reason as the identity above: last game's standing must
            // not become this game's *before*, which would measure the wrong
            // interval entirely.
            *sup.lock(Lock::RankBefore, &sup.rank_before) = None;
            sup.fetch_game_identity().await;

            let client = match live_client::LiveClientDataClient::new() {
                Ok(c) => c,
                Err(e) => {
                    error!(
                        "state_machine",
                        "failed to build Live Client Data client: {e}"
                    );
                    return;
                }
            };
            live_client::poller::watch(
                &client,
                Duration::from_secs(1),
                {
                    let sup = Arc::clone(&sup);
                    move |snapshot, raw| sup.on_snapshot(snapshot, Some(raw))
                },
                {
                    let sup = Arc::clone(&sup);
                    move || sup.on_unreadable_poll()
                },
                {
                    let sup = Arc::clone(&sup);
                    move || sup.dispatch(StateEvent::LiveClientDown)
                },
            )
            .await;
        });
        *self.lock(Lock::LiveClientTask, &self.live_client_task) = Some(handle);
    }

    /// Archives a recording's live snapshot (#349). Best effort: a missing
    /// document costs a later re-derivation its live half, never the game.
    fn archive_live_document(&self, recording_id: i64, text: &str) {
        if let Err(e) = self.db.put_document(
            recording_id,
            db::documents::DocumentKind::Live,
            text,
            timestamp_millis(),
        ) {
            warn!("documents", "could not archive the live snapshot: {e}");
        }
    }

    fn stop_live_client_poll(&self) {
        if let Some(handle) = self
            .lock(Lock::LiveClientTask, &self.live_client_task)
            .take()
        {
            handle.abort();
        }
    }

    /// Every successful poll: (1) tells the state machine Live Client Data
    /// is reachable — a no-op unless we're still `WaitingForGame`, in
    /// which case it starts recording; (2) if we're recording, hands the
    /// snapshot to the session.
    ///
    /// The elapsed-time read is the only thing this does beyond locking and
    /// delegating: `RecordingSession::ingest` takes it as an argument so the
    /// summary/marker/sample/alignment logic is a pure function of its
    /// inputs and can be unit-tested without a clock or a live game
    /// (CLAUDE.md: pure decision, thin I/O wrapper).
    fn on_snapshot(self: &Arc<Self>, snapshot: AllGameData, raw: Option<Arc<str>>) {
        self.dispatch(StateEvent::LiveClientUp);
        // The poll only runs while the game is up, so this is what ends the
        // retries with the game.
        self.retry_waiting_start(Instant::now());

        let mut guard = self.lock(Lock::Session, &self.session);
        let Some(session) = guard.as_mut() else {
            // Polls before capture begins. Traced too: "the endpoint was
            // answering for 40s before recording started" is the answer to
            // a recording that begins late.
            debug!(
                "live-poll",
                "game={:.1} waiting (not recording yet)", snapshot.game_data.game_time
            );
            return;
        };
        let elapsed_s = session.record_started_at.elapsed().as_secs_f64();
        let samples_before = session.samples.len();
        let added = session.ingest(&snapshot, elapsed_s);
        let new_sample = session.sample_added_since(samples_before);
        // A sample after an unreadable stretch moves the last known moment of
        // the game past it, so the stretch no longer sits in the tail (#305).
        if new_sample.is_some() {
            session.unreadable_since_sample = false;
        }
        // The identity is fetched once per game by a task that races the
        // first polls, so it is picked up here rather than at `start`, and
        // absorbed rather than assigned: a client that drops out later must
        // not be able to hand back an id this recording already read.
        session
            .game
            .absorb(*self.lock(Lock::PendingGame, &self.pending_game));
        // Last-good, like the scoreboard: the polls after `GameEnd` carry no
        // players and must not replace the one that did (#349).
        if let Some(raw) = raw.filter(|_| !snapshot.all_players.is_empty()) {
            session.live_document = Some(raw);
        }
        let live_document = match (session.recording_id, &session.live_document) {
            (Some(_), Some(doc))
                if session
                    .live_document_archived_at
                    .is_none_or(|at| at.elapsed() >= LIVE_DOCUMENT_EVERY) =>
            {
                session.live_document_archived_at = Some(Instant::now());
                Some(Arc::clone(doc))
            }
            _ => None,
        };
        // Only when this poll actually established something. A KDA moves on
        // a kill rather than on a tick, so most polls leave this `None` and
        // cost no write at all; the loading screen and the end-of-game screen
        // leave it `None` for every poll they produce.
        let live_row = {
            let row = session.live_row();
            (session.last_live_written.as_ref() != Some(&row)).then_some(row)
        };
        let recording_id = session.recording_id;
        let polls = session.polls;
        // The session lock is dropped before publishing: `publish` runs the
        // sink inline, and holding this across it would put a `lib.rs` closure
        // inside the lock that every poll and the whole finalize contend for.
        drop(guard);

        if let (Some(id), Some(doc)) = (recording_id, live_document) {
            self.archive_live_document(id, &doc);
        }

        // **Written now, not at finalize** (#150). This is the whole fix: a
        // daemon killed from here on leaves these markers in the database
        // attached to a real row, instead of taking every one of them with it.
        //
        // Positions are provisional in the same way the published event below
        // is provisional, and for the same reason: a marker seen during the
        // loading screen, before game time ever advanced, resolves against a
        // 1:1 fallback that a later poll improves on. The finalize deletes
        // these and re-inserts them against the final alignment, so the
        // durable answer is never worse than it was before. What changes is
        // that there is an answer at all when the finalize never runs.
        //
        // Only when there were markers: a quiet poll must not open a write
        // transaction, and at 1 Hz for a 30-minute game most polls are quiet.
        if let Some(id) = recording_id
            && !added.is_empty()
        {
            let rows: Vec<db::NewMarker> = added.iter().map(marker_row).collect();
            if let Err(e) = self.db.insert_markers(id, &rows) {
                // Logged, never fatal. The in-memory copy is still there and
                // the finalize will write it, which is exactly the behaviour
                // this replaced.
                warn!(
                    "state_machine",
                    "could not write {} live marker(s) for recording {id}: {e}",
                    rows.len()
                );
            }
        }

        // The same fix as the markers above, for the curve: #150 covered only
        // half of this, and #185 is the other half. A killed daemon used to
        // leave a recovered recording with its markers on the timeline and an
        // empty graph underneath them, because samples were written only at
        // finalize.
        //
        // One row per poll at 1 Hz, and only when game time moved, so this is
        // a write a second during a game and nothing at all on a loading
        // screen. Its position is provisional exactly as a marker's is, and
        // the finalize deletes and re-inserts against the final alignment.
        //
        // Logged, never fatal, for the same reason as the markers: the
        // in-memory copy survives and the finalize will write it.
        if let Some(id) = recording_id
            && let Some(sample) = new_sample.as_ref()
            && let Err(e) = self.db.insert_samples(id, &[sample_row(sample)])
        {
            warn!(
                "state_machine",
                "could not write a live sample for recording {id}: {e}"
            );
        }

        // The third thing a killed daemon used to lose, after the markers
        // (#150) and the curve (#185); this half is #190. Champion, KDA, mode
        // and outcome were held in `session.live` for the whole game and
        // written once, at finalize, so a recovered recording came back as a
        // card with no title. The polls knew: nothing had asked them.
        //
        // Not a `COALESCE` merge like the LCU's later patch. This is the live
        // client writing the row it owns while it owns it, and `absorb` never
        // hands back a field it once knew, so a plain overwrite cannot lose
        // anything. The finalize rewrites all of it regardless.
        if let Some(id) = recording_id
            && let Some(row) = live_row
        {
            match self.db.update_live_summary(id, &row) {
                // Remembered only once it is actually in the database. A write
                // that failed has to be retried, and the next poll will retry
                // it without being told to, because the comparison above is
                // still looking at the last value that landed.
                Ok(()) => {
                    if let Some(session) = self.lock(Lock::Session, &self.session).as_mut()
                        && session.recording_id == Some(id)
                    {
                        session.last_live_written = Some(row);
                    }
                }
                Err(e) => warn!(
                    "state_machine",
                    "could not write the live summary for recording {id}: {e}"
                ),
            }
        }

        // The capture worker's own output only moves when the recorder talks
        // to it, and in the middle of a game nothing else does (#221). Asked
        // every few polls rather than every one, since a quiet worker has
        // nothing to hand over.
        //
        // `try_lock`, not `lock`: a recorder that is busy is being stopped or
        // started, and either one reads the pipe itself. Waiting here would
        // park this task for the length of a stop's remux. Only a recorder
        // another thread holds is skipped: one a panic poisoned is recovered
        // and asked like any other.
        if collect_output_due(polls)
            && let Some(mut recorder) = self.try_lock(Lock::Recorder, &self.recorder)
        {
            recorder.collect_output();
        }

        // The backend's watch (`capture_watch`) is what notices a lost
        // capture at once; this is the net under it, a second later at most,
        // should that call never come. `try_lock` for the reason above.
        self.check_capture_lost(false);

        for marker in added {
            // `None` even though a row now exists. The row is deliberately not
            // a library entry until it is finished, so handing out its id
            // would invite a client to look up something `list_recordings`
            // hides. Correlation stays what it was: the `RecordingStarted`
            // the client has already seen, and its `file_stem`.
            self.publish(crate::contract::events::Event::MarkerAdded {
                recording_id: None,
                marker,
            });
        }
    }

    /// Every poll the endpoint answered but that could not be read as a
    /// snapshot (#305). The game is alive, so nothing ends; what changes is
    /// that the recording's tail after the last sample is now known to be
    /// game, which the finalize stores for the trim and the player.
    fn on_unreadable_poll(&self) {
        if let Some(session) = self.lock(Lock::Session, &self.session).as_mut() {
            session.unreadable_since_sample = true;
            session.unreadable_polls += 1;
        }
    }

    /// Executes `Action::StartRecording`. The state machine has already
    /// optimistically transitioned to `Recording` by the time this runs, so a
    /// start that fails leaves its belief and the recorder's actual state
    /// apart. Reachable from the game path, not only from the dev panel's
    /// manual start button, which diverges from this in that it does not go
    /// through the state machine at all.
    ///
    /// - A start that failed because the game window was not ready
    ///   (`RecorderError::NotReady`) is waited for: `retry_waiting_start`
    ///   tries again from the Live Client poll while the game runs, the window
    ///   is told once, and there is no toast. If the game ends first,
    ///   `stop_recording` says it was never recorded.
    /// - Any other failure is final: logged, toasted and told, with nothing
    ///   recording until the game ends.
    ///
    /// The recorder lock is held from the start to the end, so a stop that
    /// arrives sees the outcome of an attempt whole: a session, a waiting
    /// entry, or neither.
    fn start_recording(self: &Arc<Self>) {
        self.start_attempt(false);
    }

    /// One start, with the recorder lock held from its first line to its
    /// last: the settings it reads, the disk-space refusal, the start and what
    /// follows it.
    ///
    /// A `retry` first checks that the wait it is for is still live: a stop
    /// takes the wait under that lock, so a wait that is gone, or a machine
    /// that has left `Recording`, means the game ended since the retry was
    /// decided, and nothing starts or is said.
    ///
    /// A game's first start drops any wait it finds, because it never
    /// continues one. One can be left by a game whose whole stop ran in the
    /// moment between the machine moving to `Recording` and its first start
    /// taking the lock: that start's not-ready answer finds the machine in
    /// `Finalizing` and keeps its entry for a stop that has already been
    /// (`wait_for_window`). Left in place, it would make the next game's own
    /// wait look like a continuation, said by nobody.
    fn start_attempt(self: &Arc<Self>, retry: bool) {
        let mut recorder = self.lock(Lock::Recorder, &self.recorder);
        if retry {
            if !self.wait_is_live() {
                debug!(
                    "state_machine",
                    "not retrying the start: the game ended while it waited"
                );
                return;
            }
        } else {
            self.lock(Lock::WaitingStart, &self.waiting_start).take();
        }
        // Read once, at this recording's start: the floor and the encoder's
        // bitrate come from the same level, so they always agree.
        let quality = self.db.get_video_quality().unwrap_or_else(|e| {
            warn!(
                "state_machine",
                "could not read the video quality ({e}), using the default"
            );
            Default::default()
        });
        if !crate::retention::has_room_to_record(&self.recordings_dir, quality) {
            // A refusal is final, so nothing waits any more.
            self.lock(Lock::WaitingStart, &self.waiting_start).take();
            let free = crate::retention::free_space_bytes(&self.recordings_dir).unwrap_or(0);
            error!(
                "state_machine",
                "refusing to start recording: {free} bytes free, {} needed at {quality:?}",
                crate::retention::min_free_bytes_to_record(quality)
            );
            self.emit(SupervisorEvent::RecordingFailed(
                "not enough free disk space to record this game".into(),
            ));
            self.publish(crate::contract::events::Event::RecordingStopped {
                recording_id: None,
                outcome: crate::contract::events::StopOutcome::Refused {
                    reason: "not enough free disk space to record this game".into(),
                },
            });
            return;
        }

        let started_at_millis = timestamp_millis();
        // Read the preset per recording rather than caching it at startup:
        // the user can change what gets captured between games, and the
        // next game should honour that without a restart.
        // Kept rather than read back off `config`: `start` consumes it, and
        // this is the only correlation key a client has until finalize.
        let config_file_stem = format!("recording-{started_at_millis}");
        let config = RecordConfig {
            output_dir: self.recordings_dir.clone(),
            file_stem: config_file_stem.clone(),
            audio: self.db.get_audio_preset().unwrap_or_else(|e| {
                warn!(
                    "state_machine",
                    "could not read the audio preset ({e}), using the default"
                );
                Default::default()
            }),
            // Per recording too: a level chosen during a game is the next
            // game's, never this one's.
            video: crate::recorder::video::params(quality),
        };
        // What the recording starts with, for saving a microphone it finds
        // again: `start` consumes the config.
        let started_preset = config.audio.clone();
        // Read before `start` consumes the config. A prediction of where the
        // backend will write, which is enough for the row below: the finalize
        // corrects it by id from what `stop` actually reports.
        let expected_path = config.expected_output_path();
        // The backend's name is read under the same lock as the start, so the
        // line below names the one that started this recording rather than
        // whatever is in the box a moment later. The audio layout likewise,
        // for the row below.
        // Before every start rather than once: the box can be replaced
        // with another backend between games (`daemon::backends`).
        recorder.watch_capture(self.capture_watch());
        let started = recorder.start(config).map(|()| {
            (
                recorder.backend_name(),
                recorder.current_audio(),
                recorder.found_microphone(),
            )
        });
        // Held to the end of the function, so the session this opens or the
        // wait it records is in place before a stop looks for either. The
        // database and the callbacks are fine under it (see "Locks").
        match started {
            Ok((backend, audio, found_microphone)) => {
                let waited = self.lock(Lock::WaitingStart, &self.waiting_start).take();
                if let Some(wait) = waited {
                    info!(
                        "state_machine",
                        "recording started after waiting {} s for the game window ({} attempts)",
                        wait.first_failed_at.elapsed().as_secs(),
                        wait.attempts + 1
                    );
                }
                // Only a microphone found again at the start is saved: one
                // found mid-game waits for the next start to find it again.
                if let Some(found) = &found_microphone {
                    self.save_found_microphone(&started_preset, found);
                }
                // Said here as well as by the backend, so the log names what
                // recorded this game without depending on the backend's own
                // output reaching a file (#221).
                info!(
                    "state_machine",
                    "recording started: backend {backend}, file {}",
                    expected_path.display()
                );
                // The row goes in now, unfinished, so that markers have
                // somewhere to go for the rest of the game (#150). Before
                // this, every marker lived in the `markers` vec below until
                // finalize, and a daemon killed mid-game took all of them
                // with it while leaving a perfectly playable file behind.
                //
                // Unfinished means `finished_at IS NULL`, which keeps it out
                // of the library and away from retention until a finalize or
                // a recovery pass completes it.
                //
                // A failure here is logged and carried: recording without
                // crash-safe markers is worth more than not recording.
                //
                // The audio layout goes in with it (#311), so a recording
                // that startup recovery finishes still offers its stems.
                // The finalize rewrites it from what `stop` reports.
                let audio_tracks_json = audio.and_then(|layout| {
                    serde_json::to_string(&layout)
                        .inspect_err(|e| {
                            warn!(
                                "state_machine",
                                "could not encode the audio track layout: {e}"
                            )
                        })
                        .ok()
                });
                let recording_id = match self.db.begin_recording(
                    &expected_path.display().to_string(),
                    started_at_millis,
                    audio_tracks_json.as_deref(),
                ) {
                    Ok(id) => Some(id),
                    Err(e) => {
                        error!(
                            "state_machine",
                            "could not open a recording row ({e}); markers for this game will \
                             only be written at finalize"
                        );
                        None
                    }
                };
                // The game goes in beside the recording (WS9), so a review,
                // its block and the objectives it is played against exist
                // from the start. Logged and carried like the row above:
                // nothing about reviewing is worth a recording.
                let game_id = match self.db.start_game(recording_id, started_at_millis) {
                    Ok(id) => Some(id),
                    Err(e) => {
                        warn!(
                            "state_machine",
                            "could not open a game for this recording ({e}); it will be made \
                             at finalize, without an objective snapshot"
                        );
                        None
                    }
                };
                *self.lock(Lock::Session, &self.session) = Some(RecordingSession {
                    recording_id,
                    game_id,
                    tracker: MarkerTracker::new(),
                    markers: Vec::new(),
                    samples: Vec::new(),
                    align: AlignmentTracker::new(),
                    live: LiveSummary::default(),
                    scoreboard: None,
                    unreadable_since_sample: false,
                    unreadable_polls: 0,
                    polls: 0,
                    first_game_time_s: None,
                    last_game_time_s: None,
                    ever_matched: false,
                    game: lcu::GameIdentity::default(),
                    last_live_written: None,
                    live_document: None,
                    live_document_archived_at: None,
                    record_started_at: Instant::now(),
                    file_stem: config_file_stem.clone(),
                    started_at_millis,
                });
                self.emit(SupervisorEvent::RecordingStarted);
                self.publish(crate::contract::events::Event::RecordingStarted {
                    recording_id: None,
                    file_stem: config_file_stem,
                    started_at_ms: started_at_millis,
                });
            }
            Err(e) if start_retry::after_failure(&e) == AfterFailure::Wait => {
                self.wait_for_window(&e);
            }
            Err(e) => {
                self.lock(Lock::WaitingStart, &self.waiting_start).take();
                error!("state_machine", "failed to start recording: {e}");
                // Silence here means the user finds out after the game, when
                // the VOD isn't in the library. The build goes in the message
                // because a refusal on a machine nobody here has is only a
                // bug report if it says which Windows it was.
                let windows_build = crate::recorder::problem::windows_build();
                self.emit(SupervisorEvent::RecordingFailed(
                    crate::recorder::problem::refused_message(&e.to_string(), windows_build),
                ));
                // `Crashed`, not `Refused`: the recorder was asked and failed.
                // A refusal is this module deciding not to record at all.
                self.publish(crate::contract::events::Event::RecordingStopped {
                    recording_id: None,
                    outcome: crate::contract::events::StopOutcome::Crashed,
                });
                // And said in the window too, which a toast is not (#10).
                self.publish(crate::contract::events::Event::CaptureProblems {
                    recording_id: None,
                    windows_build,
                    problems: vec![crate::recorder::CaptureProblem::NotStarted {
                        reason: e.to_string(),
                    }],
                });
            }
        }
    }

    /// Whether a start is waiting for its window and the game is still on.
    /// Called with the recorder lock held, which a stop takes the wait under.
    fn wait_is_live(&self) -> bool {
        let waiting = self.lock(Lock::WaitingStart, &self.waiting_start).is_some();
        waiting
            && matches!(
                self.lock(Lock::Machine, &self.machine).machine.state,
                GameState::Recording
            )
    }

    /// Records that a start failed because the game window was not ready, and
    /// says so once per wait: in the log, and as one `WaitingForWindow` in the
    /// window. Called with the recorder lock held.
    fn wait_for_window(&self, error: &RecorderError) {
        let reason = match error {
            RecorderError::NotReady(reason) => reason.clone(),
            other => other.to_string(),
        };
        let now = Instant::now();
        let (first, attempts) = {
            let mut waiting = self.lock(Lock::WaitingStart, &self.waiting_start);
            match waiting.as_mut() {
                Some(wait) => {
                    wait.attempts += 1;
                    wait.last_attempt_at = now;
                    wait.last_reason.clone_from(&reason);
                    (false, wait.attempts)
                }
                None => {
                    *waiting = Some(WaitingStart {
                        first_failed_at: now,
                        last_attempt_at: now,
                        attempts: 1,
                        last_reason: reason.clone(),
                    });
                    (true, 1)
                }
            }
        };
        // Read after the write, so the entry is never left behind by a game
        // that ended while this attempt was out. `Finalizing` is a stop that
        // is waiting for the recorder lock this holds, and it takes the entry
        // itself. (Or, for a game's first start only, a stop that ran in the
        // moment before this took the lock; the entry kept for it is dropped
        // by the next game's first start, in `start_attempt`.) Any other
        // state means the stop has already run: take the entry back, and say
        // nothing.
        let state = self
            .lock(Lock::Machine, &self.machine)
            .machine
            .state
            .clone();
        match state {
            GameState::Recording => {}
            GameState::Finalizing => return,
            _ => {
                self.lock(Lock::WaitingStart, &self.waiting_start).take();
                debug!(
                    "state_machine",
                    "the game ended while waiting for its window ({reason})"
                );
                return;
            }
        }
        if first {
            warn!(
                "state_machine",
                "waiting for the game window to record: {reason}; trying again every {} s while \
                 the game runs",
                start_retry::RETRY_EVERY.as_secs()
            );
            self.publish(crate::contract::events::Event::CaptureProblems {
                recording_id: None,
                windows_build: crate::recorder::problem::windows_build(),
                problems: vec![crate::recorder::CaptureProblem::WaitingForWindow { reason }],
            });
        } else if start_retry::worth_logging(attempts) {
            warn!(
                "state_machine",
                "still waiting for the game window to record ({attempts} attempts): {reason}"
            );
        } else {
            debug!(
                "state_machine",
                "the game window is still not ready ({attempts} attempts): {reason}"
            );
        }
    }

    /// Tries a start again if one is waiting for the game window and is due
    /// (`start_retry::retry_due`). Called from every Live Client poll, which
    /// runs only while the game is up, so the retries end with the game.
    ///
    /// The poll's task runs this, and an attempt can sit in the recorder for
    /// seconds while the gameflow watch ends the game on another task. So
    /// after it returns, a game that is over with a session open is stopped
    /// here: nothing else would.
    fn retry_waiting_start(self: &Arc<Self>, now: Instant) {
        let since_last_attempt = match self.lock(Lock::WaitingStart, &self.waiting_start).as_ref() {
            Some(wait) => now.saturating_duration_since(wait.last_attempt_at),
            None => return,
        };
        let state = self
            .lock(Lock::Machine, &self.machine)
            .machine
            .state
            .clone();
        let session_open = self.lock(Lock::Session, &self.session).is_some();
        if !start_retry::retry_due(&state, session_open, since_last_attempt) {
            return;
        }
        self.start_attempt(true);
        // `Finalizing` is a stop on its way, which takes the session itself.
        let over = !matches!(
            self.lock(Lock::Machine, &self.machine).machine.state,
            GameState::Recording | GameState::Finalizing
        );
        if over && self.lock(Lock::Session, &self.session).is_some() {
            self.stop_recording();
        }
    }

    /// The game ended with a start still waiting for its window: nothing was
    /// recorded. Said once, in the log, as a toast and in the window (which
    /// replaces the waiting notice). Not a stop: nothing was recording.
    fn publish_never_ready(&self, wait: &WaitingStart) {
        let reason = format!(
            "the game window was never ready to record: {}",
            wait.last_reason
        );
        warn!(
            "state_machine",
            "{reason} ({} attempts over {} s); nothing was recorded",
            wait.attempts,
            wait.first_failed_at.elapsed().as_secs()
        );
        let windows_build = crate::recorder::problem::windows_build();
        self.emit(SupervisorEvent::RecordingFailed(
            crate::recorder::problem::refused_message(&reason, windows_build),
        ));
        self.publish(crate::contract::events::Event::CaptureProblems {
            recording_id: None,
            windows_build,
            problems: vec![crate::recorder::CaptureProblem::NotStarted { reason }],
        });
    }

    /// Saves a microphone the recording found again under another endpoint id
    /// as the chosen one, so the next game opens it directly. Only when the
    /// saved preset still names the id the recording started with. A failed
    /// write is logged and costs nothing: the next start finds it again.
    fn save_found_microphone(
        &self,
        started: &crate::recorder::audio::AudioPreset,
        found: &crate::recorder::audio::MicIdentity,
    ) {
        let Some(old_id) = started.mic_device_id() else {
            return;
        };
        let saved = match self.db.get_audio_preset() {
            Ok(saved) => saved,
            Err(e) => {
                warn!(
                    "state_machine",
                    "could not read the audio preset to save the microphone found again ({e})"
                );
                return;
            }
        };
        let Some(rebound) = saved.rebind_mic(old_id, found) else {
            return;
        };
        match self.db.set_audio_preset(&rebound) {
            Ok(()) => info!(
                "state_machine",
                "the chosen microphone {old_id} was found again as {}; saved as the microphone",
                crate::recorder::own::mic::label(found.name.as_deref(), &found.id)
            ),
            Err(e) => warn!(
                "state_machine",
                "could not save the microphone found again ({e})"
            ),
        }
    }

    /// What the recorder is given to call when it notices the recording in
    /// flight may have lost its capture (`Recorder::watch_capture`): the own
    /// backend calls it from the capture worker's reply thread the moment the
    /// worker's pipe closes (#299).
    ///
    /// The check runs elsewhere, because the caller must not wait: stopping a
    /// recording remuxes it, under the recorder lock, and the caller is the
    /// thread that reads the worker's replies. **On the async runtime's
    /// blocking pool, not a plain thread**, because the finalize it runs calls
    /// the callbacks the daemon gives, and those spawn tasks: on a thread with
    /// no runtime that panics under the recorder lock, which costs that
    /// finalize and the resume after it (#299). Holds the supervisor weakly,
    /// because the recorder that holds this closure is held by the supervisor.
    fn capture_watch(self: &Arc<Self>) -> crate::recorder::CaptureWatch {
        let supervisor = Arc::downgrade(self);
        Arc::new(move || {
            let Some(supervisor) = supervisor.upgrade() else {
                return;
            };
            tauri::async_runtime::spawn_blocking(move || supervisor.check_capture_lost(true));
        })
    }

    /// Asks the recorder whether the recording in flight has lost its
    /// capture, and if it has, sends `CaptureLost` through the machine,
    /// which finishes the recording now and records the rest of the game
    /// into a fresh one. `wait` says whether to wait for the recorder lock
    /// or skip the check when another thread holds it. A recorder lock that a
    /// panic poisoned is recovered either way, so the check still runs.
    ///
    /// The recorder reports a loss once, so this and the poll's check cannot
    /// both act on the same one. The lock is released before the dispatch,
    /// whose stop takes it again.
    fn check_capture_lost(self: &Arc<Self>, wait: bool) {
        let recorder = if wait {
            Some(self.lock(Lock::Recorder, &self.recorder))
        } else {
            self.try_lock(Lock::Recorder, &self.recorder)
        };
        let lost = recorder.and_then(|mut recorder| recorder.capture_lost());
        let Some(why) = lost else { return };
        warn!(
            "state_machine",
            "the capture stopped while the game was still running ({why}); finishing \
             the recording now"
        );
        self.dispatch(StateEvent::CaptureLost);
        // Said either way, so a run that does not resume shows why in the log
        // rather than simply going quiet.
        let state = self
            .lock(Lock::Machine, &self.machine)
            .machine
            .state
            .clone();
        info!(
            "state_machine",
            "{}",
            resume_note(&state, self.is_polling())
        );
    }

    /// Whether the Live Client poll is running, for the log line above.
    fn is_polling(&self) -> bool {
        self.lock(Lock::LiveClientTask, &self.live_client_task)
            .is_some()
    }

    /// Executes `Action::StopRecording`: stops the recorder, decides what to
    /// write (`finalize::decide`, pure), stores it in one transaction
    /// (`Db::finalize_recording`) and publishes what happened.
    ///
    /// A store that fails is logged and costs the library row, not the
    /// in-memory copy: `last_finalized` is set either way, with
    /// `recording_id: None`. The file stays on disk, and an opened row stays
    /// unfinished for `recover_unfinished` at the next start.
    fn stop_recording(&self) {
        // Held to the end of the function, as it always was. Why that is safe
        // with the database and the callbacks is argued under "Locks" on
        // `Supervisor`.
        //
        // Taken before the session, so a start that is in flight has opened
        // its session or recorded its wait by the time this looks for either.
        let mut recorder = self.lock(Lock::Recorder, &self.recorder);
        let session = self.lock(Lock::Session, &self.session).take();
        // Read before the stop: stopping runs the recorder's shutdown and
        // ffmpeg remux, which takes seconds on a long game, and every one of
        // them would be counted as footage the library claims the file has.
        let elapsed_s = session
            .as_ref()
            .map(|s| s.record_started_at.elapsed().as_secs_f64());
        let session = session.map(RecordingSession::into_record);

        // A start still waiting for its window, with nothing recording: the
        // game ended first.
        let waited = self.lock(Lock::WaitingStart, &self.waiting_start).take();
        if session.is_none()
            && let Some(wait) = waited
        {
            self.publish_never_ready(&wait);
            return;
        }
        let backend = recorder.backend_name();
        let stopped = recorder.stop().map_err(|e| e.to_string());

        let ctx = finalize::Context {
            elapsed_s,
            backend,
            size_bytes: stopped
                .as_ref()
                .ok()
                .and_then(|o| std::fs::metadata(&o.path).ok())
                .map_or(0, |m| m.len() as i64),
            now_ms: timestamp_millis(),
            windows_build: crate::recorder::problem::windows_build(),
            pending_game: *self.lock(Lock::PendingGame, &self.pending_game),
        };
        match finalize::decide(session, stopped, &ctx) {
            finalize::Decision::NotSaved(problem) => self.publish_not_saved(problem, &ctx),
            finalize::Decision::Store(store) => {
                let recording_id = self.store_finalized(&store);
                self.publish_finalized(recording_id, *store);
            }
        }
    }

    /// Writes a decided recording in one transaction, and archives the live
    /// document after it. Returns the row's id, or `None` if the write failed.
    fn store_finalized(&self, store: &finalize::ToStore) -> Option<i64> {
        for warning in &store.warnings {
            warn!("state_machine", "{warning}");
        }
        for problem in &store.problems {
            warn!(
                "state_machine",
                "the recording lost something: {}: {}",
                problem.headline(),
                problem.reason()
            );
        }
        let id = match self.db.finalize_recording(&store.write) {
            Ok(id) => id,
            Err(e) => {
                error!(
                    "state_machine",
                    "failed to store the finished recording: {e}"
                );
                return None;
            }
        };
        // The last live snapshot, as it arrived: the one every re-derivation
        // of this recording's live half reads, so it is written whatever the
        // throttle says. Best effort, and outside the transaction.
        if let Some(doc) = store.live_document.as_deref() {
            self.archive_live_document(id, doc);
        }
        // From the rows just written, so it needs no read under the recorder
        // lock. They are all live samples: the gold curve comes later.
        let points: Vec<(f64, f64)> = store
            .write
            .samples
            .iter()
            .map(|s| (s.game_time_s, s.video_time_s))
            .collect();
        info!(
            "state_machine",
            "recording {id}: {}",
            game_start::words(game_start::measure(&points), points.len())
        );
        Some(id)
    }

    /// Everything that follows a stored (or unstorable) recording, in the
    /// order a client sees it.
    fn publish_finalized(&self, recording_id: Option<i64>, store: finalize::ToStore) {
        *self.lock(Lock::LastFinalized, &self.last_finalized) = Some(FinalizedRecording {
            recording_id,
            path: store.path,
            markers: store.session_markers,
        });
        self.run_retention();

        // After the row, its markers and samples, and any retention
        // deletions: one notification for the whole finalize.
        self.emit_library_changed(crate::contract::events::LibraryChangeReason::Finalized);
        // Separate from the library signal because it carries what was
        // written: the frontend refreshes off the first, a tray notification
        // describes the second. Runs under the recorder lock, so whatever is
        // behind this notifier must stay quick.
        // Cloned in its own statement, so `last_finalized` is let go of before
        // the notifier runs.
        let finalized = self.lock(Lock::LastFinalized, &self.last_finalized).clone();
        if let Some(finalized) = finalized {
            self.emit(SupervisorEvent::Finalized(
                finalized,
                store.problems.clone(),
            ));
        }
        self.publish(crate::contract::events::Event::RecordingStopped {
            recording_id,
            outcome: crate::contract::events::StopOutcome::Clean,
        });
        // After the stop, so a client that correlates on the id has already
        // heard the recording ended. Once per recording, and only when it
        // lost something.
        if !store.problems.is_empty() {
            self.publish(crate::contract::events::Event::CaptureProblems {
                recording_id,
                windows_build: store.windows_build,
                problems: store.problems,
            });
        }
        // Deliberately after retention and the library signal: the LCU still
        // has no stats for this game, so `queue`, `role` and `patch` are filled
        // in later, off this path, and the size on the card is whatever the
        // trim leaves behind. `crate::settle` owns the order and the waiting;
        // this only hands over the identifiers.
        self.request_settle(recording_id, store.game, &store.live);
    }

    /// The recorder could not finish the file. The user is mid-game with the
    /// window closed, and this is the one thing they cannot otherwise
    /// discover.
    fn publish_not_saved(&self, problem: crate::recorder::CaptureProblem, ctx: &finalize::Context) {
        let crate::recorder::CaptureProblem::NotSaved { reason } = &problem else {
            return;
        };
        error!("state_machine", "failed to stop recording: {reason}");
        self.emit(SupervisorEvent::RecordingFailed(format!(
            "the recording could not be finished: {reason}"
        )));
        // No id: there was no output to write a row from. Whatever the
        // recorder managed to write is still on disk, which is what
        // `Crashed` says.
        self.publish(crate::contract::events::Event::RecordingStopped {
            recording_id: None,
            outcome: crate::contract::events::StopOutcome::Crashed,
        });
        self.publish(crate::contract::events::Event::CaptureProblems {
            recording_id: None,
            windows_build: ctx.windows_build,
            problems: vec![problem],
        });
    }

    /// Retention, enforced right after every finalize in addition to app
    /// start (`lib.rs`'s `setup`): this is what keeps disk usage bounded
    /// during a long play session where the app never restarts.
    fn run_retention(&self) {
        let policy = match self.db.get_retention_policy() {
            Ok(policy) => policy,
            Err(e) => return error!("retention", "failed to load policy: {e}"),
        };
        match crate::retention::enforce_now(&self.db, &policy) {
            Ok(report) => {
                if !report.deleted.is_empty() {
                    info!(
                        "retention",
                        "post-finalize enforcement: removed {} recording(s), freed {} bytes",
                        report.deleted.len(),
                        report.freed_bytes
                    );
                }
                // Published even when nothing was deleted: "the pass ran and
                // took nothing" is the answer to "why is my disk still full",
                // and the log line stays quiet for the same case.
                self.publish(crate::contract::events::Event::RetentionRan {
                    deleted: report.deleted.clone(),
                    freed_bytes: report.freed_bytes,
                });
            }
            Err(e) => error!("retention", "post-finalize enforcement failed: {e}"),
        }
    }

    /// Asks for the recording just written to be settled, and returns.
    ///
    /// Nothing is sent when there is no `recording_id`: the row write itself
    /// failed, and recovery finishes that row at the next start. The summary
    /// request is built only when the game id and the lockfile are both known.
    /// No `game_id` means the gameflow read lost its race or there was no
    /// client to ask, which is simply what Practice Tool looks like, and the
    /// settle then records the summary from what the row already holds.
    fn request_settle(
        &self,
        recording_id: Option<i64>,
        game: lcu::GameIdentity,
        live: &LiveSummary,
    ) {
        let Some(recording_id) = recording_id else {
            return;
        };
        // Stashed when the gameflow watch started, and deliberately not
        // cleared by `stop_gameflow_watch`: the client is still running and
        // this is exactly when it is needed.
        let lockfile = self.lock(Lock::Lockfile, &self.lockfile).clone();
        let summary = match (game.game_id, lockfile) {
            (Some(game_id), Some(lockfile)) => {
                Some(Box::new(crate::match_summary::SummaryRequest {
                    recording_id,
                    game_id,
                    is_custom: game.is_custom,
                    queue_id: game.queue_id,
                    // Now, because this runs from the finalize: the game has just
                    // ended, which is the whole reason a rank read here is about
                    // this game and the same read tomorrow would not be.
                    standing_before: self.lock(Lock::RankBefore, &self.rank_before).clone(),
                    game_ended_at_ms: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0),
                    lockfile,
                    live: live.clone(),
                }))
            }
            _ => None,
        };
        self.request_settle_work(SettleRequest::Finalized {
            recording_id,
            summary,
        });
    }
}

/// Dev-portal entry points into the otherwise-private async glue. These
/// exist because `machine.rs`'s pure transition function is well covered
/// by unit tests while *this* file — the part that actually spawns
/// watchers and drives the recorder — has never run against a real LCU
/// (DEVELOPMENT.md §3.4). Feeding it synthetic events from the dev portal
/// is the first exercise it gets.
#[cfg(feature = "devtools")]
impl Supervisor {
    /// Feeds one event through the real `dispatch`, executing whatever
    /// actions it returns for real: watchers are spawned, the recorder is
    /// started and stopped, DB rows are written. That is the point — this
    /// is not a dry run.
    ///
    /// A gameflow phase is published as `LcuPhase` first, as the real watcher
    /// does, because the upload queue hears about a game only from that event.
    pub fn dev_dispatch(self: &Arc<Self>, event: StateEvent) {
        if let StateEvent::GameflowPhase(phase) = &event {
            self.publish(crate::contract::events::Event::LcuPhase {
                phase: Some(phase.clone()),
                client_present: true,
            });
        }
        self.dispatch(event);
    }

    /// Feeds one Live Client Data payload through the real marker/sample
    /// pipeline, exactly as the poller would.
    pub fn dev_on_snapshot(self: &Arc<Self>, snapshot: AllGameData) {
        // A simulated snapshot has no text it arrived as, so nothing to archive.
        self.on_snapshot(snapshot, None);
    }

    /// A read-only view of the in-flight recording session. Nothing else
    /// exposes this — `SupervisorStatus` only carries the *last finalized*
    /// recording, so markers and samples accumulating during a recording
    /// are otherwise invisible until it ends.
    pub fn dev_session_view(&self) -> Option<DevSessionView> {
        let guard = self.lock(Lock::Session, &self.session);
        let session = guard.as_ref()?;
        Some(DevSessionView {
            marker_count: session.markers.len(),
            sample_count: session.samples.len(),
            alignment_offset_s: session.align.current_offset_s(),
            elapsed_s: session.record_started_at.elapsed().as_secs_f64(),
            started_at_millis: session.started_at_millis,
            recent_markers: session
                .resolved_markers()
                .into_iter()
                .rev()
                .take(20)
                .collect(),
            last_sample: session.resolved_samples().pop(),
        })
    }

    /// Emits `library-changed` on behalf of the dev commands, which mutate
    /// the DB directly rather than going through a finalize.
    pub fn dev_emit_library_changed(&self) {
        self.emit_library_changed(crate::contract::events::LibraryChangeReason::Edited);
    }
}

/// See `Supervisor::dev_session_view`. `alignment_offset_s` is `None` until
/// `gameTime` is first seen to advance — recording starts on the loading
/// screen, where the game clock is frozen at 0, so there is always a window
/// where the session exists but has no proven game-time-to-video-time
/// mapping yet. See `AlignmentTracker`.
#[cfg(feature = "devtools")]
#[derive(Debug, Clone, Serialize)]
pub struct DevSessionView {
    pub marker_count: usize,
    pub sample_count: usize,
    pub alignment_offset_s: Option<f64>,
    pub elapsed_s: f64,
    pub started_at_millis: i64,
    /// Newest first, capped — this is polled at 1 Hz by the portal.
    pub recent_markers: Vec<SessionMarker>,
    pub last_sample: Option<SessionSample>,
}

fn timestamp_millis() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// What happens to the game after a lost capture's recording is finished,
/// for the log line that follows it, from the state the machine is in by then
/// and whether the Live Client poll is still running.
///
/// `Recording` already is the resume: the poll runs on its own task, and its
/// `LiveClientUp` can land while the finish is still returning (#299's box run
/// saw exactly that), so it must not read as the game having moved on.
fn resume_note(state: &GameState, polling: bool) -> String {
    match (state, polling) {
        (GameState::Recording, _) => {
            "the game was resumed into a new recording by the Live Client poll".to_string()
        }
        (GameState::WaitingForGame, true) => {
            "resuming the game into a new recording at the next Live Client poll".to_string()
        }
        (GameState::WaitingForGame, false) => {
            "not resuming: this game's capture restarts are spent; waiting for it to end"
                .to_string()
        }
        (state, _) => {
            format!("not resuming: the game ended while the recording was finished ({state:?})")
        }
    }
}

/// How many polls apart `Recorder::collect_output` is called while recording:
/// about every five seconds at the Live Client's 1 Hz. Often enough that a
/// worker logging steadily (an audio device dropping and retrying, say) never
/// comes near filling its pipe, and seldom enough to cost nothing.
const COLLECT_OUTPUT_EVERY_POLLS: usize = 5;

/// Whether this poll, the `polls`th of the recording, should collect the
/// backend's output. The first poll does, so a worker that had a lot to say
/// while starting hands it over straight away.
fn collect_output_due(polls: usize) -> bool {
    polls % COLLECT_OUTPUT_EVERY_POLLS == 1
}

#[cfg(test)]
mod tests {
    //! `start_recording`/`stop_recording` are the one piece of this
    //! module's async glue that genuinely can be tested without a live
    //! LCU/Live Client Data connection: they only touch the (already
    //! StubRecorder-backed) `Recorder` trait and the DB, both already
    //! exercised elsewhere. Everything else here (gameflow/lockfile/
    //! live-client watchers) is deliberately left untested per this
    //! file's header — no League client is installed on this machine.
    use super::*;
    // Aliased: `Event` alone would read as something this module owns, and
    // the tests below are specifically about what crosses the boundary.
    use crate::contract::events::{Event as ContractEvent, LibraryChangeReason};
    use crate::db::Db;
    use crate::lcu::gameflow::GameflowPhase;
    use crate::lcu::lockfile::{LockfileInfo, LockfileState};
    use crate::live_client::MarkerKind;
    use crate::recorder::RecorderError;
    use crate::recorder::stub::StubRecorder;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts `prepare`/`release` so the capture-backend lifecycle can be
    /// asserted on. The real bring-up only exists on Windows, so this is
    /// the only place the *policy* — warm with the client, cold at idle —
    /// is testable at all. Counters are shared with the test rather than
    /// read back out of the `Box<dyn Recorder>`, which can't be downcast.
    #[derive(Clone, Default)]
    struct Counts {
        prepared: Arc<AtomicUsize>,
        released: Arc<AtomicUsize>,
        collected: Arc<AtomicUsize>,
    }

    impl Counts {
        fn get(&self) -> (usize, usize) {
            (
                self.prepared.load(Ordering::Relaxed),
                self.released.load(Ordering::Relaxed),
            )
        }
    }

    struct CountingRecorder(Counts);

    impl Recorder for CountingRecorder {
        fn start(&mut self, _config: crate::recorder::RecordConfig) -> Result<(), RecorderError> {
            Ok(())
        }

        fn stop(&mut self) -> Result<crate::recorder::RecordingOutput, RecorderError> {
            Err(RecorderError::NotRecording)
        }

        fn is_recording(&self) -> bool {
            false
        }

        fn backend_name(&self) -> String {
            "counting".to_string()
        }

        fn prepare(&mut self) -> Result<(), RecorderError> {
            self.0.prepared.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn release(&mut self) {
            self.0.released.fetch_add(1, Ordering::Relaxed);
        }

        fn collect_output(&mut self) {
            self.0.collected.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn counting_supervisor() -> (Arc<Supervisor>, Counts) {
        let counts = Counts::default();
        let recorder: Arc<Mutex<Box<dyn Recorder>>> =
            Arc::new(Mutex::new(Box::new(CountingRecorder(counts.clone()))));
        let db = Arc::new(Db::open_temporary().unwrap());
        (Supervisor::new(recorder, std::env::temp_dir(), db), counts)
    }

    // --- The event sink (WS2.3) -------------------------------------------

    /// A supervisor with a recording sink attached, so a test can assert on
    /// what crossed the contract boundary rather than on internal state.
    fn supervisor_with_sink() -> (Arc<Supervisor>, Arc<Mutex<Vec<ContractEvent>>>, PathBuf) {
        supervisor_with_sink_and(Callbacks::default())
    }

    /// `supervisor_with_sink` that also carries the rest of `callbacks`.
    fn supervisor_with_sink_and(
        mut callbacks: Callbacks,
    ) -> (Arc<Supervisor>, Arc<Mutex<Vec<ContractEvent>>>, PathBuf) {
        let seen: Arc<Mutex<Vec<ContractEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        callbacks.on_contract_event = Some(Box::new(move |event| sink.lock().unwrap().push(event)));
        let (sup, dir) = test_supervisor_with(callbacks);
        (sup, seen, dir)
    }

    /// Just the states, in order, from whatever else the run published.
    fn states(seen: &Arc<Mutex<Vec<ContractEvent>>>) -> Vec<GameState> {
        seen.lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                ContractEvent::StateChanged { state, .. } => Some(state.clone()),
                _ => None,
            })
            .collect()
    }

    fn present() -> StateEvent {
        StateEvent::LockfileChanged(LockfileState::Present(LockfileInfo {
            name: "LeagueClient".into(),
            pid: 2,
            port: 1,
            password: "x".into(),
            protocol: "https".into(),
        }))
    }

    /// **The exit criterion.** One `StateChanged` per transition, in order,
    /// across a whole game driven through the real dispatch path.
    ///
    /// `dispatch` runs the machine twice per call — the caller's event, then a
    /// blanket `FinalizeComplete` — so the end of the game produces two moves
    /// from one call, and both are here. That is the property worth pinning: an
    /// event per *transition*, not per `dispatch`.
    #[test]
    fn one_state_changed_per_transition_across_a_whole_game() {
        let (sup, seen, _dir) = supervisor_with_sink();

        sup.dispatch(present());
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::InProgress));
        sup.dispatch(StateEvent::LiveClientUp);
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::EndOfGame));

        assert_eq!(
            states(&seen),
            vec![
                GameState::ClientRunning,
                GameState::WaitingForGame,
                GameState::Recording,
                GameState::Finalizing,
                // FinalizeComplete, from the same `dispatch` as Finalizing:
                // the lockfile is still present, so it lands back here rather
                // than at Idle.
                GameState::ClientRunning,
            ]
        );
    }

    /// The other half of "one per transition": a handled event that does not
    /// move the state publishes nothing.
    ///
    /// Gameflow re-reports the phase it is already in, and `dispatch`'s blanket
    /// `FinalizeComplete` is a no-op in every state but `Finalizing`. Emitting
    /// on every `handle` would push a redraw at 1 Hz for a state nobody left.
    #[test]
    fn an_event_that_does_not_move_the_state_publishes_nothing() {
        let (sup, seen, _dir) = supervisor_with_sink();

        sup.dispatch(present());
        let after_first = states(&seen).len();
        assert_eq!(after_first, 1);

        // The same lockfile again, then a phase this state ignores.
        sup.dispatch(present());
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::ChampSelect));
        sup.dispatch(StateEvent::LiveClientDown);

        assert_eq!(
            states(&seen).len(),
            after_first,
            "a handled-but-stationary event published a StateChanged"
        );
    }

    /// `since_ms` is the moment the state was entered, not the moment the
    /// event was rendered — so a client can show "recording for 4:12" without
    /// timing it, and without drifting when the window was asleep.
    #[test]
    fn since_ms_is_stamped_at_the_transition() {
        let (sup, seen, _dir) = supervisor_with_sink();
        let before = timestamp_millis();
        sup.dispatch(present());
        let after = timestamp_millis();

        let stamps: Vec<i64> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                ContractEvent::StateChanged { since_ms, .. } => Some(*since_ms),
                _ => None,
            })
            .collect();
        assert_eq!(stamps.len(), 1);
        assert!(
            stamps[0] >= before && stamps[0] <= after,
            "since_ms {} is outside [{before}, {after}]",
            stamps[0]
        );
    }

    /// The client going away is published as `phase: None`, which is a
    /// different statement from `GameflowPhase::None`.
    #[test]
    fn losing_the_client_publishes_an_absent_phase() {
        let (sup, seen, _dir) = supervisor_with_sink();
        sup.dispatch(present());
        sup.dispatch(StateEvent::LockfileChanged(LockfileState::Absent));

        let phases: Vec<(Option<GameflowPhase>, bool)> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                ContractEvent::LcuPhase {
                    phase,
                    client_present,
                } => Some((phase.clone(), *client_present)),
                _ => None,
            })
            .collect();
        assert_eq!(phases, vec![(None, false)]);
    }

    /// Installing no sink must leave every path exactly as it was. This is
    /// what every other test in this module relies on without saying so.
    #[test]
    fn a_supervisor_with_no_sink_publishes_nowhere_and_still_works() {
        let (sup, _dir) = test_supervisor();
        sup.dispatch(present());
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::InProgress));
        assert_eq!(sup.status().state, GameState::WaitingForGame);
    }

    /// A finalize publishes the library change *and* names the reason, so a
    /// client can tell a one-row patch from a reconcile that moved many.
    #[test]
    fn a_library_change_names_its_reason() {
        let (sup, seen, _dir) = supervisor_with_sink();
        // The private emitter directly rather than `dev_emit_library_changed`,
        // which is behind the `devtools` feature — this behaviour is not.
        sup.emit_library_changed(LibraryChangeReason::Edited);

        let reasons: Vec<LibraryChangeReason> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                ContractEvent::LibraryChanged { reason } => Some(*reason),
                _ => None,
            })
            .collect();
        assert_eq!(reasons, vec![LibraryChangeReason::Edited]);
    }

    #[test]
    fn capture_backend_is_released_at_idle() {
        let (sup, counts) = counting_supervisor();
        sup.sync_capture_backend(&GameState::Idle);
        assert_eq!(counts.get(), (0, 1), "idle should release, never prepare");
    }

    #[test]
    fn capture_backend_is_prepared_once_the_client_is_running() {
        let (sup, counts) = counting_supervisor();
        for state in [
            GameState::ClientRunning,
            GameState::WaitingForGame,
            GameState::Recording,
            GameState::Finalizing,
        ] {
            let before = counts.get();
            sup.sync_capture_backend(&state);
            let after = counts.get();
            assert_eq!(after.0, before.0 + 1, "{state:?} should prepare");
            assert_eq!(after.1, before.1, "{state:?} should not release");
        }
    }

    #[test]
    fn a_client_restart_does_not_churn_the_capture_backend() {
        // A restart emits StopGameflowWatch + StartGameflowWatch while
        // staying in ClientRunning. Syncing off the state — not the actions
        // — means nothing is torn down and brought straight back up.
        let (sup, counts) = counting_supervisor();
        sup.sync_capture_backend(&GameState::ClientRunning);
        sup.sync_capture_backend(&GameState::ClientRunning);
        assert_eq!(counts.get().1, 0, "no release across a restart");
    }

    // --- The capture worker's output keeps moving (#221) -------------------

    #[test]
    fn output_is_collected_on_the_first_poll_and_every_fifth_after() {
        let due: Vec<usize> = (1..=16).filter(|&p| collect_output_due(p)).collect();
        assert_eq!(due, vec![1, 6, 11, 16]);
    }

    #[test]
    fn a_recording_collects_the_backends_output_as_it_polls() {
        let (sup, counts) = counting_supervisor();
        sup.start_recording();
        for second in 0..11 {
            sup.on_snapshot(snapshot(60.0 + f64::from(second), &[]), None);
        }
        assert_eq!(
            counts.collected.load(Ordering::Relaxed),
            3,
            "polls 1, 6 and 11"
        );
    }

    #[test]
    fn polls_before_capture_begins_collect_nothing() {
        // Nothing is recording, so there is no session and no worker output
        // this path is responsible for.
        let (sup, counts) = counting_supervisor();
        for second in 0..6 {
            sup.on_snapshot(snapshot(f64::from(second), &[]), None);
        }
        assert_eq!(counts.collected.load(Ordering::Relaxed), 0);
    }

    fn test_supervisor() -> (Arc<Supervisor>, PathBuf) {
        test_supervisor_with(Callbacks::default())
    }

    fn test_supervisor_with(callbacks: Callbacks) -> (Arc<Supervisor>, PathBuf) {
        // `line!()` used to stand in for a per-test discriminator here, but
        // it expands at this call site, not the caller's — so it's a single
        // constant and every test shared one directory. With tests running
        // in parallel, whichever finished first would `remove_dir_all` the
        // directory another was still recording into, failing that test's
        // `Recorder::stop` about 1 run in 5. A real counter keeps them apart.
        static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

        let recorder: Arc<Mutex<Box<dyn Recorder>>> =
            Arc::new(Mutex::new(Box::new(StubRecorder::new())));
        let dir = std::env::temp_dir().join(format!(
            "kage-supervisor-test-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let db = Arc::new(Db::open_temporary().unwrap());
        (
            Supervisor::with_callbacks(recorder, dir.clone(), db, |_| callbacks),
            dir,
        )
    }

    // --- Time alignment across a real poll sequence ----------------------
    //
    // `RecordingSession::ingest` takes `elapsed_s` as an argument precisely
    // so a whole game — loading screen, first blood, a pause — can be driven
    // here in microseconds. `on_snapshot` adds only the lock and the clock
    // read on top of this.

    /// One poll, built from the shared Live Client Data fixture with the
    /// game clock set and the event list narrowed to `event_ids` — so a test
    /// controls exactly which events the API has revealed by that poll.
    fn snapshot(game_time_s: f64, event_ids: &[i64]) -> AllGameData {
        let json = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/live-client/sample-allgamedata.json"
        ));
        let mut data: AllGameData = serde_json::from_str(json).unwrap();
        data.game_data.game_time = game_time_s;
        data.events
            .events
            .retain(|e| event_ids.contains(&e.event_id));
        data
    }

    fn empty_session() -> RecordingSession {
        RecordingSession {
            // These tests drive `ingest` directly, with no database behind
            // them: `None` is the "the start-insert did not happen" case, and
            // exercising it here keeps the fallback path honest.
            recording_id: None,
            game_id: None,
            tracker: MarkerTracker::new(),
            markers: Vec::new(),
            samples: Vec::new(),
            align: AlignmentTracker::new(),
            live: LiveSummary::default(),
            scoreboard: None,
            unreadable_since_sample: false,
            unreadable_polls: 0,
            polls: 0,
            first_game_time_s: None,
            last_game_time_s: None,
            ever_matched: false,
            game: lcu::GameIdentity::default(),
            last_live_written: None,
            live_document: None,
            live_document_archived_at: None,
            record_started_at: Instant::now(),
            file_stem: "recording-0".to_string(),
            started_at_millis: 0,
        }
    }

    /// The regression this whole mechanism exists for. Recording starts on
    /// the first successful poll, which lands on the loading screen where
    /// `gameTime` is a frozen 0 — so the old "measure on the first poll"
    /// rule computed `0 - 0` and placed every marker at
    /// `video_time == game_time`, one entire loading screen early.
    #[test]
    fn markers_land_after_the_loading_screen_not_at_game_time() {
        let mut session = empty_session();

        // 11 seconds of loading screen at 1 Hz: the clock is stuck at 0
        // while the video records the whole thing.
        for i in 0..11 {
            session.ingest(&snapshot(0.0, &[]), i as f64);
        }
        // The clock starts running.
        session.ingest(&snapshot(1.0, &[]), 11.0);
        // First blood, 210.5s of game time later.
        session.ingest(&snapshot(210.5, &[3]), 221.0);

        let markers = session.resolved_markers();
        assert_eq!(markers.len(), 1, "the kill should be the only marker");
        assert_eq!(markers[0].marker.game_time_s, 210.5);
        assert_eq!(
            markers[0].video_time_s, 221.0,
            "the marker belongs at loading screen + game time, not at game time"
        );
    }

    /// A marker extracted before the clock was ever seen to move must still
    /// be kept — and, just as importantly, still be fed to the tracker, or
    /// its event ID never gets deduped and it reappears on every later poll.
    #[test]
    fn markers_seen_during_the_loading_screen_are_kept_and_deduped() {
        let mut session = empty_session();

        // The event is already in the payload while the clock is frozen.
        session.ingest(&snapshot(0.0, &[3]), 0.0);
        assert_eq!(session.markers.len(), 1, "kept, not dropped");
        assert!(
            session.markers[0].alignment.is_none(),
            "nothing was proven about the clock yet"
        );

        // Re-polled during the same loading screen: no duplicate.
        session.ingest(&snapshot(0.0, &[3]), 1.0);
        assert_eq!(session.markers.len(), 1, "the event ID was deduped");

        // The clock moves and proves an offset of 8s.
        session.ingest(&snapshot(1.0, &[3]), 9.0);
        assert_eq!(session.markers.len(), 1);

        let markers = session.resolved_markers();
        assert_eq!(
            markers[0].video_time_s, 218.5,
            "resolved against the first proven alignment (210.5 + 8)"
        );
    }

    /// The game ended during the loading screen, so no offset was ever
    /// proven. Markers fall back to a 1:1 mapping rather than being lost.
    #[test]
    fn markers_survive_a_game_whose_clock_never_moves() {
        let mut session = empty_session();
        for i in 0..5 {
            session.ingest(&snapshot(0.0, &[3]), i as f64);
        }

        let markers = session.resolved_markers();
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].video_time_s, 210.5, "1:1 fallback");
    }

    /// Deferring the mapping is what makes this possible: a pause freezes
    /// the game clock while the video keeps rolling, so markers after it need
    /// a larger offset than markers before it. A single offset measured once
    /// cannot express that.
    #[test]
    fn markers_on_either_side_of_a_pause_use_different_offsets() {
        let mut session = empty_session();

        session.ingest(&snapshot(0.0, &[]), 5.0);
        // Clock live: offset 5s. A kill at 210.5 lands at 215.5.
        session.ingest(&snapshot(210.5, &[3]), 215.5);

        // 60s paused — the clock does not advance, so no re-derivation.
        for i in 0..60 {
            session.ingest(&snapshot(210.5, &[]), 216.5 + i as f64);
        }

        // Resumed. A dragon at 540 is now 60s further into the video than a
        // fixed offset would have put it.
        session.ingest(&snapshot(540.0, &[8]), 605.0);

        let markers = session.resolved_markers();
        assert_eq!(markers.len(), 2);
        assert_eq!(markers[0].video_time_s, 215.5, "before the pause");
        assert_eq!(
            markers[1].video_time_s, 605.0,
            "after the pause: 540 + 65, not 540 + 5"
        );
    }

    /// Samples are time-aligned the same way, and the advantage graph is
    /// drawn against `video_time_s`, so the same bug skewed the curve.
    #[test]
    fn samples_are_aligned_the_same_way_as_markers() {
        let mut session = empty_session();
        for i in 0..10 {
            session.ingest(&snapshot(0.0, &[]), i as f64);
        }
        session.ingest(&snapshot(1.0, &[]), 10.0);
        session.ingest(&snapshot(2.0, &[]), 11.0);

        let samples = session.resolved_samples();
        // One frozen-clock sample, then one per advancing poll.
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[0].game_time_s, 0.0);
        assert_eq!(
            samples[0].video_time_s, 9.0,
            "fallback: first proven offset"
        );
        assert_eq!(samples[2].game_time_s, 2.0);
        assert_eq!(samples[2].video_time_s, 11.0);
    }

    // --- From polls to the trim point ------------------------------------

    /// What a sequence of polls comes to once it is stored.
    struct Measured {
        start: Option<f64>,
        /// Where the trim would cut the front.
        cut: Option<f64>,
        /// The stored samples' video positions, by game time.
        rows: Vec<f64>,
        markers: Vec<f64>,
    }

    /// Feeds `(game_time_s, elapsed_s)` polls through `ingest`, stores the
    /// resolved samples, and reads the start back as the trim does. Where the
    /// tracker proved a start, the stored rows must measure to it.
    fn measured(polls: &[(f64, f64)]) -> Measured {
        let mut session = empty_session();
        for &(game, elapsed) in polls {
            session.ingest(&snapshot(game, &[3]), elapsed);
        }
        let db = Db::open_temporary().unwrap();
        let id = db
            .insert_recording(&db::NewRecording {
                path: "game.mp4".to_string(),
                started_at: 1,
                ..Default::default()
            })
            .unwrap();
        let rows: Vec<db::NewSample> = session.resolved_samples().iter().map(sample_row).collect();
        db.insert_samples(id, &rows).unwrap();
        let start = db.sample_alignment_offset(id).unwrap();
        if let Some(proven) = session.align.start_offset_s() {
            let stored = start.expect("the tracker proved a start, so the rows show one");
            assert!((stored - proven).abs() < 1e-6, "{stored} != {proven}");
        }
        Measured {
            start,
            cut: start.and_then(crate::trim::trim_point_s),
            rows: rows.iter().map(|r| r.video_time_s).collect(),
            markers: session
                .resolved_markers()
                .iter()
                .map(|m| m.video_time_s)
                .collect(),
        }
    }

    fn assert_near(got: impl IntoIterator<Item = f64>, want: &[f64]) {
        let got: Vec<f64> = got.into_iter().collect();
        assert!(
            got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-6),
            "{got:?} != {want:?}"
        );
    }

    /// One poll a second with the clock stuck at `game`.
    fn frozen(game: f64, from: u32, to: u32) -> impl Iterator<Item = (f64, f64)> {
        (from..=to).map(move |elapsed| (game, f64::from(elapsed)))
    }

    #[test]
    fn a_tick_while_loading_is_not_the_start() {
        let mut polls = vec![(0.0, 0.0)];
        polls.extend(frozen(0.1, 1, 20));
        polls.extend([(1.1, 21.0), (2.1, 22.0), (3.1, 23.0)]);

        let m = measured(&polls);

        assert_near(m.start, &[19.9]);
        assert_near(m.cut, &[18.9]);
        // The tick's own sample goes through the measured start too.
        assert_near(m.rows, &[19.9, 20.0, 21.0, 22.0, 23.0]);
    }

    #[test]
    fn a_clock_starting_between_polls_is_measured_at_the_median() {
        let mut polls = vec![(0.0, 0.0)];
        polls.extend(frozen(0.1, 1, 20));
        polls.extend([(0.7, 21.0), (1.7, 22.0), (2.7, 23.0)]);

        let m = measured(&polls);

        assert_near(m.start, &[20.3]);
        assert_near(m.cut, &[19.3]);
    }

    #[test]
    fn a_tick_eight_seconds_in_is_not_the_start() {
        let mut polls: Vec<_> = frozen(0.0, 0, 7).collect();
        polls.extend(frozen(0.1, 8, 20));
        polls.extend([(1.1, 21.0), (2.1, 22.0), (3.1, 23.0)]);

        let m = measured(&polls);

        assert_near(m.start, &[19.9]);
        assert_near(m.cut, &[18.9]);
    }

    #[test]
    fn a_tick_then_a_clock_that_stays_frozen_is_not_measured() {
        let mut polls: Vec<_> = frozen(0.0, 0, 7).collect();
        polls.extend(frozen(0.1, 8, 30));

        let m = measured(&polls);

        assert_eq!((m.start, m.cut), (None, None));
        assert_near(m.rows, &[7.9, 8.0]);
    }

    #[test]
    fn creeping_ticks_are_not_a_running_clock_and_nothing_is_dropped() {
        let mut polls = vec![(0.0, 0.0), (0.1, 1.0), (0.2, 2.0)];
        polls.extend(frozen(0.3, 3, 20));

        let m = measured(&polls);

        assert_eq!((m.start, m.cut), (None, None));
        assert_near(m.rows, &[0.9, 1.0, 2.0, 3.0]);
        // Seen at the first poll, so placed through the first advance.
        assert_near(m.markers, &[211.4]);
    }

    #[test]
    fn a_clock_frozen_at_zero_measures_as_it_did() {
        let mut polls: Vec<_> = frozen(0.0, 0, 11).collect();
        polls.extend([(1.0, 12.0), (2.0, 13.0), (3.0, 14.0)]);

        let m = measured(&polls);

        assert_near(m.start, &[11.0]);
        assert_near(m.cut, &[10.0]);
    }

    #[test]
    fn a_reconnect_has_a_negative_offset_and_nothing_to_cut() {
        let m = measured(&[(600.0, 0.2), (601.0, 1.2), (602.0, 2.2)]);
        assert_near(m.start, &[-599.8]);
        assert_eq!(m.cut, None);

        // The first row lands before the video and clamps to 0.
        let clamped = measured(&[(600.0, 0.2), (601.3, 1.2), (602.3, 2.2)]);
        assert_near(clamped.start, &[-600.1]);
        assert_near(clamped.rows, &[0.0, 1.2, 2.2]);
    }

    #[test]
    fn fewer_than_three_samples_cut_nothing() {
        let m = measured(&[(0.0, 0.0), (1.0, 12.0)]);
        assert_eq!((m.start, m.cut), (None, None));
    }

    #[test]
    fn stop_recording_writes_recording_and_markers_to_db() {
        let (sup, dir) = test_supervisor();

        sup.start_recording();
        assert!(sup.session.lock().unwrap().is_some());

        // Simulate a marker collected mid-recording — normally done by
        // `on_snapshot`, which needs a live poll to drive it.
        {
            let mut guard = sup.session.lock().unwrap();
            let session = guard.as_mut().unwrap();
            session.markers.push(PendingMarker {
                marker: Marker {
                    kind: MarkerKind::Kill,
                    game_time_s: 12.5,
                    payload: serde_json::json!({ "victim": "EnemyA" }),
                },
                alignment: Some(TimeAlignment::new(12.5, 15.0)),
            });
        }

        // Likewise a sample — normally pushed by `on_snapshot`.
        {
            let mut guard = sup.session.lock().unwrap();
            let session = guard.as_mut().unwrap();
            session.samples.push(PendingSample {
                game_time_s: 12.0,
                diff: Some(live_client::TeamDiff {
                    our_team: "CHAOS".into(),

                    kill_diff: -2,
                    cs_diff: 15,
                }),
                our_gold: 450.0,
                our_level: 11,
                alignment: Some(TimeAlignment::new(12.0, 14.5)),
            });
        }

        sup.stop_recording();

        let finalized = sup
            .status()
            .last_finalized
            .expect("stop_recording should set last_finalized");
        assert!(
            finalized.recording_id.is_some(),
            "DB write should have succeeded"
        );
        assert_eq!(finalized.markers.len(), 1);

        // Samples must land alongside the markers, signs intact — a
        // recording that finalizes without them renders a blank graph.
        let samples = sup.db.get_samples(finalized.recording_id.unwrap()).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].our_team, Some("CHAOS".to_string()));
        // Gold is not a live number any more; the finalize writes none.
        assert_eq!(samples[0].gold_diff, None);
        assert_eq!(samples[0].kill_diff, Some(-2));

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, finalized.recording_id.unwrap());

        // The library's Length column and its Recorded total both read this;
        // a NULL here is what made every card say "unknown".
        let duration = rows[0]
            .duration_s
            .expect("finalize should record how long the capture ran");
        assert!(
            duration >= 0.0,
            "duration should come from the session clock, got {duration}"
        );

        assert!(
            sup.session.lock().unwrap().is_none(),
            "session should be cleared after stop"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A whole fixture file, unmodified — as against `snapshot` above,
    /// which narrows the shared fixture down to one poll of a game.
    fn fixture_snapshot(name: &str) -> AllGameData {
        let json = match name {
            "mid-game" => include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../fixtures/live-client/sample-allgamedata.json"
            )),
            "won" => include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../fixtures/live-client/game-end-win.json"
            )),
            // Trimmed to have no `allPlayers` at all, so `find_us` cannot
            // place us — the state a NULL champion comes from.
            "unmatched" => include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../fixtures/live-client/summoner-name-mismatch.json"
            )),
            other => panic!("no such fixture: {other}"),
        };
        serde_json::from_str(json).unwrap()
    }

    // --- capture problems (#10) -------------------------------------------

    /// Records into a real file and reports that it lost the game's audio:
    /// the own backend's shape when process loopback is refused.
    struct LossyRecorder {
        dir: PathBuf,
        recording: bool,
    }

    fn refused_game_audio() -> crate::recorder::CaptureProblem {
        crate::recorder::CaptureProblem::SourceFailed {
            source: "game".into(),
            reason: "process-loopback activation for PID 9 was refused: (0x80070005)".into(),
            explained: None,
        }
    }

    impl Recorder for LossyRecorder {
        fn start(&mut self, _config: crate::recorder::RecordConfig) -> Result<(), RecorderError> {
            self.recording = true;
            Ok(())
        }

        fn stop(&mut self) -> Result<crate::recorder::RecordingOutput, RecorderError> {
            self.recording = false;
            let path = self.dir.join("lossy.mp4");
            std::fs::create_dir_all(&self.dir)?;
            std::fs::write(&path, b"not really an mp4")?;
            Ok(crate::recorder::RecordingOutput {
                path,
                audio: crate::recorder::audio::AudioLayout {
                    sources: vec![],
                    tracks: vec![],
                },
                problems: vec![refused_game_audio()],
                duration_s: None,
                remux: crate::settle::StepState::NotNeeded,
                video_bitrate_bps: None,
            })
        }

        fn is_recording(&self) -> bool {
            self.recording
        }

        fn backend_name(&self) -> String {
            "lossy".to_string()
        }
    }

    fn supervisor_recording_with(
        recorder: Box<dyn Recorder>,
    ) -> (
        Arc<Supervisor>,
        Arc<Mutex<Vec<ContractEvent>>>,
        Arc<Mutex<Vec<SupervisorEvent>>>,
    ) {
        supervisor_recording_with_settler(recorder, None)
    }

    /// `supervisor_recording_with` that also asks a settle requester, which has
    /// to be built before the supervisor now that it is given at construction.
    fn supervisor_recording_with_settler(
        recorder: Box<dyn Recorder>,
        settle_requester: Option<SettleRequester>,
    ) -> (
        Arc<Supervisor>,
        Arc<Mutex<Vec<ContractEvent>>>,
        Arc<Mutex<Vec<SupervisorEvent>>>,
    ) {
        let recorder: Arc<Mutex<Box<dyn Recorder>>> = Arc::new(Mutex::new(recorder));
        let db = Arc::new(Db::open_temporary().unwrap());
        let seen: Arc<Mutex<Vec<ContractEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let told: Arc<Mutex<Vec<SupervisorEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let notifier = Arc::clone(&told);
        let sup = Supervisor::with_callbacks(recorder, std::env::temp_dir(), db, |_| Callbacks {
            on_contract_event: Some(Box::new(move |event| sink.lock().unwrap().push(event))),
            on_event: Some(Box::new(move |event| notifier.lock().unwrap().push(event))),
            settle_requester,
        });
        (sup, seen, told)
    }

    /// A recorder that finds the chosen microphone again under another id.
    struct FindingRecorder {
        started: bool,
    }

    impl Recorder for FindingRecorder {
        fn start(&mut self, _config: crate::recorder::RecordConfig) -> Result<(), RecorderError> {
            self.started = true;
            Ok(())
        }

        fn stop(&mut self) -> Result<crate::recorder::RecordingOutput, RecorderError> {
            Err(RecorderError::NotRecording)
        }

        fn is_recording(&self) -> bool {
            self.started
        }

        fn backend_name(&self) -> String {
            "finding".to_string()
        }

        fn found_microphone(&self) -> Option<crate::recorder::audio::MicIdentity> {
            self.started.then(|| crate::recorder::audio::MicIdentity {
                id: "new".into(),
                name: Some("Blue Yeti".into()),
                container_id: Some("{c1}".into()),
            })
        }
    }

    fn mic_preset(id: &str) -> crate::recorder::audio::AudioPreset {
        crate::recorder::audio::AudioPreset::GameMic {
            mic_device_id: Some(id.into()),
            mic_name: None,
            mic_container_id: None,
        }
    }

    /// A microphone found again at the start is saved as the microphone, with
    /// its name and container, and the next game opens it directly.
    #[test]
    fn a_microphone_found_again_at_the_start_is_saved_as_the_microphone() {
        let (sup, _, _) = supervisor_recording_with(Box::new(FindingRecorder { started: false }));
        sup.db.set_audio_preset(&mic_preset("old")).unwrap();
        sup.start_recording();
        let saved = sup.db.get_audio_preset().unwrap();
        assert_eq!(saved.mic_device_id(), Some("new"));
        let crate::recorder::audio::AudioPreset::GameMic {
            mic_name,
            mic_container_id,
            ..
        } = saved
        else {
            panic!("the preset kind is kept");
        };
        assert_eq!(mic_name.as_deref(), Some("Blue Yeti"));
        assert_eq!(mic_container_id.as_deref(), Some("{c1}"));
    }

    /// A preset changed since the recording started is left as it is.
    #[test]
    fn a_microphone_found_again_does_not_overwrite_a_changed_setting() {
        let (sup, _, _) = supervisor_recording_with(Box::new(FindingRecorder { started: false }));
        sup.db
            .set_audio_preset(&mic_preset("chosen-since"))
            .unwrap();
        let found = crate::recorder::audio::MicIdentity {
            id: "new".into(),
            name: None,
            container_id: None,
        };
        sup.save_found_microphone(&mic_preset("old"), &found);
        assert_eq!(
            sup.db.get_audio_preset().unwrap().mic_device_id(),
            Some("chosen-since")
        );
    }

    /// A recorder that keeps the `video` of every `start`.
    struct VideoKeeper {
        seen: Arc<Mutex<Vec<crate::recorder::video::VideoParams>>>,
        started: bool,
    }

    impl Recorder for VideoKeeper {
        fn start(&mut self, config: crate::recorder::RecordConfig) -> Result<(), RecorderError> {
            self.seen.lock().unwrap().push(config.video);
            self.started = true;
            Ok(())
        }

        fn stop(&mut self) -> Result<crate::recorder::RecordingOutput, RecorderError> {
            self.started = false;
            Err(RecorderError::NotRecording)
        }

        fn is_recording(&self) -> bool {
            self.started
        }

        fn backend_name(&self) -> String {
            "video-keeper".to_string()
        }
    }

    /// The level is read at each recording's start, not once: one chosen
    /// while a recording runs is the next recording's.
    #[test]
    fn the_video_quality_is_read_at_each_recordings_start() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (sup, _, _) = supervisor_recording_with(Box::new(VideoKeeper {
            seen: Arc::clone(&seen),
            started: false,
        }));
        sup.start_recording();
        sup.db.set_ui_pref("videoQuality", "sharper").unwrap();
        sup.stop_recording();
        sup.start_recording();
        let bitrates: Vec<u32> = seen.lock().unwrap().iter().map(|v| v.bitrate_bps).collect();
        assert_eq!(bitrates, vec![8_000_000, 12_000_000]);
    }

    fn capture_problems(seen: &Arc<Mutex<Vec<ContractEvent>>>) -> Vec<ContractEvent> {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ContractEvent::CaptureProblems { .. }))
            .cloned()
            .collect()
    }

    /// What the recording lost is stored with it, published once with its
    /// id after the stop, and handed to the notifier with the finalize.
    #[test]
    fn a_recording_that_lost_a_source_stores_publishes_and_tells_it_once() {
        let dir = std::env::temp_dir().join(format!("kage-lossy-{}", timestamp_millis()));
        let (sup, seen, told) = supervisor_recording_with(Box::new(LossyRecorder {
            dir: dir.clone(),
            recording: false,
        }));
        sup.start_recording();
        sup.stop_recording();

        let d = diagnostics_of(&sup);
        assert_eq!(d.capture_problems, vec![refused_game_audio()]);
        assert_eq!(d.windows_build, crate::recorder::problem::windows_build());

        let id = sup.db.list_recordings().unwrap()[0].id;
        let published = capture_problems(&seen);
        assert_eq!(published.len(), 1, "once per recording");
        let ContractEvent::CaptureProblems {
            recording_id,
            problems,
            ..
        } = &published[0]
        else {
            unreachable!()
        };
        assert_eq!(
            (*recording_id, problems.clone()),
            (Some(id), vec![refused_game_audio()])
        );
        let events = seen.lock().unwrap();
        let stopped = events
            .iter()
            .position(|e| matches!(e, ContractEvent::RecordingStopped { .. }));
        let problem = events
            .iter()
            .position(|e| matches!(e, ContractEvent::CaptureProblems { .. }));
        assert!(
            stopped < problem,
            "the stop first, so the id is already known"
        );
        drop(events);

        let told = told.lock().unwrap();
        let finalized: Vec<&Vec<crate::recorder::CaptureProblem>> = told
            .iter()
            .filter_map(|e| match e {
                SupervisorEvent::Finalized(_, problems) => Some(problems),
                _ => None,
            })
            .collect();
        assert_eq!(finalized, vec![&vec![refused_game_audio()]]);
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- a capture lost mid-game (#299) ------------------------------------

    /// The line after a lost capture's finish says what actually happened:
    /// a poll that already restarted the recording is a resume, not a game
    /// that moved on, and only the real non-resumes say "not resuming".
    #[test]
    fn the_resume_note_reads_the_state_the_finish_left() {
        for polling in [true, false] {
            let note = resume_note(&GameState::Recording, polling);
            assert!(note.contains("was resumed"), "{note}");
            assert!(!note.contains("not resuming"), "{note}");
        }
        assert!(resume_note(&GameState::WaitingForGame, true).starts_with("resuming"));
        assert!(resume_note(&GameState::WaitingForGame, false).contains("restarts are spent"));
        for state in [
            GameState::Finalizing,
            GameState::ClientRunning,
            GameState::Idle,
        ] {
            let note = resume_note(&state, true);
            assert!(note.starts_with("not resuming"), "{note}");
        }
    }

    /// Stands in for the own backend whose capture worker is killed mid-game:
    /// setting `lost` is the worker dying, the test then calls the installed
    /// watch the way the worker's reply thread does, and the stop that
    /// follows reports a file shorter than the time since `start`, as a
    /// repaired one is.
    #[derive(Default)]
    struct DyingRecorder {
        dir: PathBuf,
        recording: bool,
        /// Set by the test: the worker has died.
        lost: Arc<std::sync::atomic::AtomicBool>,
        reported: bool,
        starts: Arc<Mutex<usize>>,
        watch: Arc<Mutex<Option<crate::recorder::CaptureWatch>>>,
    }

    const FILE_LENGTH_S: f64 = 178.0;

    fn worker_died() -> crate::recorder::CaptureProblem {
        crate::recorder::CaptureProblem::EndedEarly {
            reason: "the capture worker stopped at 2:58: pid 7 exited with code 1".into(),
            explained: None,
        }
    }

    impl Recorder for DyingRecorder {
        fn start(&mut self, _config: crate::recorder::RecordConfig) -> Result<(), RecorderError> {
            self.recording = true;
            self.lost.store(false, std::sync::atomic::Ordering::SeqCst);
            self.reported = false;
            *self.starts.lock().unwrap() += 1;
            Ok(())
        }

        fn stop(&mut self) -> Result<crate::recorder::RecordingOutput, RecorderError> {
            self.recording = false;
            let path = self
                .dir
                .join(format!("dying-{}.mp4", self.starts.lock().unwrap()));
            std::fs::create_dir_all(&self.dir)?;
            std::fs::write(&path, b"not really an mp4")?;
            let lost = self.lost.swap(false, std::sync::atomic::Ordering::SeqCst);
            Ok(crate::recorder::RecordingOutput {
                path,
                audio: crate::recorder::audio::AudioLayout {
                    sources: vec![],
                    tracks: vec![],
                },
                problems: if lost { vec![worker_died()] } else { vec![] },
                duration_s: lost.then_some(FILE_LENGTH_S),
                remux: crate::settle::StepState::NotNeeded,
                video_bitrate_bps: None,
            })
        }

        fn is_recording(&self) -> bool {
            self.recording
        }

        fn backend_name(&self) -> String {
            "dying".to_string()
        }

        fn watch_capture(&mut self, watch: crate::recorder::CaptureWatch) {
            *self.watch.lock().unwrap() = Some(watch);
        }

        fn capture_lost(&mut self) -> Option<String> {
            let lost = self.lost.load(std::sync::atomic::Ordering::SeqCst);
            if !self.recording || !lost || self.reported {
                return None;
            }
            self.reported = true;
            Some("capture worker pid 7 exited with code 1".into())
        }
    }

    /// Waits for `done` for up to five seconds: the watch runs the check on a
    /// thread of its own, as it must off the worker's reply thread.
    fn eventually(done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "never happened");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The worker dies mid-game: the recording is finished then, not at the
    /// end of the game. The state leaves `Recording`, the row is finished by
    /// id with the file's length rather than the wall clock's, the problem is
    /// told and published, and the next poll records the rest of the game.
    #[test]
    fn a_capture_lost_mid_game_is_finished_at_once_and_the_game_recorded_on() {
        let dir = std::env::temp_dir().join(format!("kage-dying-{}", timestamp_millis()));
        let starts = Arc::new(Mutex::new(0));
        let watch = Arc::new(Mutex::new(None));
        let lost = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Shaped like the daemon's: it spawns onto the ambient runtime, which
        // panics on a thread that has none. The first box run of #299 did
        // exactly that from the capture check's thread, under the recorder
        // lock, poisoning it so that the resume never started.
        let settles = Arc::new(Mutex::new(Vec::new()));
        // This thread stands in for the daemon's watcher tasks, which run on
        // the runtime; the capture check's thread gets no such help from it.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _on_the_runtime = runtime.enter();
        let requester: SettleRequester = {
            let settles = Arc::clone(&settles);
            Box::new(move |request| {
                tokio::spawn(async {});
                if let SettleRequest::Finalized { recording_id, .. } = request {
                    settles.lock().unwrap().push(recording_id);
                }
            })
        };
        let (sup, seen, told) = supervisor_recording_with_settler(
            Box::new(DyingRecorder {
                dir: dir.clone(),
                lost: Arc::clone(&lost),
                starts: Arc::clone(&starts),
                watch: Arc::clone(&watch),
                ..Default::default()
            }),
            Some(requester),
        );
        sup.dispatch(present());
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::InProgress));
        sup.dispatch(StateEvent::LiveClientUp);
        assert_eq!(sup.status().state, GameState::Recording);
        let opened = sup.db.unfinished_recordings().unwrap()[0].id;

        // A poll while the capture is fine changes nothing.
        sup.check_capture_lost(true);
        assert_eq!(sup.status().state, GameState::Recording);

        // The worker dies, and its reply thread calls the watch.
        lost.store(true, std::sync::atomic::Ordering::SeqCst);
        let installed = watch
            .lock()
            .unwrap()
            .clone()
            .expect("start installed the watch");
        installed();

        // The whole finalize, to the settle it asks for last, ran on a thread
        // with a runtime.
        eventually(|| settles.lock().unwrap().as_slice() == [opened]);
        assert!(
            told.lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, SupervisorEvent::Finalized(..)))
        );
        assert!(
            !sup.recorder.is_poisoned(),
            "the finalize panicked under the recorder lock"
        );
        assert_eq!(
            sup.status().state,
            GameState::WaitingForGame,
            "no longer Recording"
        );
        assert!(sup.current_recording().is_none());

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, opened, "finished by id");
        assert_eq!(
            rows[0].duration_s,
            Some(FILE_LENGTH_S),
            "the file's length, not the clock's"
        );
        assert_eq!(diagnostics_of(&sup).capture_problems, vec![worker_died()]);
        assert_eq!(capture_problems(&seen).len(), 1);

        // A second report of the same loss (the poll's net) does nothing.
        sup.check_capture_lost(false);
        assert_eq!(sup.status().state, GameState::WaitingForGame);

        // The next poll starts a fresh recording of the rest of the game.
        sup.dispatch(StateEvent::LiveClientUp);
        assert_eq!(sup.status().state, GameState::Recording);
        assert_eq!(*starts.lock().unwrap(), 2);
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::EndOfGame));
        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(
            rows.len(),
            2,
            "the rest of the game is a recording of its own"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A clean recording says nothing, and its diagnostics keep the shape
    /// they always had: no empty list, no build.
    #[test]
    fn a_clean_recording_publishes_no_problems_and_stores_none() {
        let (sup, seen, _dir) = supervisor_with_sink();
        sup.start_recording();
        sup.stop_recording();
        assert!(capture_problems(&seen).is_empty());
        let json = sup.db.list_recordings().unwrap()[0]
            .diagnostics_json
            .clone()
            .unwrap();
        assert!(!json.contains("capture_problems"), "{json}");
        assert!(diagnostics_of(&sup).capture_problems.is_empty());
    }

    /// A row written before #10 has neither field, and still reads.
    #[test]
    fn diagnostics_from_before_capture_problems_still_read() {
        let old = r#"{"game_id":null,"queue_id":null,"is_custom":false,"polls":0,
            "first_game_time_s":null,"last_game_time_s":null,"ever_matched":false,
            "alignment_offset_s":null,"backend":"stub","markers":0,"samples":0}"#;
        let d: RecordingDiagnostics = serde_json::from_str(old).unwrap();
        assert!(d.capture_problems.is_empty());
        assert_eq!(d.windows_build, None);
        // Nor the #305 pair, and "not known" is what it reads as: not a clean
        // end, which would let the trim cut a tail nobody measured.
        assert_eq!(d.unreadable_polls, 0);
        assert_eq!(d.unreadable_at_end, None);
        assert_eq!(
            crate::trim::TailEvidence::from_diagnostics(Some(old)),
            crate::trim::TailEvidence::Unknown
        );
    }

    /// A start the backend refuses is a toast naming the build, and a
    /// `NotStarted` problem in the window, not only a line in the log.
    #[test]
    fn a_refused_start_is_told_and_published() {
        let (sup, seen, told) = supervisor_recording_with(Box::new(
            crate::recorder::FailedRecorder("no frame from WGC for the game window".into()),
        ));
        sup.start_recording();

        let published = capture_problems(&seen);
        assert_eq!(published.len(), 1);
        let ContractEvent::CaptureProblems {
            recording_id: None,
            problems,
            ..
        } = &published[0]
        else {
            panic!("{published:?}")
        };
        let [crate::recorder::CaptureProblem::NotStarted { reason }] = problems.as_slice() else {
            panic!("{problems:?}")
        };
        assert!(reason.contains("no frame from WGC"), "{reason}");

        let told = told.lock().unwrap();
        let message = told
            .iter()
            .find_map(|e| match e {
                SupervisorEvent::RecordingFailed(message) => Some(message.clone()),
                _ => None,
            })
            .expect("a refused start is a notification");
        assert!(message.contains("no frame from WGC"), "{message}");
        assert!(
            message.contains("Windows build"),
            "the build is in it: {message}"
        );
    }

    // --- A game window that is not ready at the start ---------------------

    /// How a `ScriptedRecorder` answers a start, by the attempt's number
    /// (from 1).
    #[derive(Clone, Copy)]
    enum Answer {
        /// Not ready for this many attempts, then records.
        NotReadyFor(usize),
        /// Never ready.
        NeverReady,
        /// Refused for good.
        Refuse,
    }

    /// A recorder whose starts answer as a script says, counting them, and
    /// that records like the stub once it is let. When `gate` is set, an
    /// attempt first says it is in (`entered`) and then waits to be let go
    /// with whether it should then be ready.
    struct ScriptedRecorder {
        answer: Answer,
        starts: Arc<AtomicUsize>,
        gate: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<bool>)>,
        inner: StubRecorder,
    }

    impl ScriptedRecorder {
        fn new(answer: Answer) -> (Self, Arc<AtomicUsize>) {
            let starts = Arc::new(AtomicUsize::new(0));
            let recorder = ScriptedRecorder {
                answer,
                starts: Arc::clone(&starts),
                gate: None,
                inner: StubRecorder::new(),
            };
            (recorder, starts)
        }
    }

    impl Recorder for ScriptedRecorder {
        fn start(&mut self, config: crate::recorder::RecordConfig) -> Result<(), RecorderError> {
            let attempt = self.starts.fetch_add(1, Ordering::SeqCst) + 1;
            // Only the attempts after the first wait at the gate.
            if attempt > 1
                && let Some((entered, release)) = &self.gate
            {
                entered.send(()).unwrap();
                return match release.recv().unwrap() {
                    true => self.inner.start(config),
                    false => Err(RecorderError::NotReady("2x2".into())),
                };
            }
            match self.answer {
                Answer::NotReadyFor(n) if attempt <= n => {
                    Err(RecorderError::NotReady("2x2".into()))
                }
                Answer::NeverReady => Err(RecorderError::NotReady("2x2".into())),
                Answer::Refuse => Err(RecorderError::Backend("refused".into())),
                Answer::NotReadyFor(_) => self.inner.start(config),
            }
        }

        fn stop(&mut self) -> Result<crate::recorder::RecordingOutput, RecorderError> {
            self.inner.stop()
        }

        fn is_recording(&self) -> bool {
            self.inner.is_recording()
        }

        fn backend_name(&self) -> String {
            "scripted".to_string()
        }
    }

    /// The `CaptureProblems` the run published, flattened.
    fn problems_published(
        seen: &Arc<Mutex<Vec<ContractEvent>>>,
    ) -> Vec<crate::recorder::CaptureProblem> {
        capture_problems(seen)
            .into_iter()
            .flat_map(|event| match event {
                ContractEvent::CaptureProblems { problems, .. } => problems,
                _ => unreachable!(),
            })
            .collect()
    }

    fn waiting_notices(seen: &Arc<Mutex<Vec<ContractEvent>>>) -> usize {
        problems_published(seen)
            .iter()
            .filter(|p| matches!(p, crate::recorder::CaptureProblem::WaitingForWindow { .. }))
            .count()
    }

    fn stopped_events(seen: &Arc<Mutex<Vec<ContractEvent>>>) -> usize {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ContractEvent::RecordingStopped { .. }))
            .count()
    }

    fn toasts(told: &Arc<Mutex<Vec<SupervisorEvent>>>) -> Vec<String> {
        told.lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                SupervisorEvent::RecordingFailed(message) => Some(message.clone()),
                _ => None,
            })
            .collect()
    }

    /// Drives a game to `Recording`, so the first start runs through the
    /// state machine.
    fn game_up(sup: &Arc<Supervisor>) {
        sup.dispatch(present());
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::InProgress));
        sup.dispatch(StateEvent::LiveClientUp);
    }

    fn waiting(sup: &Arc<Supervisor>) -> bool {
        sup.waiting_start.lock().unwrap().is_some()
    }

    /// A window that is not ready is said once, with no toast and no stop, is
    /// tried again once `RETRY_EVERY` has passed, and records from the first
    /// attempt it is ready for.
    #[test]
    fn a_game_window_that_is_not_ready_is_waited_for_and_then_recorded() {
        let (recorder, starts) = ScriptedRecorder::new(Answer::NotReadyFor(2));
        let (sup, seen, told) = supervisor_recording_with(Box::new(recorder));
        game_up(&sup);

        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(waiting_notices(&seen), 1);
        assert_eq!(problems_published(&seen).len(), 1, "nothing but the wait");
        assert!(toasts(&told).is_empty());
        assert_eq!(stopped_events(&seen), 0);
        assert!(waiting(&sup));

        // Not due yet.
        sup.retry_waiting_start(Instant::now());
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        // Due, and still not ready: nothing more is said.
        sup.retry_waiting_start(Instant::now() + start_retry::RETRY_EVERY);
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert_eq!(waiting_notices(&seen), 1);
        assert_eq!(problems_published(&seen).len(), 1);
        assert!(toasts(&told).is_empty());

        // Due and ready.
        sup.retry_waiting_start(Instant::now() + start_retry::RETRY_EVERY);
        assert_eq!(starts.load(Ordering::SeqCst), 3);
        assert!(!waiting(&sup));
        assert!(sup.session.lock().unwrap().is_some());
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, ContractEvent::RecordingStarted { .. }))
        );
        assert!(toasts(&told).is_empty());

        // A session is open now, so nothing is retried, and the game's end
        // stops and stores it.
        sup.retry_waiting_start(Instant::now() + start_retry::RETRY_EVERY * 4);
        assert_eq!(starts.load(Ordering::SeqCst), 3);
        sup.stop_recording();
        assert_eq!(sup.db.list_recordings().unwrap().len(), 1);
    }

    /// A game that ends with its window never ready is said once, as not
    /// recorded, in place of the waiting notice, and is not a failed stop.
    #[test]
    fn a_game_that_ends_before_its_window_is_ready_is_told_once_as_not_recorded() {
        let (recorder, starts) = ScriptedRecorder::new(Answer::NeverReady);
        let (sup, seen, told) = supervisor_recording_with(Box::new(recorder));
        game_up(&sup);
        sup.retry_waiting_start(Instant::now() + start_retry::RETRY_EVERY);
        assert_eq!(starts.load(Ordering::SeqCst), 2);

        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::EndOfGame));

        let problems = problems_published(&seen);
        let [
            crate::recorder::CaptureProblem::WaitingForWindow { .. },
            crate::recorder::CaptureProblem::NotStarted { reason },
        ] = problems.as_slice()
        else {
            panic!("{problems:?}")
        };
        assert!(reason.contains("never ready"), "{reason}");
        assert!(reason.contains("2x2"), "{reason}");
        let toasts = toasts(&told);
        assert_eq!(toasts.len(), 1, "{toasts:?}");
        assert!(toasts[0].contains("never ready"), "{}", toasts[0]);
        assert!(toasts[0].contains("Windows build"), "{}", toasts[0]);
        assert_eq!(stopped_events(&seen), 0, "nothing was recording to stop");
        assert!(sup.db.list_recordings().unwrap().is_empty());
        assert!(sup.status().last_finalized.is_none());
        assert!(!waiting(&sup));

        // The game is over: nothing is retried.
        sup.retry_waiting_start(Instant::now() + start_retry::RETRY_EVERY * 4);
        assert_eq!(starts.load(Ordering::SeqCst), 2);
    }

    /// The next game after one that never became ready says its own wait.
    #[test]
    fn a_second_game_after_one_that_never_became_ready_says_its_own_wait() {
        let (recorder, _) = ScriptedRecorder::new(Answer::NeverReady);
        let (sup, seen, _told) = supervisor_recording_with(Box::new(recorder));
        game_up(&sup);
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::EndOfGame));
        assert_eq!(waiting_notices(&seen), 1);

        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::InProgress));
        sup.dispatch(StateEvent::LiveClientUp);
        assert_eq!(waiting_notices(&seen), 2);
        assert!(waiting(&sup));
    }

    /// A retry decided before the game ended, whose attempt begins after the
    /// stop ran, starts nothing: no session, no wait, no `RecordingStarted`.
    #[test]
    fn a_retry_that_begins_after_the_game_ended_starts_nothing() {
        let (recorder, starts) = ScriptedRecorder::new(Answer::NotReadyFor(1));
        let (sup, seen, _told) = supervisor_recording_with(Box::new(recorder));
        game_up(&sup);
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::EndOfGame));
        assert!(!waiting(&sup));

        sup.start_attempt(true);

        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert!(sup.session.lock().unwrap().is_none());
        assert!(!waiting(&sup));
        assert!(!sup.recorder.lock().unwrap().is_recording());
        assert!(
            !seen
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, ContractEvent::RecordingStarted { .. }))
        );
    }

    /// A wait left in place by an earlier game is dropped by the next game's
    /// first start, which says its own wait and counts its own attempts. The
    /// entry is put there by hand: the interleaving that leaves one (a whole
    /// stop between the move to `Recording` and the first start taking the
    /// recorder) has no seam a test can hold open.
    #[test]
    fn a_first_start_drops_a_wait_an_earlier_game_left() {
        let (recorder, starts) = ScriptedRecorder::new(Answer::NeverReady);
        let (sup, seen, told) = supervisor_recording_with(Box::new(recorder));
        *sup.waiting_start.lock().unwrap() = Some(WaitingStart {
            first_failed_at: Instant::now(),
            last_attempt_at: Instant::now(),
            attempts: 7,
            last_reason: "the last game's".into(),
        });

        game_up(&sup);

        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(waiting_notices(&seen), 1, "this game says its own wait");
        assert!(toasts(&told).is_empty());
        {
            let waiting = sup.waiting_start.lock().unwrap();
            let wait = waiting.as_ref().expect("this game's wait");
            assert_eq!(wait.attempts, 1);
            assert_eq!(wait.last_reason, "2x2");
        }

        // And a first start that records leaves no wait, and does not say it
        // waited.
        let (recorder, _) = ScriptedRecorder::new(Answer::NotReadyFor(0));
        let (sup, seen, _told) = supervisor_recording_with(Box::new(recorder));
        *sup.waiting_start.lock().unwrap() = Some(WaitingStart {
            first_failed_at: Instant::now(),
            last_attempt_at: Instant::now(),
            attempts: 7,
            last_reason: "the last game's".into(),
        });
        game_up(&sup);
        assert!(!waiting(&sup));
        assert!(sup.session.lock().unwrap().is_some());
        assert_eq!(waiting_notices(&seen), 0);
    }

    /// A refusal that is not "not ready" is final: told as it always was, and
    /// never started again.
    #[test]
    fn a_refused_start_is_not_retried() {
        let (recorder, starts) = ScriptedRecorder::new(Answer::Refuse);
        let (sup, seen, told) = supervisor_recording_with(Box::new(recorder));
        game_up(&sup);

        let problems = problems_published(&seen);
        assert!(
            matches!(
                problems.as_slice(),
                [crate::recorder::CaptureProblem::NotStarted { .. }]
            ),
            "{problems:?}"
        );
        assert_eq!(toasts(&told).len(), 1);
        assert!(!waiting(&sup));

        sup.retry_waiting_start(Instant::now() + start_retry::RETRY_EVERY * 4);
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    /// A not-ready answer that comes back after the game is over leaves
    /// nothing behind: no wait, no notice.
    #[test]
    fn a_not_ready_answer_after_the_game_is_over_leaves_nothing_behind() {
        let (recorder, _) = ScriptedRecorder::new(Answer::NeverReady);
        let (sup, seen, told) = supervisor_recording_with(Box::new(recorder));
        sup.dispatch(present());
        // Not `Recording`: the game ended before the attempt returned.
        sup.start_recording();

        assert!(!waiting(&sup));
        assert_eq!(waiting_notices(&seen), 0);
        assert!(toasts(&told).is_empty());
        // And the next game's first wait is not swallowed by a stale entry.
        sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::InProgress));
        sup.dispatch(StateEvent::LiveClientUp);
        assert_eq!(waiting_notices(&seen), 1);
    }

    /// An attempt that is still out when the game ends, and comes back either
    /// not ready or ready: afterwards there is no session, no wait, no notice
    /// after the game, and nothing recording.
    fn an_attempt_out_when_the_game_ends(ready: bool) {
        let (mut recorder, starts) = ScriptedRecorder::new(Answer::NeverReady);
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release_tx, release) = std::sync::mpsc::channel();
        recorder.gate = Some((entered_tx, release));
        let (sup, seen, told) = supervisor_recording_with(Box::new(recorder));
        game_up(&sup);
        assert_eq!(waiting_notices(&seen), 1);

        std::thread::scope(|scope| {
            let sup = &sup;
            let retry = scope
                .spawn(move || sup.retry_waiting_start(Instant::now() + start_retry::RETRY_EVERY));
            entered.recv().unwrap();
            // The attempt is inside `start`, holding the recorder. The game
            // ends on another task, which waits for it.
            let end = scope
                .spawn(move || sup.dispatch(StateEvent::GameflowPhase(GameflowPhase::EndOfGame)));
            while !matches!(
                sup.machine.lock().unwrap().machine.state,
                GameState::Finalizing | GameState::ClientRunning
            ) {
                std::thread::sleep(Duration::from_millis(5));
            }
            release_tx.send(ready).unwrap();
            retry.join().unwrap();
            end.join().unwrap();
        });

        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert!(sup.session.lock().unwrap().is_none());
        assert!(!waiting(&sup));
        assert!(!sup.recorder.lock().unwrap().is_recording());
        // The one wait said while the game ran, and nothing about a wait
        // after it.
        assert_eq!(waiting_notices(&seen), 1);
        assert!(
            !toasts(&told)
                .iter()
                .any(|m| m.contains("could not be finished")),
            "{:?}",
            toasts(&told)
        );
        sup.retry_waiting_start(Instant::now() + start_retry::RETRY_EVERY * 4);
        assert_eq!(starts.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn an_attempt_out_when_the_game_ends_and_not_ready_leaves_nothing_behind() {
        an_attempt_out_when_the_game_ends(false);
    }

    #[test]
    fn an_attempt_out_when_the_game_ends_and_ready_is_stopped_with_the_game() {
        an_attempt_out_when_the_game_ends(true);
    }

    /// The end-to-end shape of the live metadata path: polls arrive, the
    /// session accumulates, the finalize writes it. Everything the library
    /// card shows without the LCU comes through here.
    #[test]
    fn a_finalized_recording_carries_what_the_live_client_reported() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();

        // A mid-game poll, then the one carrying GameEnd — which in a real
        // game is routinely the last poll that ever succeeds.
        sup.on_snapshot(fixture_snapshot("mid-game"), None);
        sup.on_snapshot(fixture_snapshot("won"), None);

        sup.stop_recording();

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].champion.as_deref(), Some("Ahri"));
        assert_eq!(rows[0].win, Some(true));
        assert_eq!(rows[0].kda_k, Some(3));
        assert_eq!(rows[0].kda_d, Some(1));
        assert_eq!(rows[0].kda_a, Some(2));
        assert_eq!(rows[0].game_mode.as_deref(), Some("CLASSIC"));

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- The trim hears how the polls ended (#305) ------------------------

    /// Drives one recording through `polls` and returns what its stored
    /// diagnostics tell the trim about its end.
    fn tail_evidence_after(
        polls: impl Fn(&Arc<Supervisor>),
    ) -> (crate::trim::TailEvidence, RecordingDiagnostics) {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        polls(&sup);
        sup.stop_recording();
        std::fs::remove_dir_all(&dir).ok();

        let row = &sup.db.list_recordings().unwrap()[0];
        let tail = crate::trim::TailEvidence::from_diagnostics(row.diagnostics_json.as_deref());
        (tail, diagnostics_of(&sup))
    }

    /// #305 as it happened: the polls went unreadable mid-game and stayed
    /// that way to the end. The stretch after the last sample is game, and
    /// the trim is told so.
    #[test]
    fn unreadable_polls_at_the_end_reach_the_trim() {
        let (tail, diagnostics) = tail_evidence_after(|sup| {
            sup.on_snapshot(snapshot(10.0, &[]), None);
            sup.on_snapshot(snapshot(11.0, &[]), None);
            sup.on_unreadable_poll();
            sup.on_unreadable_poll();
        });
        assert_eq!(tail, crate::trim::TailEvidence::Unreadable);
        assert_eq!(diagnostics.unreadable_polls, 2);
        assert_eq!(diagnostics.unreadable_at_end, Some(true));
    }

    /// A readable sample after an unreadable stretch moves the end of the
    /// game past it, so the tail is clean again.
    #[test]
    fn a_sample_after_unreadable_polls_clears_them() {
        let (tail, _) = tail_evidence_after(|sup| {
            sup.on_snapshot(snapshot(10.0, &[]), None);
            sup.on_unreadable_poll();
            sup.on_snapshot(snapshot(12.0, &[]), None);
        });
        assert_eq!(tail, crate::trim::TailEvidence::Clean);
    }

    /// A readable poll whose clock has stopped — the end-of-game screen —
    /// takes no sample, so it cannot clear an unreadable stretch before it.
    #[test]
    fn a_frozen_clock_does_not_clear_unreadable_polls() {
        let (tail, _) = tail_evidence_after(|sup| {
            sup.on_snapshot(snapshot(10.0, &[]), None);
            sup.on_unreadable_poll();
            sup.on_snapshot(snapshot(10.0, &[]), None);
        });
        assert_eq!(tail, crate::trim::TailEvidence::Unreadable);
    }

    /// The ordinary game: every poll read, then the endpoint went away.
    #[test]
    fn a_clean_game_reaches_the_trim_as_clean() {
        let (tail, _) = tail_evidence_after(|sup| {
            sup.on_snapshot(snapshot(10.0, &[]), None);
            sup.on_snapshot(snapshot(11.0, &[]), None);
        });
        assert_eq!(tail, crate::trim::TailEvidence::Clean);
    }

    // --- A killed daemon keeps its markers (#150) -------------------------

    /// **The bug, reproduced.** Markers used to live in `session.markers`
    /// for the whole game and reach SQLite once, at finalize, so a daemon
    /// killed mid-game took every one of them with it while leaving a
    /// perfectly playable file behind.
    ///
    /// Not calling `stop_recording` is the kill: that is precisely what a
    /// process dying does, and what the state machine's finalize is the only
    /// caller of.
    #[test]
    fn a_killed_daemon_leaves_its_markers_in_the_database() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(snapshot(210.5, &[3]), None);

        // The daemon dies here. No finalize, ever.

        let open = sup.db.unfinished_recordings().unwrap();
        assert_eq!(open.len(), 1, "the recording opened a row when it started");

        let markers = sup.db.get_markers(open[0].id).unwrap();
        assert_eq!(
            markers.len(),
            1,
            "written as it arrived, not held for a finalize"
        );
        assert_eq!(markers[0].game_time_s, 210.5);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The other half of the same decision: the row exists, and it is still
    /// not a library entry. A card with no duration, no champion and a
    /// growing file behind it is not something to put in front of someone,
    /// and one left by a crash would sit there forever looking broken.
    #[test]
    fn the_row_a_recording_opens_is_not_in_the_library_yet() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(snapshot(210.5, &[3]), None);

        assert!(
            sup.db.list_recordings().unwrap().is_empty(),
            "an unfinished recording is not a library entry"
        );
        assert_eq!(sup.db.unfinished_recordings().unwrap().len(), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Reports one layout at the start and another at the stop, as a backend
    /// whose microphone stopped existing mid-game would.
    struct ShrinkingRecorder {
        dir: PathBuf,
        recording: bool,
    }

    fn with_discord() -> crate::recorder::audio::AudioLayout {
        crate::recorder::audio::AudioPreset::GameMicDiscord {
            mic_device_id: None,
            mic_name: None,
            mic_container_id: None,
        }
        .layout()
    }

    fn without_discord() -> crate::recorder::audio::AudioLayout {
        crate::recorder::audio::AudioPreset::GameMic {
            mic_device_id: None,
            mic_name: None,
            mic_container_id: None,
        }
        .layout()
    }

    impl Recorder for ShrinkingRecorder {
        fn start(&mut self, _config: crate::recorder::RecordConfig) -> Result<(), RecorderError> {
            self.recording = true;
            Ok(())
        }

        fn stop(&mut self) -> Result<crate::recorder::RecordingOutput, RecorderError> {
            self.recording = false;
            let path = self.dir.join("shrinking.mp4");
            std::fs::create_dir_all(&self.dir)?;
            std::fs::write(&path, b"not really an mp4")?;
            Ok(crate::recorder::RecordingOutput {
                path,
                audio: without_discord(),
                problems: vec![],
                duration_s: None,
                remux: crate::settle::StepState::NotNeeded,
                video_bitrate_bps: None,
            })
        }

        fn is_recording(&self) -> bool {
            self.recording
        }

        fn backend_name(&self) -> String {
            "shrinking".to_string()
        }

        fn current_audio(&self) -> Option<crate::recorder::audio::AudioLayout> {
            self.recording.then(with_discord)
        }
    }

    fn layout_of(json: Option<&str>) -> crate::recorder::audio::AudioLayout {
        serde_json::from_str(json.expect("a stored layout")).unwrap()
    }

    /// #311: the row a recording opens carries the layout the backend
    /// reported at the start, so a daemon killed mid-game leaves a row that
    /// startup recovery can finish with its stems intact.
    #[test]
    fn a_killed_daemon_leaves_the_audio_layout_on_the_row() {
        let dir = std::env::temp_dir().join(format!("kage-shrinking-{}", timestamp_millis()));
        let (sup, _, _) = supervisor_recording_with(Box::new(ShrinkingRecorder {
            dir: dir.clone(),
            recording: false,
        }));
        sup.start_recording();

        // The daemon dies here. No finalize, ever.

        let open = sup.db.unfinished_recordings().unwrap();
        assert_eq!(
            layout_of(open[0].audio_tracks_json.as_deref()),
            with_discord()
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The finalize still has the last word: what `stop` reports is what the
    /// file holds, and it replaces what the start said.
    #[test]
    fn the_finalize_rewrites_the_audio_layout_the_start_stored() {
        let dir = std::env::temp_dir().join(format!("kage-shrinking-fin-{}", timestamp_millis()));
        let (sup, _, _) = supervisor_recording_with(Box::new(ShrinkingRecorder {
            dir: dir.clone(),
            recording: false,
        }));
        sup.start_recording();
        sup.stop_recording();

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(
            layout_of(rows[0].audio_tracks_json.as_deref()),
            without_discord()
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A finalize must complete the row the recording opened, not add a
    /// second one beside it. Getting this wrong strands the markers written
    /// during the game on a row nothing ever shows.
    #[test]
    fn a_finalize_completes_the_row_the_recording_opened() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        let opened = sup.db.unfinished_recordings().unwrap()[0].id;

        sup.on_snapshot(snapshot(210.5, &[3]), None);
        sup.stop_recording();

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1, "one row, not one per phase");
        assert_eq!(rows[0].id, opened, "the same row, finished");
        assert!(sup.db.unfinished_recordings().unwrap().is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The finalize deletes and re-inserts rather than appending. Appending
    /// would leave every marker in the timeline twice: once from the poll
    /// that saw it, once from the finalize that resolved it against the
    /// alignment the whole game proved.
    #[test]
    fn a_finalize_replaces_the_live_markers_rather_than_appending() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();

        // Two polls carrying the same event, then a third carrying a
        // second. The tracker dedupes by event id, so this is two markers
        // written live across three polls.
        sup.on_snapshot(snapshot(210.5, &[3]), None);
        sup.on_snapshot(snapshot(211.5, &[3]), None);
        sup.on_snapshot(snapshot(540.0, &[3, 8]), None);

        let id = sup.db.unfinished_recordings().unwrap()[0].id;
        let live = sup.db.get_markers(id).unwrap().len();
        assert_eq!(live, 2, "deduped by event id while the game ran");

        sup.stop_recording();

        assert_eq!(
            sup.db.get_markers(id).unwrap().len(),
            live,
            "the finalize rewrites the markers, it does not add to them"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The correction the delete-and-reinsert exists for. A marker seen
    /// before game time ever advanced is resolved against a 1:1 fallback
    /// when it is written live, and against the alignment the game proved
    /// once there is one. The durable answer is the second.
    #[test]
    fn the_finalize_corrects_a_marker_written_before_the_clock_moved() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();

        // The loading screen: game time pinned at 0 while capture runs on.
        // The event's own clock reads 210.5, and with no alignment proven
        // yet it resolves 1:1 against that.
        sup.on_snapshot(snapshot(0.0, &[3]), None);
        let id = sup.db.unfinished_recordings().unwrap()[0].id;
        let live = sup.db.get_markers(id).unwrap()[0].video_time_s;
        assert_eq!(
            live, 210.5,
            "the 1:1 fallback, which is all there is to go on"
        );

        // Now the clock jumps to 30s while barely any capture time has
        // passed, which proves an offset of about -30.
        sup.on_snapshot(snapshot(30.0, &[3]), None);
        sup.stop_recording();

        let settled = sup.db.get_markers(id).unwrap();
        assert_eq!(settled.len(), 1);
        assert_ne!(
            settled[0].video_time_s, live,
            "the live value was provisional and the finalize was supposed to replace it"
        );
        // 210.5 game seconds, less the ~30s the alignment proved the video
        // runs behind by. Within a second because `elapsed_s` is a real clock.
        assert!(
            (settled[0].video_time_s - 180.5).abs() < 1.0,
            "resolved against the proven alignment, not the fallback: {}",
            settled[0].video_time_s
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- A killed daemon keeps its curve too ------------------------------

    /// The other half of #150, which covered only the markers. Samples were
    /// held in `session.samples` for the whole game and written once, at
    /// finalize, so a daemon killed mid-game left a recovered recording with
    /// its markers intact and an empty advantage graph behind them.
    #[test]
    fn a_killed_daemon_leaves_its_samples_in_the_database() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(snapshot(210.5, &[3]), None);

        // The daemon dies here. No finalize, ever.

        let open = sup.db.unfinished_recordings().unwrap();
        let samples = sup.db.get_samples(open[0].id).unwrap();
        assert_eq!(samples.len(), 1, "written as the poll produced it");
        assert_eq!(samples[0].game_time_s, 210.5);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// One sample per poll that moved the clock, and none from one that did
    /// not. `ingest` skips a repeated timestamp so the graph has no vertical
    /// artefact through it, and the live write has to skip exactly the same
    /// polls or it would reintroduce one.
    #[test]
    fn a_poll_that_does_not_move_the_clock_writes_no_sample() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();

        let id = sup.db.unfinished_recordings().unwrap()[0].id;

        sup.on_snapshot(snapshot(210.5, &[3]), None);
        assert_eq!(sup.db.get_samples(id).unwrap().len(), 1);

        // The loading-screen and pause case: the poller re-fetches the same
        // payload, game time unchanged.
        sup.on_snapshot(snapshot(210.5, &[3]), None);
        assert_eq!(
            sup.db.get_samples(id).unwrap().len(),
            1,
            "a repeated timestamp is not a second point on the curve"
        );

        sup.on_snapshot(snapshot(211.5, &[3]), None);
        assert_eq!(sup.db.get_samples(id).unwrap().len(), 2);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The finalize deletes and re-inserts the samples rather than appending,
    /// exactly as it does the markers. Appending would draw every point on
    /// the curve twice.
    #[test]
    fn a_finalize_replaces_the_live_samples_rather_than_appending() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();

        sup.on_snapshot(snapshot(210.5, &[3]), None);
        sup.on_snapshot(snapshot(211.5, &[3]), None);
        sup.on_snapshot(snapshot(212.5, &[3]), None);

        let id = sup.db.unfinished_recordings().unwrap()[0].id;
        let live = sup.db.get_samples(id).unwrap().len();
        assert_eq!(live, 3, "one per poll that moved the clock");

        sup.stop_recording();

        assert_eq!(
            sup.db.get_samples(id).unwrap().len(),
            live,
            "the finalize rewrites the samples, it does not add to them"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Why the delete-and-reinsert is there rather than an insert guard. A
    /// sample taken before the clock was ever seen to advance is resolved
    /// against a 1:1 fallback when it is written live, and against the
    /// alignment the game proved once there is one. The durable answer is the
    /// second, and it is the one the curve's x-axis is drawn from.
    #[test]
    fn the_finalize_corrects_a_sample_written_before_the_clock_moved() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();

        // The first poll of a game already in progress. Nothing has proven an
        // offset yet, so the sample resolves 1:1 against its own game time.
        sup.on_snapshot(snapshot(210.5, &[3]), None);
        let id = sup.db.unfinished_recordings().unwrap()[0].id;
        let live = sup.db.get_samples(id).unwrap()[0].video_time_s;
        assert_eq!(
            live, 210.5,
            "the 1:1 fallback, which is all there is to go on"
        );

        // The clock advances while capture has barely run, which proves that
        // game second 211.5 is the start of this video rather than 211 seconds
        // into it.
        sup.on_snapshot(snapshot(211.5, &[3]), None);
        sup.stop_recording();

        let settled = sup.db.get_samples(id).unwrap();
        assert_eq!(settled.len(), 2);
        assert_ne!(
            settled[0].video_time_s, live,
            "the live value was provisional and the finalize was supposed to replace it"
        );
        // A second before capture began, and `video_time_s` clamps at the
        // start of the file.
        assert_eq!(settled[0].video_time_s, 0.0);

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- A recording started mid-game inherits nothing (#199) -------------

    /// The shared fixture's events up to minute ten. Six of them are ours:
    /// first blood and the kill it came with (210.5), a death (340), an
    /// assist (355.2), a turret (480) and a dragon (540). Six markers, if any
    /// of them were let through.
    const EARLIER: [i64; 8] = [0, 1, 2, 3, 4, 5, 7, 8];

    /// Moves the session's capture clock so that `elapsed_s` reads `secs` on
    /// the next poll. `on_snapshot` reads the real clock, and a supervisor
    /// test cannot wait fifteen minutes for a game to happen.
    fn pretend_capture_has_run_for(sup: &Supervisor, secs: f64) {
        let mut guard = sup.session.lock().unwrap();
        let session = guard.as_mut().expect("a recording is in progress");
        session.record_started_at = Instant::now() - Duration::from_secs_f64(secs);
    }

    /// **The bug, reproduced.** A daemon killed mid-game is replaced by one
    /// that identifies the same game and starts a second recording, whose
    /// first poll carries the whole game's event list. Every earlier event
    /// used to become a marker on it, and at finalize every one of them
    /// clamped to 0:00. The recording that was running at the time already
    /// has them.
    ///
    /// Both paths, because they are resolved differently: the live write
    /// happens before any alignment is proven and would have put these at
    /// their 1:1 game times, and only the finalize clamped them to 0.
    #[test]
    fn a_recording_started_mid_game_does_not_inherit_the_games_earlier_events() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        let id = sup.db.unfinished_recordings().unwrap()[0].id;

        // Ten minutes in, and the list already holds six events of ours.
        sup.on_snapshot(snapshot(600.0, &EARLIER), None);
        assert!(
            sup.db.get_markers(id).unwrap().is_empty(),
            "nothing on the first poll's list happened during this recording"
        );

        // The clock ticks, which is what proves the alignment. Still nothing.
        pretend_capture_has_run_for(&sup, 1.0);
        sup.on_snapshot(snapshot(601.0, &EARLIER), None);
        assert!(sup.db.get_markers(id).unwrap().is_empty());

        // Fifteen minutes of capture later we take Baron, at game time 1500.
        pretend_capture_has_run_for(&sup, 900.0);
        let mut later = EARLIER.to_vec();
        later.push(10);
        sup.on_snapshot(snapshot(1500.5, &later), None);

        let live = sup.db.get_markers(id).unwrap();
        assert_eq!(
            live.len(),
            1,
            "only the event this recording saw happen: {live:?}"
        );
        assert_eq!(live[0].kind, "baron");
        // Game time 1500 is 0.5s before the poll that landed 900s into
        // capture. Within a second because `elapsed_s` is a real clock.
        assert!(
            (live[0].video_time_s - 899.5).abs() < 1.0,
            "at the moment it happened in this video: {}",
            live[0].video_time_s
        );

        sup.stop_recording();

        let settled = sup.db.get_markers(id).unwrap();
        assert_eq!(
            settled.len(),
            1,
            "the finalize rewrites from the session, and the session never had them"
        );
        assert_eq!(settled[0].kind, "baron");
        assert!(
            (settled[0].video_time_s - 899.5).abs() < 1.0,
            "and the finalize puts it in the same place: {}",
            settled[0].video_time_s
        );
        assert!(
            settled.iter().all(|m| m.video_time_s > 0.0),
            "nothing piled up at 0:00"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The other side of the line. Capture began a few seconds before this
    /// poll, and an event from inside those seconds is on the video even
    /// though it is already on the first poll's list.
    #[test]
    fn an_event_between_capture_starting_and_the_first_poll_is_kept() {
        let mut session = empty_session();

        // Capture has run 5s by the time the first poll lands at 212.0, so
        // the video starts at game time ~207 and the kill at 210.5 is on it.
        let added = session.ingest(&snapshot(212.0, &[2, 3]), 5.0);
        assert_eq!(added.len(), 2, "first blood and the kill that earned it");

        session.ingest(&snapshot(213.0, &[2, 3]), 6.0);
        let markers = session.resolved_markers();
        assert_eq!(markers.len(), 2);
        // Offset proven at the second poll: 6 - 213 = -207.
        assert_eq!(markers[0].video_time_s, 3.5);
    }

    /// Only the first poll's list is ever disowned from. An event that
    /// first shows up later happened while this recording was running,
    /// whatever its timestamp says, so a game clock that misbehaves (the
    /// Practice Tool's can pause and skip, #198) cannot take one of the
    /// recording's own events with it. The same is what makes an outage of
    /// the Live Client inside one recording harmless: the polls after it
    /// are not a first poll.
    #[test]
    fn an_event_first_seen_after_the_first_poll_is_always_kept() {
        let mut session = empty_session();
        session.ingest(&snapshot(600.0, &[0, 1, 2, 3]), 0.0);
        assert!(session.markers.is_empty());

        // The dragon's timestamp (540) is earlier than the game time capture
        // began at, but it was not on the first list, so it is this
        // recording's.
        let added = session.ingest(&snapshot(601.0, &[0, 1, 2, 3, 8]), 1.0);
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].marker.kind, live_client::MarkerKind::Dragon);
    }

    // --- A killed daemon keeps its card too -------------------------------

    /// The third thing a crash used to take, after the markers (#150) and the
    /// curve (#185). Champion, KDA, mode and outcome lived in `session.live`
    /// for the whole game and reached SQLite once, at finalize, so a daemon
    /// killed mid-game left a recovered recording with a card that had no
    /// title on it. The polls had known since the first one.
    #[test]
    fn a_killed_daemon_leaves_its_card_filled_in() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("mid-game"), None);

        // The daemon dies here. No finalize, ever.

        let open = sup.db.unfinished_recordings().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].champion.as_deref(), Some("Ahri"));
        assert_eq!(open[0].game_mode.as_deref(), Some("CLASSIC"));
        assert_eq!(open[0].kda_k, Some(3));
        assert_eq!(open[0].kda_d, Some(1));
        assert_eq!(open[0].kda_a, Some(2));
        assert_eq!(
            open[0].win, None,
            "the game had not ended, so it is not a loss"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The fourth thing a crash took (#200). Champion and KDA survived the
    /// kill, but items, spells and runes live in `scoreboard_json`, which
    /// only the finalize wrote, so the recovered card was half a card.
    #[test]
    fn a_killed_daemon_leaves_its_scoreboard_behind() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("mid-game"), None);

        // The daemon dies here. No finalize, ever.

        let open = sup.db.unfinished_recordings().unwrap();
        let json = open[0]
            .scoreboard_json
            .as_deref()
            .expect("the scoreboard reached the row before the kill");
        let board: live_client::Scoreboard = serde_json::from_str(json).unwrap();
        assert_eq!(
            Some(&board),
            live_client::scoreboard(&fixture_snapshot("mid-game")).as_ref(),
            "the whole scoreboard the poll produced, not a summary of it"
        );
        let us = board
            .players
            .iter()
            .find(|p| p.is_us)
            .expect("we are on it");
        assert!(
            !us.items.is_empty(),
            "items are what the recovered card was missing"
        );
        assert_eq!(open[0].cs, Some(us.cs), "the column and the blob agree");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The live half of the document archive (#349), from a real capture.
    fn paired_live() -> (AllGameData, Arc<str>) {
        let text = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/live-client/allgamedata-paired.json"
        ));
        (serde_json::from_str(text).unwrap(), Arc::from(text))
    }

    /// A killed daemon keeps the live snapshot, as the text it arrived as:
    /// the first poll with players is archived at once, not only at finalize.
    #[test]
    fn a_killed_daemon_keeps_its_live_snapshot() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        let (snapshot, raw) = paired_live();
        sup.on_snapshot(snapshot, Some(Arc::clone(&raw)));

        let id = sup.db.unfinished_recordings().unwrap()[0].id;
        let kept = sup
            .db
            .get_document(id, db::documents::DocumentKind::Live)
            .unwrap();
        assert_eq!(
            kept.as_deref(),
            Some(&*raw),
            "byte for byte, not re-serialised"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Last-good, like the scoreboard: the end-of-game polls carry no players
    /// and must not replace the snapshot that had them.
    #[test]
    fn a_poll_without_players_does_not_replace_the_live_snapshot() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        let (snapshot, raw) = paired_live();
        sup.on_snapshot(snapshot, Some(Arc::clone(&raw)));
        let (empty, _) = paired_live();
        let empty = AllGameData {
            all_players: Vec::new(),
            ..empty
        };
        sup.on_snapshot(empty, Some(Arc::from("{\"allPlayers\": []}")));

        let guard = sup.session.lock().unwrap();
        let kept = guard.as_ref().and_then(|s| s.live_document.as_deref());
        assert_eq!(kept, Some(&*raw));
        drop(guard);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A poll with no player list after a good one does not take the
    /// scoreboard back. The session keeps the last good one, and the write is
    /// an assignment, so this is the property that makes that safe.
    #[test]
    fn a_poll_without_players_does_not_erase_the_written_scoreboard() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("mid-game"), None);
        let before = sup.db.unfinished_recordings().unwrap()[0]
            .scoreboard_json
            .clone();
        assert!(before.is_some());

        sup.on_snapshot(fixture_snapshot("unmatched"), None);

        let after = sup.db.unfinished_recordings().unwrap()[0]
            .scoreboard_json
            .clone();
        assert_eq!(after, before);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The outcome is the field the live write exists for as much as the
    /// champion is. `GameEnd` arrives on one poll and the game process can
    /// exit before the next, so a recording killed seconds later still knows
    /// it won.
    #[test]
    fn an_outcome_seen_before_the_kill_is_on_the_row() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("mid-game"), None);
        sup.on_snapshot(fixture_snapshot("won"), None);

        let open = sup.db.unfinished_recordings().unwrap();
        assert_eq!(open[0].win, Some(true));

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A poll that establishes nothing new is not a write. Most polls in a
    /// game are that poll: a KDA moves on a kill, not on a tick, and the
    /// loading screen and the end-of-game screen produce nothing but repeats.
    ///
    /// Tested through the comparison rather than through a write counter,
    /// because the comparison is the decision. A row that changed shape but
    /// not content would still compare equal and still be skipped, which is
    /// the property worth pinning.
    #[test]
    fn a_poll_that_establishes_nothing_new_is_not_a_write() {
        let mut session = empty_session();

        session.ingest(&fixture_snapshot("mid-game"), 1.0);
        let first = session.live_row();
        assert_eq!(first.champion.as_deref(), Some("Ahri"));

        session.ingest(&fixture_snapshot("mid-game"), 2.0);
        assert_eq!(
            session.live_row(),
            first,
            "the same payload, so nothing to write"
        );

        session.ingest(&fixture_snapshot("won"), 3.0);
        assert_ne!(session.live_row(), first, "the outcome arrived");
        assert_eq!(session.live_row().win, Some(true));
    }

    /// The finalize still owns the row. The live write is not a second
    /// opinion about a finished recording: everything it set is rewritten,
    /// and anything only the finalize knows lands beside it.
    #[test]
    fn the_finalize_still_writes_the_whole_row() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("mid-game"), None);
        sup.on_snapshot(fixture_snapshot("won"), None);
        sup.stop_recording();

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1, "one row, still finished by id");
        assert_eq!(rows[0].champion.as_deref(), Some("Ahri"));
        assert_eq!(rows[0].win, Some(true));
        assert!(
            rows[0].duration_s.is_some(),
            "the session clock is the finalize's to write, and it did"
        );
        assert!(sup.db.unfinished_recordings().unwrap().is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The fourth thing a crash used to take, after the markers (#150), the
    /// curve (#185) and the card (#190). The identity is read once per game
    /// from the gameflow session and was held on the supervisor until the
    /// finalize, so a killed daemon left a row that could only ever be
    /// matched back to its game on the clock, and only while the client still
    /// remembered the game at all.
    #[test]
    fn a_killed_daemon_leaves_the_game_identity_on_the_row() {
        let (sup, dir) = test_supervisor();
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity {
            game_id: Some(5147823901),
            queue_id: Some(420),
            is_custom: false,
        };

        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("mid-game"), None);

        // The daemon dies here. No finalize, ever.

        let open = sup.db.unfinished_recordings().unwrap();
        assert_eq!(open[0].game_id, Some(5147823901));
        assert_eq!(open[0].queue, Some(420));

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The identity is absorbed, not re-read. The gameflow watch is torn down
    /// with the transition out of `InProgress`, so a read taken after that
    /// comes back empty, and an empty read is the client not answering rather
    /// than the game having had no id.
    #[test]
    fn a_client_that_goes_away_cannot_take_the_identity_back() {
        let (sup, dir) = test_supervisor();
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity {
            game_id: Some(5147823901),
            queue_id: Some(420),
            is_custom: false,
        };

        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("mid-game"), None);

        // The client drops out: the next read has nothing in it.
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity::default();
        sup.on_snapshot(fixture_snapshot("won"), None);

        let id = sup.db.unfinished_recordings().unwrap()[0].id;
        assert_eq!(
            sup.db.get_recording(id).unwrap().unwrap().game_id,
            Some(5147823901),
            "the row keeps what it read while the game was running"
        );

        sup.stop_recording();
        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(
            rows[0].game_id,
            Some(5147823901),
            "and so does the finalize"
        );
        assert_eq!(rows[0].queue, Some(420));

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A recording with no successful poll never absorbs anything, so the
    /// finalize has to fall back to the supervisor's own copy. This is the
    /// path `the_identified_game_lands_on_the_finalized_row` already covers
    /// from the other direction; here it is with the session in play.
    #[test]
    fn a_game_with_no_polls_still_gets_its_identity_at_finalize() {
        let (sup, dir) = test_supervisor();
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity {
            game_id: Some(7),
            queue_id: Some(0),
            is_custom: true,
        };

        sup.start_recording();
        sup.stop_recording();

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(rows[0].game_id, Some(7));
        assert_eq!(
            rows[0].queue,
            Some(0),
            "a custom game's queue id is zero, not absent"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The identity is resolved when gameflow reaches `InProgress`, long
    /// before this recording's session exists, so it lives on the
    /// supervisor and is read at finalize. Set here directly because the
    /// fetch itself needs a live client.
    #[test]
    fn the_identified_game_lands_on_the_finalized_row() {
        let (sup, dir) = test_supervisor();
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity {
            game_id: Some(5147823901),
            queue_id: Some(420),
            is_custom: false,
        };

        sup.start_recording();
        sup.stop_recording();

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(rows[0].game_id, Some(5147823901));
        assert_eq!(rows[0].queue, Some(420));

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Queue 0 is a custom game, and the library labels it "Custom". If
    /// this were treated as absent the whole row would lose its queue.
    #[test]
    fn a_custom_games_queue_id_of_zero_survives_to_the_row() {
        let (sup, dir) = test_supervisor();
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity {
            game_id: Some(7),
            queue_id: Some(0),
            is_custom: true,
        };

        sup.start_recording();
        sup.stop_recording();

        assert_eq!(sup.db.list_recordings().unwrap()[0].queue, Some(0));

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- recording diagnostics (#71) --------------------------------------

    fn diagnostics_of(sup: &Supervisor) -> RecordingDiagnostics {
        let rows = sup.db.list_recordings().unwrap();
        let json = rows[0]
            .diagnostics_json
            .as_ref()
            .expect("a finalize should always record what it observed");
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_finalize_records_what_it_observed_not_just_what_it_wrote() {
        let (sup, dir) = test_supervisor();
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity {
            game_id: Some(5147823901),
            queue_id: Some(420),
            is_custom: false,
        };

        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("mid-game"), None);
        sup.on_snapshot(fixture_snapshot("won"), None);
        sup.stop_recording();

        let d = diagnostics_of(&sup);
        assert_eq!(d.game_id, Some(5147823901));
        assert_eq!(d.queue_id, Some(420));
        assert!(!d.is_custom);
        assert_eq!(d.polls, 2, "both polls should be counted");
        assert!(d.ever_matched);
        assert_eq!(d.backend, "stub");
        assert!(d.first_game_time_s.is_some());
        assert!(d.last_game_time_s.is_some());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The single most useful thing in the record. A game where we were
    /// never found in `allPlayers` has a NULL champion, a NULL KDA and an
    /// empty advantage curve, and nothing else afterwards says why — the
    /// payload is gone the moment the game ends.
    #[test]
    fn a_game_we_were_never_placed_in_says_so() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("unmatched"), None);
        sup.stop_recording();

        let d = diagnostics_of(&sup);
        assert!(!d.ever_matched);
        assert_eq!(d.polls, 1);
        // And the row it explains.
        assert_eq!(sup.db.list_recordings().unwrap()[0].champion, None);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A recording whose poller never came up at all still gets a record,
    /// and the record is what says the poller never came up.
    #[test]
    fn a_recording_with_no_polls_still_records_that_it_had_none() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.stop_recording();

        let d = diagnostics_of(&sup);
        assert_eq!(d.polls, 0);
        assert_eq!(d.first_game_time_s, None);
        assert_eq!(d.alignment_offset_s, None, "no clock, so no proven offset");
        assert!(!d.ever_matched);
        assert_eq!(d.game_id, None);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// `reconcile` upserts on `path` with an all-default row, so a rescan
    /// landing after a finalize must not erase the record — the same rule
    /// `audio_tracks_json` and `game_mode` already have.
    #[test]
    fn a_rescan_upsert_cannot_erase_the_diagnostics() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("mid-game"), None);
        sup.stop_recording();

        let path = sup.db.list_recordings().unwrap()[0].path.clone();
        sup.db
            .insert_recording(&db::NewRecording {
                path,
                started_at: 1,
                ..Default::default()
            })
            .unwrap();

        assert_eq!(diagnostics_of(&sup).polls, 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- the deferred summary request ------------------------------------

    fn a_lockfile() -> lcu::LockfileInfo {
        lcu::LockfileInfo {
            name: "LeagueClient".into(),
            pid: 1234,
            port: 2999,
            password: "hunter2".into(),
            protocol: "https".into(),
        }
    }

    type Settles = Arc<Mutex<Vec<(i64, Option<Box<crate::match_summary::SummaryRequest>>)>>>;

    /// Collects what `stop_recording` hands over, standing in for the
    /// closure the daemon installs, which spawns a task, which is exactly
    /// what must not happen in a test binary.
    fn recording_settler() -> (SettleRequester, Settles) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let requester: SettleRequester = Box::new(move |request| {
            if let SettleRequest::Finalized {
                recording_id,
                summary,
            } = request
            {
                sink.lock().unwrap().push((recording_id, summary));
            }
        });
        (requester, seen)
    }

    /// `test_supervisor` with a settle requester that collects what it is asked.
    fn supervisor_settling() -> (Arc<Supervisor>, PathBuf, Settles) {
        let (requester, seen) = recording_settler();
        let (sup, dir) = test_supervisor_with(Callbacks {
            settle_requester: Some(requester),
            ..Callbacks::default()
        });
        (sup, dir, seen)
    }

    /// The finalize's whole contribution to the LCU patch: hand over the
    /// identifiers and return. Everything else — the HTTP client, the
    /// retry schedule, the UPDATE — lives behind this seam in
    /// `crate::match_summary`.
    #[test]
    fn a_finalize_asks_for_the_summary_of_the_game_it_identified() {
        let (sup, dir, seen) = supervisor_settling();

        sup.start_recording();
        sup.on_snapshot(fixture_snapshot("won"), None);
        // Set after the poll, not before: this test drives the supervisor
        // directly, so the machine is still `Idle`, and a dispatch from
        // `Idle` clears the lockfile stash on purpose (`dispatch_one` —
        // idle means the client is gone). In a real game the machine is in
        // `Recording` and both of these were established long before.
        *sup.lockfile.lock().unwrap() = Some(a_lockfile());
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity {
            game_id: Some(5147823901),
            queue_id: Some(420),
            is_custom: false,
        };

        sup.stop_recording();

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "exactly one settle request");
        let (id, request) = &seen[0];
        assert_eq!(*id, sup.db.list_recordings().unwrap()[0].id);
        let request = request.as_ref().expect("the game and the client are known");
        assert_eq!(request.game_id, 5147823901);
        assert!(!request.is_custom);
        assert_eq!(
            request.recording_id, *id,
            "the request must name the row that was just written"
        );
        // Carried so the patch can report a disagreement rather than
        // silently overwriting one source with the other.
        assert_eq!(request.live.win, Some(true));

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Practice Tool, or a game where the gameflow read lost its race.
    /// There is nothing to fetch a summary *by*, and asking anyway would
    /// mean a minute of retries against a game id we do not have.
    #[test]
    fn no_game_id_means_no_summary_is_asked_for() {
        let (sup, dir, seen) = supervisor_settling();
        *sup.lockfile.lock().unwrap() = Some(a_lockfile());

        sup.start_recording();
        sup.stop_recording();

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "the recording still settles");
        assert!(seen[0].1.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The client exited between the game and the finalize. Nothing to
    /// ask, and `discover`ing a fresh one would risk answering about a
    /// different client session than the one that played the game.
    #[test]
    fn no_lockfile_means_no_summary_is_asked_for() {
        let (sup, dir, seen) = supervisor_settling();
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity {
            game_id: Some(5147823901),
            queue_id: Some(420),
            is_custom: false,
        };

        sup.start_recording();
        sup.stop_recording();

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "the recording still settles");
        assert!(seen[0].1.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The acceptance criterion for the whole seam: with nothing
    /// installed, a finalize is exactly what it was before this existed.
    /// Every other test in this module relies on it.
    #[test]
    fn a_finalize_with_no_fetcher_installed_still_writes_its_row() {
        let (sup, dir) = test_supervisor();
        *sup.lockfile.lock().unwrap() = Some(a_lockfile());
        *sup.pending_game.lock().unwrap() = lcu::GameIdentity {
            game_id: Some(5147823901),
            queue_id: Some(420),
            is_custom: false,
        };

        sup.start_recording();
        sup.stop_recording();

        assert_eq!(sup.db.list_recordings().unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A game the poller never reached — it crashed on the loading screen,
    /// or port 2999 never came up. The footage still has to land in the
    /// library; it just lands without metadata, as it always has.
    #[test]
    fn a_recording_with_no_live_data_still_writes_its_row() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        sup.stop_recording();

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].champion, None);
        assert_eq!(rows[0].win, None);
        assert_eq!(rows[0].game_mode, None);
        assert_eq!(rows[0].game_id, None, "no LCU, so no game id");
        assert_eq!(rows[0].queue, None);
        assert!(
            rows[0].duration_s.is_some(),
            "the session clock does not depend on the live client"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn finalize_for_shutdown_is_a_no_op_with_nothing_recording() {
        let (sup, _dir) = test_supervisor();
        assert!(
            !sup.finalize_for_shutdown(),
            "nothing was recording, so there was nothing to finalize"
        );
        assert!(sup.status().last_finalized.is_none());
    }

    #[test]
    fn finalize_for_shutdown_writes_the_recording_so_quitting_cannot_lose_it() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        assert!(sup.session.lock().unwrap().is_some());

        assert!(sup.finalize_for_shutdown(), "a recording was in flight");

        let finalized = sup
            .status()
            .last_finalized
            .expect("quitting mid-recording must still write the row");
        assert!(
            finalized.recording_id.is_some(),
            "DB write should have succeeded"
        );
        assert!(
            sup.session.lock().unwrap().is_none(),
            "session should be cleared"
        );

        // Same finalize path, so the duration must survive the tray's Quit too.
        let rows = sup.db.list_recordings().unwrap();
        assert!(rows[0].duration_s.is_some());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// WS9: a recording opens its game as it starts, in a block and against
    /// the objectives active then, and finalize completes it.
    #[test]
    fn a_recording_opens_its_game_and_finalize_completes_it() {
        let (sup, dir) = test_supervisor();
        let objective = sup
            .db
            .create_objective("ward at 2:45", db::review::ObjectiveCategory::Macro, 0)
            .unwrap();
        sup.start_recording();
        let game_id = sup
            .session
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .game_id
            .expect("a game");
        let review = sup.db.get_game_review(game_id).unwrap().unwrap();
        assert!(review.game.block_id.is_some());
        assert_eq!(review.objectives[0].objective_id, objective.id);
        assert_eq!(review.game.ended_at, None, "in progress");

        sup.stop_recording();

        let recording_id = sup.status().last_finalized.unwrap().recording_id.unwrap();
        let game = sup.db.get_game_review(game_id).unwrap().unwrap().game;
        assert_eq!(game.recording_id, Some(recording_id));
        assert!(game.ended_at.is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A session that lost its game id finds the recording's game at
    /// finalize rather than making a second one.
    #[test]
    fn a_session_without_a_game_id_completes_the_recordings_game_not_a_new_one() {
        let (sup, dir) = test_supervisor();
        sup.start_recording();
        let opened = sup
            .session
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .game_id
            .take()
            .unwrap();

        sup.stop_recording();

        let recording_id = sup.status().last_finalized.unwrap().recording_id.unwrap();
        assert_eq!(
            sup.db.ensure_game_for_recording(recording_id).unwrap(),
            opened
        );
        assert!(
            sup.db
                .get_game_review(opened)
                .unwrap()
                .unwrap()
                .game
                .ended_at
                .is_some()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The finalize is one transaction. When it cannot be stored, the row
    /// stays unfinished (and hidden) for `recover_unfinished`, the file stays
    /// where it is, and the events still go out, with no recording id.
    #[test]
    fn a_finalize_that_cannot_be_stored_leaves_the_row_for_recovery() {
        let (requester, settles) = recording_settler();
        let (sup, seen, dir) = supervisor_with_sink_and(Callbacks {
            settle_requester: Some(requester),
            ..Callbacks::default()
        });
        sup.start_recording();
        sup.on_snapshot(snapshot(210.5, &[3]), None);
        let opened = sup.db.unfinished_recordings().unwrap()[0].id;
        // A game with no row: completing it fails inside the transaction,
        // after the row, markers and samples have been written to it.
        sup.session.lock().unwrap().as_mut().unwrap().game_id = Some(987_654);

        sup.stop_recording();

        let finalized = sup.status().last_finalized.unwrap();
        assert_eq!(finalized.recording_id, None);
        assert_eq!(finalized.markers.len(), 1, "the in-memory copy is kept");
        let path = PathBuf::from(&finalized.path);
        assert!(path.exists(), "the file is not touched");
        assert!(sup.db.list_recordings().unwrap().is_empty());
        let unfinished = sup.db.unfinished_recordings().unwrap();
        assert_eq!(unfinished.len(), 1);
        assert_eq!(unfinished[0].id, opened);
        let live = sup.db.get_markers(opened).unwrap();
        assert_eq!(
            (live.len(), live[0].game_time_s),
            (1, 210.5),
            "the live marker is as it was"
        );

        let events = seen.lock().unwrap();
        let library = events.iter().position(|e| {
            matches!(
                e,
                ContractEvent::LibraryChanged {
                    reason: LibraryChangeReason::Finalized
                }
            )
        });
        let stopped = events.iter().position(|e| {
            matches!(
                e,
                ContractEvent::RecordingStopped {
                    recording_id: None,
                    outcome: crate::contract::events::StopOutcome::Clean
                }
            )
        });
        assert!(library.is_some() && stopped.is_some(), "{events:?}");
        assert!(library < stopped);
        assert!(settles.lock().unwrap().is_empty(), "nothing to settle");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stop_recording_without_start_writes_nothing() {
        let (sup, dir) = test_supervisor();

        // StubRecorder::stop() without a prior start() errors — nothing
        // should reach the DB.
        sup.stop_recording();

        assert!(sup.status().last_finalized.is_none());
        assert!(sup.db.list_recordings().unwrap().is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- A panic while a lock is held -------------------------------------

    /// Runs `f` on a thread that panics while it holds, and discards the
    /// panic. Joined inside the scope: an unjoined panicked scoped thread
    /// makes `std::thread::scope` panic itself.
    fn panic_holding(f: impl FnOnce() + Send) {
        std::thread::scope(|scope| {
            let _ = scope
                .spawn(|| {
                    f();
                    panic!("a panic while holding the locks, on purpose");
                })
                .join();
        });
    }

    #[test]
    fn a_panic_under_the_locks_does_not_stop_the_supervisor() {
        let (sup, dir) = test_supervisor();
        panic_holding(|| {
            let _session = sup.session.lock().unwrap();
            let _machine = sup.machine.lock().unwrap();
            let _recorder = sup.recorder.lock().unwrap();
            panic!("poisons all three");
        });
        assert!(sup.session.is_poisoned());
        assert!(sup.machine.is_poisoned());
        assert!(sup.recorder.is_poisoned());

        assert_eq!(sup.status().state, GameState::Idle);
        assert!(sup.current_recording().is_none());

        sup.start_recording();
        assert!(sup.current_recording().is_some());
        sup.on_snapshot(snapshot(210.5, &[3]), None);
        sup.stop_recording();

        let rows = sup.db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1, "the row was written");
        assert!(sup.status().last_finalized.is_some());
        // Recovery does not clear the flag: the daemon shares the recorder
        // lock and reads it.
        assert!(sup.session.is_poisoned());
        assert!(sup.machine.is_poisoned());
        assert!(sup.recorder.is_poisoned());
        // Each was noted by the call that recovered it, so none of these is
        // the first. A lock no panic touched was never noted.
        assert!(!sup.note_poisoned(Lock::Session));
        assert!(!sup.note_poisoned(Lock::Machine));
        assert!(!sup.note_poisoned(Lock::Recorder));
        assert!(sup.note_poisoned(Lock::PendingGame));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_poisoned_lock_is_noted_once_for_each_lock() {
        let (sup, dir) = test_supervisor();
        assert!(sup.note_poisoned(Lock::Session));
        assert!(!sup.note_poisoned(Lock::Session));
        assert!(!sup.note_poisoned(Lock::Session));
        assert!(
            sup.note_poisoned(Lock::Recorder),
            "another lock is its own first"
        );
        assert!(!sup.note_poisoned(Lock::Recorder));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Asked whether the capture was lost, and counts it.
    struct AskedRecorder {
        asked: Arc<AtomicUsize>,
    }

    impl Recorder for AskedRecorder {
        fn start(&mut self, _config: crate::recorder::RecordConfig) -> Result<(), RecorderError> {
            Ok(())
        }

        fn stop(&mut self) -> Result<crate::recorder::RecordingOutput, RecorderError> {
            Err(RecorderError::NotRecording)
        }

        fn is_recording(&self) -> bool {
            false
        }

        fn backend_name(&self) -> String {
            "asked".to_string()
        }

        fn capture_lost(&mut self) -> Option<String> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            None
        }
    }

    #[test]
    fn the_capture_loss_check_still_runs_on_a_poisoned_recorder_nobody_holds() {
        let asked = Arc::new(AtomicUsize::new(0));
        let (sup, _seen, _told) = supervisor_recording_with(Box::new(AskedRecorder {
            asked: Arc::clone(&asked),
        }));
        panic_holding(|| {
            let _recorder = sup.recorder.lock().unwrap();
            panic!("poisons the recorder");
        });
        assert!(sup.recorder.is_poisoned());

        sup.check_capture_lost(false);

        assert_eq!(
            asked.load(Ordering::Relaxed),
            1,
            "it was asked, not skipped as busy"
        );
        assert!(sup.recorder.is_poisoned(), "the flag is left set");
        assert!(!sup.note_poisoned(Lock::Recorder), "`try_lock` noted it");
    }

    /// The other side of the rule on `Callbacks`: the notifier is called with
    /// no supervisor lock held but the recorder, so one that reads `status()`
    /// does not wait for a lock its own caller holds.
    #[test]
    fn the_notifier_is_called_with_no_lock_held_but_the_recorder() {
        let me: Arc<std::sync::OnceLock<Weak<Supervisor>>> = Arc::default();
        let free: Arc<Mutex<Vec<(bool, bool)>>> = Arc::default();
        let (sup, dir) = test_supervisor_with(Callbacks {
            on_event: Some({
                let me = Arc::clone(&me);
                let free = Arc::clone(&free);
                Box::new(move |event| {
                    let Some(sup) = me.get().and_then(Weak::upgrade) else {
                        return;
                    };
                    let all_free = sup.machine.try_lock().is_ok()
                        && sup.last_finalized.try_lock().is_ok()
                        && sup.session.try_lock().is_ok()
                        && sup.pending_game.try_lock().is_ok();
                    let finalized = matches!(event, SupervisorEvent::Finalized(..));
                    free.lock().unwrap().push((finalized, all_free));
                })
            }),
            ..Callbacks::default()
        });
        me.set(Arc::downgrade(&sup)).unwrap();

        sup.start_recording();
        sup.on_snapshot(snapshot(210.5, &[3]), None);
        sup.stop_recording();

        let free = free.lock().unwrap();
        assert!(
            free.iter().any(|(finalized, _)| *finalized),
            "the finalize was told"
        );
        assert!(free.iter().all(|(_, all_free)| *all_free), "{free:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn try_lock_on_a_lock_another_thread_holds_is_none_and_notes_nothing() {
        let (sup, dir) = test_supervisor();
        let held = sup.session.lock().unwrap();
        let got = std::thread::scope(|scope| {
            scope
                .spawn(|| sup.try_lock(Lock::Session, &sup.session).is_some())
                .join()
                .unwrap()
        });
        drop(held);
        assert!(!got, "a lock another thread holds is skipped");
        assert!(sup.note_poisoned(Lock::Session), "nothing was noted for it");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The upload queue hears a game only through `LcuPhase`, which the real
    /// watcher publishes before it dispatches. A simulated phase has to as well.
    #[cfg(feature = "devtools")]
    #[test]
    fn a_simulated_phase_is_published_as_lcu_phase() {
        let (sup, seen, dir) = supervisor_with_sink();
        sup.dev_dispatch(StateEvent::GameflowPhase(GameflowPhase::ChampSelect));
        sup.dev_dispatch(StateEvent::LiveClientUp);
        let phases: Vec<_> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                ContractEvent::LcuPhase {
                    phase,
                    client_present,
                } => Some((phase.clone(), *client_present)),
                _ => None,
            })
            .collect();
        assert_eq!(phases, vec![(Some(GameflowPhase::ChampSelect), true)]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
