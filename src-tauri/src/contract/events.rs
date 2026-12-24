//! The event half of the contract — WS2 task 2.3.
//!
//! v1 has no declaration of this half at all. Commands are declared once in
//! `core::dispatch`'s `dispatch_table!`; events were whatever `lib.rs` happened
//! to pass to `Emitter::emit`, named by string constants at the call site and
//! mirrored by hand in TypeScript. This module is the other half of the same
//! idea: one table, from which the enum, the subscription topic, the name list
//! and the generator's manifest are all derived.
//!
//! ## Why a `macro_rules!` and not a derive
//!
//! The plan's Appendix B calls `ContractEvent` "a small derive". A real derive
//! needs a proc-macro crate, which would mean turning `src-tauri` into a
//! workspace and taking `syn`, `quote` and `proc-macro2` — three dependencies
//! and a restructure — to produce output a declarative macro produces already.
//! `dispatch_table!` is the exact precedent: it declares the command half and
//! emits `command_names()` and `contract_manifest()` beside it. This is that
//! shape, for events. The plan's *output* is unchanged; only the mechanism is.
//!
//! ## The one open question, answered by the code
//!
//! Issue #73 (Q7) asks whether `Event::LcuPhase` carries the full
//! `gameflow-phase` enumeration or "the subset `lcu/gameflow.rs` models today".
//! There is no subset: `GameflowPhase` already names all fourteen phases the
//! LCU defines and carries `Unknown(String)` for anything a client update
//! invents. The state machine *consumes* a subset — `is_game_running_phase`
//! matches two variants — but that is a reader narrowing a full type, not a
//! narrow type. So this carries `GameflowPhase` whole, and a phase nothing
//! recognises still reaches the UI as `Unknown` rather than being dropped.

use serde::Serialize;

/// The subscription key. A client asks for topics, not for individual events,
/// so a variant added to an existing topic reaches every subscriber that
/// already wanted that kind of thing without a client change.
///
/// Six, fixed, and deliberately not derived from the event table: the set is
/// part of the contract's shape, and a topic that existed only because some
/// event named it would appear and vanish as events came and went. The sixth,
/// `Cloud`, is for the upload queue and the device account: `uploadProgress`
/// comes up to twice a second during an upload, and on `Library` it would
/// wake every library listener that often.
// `Deserialize` because WS3.1 made this an *inbound* type as well: a client
// names the topics it wants in a `subscribe` frame, so the daemon has to read
// one off the wire as well as write one.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, serde::Deserialize, ts_rs::TS,
)]
#[serde(rename_all = "camelCase")]
pub enum Topic {
    /// The state machine, the recorder, and everything that happens during one
    /// game.
    Recording,
    /// Whether the client is there, and what it says it is doing.
    Lcu,
    /// The VOD library changed behind the frontend's back.
    Library,
    /// Update check and install progress.
    Update,
    /// The upload queue and the device account.
    Cloud,
    /// The daemon's own lifecycle, and the transport's health. The main UI
    /// subscribes to everything but this.
    Daemon,
}

/// Why the library changed. A reason rather than a bare ping so a client can
/// decide whether a full refetch is warranted — reconcile and retention can
/// both move many rows at once, while a patch touches one.
/// Three of the four now have a daemon-side producer: `Finalized` from the
/// finalize and the trim that follows it, `Reconciled` from the startup folder
/// scan, and `Edited` from the command seam `Ctx::set_library_changed_notifier`
/// hangs off. `Retention` is the one still waiting — a retention pass
/// publishes `RetentionRan`, which says the same thing and names the rows, so
/// this variant is for the UI-side sites in `lib.rs` that WS3.4 replaces.
#[cfg_attr(not(test), allow(dead_code))]
// `Deserialize` too: WS3.4 reads these back off the pipe in the UI process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LibraryChangeReason {
    /// A recording finished and was written.
    Finalized,
    /// A row was edited or deleted through a command.
    Edited,
    /// `db::reconcile` imported or forgot files after a scan.
    Reconciled,
    /// `retention` deleted rows to get back under the cap.
    Retention,
}

/// How a recording ended. `Refused` is not an error: the state machine declines
/// to record spectator sessions and reconnects to an already-recorded game, and
/// a client that cannot tell that from a crash will show the wrong thing.
// `Deserialize` too: WS3.4 reads these back off the pipe in the UI process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StopOutcome {
    /// Finalized, muxed and written.
    Clean,
    /// The recorder or the game went away mid-capture. Whatever was written
    /// before that point is still on disk.
    Crashed,
    /// Never started, and why.
    #[serde(rename_all = "camelCase")]
    Refused { reason: String },
}

/// Why the daemon is going away. The UI uses this to decide whether to say
/// anything: a quit the user asked for needs no announcement, an update install
/// does, and an error certainly does.
/// No producer until there is a daemon to shut down (WS3), and clippy runs
/// without `--all-targets`, so `-D warnings` would fail on it meanwhile.
#[cfg_attr(not(test), allow(dead_code))]
// `Deserialize` too: WS3.4 reads these back off the pipe in the UI process.
// `Copy` since WS3.3: the shutdown path passes one of these from the thread
// that decided to stop, through a channel, to the code that publishes it, and a
// fieldless three-variant enum should not need a clone at each step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShutdownReason {
    /// The user chose Quit.
    Quit,
    /// An update is being installed; the installer replaces the binary.
    Update,
    /// Something unrecoverable. The message is fit to show a user.
    Error,
}

/// One event's shape as *data*, for the generator — the event-half twin of
/// `core::dispatch::CommandSpec`.
///
/// The strings come from `stringify!`, so the table's spelling is the
/// contract's spelling. Every payload type is written as an absolute `crate::`
/// path for the same reason the command table's are: a generator reading this
/// has no module context to resolve a bare name against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventSpec {
    pub name: &'static str,
    pub topic: Topic,
    pub fields: &'static [EventField],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventField {
    pub name: &'static str,
    pub ty: &'static str,
}

/// Declares the event half once: the enum, its topic mapping, the name list and
/// the generator's manifest all come out of this table.
///
/// Each row is `Variant { field: Type, … } => Topic`. Adding a variant without
/// a topic is a syntax error, which is the property that makes this a contract
/// rather than two lists — the thing `every_command_round_trips` exists to
/// enforce for commands at runtime, enforced here at compile time instead.
macro_rules! contract_events {
    (
        $(
            $(#[$meta:meta])*
            $variant:ident {
                $( $(#[$fmeta:meta])* $field:ident : $ty:ty ),* $(,)?
            } => $topic:ident
        ),* $(,)?
    ) => {
        /// Everything the daemon pushes. One enum, internally tagged, so the
        /// wire carries `{"type":"stateChanged",…}` and a TypeScript client
        /// gets a discriminated union it can exhaustively switch on.
        ///
        /// One variant still has no producer. `SampleBatch` needs the
        /// 5-second batching window, which needs a *subscriber* to batch for;
        /// WS3.2 gave the rest one — `MatchSummaryPatched` and
        /// `DaemonShuttingDown` are published by the daemon, and `Lagged` by
        /// the broadcast when a session falls behind it. Declaring them ahead
        /// of their producers was the point: the contract is what the surface
        /// *is*, not what happens to be wired. Clippy runs without
        /// `--all-targets`, so `-D warnings` would fail on the last one
        /// meanwhile.
        // `Deserialize` because WS3.4 made this inbound as well: the UI reads
        // events off the pipe that the daemon wrote, so the same enum has to
        // cross in both directions.
        #[cfg_attr(not(test), allow(dead_code))]
        #[derive(Debug, Clone, Serialize, serde::Deserialize, ts_rs::TS)]
        #[serde(tag = "type", rename_all = "camelCase")]
        pub enum Event {
            $(
                $(#[$meta])*
                #[serde(rename_all = "camelCase")]
                $variant { $( $(#[$fmeta])* $field : $ty ),* },
            )*
        }

        /// `topic()` has no production caller yet — routing by topic needs a
        /// subscriber to route to, which is WS2.6's transport. Clippy runs
        /// without `--all-targets`, so `-D warnings` would fail on it.
        #[cfg_attr(not(test), allow(dead_code))]
        impl Event {
            /// Which topic this event is delivered on. Total by construction:
            /// the match is generated from the same table as the variants, so
            /// it cannot fall out of step with them.
            pub fn topic(&self) -> Topic {
                match self {
                    $( Event::$variant { .. } => Topic::$topic, )*
                }
            }
        }

        /// Every event name, in declaration order.
        ///
        /// These are the **Rust** variant names. The wire names are those
        /// camelCased by `rename_all`, and `wire_names_match_the_declaration`
        /// below ties the two together so the pair cannot drift silently.
        ///
        /// Nothing outside the tests calls this yet, and clippy runs without
        /// `--all-targets`, so in a shipped build it is genuinely dead code and
        /// `-D warnings` would fail on it — the same treatment, for the same
        /// reason, as `core::dispatch::contract_manifest`.
        #[cfg_attr(not(test), allow(dead_code))]
        pub fn event_names() -> &'static [&'static str] {
            &[ $( stringify!($variant), )* ]
        }

        /// The event surface as data. WS2.5's `gen-contract` is its first real
        /// consumer; the tests below are the only one today.
        #[cfg_attr(not(test), allow(dead_code))]
        pub fn event_manifest() -> &'static [EventSpec] {
            &[
                $(
                    EventSpec {
                        name: stringify!($variant),
                        topic: Topic::$topic,
                        fields: &[
                            $( EventField { name: stringify!($field), ty: stringify!($ty) }, )*
                        ],
                    },
                )*
            ]
        }
    };
}

contract_events! {
    /// Every `StateMachine::handle` that actually changes state. Not emitted
    /// for a handled event that left the state where it was — a client
    /// redrawing on those would redraw on every gameflow poll.
    StateChanged {
        state: crate::state_machine::machine::GameState,
        /// Epoch milliseconds at which this state was entered, so a client can
        /// render "recording for 4:12" without timing it itself and without
        /// drifting when the window was asleep.
        since_ms: i64,
    } => Recording,

    /// The client appeared, vanished, or said it was doing something else.
    ///
    /// `phase` is `None` exactly when `client_present` is false: with no client
    /// there is no phase, which is a different statement from `Phase::None`
    /// (a client sitting at the front page).
    LcuPhase {
        phase: Option<crate::lcu::gameflow::GameflowPhase>,
        client_present: bool,
    } => Lcu,

    /// `Recorder::start` returned `Ok`.
    RecordingStarted {
        /// `None` until finalize: the library row is written when the recording
        /// ends, so nothing has an id while it is still being captured. A
        /// client correlates on `file_stem` until `RecordingStopped` names the
        /// row.
        recording_id: Option<i64>,
        /// **The stem, not the path.** `Recorder::start` returns `Ok(())`; the
        /// file it actually wrote — extension and all, which depends on the
        /// backend — is only known when `stop` hands back a `RecordingOutput`.
        /// The stem is what capture was asked for, it is unique per recording
        /// (it carries `started_at_millis`), and it is a substring of the path
        /// the library row ends up with. Publishing a guessed path instead
        /// would be a value that is sometimes wrong.
        file_stem: String,
        started_at_ms: i64,
    } => Recording,

    /// Finalize completed, or capture ended without ever starting.
    RecordingStopped {
        recording_id: Option<i64>,
        outcome: crate::contract::events::StopOutcome,
    } => Recording,

    /// `MarkerTracker` produced one, already positioned against the video.
    MarkerAdded {
        recording_id: Option<i64>,
        marker: crate::state_machine::supervisor::SessionMarker,
    } => Recording,

    /// The 1 Hz advantage samples, batched.
    ///
    /// Batched rather than pushed individually because a 35-minute game
    /// produces about 2,000 of them, and 2,000 notifications is a frame-rate
    /// problem in the UI for data that is drawn as one line.
    SampleBatch {
        recording_id: Option<i64>,
        samples: Vec<crate::state_machine::supervisor::SessionSample>,
    } => Recording,

    /// A recording lost something to a failure, or never happened (#10):
    /// a source that should have opened and did not, one that stopped
    /// part-way, an early end, a start the backend refused, a stop that kept
    /// nothing. **Not** a source the preset names that was simply not there
    /// (Discord not running), which is not a failure (`own::problem`).
    ///
    /// The exception is `WaitingForWindow`: no recording and not a failure,
    /// once per wait for the game window, with no id.
    ///
    /// Once per recording, with everything it lost: after `RecordingStopped`
    /// for a finished one, carrying its id, and beside the crashed
    /// `RecordingStopped` with no id when there is no recording. The UI shows
    /// it as a dismissible strip; the finished row keeps the same list in its
    /// `diagnostics_json`, which is what the library shows afterwards.
    CaptureProblems {
        recording_id: Option<i64>,
        /// The Windows build it happened on, for the report the strip asks
        /// for. `None` off Windows, or if it could not be read.
        windows_build: Option<u32>,
        problems: Vec<crate::recorder::CaptureProblem>,
    } => Recording,

    /// A recording went from owing a step (the remux, the trim, the summary)
    /// to owing none (`crate::settle`), once, by the pass that settled it.
    ///
    /// **Never sent for** a row migrated as settled, an import, or a recording
    /// that the finalize or recovery wrote with nothing pending. A crash
    /// between the last state write and this event loses it, so a reader takes
    /// the states from the row at start and uses the event for what settles
    /// afterwards.
    RecordingSettled { recording_id: i64 } => Recording,

    /// The deferred LCU post-game patch landed on a row.
    MatchSummaryPatched { recording_id: i64 } => Library,

    /// Any row mutation, reconcile pass or retention run.
    LibraryChanged {
        reason: crate::contract::events::LibraryChangeReason,
    } => Library,

    /// One retention enforcement pass, whether or not it deleted anything.
    RetentionRan { deleted: Vec<i64>, freed_bytes: i64 } => Library,

    /// The update status transitioned. Named after Appendix B's variant; the
    /// payload is the same `UpdateStatus` the About block already renders.
    UpdateStatus {
        status: crate::update::UpdateStatus,
    } => Update,

    /// The device account changed: linked, unlinked (also by a `401`), or a
    /// sync read a different plan or usage. Also sent when Pause all or
    /// Resume all changes `uploads_paused`, which is not about the account;
    /// the name is kept so that no event is added. Never carries the token.
    CloudAccountChanged {
        status: crate::cloud::account::CloudStatus,
    } => Cloud,

    /// The attempt to link with a code moved on. Carries the user code while
    /// one waits, and never the device code or the token.
    CloudLinkChanged {
        link: crate::cloud::account::code::LinkState,
    } => Cloud,

    /// An upload row changed: its state, or why it waits. `state` is `None`
    /// when the row is gone. The reason it waits is not in the event; a client
    /// reads `upload_list`.
    UploadStateChanged {
        recording_id: i64,
        state: Option<crate::db::UploadState>,
        bytes_sent: i64,
        source_bytes: i64,
    } => Cloud,

    /// How far an upload has got: the parts that are finished, not the bytes
    /// of a part in flight. At most twice a second. The rate is over the last
    /// minute and the time remaining follows from it; either is `None` while
    /// there is too little to say.
    UploadProgress {
        recording_id: i64,
        bytes_sent: i64,
        source_bytes: i64,
        bytes_per_second: Option<i64>,
        seconds_remaining: Option<i64>,
    } => Cloud,

    /// Sent before the daemon starts tearing down, so a UI can say why it is
    /// about to lose its connection instead of reporting a dead pipe.
    DaemonShuttingDown {
        reason: crate::contract::events::ShutdownReason,
    } => Daemon,

    /// The client fell behind the broadcast buffer and events were dropped.
    /// The transport handles this by re-`hello`ing rather than showing it.
    Lagged { dropped: u32 } => Daemon,

    /// Someone asked for the window, from outside the window.
    ///
    /// The tray lives in the daemon since WS3.3, and its Open and Settings
    /// items have to reach a UI in another process. This is that reach: a UI
    /// that is connected shows itself, and if none is connected the daemon
    /// starts one instead (`daemon::pump`).
    ///
    /// **Not a command.** It is published to every subscriber rather than sent
    /// to one, because the daemon does not track which client is the main
    /// window, and a portal window receiving it and ignoring it costs nothing.
    ShowUi {
        /// The view to land on, in `router.ts`'s vocabulary, or `None` for
        /// wherever the window was. `Some("settings")` is the Settings item.
        view: Option<String>,
    } => Daemon,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::types::config;
    use crate::lcu::gameflow::GameflowPhase;
    use std::collections::BTreeSet;
    use ts_rs::TS;

    /// serde's `rename_all = "camelCase"` applied to a variant name, so the
    /// test can predict the wire tag from the Rust identifier.
    fn camel(pascal: &str) -> String {
        let mut chars = pascal.chars();
        match chars.next() {
            Some(first) => first.to_lowercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        }
    }

    /// The table is the contract, so its size is worth stating out loud: a
    /// variant appearing or disappearing should be a deliberate diff, not a
    /// silent one.
    ///
    /// **Nineteen, where the plan's Appendix B drafts twelve.** `ShowUi` is one
    /// addition, and it is one WS3.3 forced rather than one anybody wanted: the
    /// tray moved into the daemon, so Open and Settings have to reach a window
    /// in another process, and the pipe is the only channel between them.
    /// `CaptureProblems` is the other (#10): a capture failure has to reach the
    /// window as well as a toast, and no existing event carries one.
    /// `RecordingSettled` is the third: a recording owing nothing more is not
    /// any other event's meaning. Appendix B calls itself a draft; this is
    /// what it looks like to depart from it on purpose. The four cloud events
    /// (the account, the link attempt, a row's state, an upload's progress)
    /// are the last.
    #[test]
    fn the_event_surface_is_nineteen_variants() {
        assert_eq!(event_names().len(), 19);
        assert_eq!(event_manifest().len(), 19);
    }

    /// Two lists generated from one table cannot disagree — but they can both
    /// be wrong in the same way, so this checks they are the *same* list rather
    /// than merely the same length.
    #[test]
    fn the_manifest_and_the_name_list_describe_the_same_events() {
        let from_manifest: Vec<&str> = event_manifest().iter().map(|s| s.name).collect();
        assert_eq!(from_manifest, event_names());
    }

    #[test]
    fn every_event_name_is_unique() {
        let unique: BTreeSet<&&str> = event_names().iter().collect();
        assert_eq!(unique.len(), event_names().len(), "duplicate event name");
    }

    /// The generated `topic()` is total by construction; what this checks is
    /// that the table actually *uses* all six topics. A topic nothing is
    /// delivered on is a subscription a client can make and never hear from,
    /// which is worse than not offering it.
    #[test]
    fn every_topic_carries_at_least_one_event() {
        let used: BTreeSet<Topic> = event_manifest().iter().map(|s| s.topic).collect();
        for topic in [
            Topic::Recording,
            Topic::Lcu,
            Topic::Library,
            Topic::Update,
            Topic::Cloud,
            Topic::Daemon,
        ] {
            assert!(used.contains(&topic), "no event is delivered on {topic:?}");
        }
        assert_eq!(used.len(), 6);
    }

    /// `topic()` and the manifest are generated from one table, so this is
    /// really asserting the macro expands the two arms consistently — which is
    /// the whole reason the mapping is not hand-written.
    #[test]
    fn the_runtime_topic_matches_the_manifest() {
        let lagged = Event::Lagged { dropped: 3 };
        assert_eq!(lagged.topic(), Topic::Daemon);

        let spec = event_manifest()
            .iter()
            .find(|s| s.name == "Lagged")
            .expect("Lagged is declared");
        assert_eq!(spec.topic, lagged.topic());
    }

    /// The bridge between `event_names()` (Rust identifiers) and the wire.
    ///
    /// `event_names` cannot return camelCase — `macro_rules!` has no way to
    /// change the case of an identifier — so the two could drift if serde's
    /// `rename_all` were ever removed or changed. This makes that a test
    /// failure rather than a client that silently stops matching any event.
    #[test]
    fn wire_names_match_the_declaration() {
        let decl = <Event as TS>::decl(&config());
        for name in event_names() {
            let wire = camel(name);
            assert!(
                decl.contains(&format!(r#""{wire}""#)),
                "the TypeScript has no `\"{wire}\"` tag for {name}:\n{decl}"
            );
        }
    }

    /// A tagged enum must render as a union of objects, not a bare string
    /// union: every variant here carries a payload, and a client switching on
    /// `type` needs the payload to come with it.
    #[test]
    fn the_event_renders_as_a_discriminated_union() {
        let decl = <Event as TS>::decl(&config());
        assert!(decl.contains(r#""type""#), "the tag is missing:\n{decl}");
        assert!(decl.contains('|'), "not a union:\n{decl}");
        assert!(
            !decl.contains("bigint"),
            "JSON cannot carry a BigInt:\n{decl}"
        );
    }

    /// Q7, made executable. The LCU's own list is fourteen phases plus whatever
    /// a future client invents, and the event carries all of it — so a phase
    /// the state machine ignores still reaches a client that wants to show it.
    #[test]
    fn lcu_phase_carries_the_whole_enumeration_including_the_catch_all() {
        let decl = <GameflowPhase as TS>::decl(&config());
        for phase in [
            "None",
            "Lobby",
            "Matchmaking",
            "CheckedIntoTournament",
            "ReadyCheck",
            "ChampSelect",
            "GameStart",
            "FailedToLaunch",
            "InProgress",
            "Reconnect",
            "WaitingForStats",
            "PreEndOfGame",
            "EndOfGame",
            "TerminatedInError",
        ] {
            assert!(
                decl.contains(phase),
                "GameflowPhase lost `{phase}`:\n{decl}"
            );
        }
        assert!(
            decl.contains("Unknown"),
            "the catch-all is what keeps an unrecognised phase from being dropped:\n{decl}"
        );
    }

    /// `phase: None` and `Phase::None` are different statements and the enum
    /// has to keep them apart — "no client" versus "a client sitting at the
    /// front page". This is a compile-level assertion that the field is
    /// optional at all.
    #[test]
    fn no_client_is_distinct_from_the_none_phase() {
        let absent = Event::LcuPhase {
            phase: None,
            client_present: false,
        };
        let front_page = Event::LcuPhase {
            phase: Some(GameflowPhase::None),
            client_present: true,
        };
        let absent = serde_json::to_value(&absent).unwrap();
        let front_page = serde_json::to_value(&front_page).unwrap();
        assert_ne!(absent, front_page);
        assert_eq!(absent["phase"], serde_json::Value::Null);
        assert_eq!(front_page["phase"], serde_json::json!("None"));
    }

    /// The tag is what a client switches on, so its spelling is load-bearing in
    /// a way the rest of the payload is not.
    #[test]
    fn the_wire_shape_is_what_a_client_switches_on() {
        let event = Event::RetentionRan {
            deleted: vec![1, 2],
            freed_bytes: 4096,
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "retentionRan");
        assert_eq!(json["deleted"], serde_json::json!([1, 2]));
        assert_eq!(json["freedBytes"], 4096);
    }

    /// `Refused` carries a reason and the other two do not, which is the whole
    /// point of it being an enum rather than a boolean.
    #[test]
    fn a_refusal_is_not_a_crash() {
        let refused = serde_json::to_value(StopOutcome::Refused {
            reason: "spectator session".into(),
        })
        .unwrap();
        assert_eq!(refused["kind"], "refused");
        assert_eq!(refused["reason"], "spectator session");

        let crashed = serde_json::to_value(StopOutcome::Crashed).unwrap();
        assert_eq!(crashed["kind"], "crashed");
        assert!(crashed.get("reason").is_none());
    }

    /// The capture-problem event on the wire, as the strip reads it: tagged,
    /// camelCase, the problems as tagged objects, and the reason text as it
    /// came, newlines and markup characters included, for the UI to show as
    /// text.
    #[test]
    fn capture_problems_cross_as_tagged_data() {
        let event = Event::CaptureProblems {
            recording_id: Some(7),
            windows_build: Some(19_045),
            problems: vec![crate::recorder::CaptureProblem::SourceFailed {
                source: "game".into(),
                reason: "<b>refused</b> (0x80070005)".into(),
                explained: None,
            }],
        };
        assert_eq!(event.topic(), Topic::Recording);
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "captureProblems",
                "recordingId": 7,
                "windowsBuild": 19045,
                "problems": [{"kind": "sourceFailed", "source": "game", "reason": "<b>refused</b> (0x80070005)"}]
            })
        );
        let back: Event = serde_json::from_value(json).unwrap();
        assert!(matches!(
            back,
            Event::CaptureProblems {
                recording_id: Some(7),
                ..
            }
        ));
    }

    /// Payload types are spelled as absolute `crate::` paths so a generator
    /// with no module context can resolve them. Easy to violate by writing the
    /// short name the `use` above already provides.
    #[test]
    fn every_payload_type_is_an_absolute_path() {
        /// Everything that is not a project type, and so needs no path.
        const PRIMITIVE: &[&str] = &[
            "i64",
            "u32",
            "bool",
            "String",
            "f64",
            "Option<i64>",
            "Option<u32>",
            "Option<String>",
            "Vec<i64>",
        ];

        for spec in event_manifest() {
            for field in spec.fields {
                assert!(
                    PRIMITIVE.contains(&field.ty) || field.ty.contains("crate::"),
                    "{}.{} is `{}`; write it as an absolute crate:: path",
                    spec.name,
                    field.name,
                    field.ty
                );
            }
        }
    }

    /// What crosses the boundary for the cloud, field by field. Exact, not
    /// "contains": a field added to any of these, the token above all, fails
    /// here until it is added on purpose.
    #[test]
    fn the_cloud_payloads_have_exactly_these_fields() {
        use crate::cloud::account::{CloudPlan, CloudStatus, CloudUsage};
        use crate::cloud::queue::{UploadEntry, UploadWait};
        use crate::db::{Enqueued, UploadReason, UploadState, VodVisibility};
        use serde_json::{Value, json};

        fn exact(v: &Value, want: &[&str]) {
            let mut got: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            got.sort();
            let mut want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
            want.sort();
            assert_eq!(got, want, "{v}");
        }
        const STATUS: [&str; 7] = [
            "linked",
            "api_base",
            "display_name",
            "plan",
            "usage",
            "error",
            "uploads_paused",
        ];

        let plan = CloudPlan {
            id: "free".into(),
            status: "active".into(),
            quota_bytes: 1,
            max_vod_bytes: 1,
            retention_days: None,
            max_devices: 1,
        };
        let usage = CloudUsage {
            used_bytes: 1,
            reserved_bytes: 1,
            vod_count: 1,
        };
        let status = CloudStatus {
            linked: true,
            api_base: "https://api.example".into(),
            display_name: Some("Ada".into()),
            plan: Some(plan),
            usage: Some(usage),
            error: None,
            uploads_paused: false,
        };
        let status_json = serde_json::to_value(&status).unwrap();
        exact(&status_json, &STATUS);
        exact(
            &status_json["plan"],
            &[
                "id",
                "status",
                "quota_bytes",
                "max_vod_bytes",
                "retention_days",
                "max_devices",
            ],
        );
        exact(
            &status_json["usage"],
            &["used_bytes", "reserved_bytes", "vod_count"],
        );

        let policy = serde_json::to_value(crate::cloud::auto::CloudPolicy::default()).unwrap();
        exact(
            &policy,
            &[
                "trigger",
                "min_duration_s",
                "include_custom",
                "max_upload_kbps",
                "metered",
                "audio",
            ],
        );
        for t in [
            crate::cloud::auto::UploadTrigger::Off,
            crate::cloud::auto::UploadTrigger::Pinned,
            crate::cloud::auto::UploadTrigger::Ranked,
            crate::cloud::auto::UploadTrigger::Everything,
        ] {
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for (m, word) in [
            (crate::cloud::auto::MeteredChoice::Pause, "pause"),
            (crate::cloud::auto::MeteredChoice::Upload, "upload"),
        ] {
            assert_eq!(serde_json::to_value(m).unwrap(), word);
            assert_eq!(m.as_str(), word);
        }
        for (m, word) in [
            (crate::cloud::auto::AudioChoice::Mix, "mix"),
            (crate::cloud::auto::AudioChoice::Game, "game"),
            (crate::cloud::auto::AudioChoice::All, "all"),
        ] {
            assert_eq!(serde_json::to_value(m).unwrap(), word);
            assert_eq!(m.as_str(), word);
        }

        let account = serde_json::to_value(Event::CloudAccountChanged { status }).unwrap();
        exact(&account, &["type", "status"]);
        assert_eq!(account["type"], "cloudAccountChanged");
        exact(&account["status"], &STATUS);

        use crate::cloud::account::code::LinkState;
        let waiting = LinkState::Waiting {
            user_code: "ABCD-1234".into(),
            address: Some("https://kagerec.gg/link?code=ABCD-1234".into()),
            shown: Some("kagerec.gg/link".into()),
            expires_at: 1,
            device_name: "PC".into(),
            unreachable: false,
        };
        let links: [(LinkState, &[&str]); 12] = [
            (LinkState::Idle, &["kind"]),
            (LinkState::Asking, &["kind"]),
            (
                waiting,
                &[
                    "kind",
                    "userCode",
                    "address",
                    "shown",
                    "expiresAt",
                    "deviceName",
                    "unreachable",
                ],
            ),
            (LinkState::Finishing, &["kind"]),
            (LinkState::Linked, &["kind"]),
            (LinkState::Expired { early: true }, &["kind", "early"]),
            (LinkState::TooManyDevices, &["kind"]),
            (LinkState::ClientTooOld, &["kind"]),
            (LinkState::NotAvailable, &["kind"]),
            (LinkState::Unreachable, &["kind"]),
            (LinkState::LeftOnAccount, &["kind"]),
            (
                LinkState::Failed {
                    message: "no".into(),
                },
                &["kind", "message"],
            ),
        ];
        for (link, fields) in links {
            let event = serde_json::to_value(Event::CloudLinkChanged { link }).unwrap();
            exact(&event, &["type", "link"]);
            assert_eq!(event["type"], "cloudLinkChanged");
            exact(&event["link"], fields);
            let text = event.to_string();
            assert!(
                !text.contains("deviceCode") && !text.contains("\"token"),
                "{text}"
            );
        }

        let changed = serde_json::to_value(Event::UploadStateChanged {
            recording_id: 1,
            state: Some(UploadState::OverQuota),
            bytes_sent: 2,
            source_bytes: 3,
        })
        .unwrap();
        exact(
            &changed,
            &["type", "recordingId", "state", "bytesSent", "sourceBytes"],
        );
        assert_eq!(changed["state"], "over_quota");
        let gone = serde_json::to_value(Event::UploadStateChanged {
            recording_id: 1,
            state: None,
            bytes_sent: 0,
            source_bytes: 0,
        })
        .unwrap();
        assert_eq!(gone["state"], Value::Null);

        let progress = serde_json::to_value(Event::UploadProgress {
            recording_id: 1,
            bytes_sent: 2,
            source_bytes: 3,
            bytes_per_second: Some(4),
            seconds_remaining: None,
        })
        .unwrap();
        exact(
            &progress,
            &[
                "type",
                "recordingId",
                "bytesSent",
                "sourceBytes",
                "bytesPerSecond",
                "secondsRemaining",
            ],
        );

        let entry = UploadEntry {
            recording_id: 1,
            state: UploadState::Queued,
            reason: UploadReason::Auto,
            queued_at: 2,
            source_bytes: 3,
            bytes_sent: 4,
            attempts: 5,
            next_attempt_at: None,
            last_error: None,
            waiting: Some(UploadWait::Game),
            visibility: Some(VodVisibility::Unlisted),
            vod_url: Some("https://kagerec.gg/vod/V".into()),
        };
        let entry_json = serde_json::to_value(&entry).unwrap();
        exact(
            &entry_json,
            &[
                "recordingId",
                "state",
                "reason",
                "queuedAt",
                "sourceBytes",
                "bytesSent",
                "attempts",
                "nextAttemptAt",
                "lastError",
                "waiting",
                "visibility",
                "vodUrl",
            ],
        );
        assert_eq!(entry_json["visibility"], json!("unlisted"));

        let waits = [
            (UploadWait::ClientTooOld, json!({"kind": "clientTooOld"})),
            (UploadWait::Unlinked, json!({"kind": "unlinked"})),
            (UploadWait::PausedByUser, json!({"kind": "pausedByUser"})),
            (UploadWait::Metered, json!({"kind": "metered"})),
            (UploadWait::Game, json!({"kind": "game"})),
            (UploadWait::NotSettled, json!({"kind": "notSettled"})),
            (UploadWait::NoDiskSpace, json!({"kind": "noDiskSpace"})),
            (
                UploadWait::Backoff { until: 9 },
                json!({"kind": "backoff", "until": 9}),
            ),
            (
                UploadWait::Behind { recording_id: 7 },
                json!({"kind": "behind", "recordingId": 7}),
            ),
            (UploadWait::ReadOnly, json!({"kind": "readOnly"})),
            (
                UploadWait::AddressChanged,
                json!({"kind": "addressChanged"}),
            ),
        ];
        for (wait, want) in waits {
            assert_eq!(serde_json::to_value(&wait).unwrap(), want);
            let back: UploadWait = serde_json::from_value(want).unwrap();
            assert_eq!(back, wait);
        }

        assert_eq!(serde_json::to_value(Enqueued::New).unwrap(), "new");
        assert_eq!(
            serde_json::to_value(Enqueued::Requeued).unwrap(),
            "requeued"
        );
        assert_eq!(
            serde_json::to_value(Enqueued::AlreadyQueued).unwrap(),
            "alreadyQueued"
        );
        assert_eq!(
            serde_json::to_value(UploadReason::Manual).unwrap(),
            "manual"
        );
        assert_eq!(serde_json::to_value(UploadReason::Auto).unwrap(), "auto");

        // The window reads what the daemon wrote.
        for event in [&account, &changed, &gone, &progress] {
            let back: Event = serde_json::from_value(event.clone()).unwrap();
            assert_eq!(&serde_json::to_value(&back).unwrap(), event);
        }
        // Nothing carries a token, as a key or a value.
        for text in [
            account.to_string(),
            changed.to_string(),
            progress.to_string(),
            entry_json.to_string(),
        ] {
            assert!(!text.to_lowercase().contains("token"), "{text}");
        }
    }
}
