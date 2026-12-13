//! The I/O half of settling: runs what [`super::next`] decides.
//!
//! A pass takes one recording through its pending steps, in order, and
//! records each result as it goes. It never waits for a client: the summary
//! gets one attempt after the game (the finalize's own request, on its retry
//! schedule) and is recorded as it stands. What arrives later is the connect
//! sweep's (`match_summary::resume_pending`).
//!
//! Nothing here holds a lock across an await, a file operation or a database
//! call, and everything is spawned through the runtime handle taken at
//! construction, never `tokio::spawn`: a finalize is not always on the runtime
//! (the one a lost capture triggers runs on a plain thread, where
//! `tokio::spawn` panics for want of a runtime, under the recorder lock).

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use tokio::runtime::Handle;

use super::{Facts, Next, Step, StepState};
use crate::contract::events::{Event, LibraryChangeReason};
use crate::db::Db;
use crate::lcu::LockfileInfo;
use crate::match_summary::{self, SummaryRequest};
use crate::trim::{self, Trimmed};
use crate::{debug, info, warn};

/// Where events go. A closure so a test can collect them.
pub type Publisher = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Settler {
    db: Arc<Db>,
    publish: Publisher,
    ffmpeg: Option<PathBuf>,
    runtime: Handle,
    /// Told which recordings had a scoreboard or gold curve rewritten after
    /// the fact, for the cloud's review data. Set once by the daemon.
    on_review_data_changed: OnceLock<ReviewChanged>,
}

/// See [`Settler::set_on_review_data_changed`].
pub type ReviewChanged = Box<dyn Fn(Vec<i64>) + Send + Sync>;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Settler {
    pub fn new(
        db: Arc<Db>,
        publish: Publisher,
        ffmpeg: Option<PathBuf>,
        runtime: Handle,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            publish,
            ffmpeg,
            runtime,
            on_review_data_changed: OnceLock::new(),
        })
    }

    /// Where `client_connected` reports the recordings whose review data it
    /// rewrote. Set once; a second call is ignored.
    pub fn set_on_review_data_changed(&self, hook: ReviewChanged) {
        let _ = self.on_review_data_changed.set(hook);
    }

    fn review_data_changed(&self, ids: Vec<i64>) {
        if let Some(hook) = self.on_review_data_changed.get()
            && !ids.is_empty()
        {
            hook(ids);
        }
    }

    /// A recording was just written. Returns immediately.
    pub fn finalized(self: &Arc<Self>, recording_id: i64, summary: Option<SummaryRequest>) {
        let settler = Arc::clone(self);
        self.runtime
            .spawn(async move { settler.settle(recording_id, summary).await });
    }

    /// Settles every finished recording that still owes a step, one task each.
    /// Returns how many it started.
    pub fn pick_up_at_start(self: &Arc<Self>) -> usize {
        let ids = match self.db.unsettled_recordings() {
            Ok(ids) => ids,
            Err(e) => {
                warn!("settle", "could not look for unsettled recordings: {e}");
                return 0;
            }
        };
        for id in &ids {
            self.finalized(*id, None);
        }
        ids.len()
    }

    /// A client became reachable: finishes the patches an app exit
    /// interrupted, then the catch-up for recordings from before the document
    /// archive. Returns immediately.
    ///
    /// The gold curve in particular is written by the deferred patch and by
    /// nothing else, so without the sweep a quit inside its one-minute window
    /// loses it for good.
    pub fn client_connected(
        self: &Arc<Self>,
        lockfile: LockfileInfo,
        is_quiet: impl Fn() -> bool + Send + 'static,
    ) {
        let settler = Arc::clone(self);
        self.runtime.spawn(async move {
            let resumed = match_summary::resume_pending(&settler.db, &lockfile, now_ms()).await;
            if !resumed.is_empty() {
                settler.review_data_changed(resumed);
                (settler.publish)(Event::LibraryChanged {
                    reason: LibraryChangeReason::Edited,
                });
            }
            // Then the recordings from before the document archive (#349),
            // fetched a few seconds apart, and only while no game is on: the
            // same rule the updater uses. It stops the moment one starts, and
            // the next connect picks it up.
            let changed = crate::catch_up::run(
                &settler.db,
                &lockfile,
                is_quiet,
                env!("CARGO_PKG_VERSION"),
                now_ms,
            )
            .await;
            settler.review_data_changed(changed.scoreboards);
            if changed.changed > 0 {
                (settler.publish)(Event::LibraryChanged {
                    reason: LibraryChangeReason::Edited,
                });
            }
        });
    }

    /// One pass over one recording. `live` is the finalize's own request for
    /// the summary, when it had one.
    ///
    /// Publishes `RecordingSettled` when this pass took the recording from
    /// owing a step to owing none, and never otherwise. A state that cannot be
    /// written ends the pass without publishing, leaving the row pending for
    /// the next start.
    pub async fn settle(&self, id: i64, mut live: Option<SummaryRequest>) {
        let facts = Facts {
            ffmpeg: self.ffmpeg.is_some(),
        };
        let mut did_work = false;
        loop {
            let row = match self.db.settle_row(id) {
                Ok(Some(row)) => row,
                // Deleted meanwhile, by retention or the user.
                Ok(None) => return,
                Err(e) => return warn!("settle", "could not read recording {id}: {e}"),
            };
            let (step, state) = match super::next(&row.states, &facts) {
                Next::Settled => {
                    if did_work {
                        (self.publish)(Event::RecordingSettled { recording_id: id });
                    }
                    return;
                }
                Next::Record(step, state) => (step, state),
                Next::Run(Step::Remux) => (Step::Remux, self.run_remux(&row).await),
                Next::Run(Step::Trim) => (Step::Trim, self.run_trim(id).await),
                Next::Run(Step::Summary) => match self.run_summary(id, live.take()).await {
                    Some(state) => (Step::Summary, state),
                    None => return,
                },
            };
            did_work = true;
            if let Err(e) = self.db.record_settle_step(id, step, state) {
                return warn!(
                    "settle",
                    "could not record {step:?} for recording {id}: {e}"
                );
            }
            if step.replaces_file() {
                // The card's length and size may have changed, and the window
                // is waiting on this state to open the file. Sent whatever the
                // outcome, after the state is stored.
                (self.publish)(Event::LibraryChanged {
                    reason: LibraryChangeReason::Finalized,
                });
            }
        }
    }

    /// Only reached for a row set to pending by hand: the remux is recorded
    /// where it runs and is never pending otherwise.
    async fn run_remux(&self, row: &crate::db::SettleRow) -> StepState {
        let Some(ffmpeg) = self.ffmpeg.clone() else {
            return StepState::Failed;
        };
        let path = PathBuf::from(&row.path);
        let tracks = trim::audio_track_count(row.audio_tracks_json.as_deref());
        let result = self
            .runtime
            .spawn_blocking(move || crate::recorder::remux::remux_faststart(&ffmpeg, &path, tracks))
            .await
            .unwrap_or_else(|e| Err(format!("the remux task failed: {e}")));
        if let Err(e) = &result {
            warn!("settle", "faststart remux of {} failed: {e}", row.path);
        }
        super::remux_result(Some(&result))
    }

    async fn run_trim(&self, id: i64) -> StepState {
        let Some(ffmpeg) = self.ffmpeg.clone() else {
            return StepState::Failed;
        };
        let db = Arc::clone(&self.db);
        let result = self
            .runtime
            .spawn_blocking(move || trim::trim_recording(&db, &ffmpeg, id))
            .await
            .unwrap_or_else(|e| Err(format!("the trim task failed: {e}")));
        match &result {
            Ok(Trimmed::Cut(report)) => {
                // `head_removed_s` is a *measured* difference rather than a
                // decision, so a recording that began at or after the game
                // reports a few hundredths of a second instead of a clean
                // zero. Nothing was cut from the front in that case, and
                // `-0.0s loading screen` reads as a fault in a log that is
                // scanned for faults, so the two cases are said differently
                // (trim.rs's header has the reasoning).
                let head = if report.head_removed_s > 0.05 {
                    format!("{:.1}s loading screen", report.head_removed_s)
                } else {
                    "no loading screen".to_string()
                };
                info!(
                    "trim",
                    "cut {:.1}s off recording {id} ({head}, {:.1}s post-game)",
                    report.removed_s,
                    report.tail_removed_s
                );
            }
            // The ordinary "nothing to cut", which is what a reconnect and a
            // client that reported the game late look like.
            Ok(Trimmed::NothingToCut(why)) => debug!("trim", "no trim for recording {id}: {why}"),
            Err(e) => warn!("trim", "could not trim recording {id}: {e}"),
        }
        super::trim_result(&result)
    }

    /// `None` when the row could not be read, which ends the pass.
    async fn run_summary(&self, id: i64, request: Option<SummaryRequest>) -> Option<StepState> {
        // With the finalize's request, the patch on its schedule. Without one
        // (the start pickup, or a finalize with no client) nothing is asked:
        // the state is what the row already holds.
        if let Some(request) = request
            && match_summary::patch(&self.db, &request).await
        {
            // Nothing else will say so: the row changed minutes after the
            // library last looked at it.
            (self.publish)(Event::MatchSummaryPatched { recording_id: id });
        }
        match self.db.summary_complete(id) {
            Ok(complete) => Some(super::summary_result(complete)),
            Err(e) => {
                warn!("settle", "could not read recording {id}'s summary: {e}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewRecording;
    use crate::settle::States;
    use std::sync::Mutex;

    fn collector() -> (Publisher, Arc<Mutex<Vec<Event>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        (Arc::new(move |e| sink.lock().unwrap().push(e)), seen)
    }

    fn settled_ids(seen: &Mutex<Vec<Event>>) -> Vec<i64> {
        seen.lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                Event::RecordingSettled { recording_id } => Some(*recording_id),
                _ => None,
            })
            .collect()
    }

    fn row(db: &Db, path: &str, started_at: i64, states: States) -> i64 {
        let id = db
            .insert_recording(&NewRecording {
                path: path.into(),
                started_at,
                game_id: Some(7),
                finished_at: Some(1),
                ..Default::default()
            })
            .unwrap();
        for (step, state) in [
            (Step::Remux, states.remux),
            (Step::Trim, states.trim),
            (Step::Summary, states.summary),
        ] {
            db.record_settle_step(id, step, state).unwrap();
        }
        id
    }

    fn owing(remux: StepState, trim: StepState, summary: StepState) -> States {
        States {
            remux,
            trim,
            summary,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_pass_with_no_ffmpeg_and_no_request_ends_and_publishes_once() {
        let db = Arc::new(Db::open_temporary().unwrap());
        let id = row(
            &db,
            "/a.mp4",
            1,
            owing(StepState::Done, StepState::Pending, StepState::Pending),
        );
        let (publish, seen) = collector();
        let settler = Settler::new(Arc::clone(&db), publish, None, Handle::current());

        settler.settle(id, None).await;

        let states = db.settle_row(id).unwrap().unwrap().states;
        assert_eq!(states.trim, StepState::Failed, "no ffmpeg to cut with");
        assert_eq!(
            states.summary,
            StepState::Failed,
            "no request and no summary on the row"
        );
        assert_eq!(settled_ids(&seen), vec![id]);
        assert!(db.unsettled_recordings().unwrap().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_library_changes_once_the_trim_state_is_stored_and_before_the_settle() {
        let db = Arc::new(Db::open_temporary().unwrap());
        let id = row(
            &db,
            "/a.mp4",
            1,
            owing(StepState::Done, StepState::Pending, StepState::Pending),
        );
        let seen = Arc::new(Mutex::new(Vec::<Event>::new()));
        let trim_when_changed = Arc::new(Mutex::new(Vec::new()));
        let publish: Publisher = {
            let (db, seen, trim_when_changed) = (
                Arc::clone(&db),
                Arc::clone(&seen),
                Arc::clone(&trim_when_changed),
            );
            Arc::new(move |e| {
                if matches!(e, Event::LibraryChanged { .. }) {
                    let trim = db.settle_row(id).unwrap().unwrap().states.trim;
                    trim_when_changed.lock().unwrap().push(trim);
                }
                seen.lock().unwrap().push(e);
            })
        };
        let settler = Settler::new(Arc::clone(&db), publish, None, Handle::current());

        settler.settle(id, None).await;

        let events = seen.lock().unwrap();
        let changed = events
            .iter()
            .position(|e| matches!(e, Event::LibraryChanged { .. }))
            .expect("a library change");
        let settled = events
            .iter()
            .position(|e| matches!(e, Event::RecordingSettled { .. }))
            .expect("a settle");
        assert!(changed < settled);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, Event::LibraryChanged { .. }))
                .count(),
            1
        );
        assert_eq!(
            *trim_when_changed.lock().unwrap(),
            vec![StepState::Failed],
            "the state is stored before the window is told"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_summary_only_pass_does_not_change_the_library() {
        let db = Arc::new(Db::open_temporary().unwrap());
        let id = row(
            &db,
            "/a.mp4",
            1,
            owing(StepState::Done, StepState::NotNeeded, StepState::Pending),
        );
        let (publish, seen) = collector();
        let settler = Settler::new(Arc::clone(&db), publish, None, Handle::current());

        settler.settle(id, None).await;

        assert!(
            !seen
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, Event::LibraryChanged { .. }))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_complete_summary_is_recorded_as_done() {
        let db = Arc::new(Db::open_temporary().unwrap());
        let id = row(
            &db,
            "/a.mp4",
            1,
            owing(StepState::Done, StepState::NotNeeded, StepState::Pending),
        );
        db.update_match_metadata(
            id,
            &crate::db::MatchMetadata {
                patch: Some("14.1".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let (publish, seen) = collector();
        let settler = Settler::new(Arc::clone(&db), publish, None, Handle::current());

        settler.settle(id, None).await;

        assert_eq!(
            db.settle_row(id).unwrap().unwrap().states.summary,
            StepState::Done
        );
        assert_eq!(settled_ids(&seen), vec![id]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_pass_over_a_settled_recording_publishes_nothing() {
        let db = Arc::new(Db::open_temporary().unwrap());
        let id = row(&db, "/a.mp4", 1, States::SETTLED);
        let (publish, seen) = collector();
        let settler = Settler::new(Arc::clone(&db), publish, None, Handle::current());

        settler.settle(id, None).await;
        settler.settle(id + 100, None).await;

        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_start_pickup_settles_every_unsettled_recording_once_each() {
        let db = Arc::new(Db::open_temporary().unwrap());
        let owed = owing(
            StepState::NotNeeded,
            StepState::NotNeeded,
            StepState::Pending,
        );
        let a = row(&db, "/a.mp4", 1, owed);
        let b = row(&db, "/b.mp4", 2, owed);
        let _settled = row(&db, "/c.mp4", 3, States::SETTLED);
        let (publish, seen) = collector();
        let settler = Settler::new(Arc::clone(&db), publish, None, Handle::current());

        assert_eq!(settler.pick_up_at_start(), 2);
        for _ in 0..200 {
            if settled_ids(&seen).len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let mut ids = settled_ids(&seen);
        ids.sort();
        assert_eq!(ids, vec![a, b]);
        assert_eq!(settler.pick_up_at_start(), 0, "nothing is left to pick up");
    }

    /// The remux is never pending in practice, but the arm is there, so a row
    /// set to pending by hand comes out faststart and `done`.
    #[tokio::test(flavor = "current_thread")]
    async fn a_remux_set_to_pending_by_hand_comes_out_faststart_and_done() {
        use crate::recorder::remux::fixtures;
        let Some(ffmpeg) = fixtures::ffmpeg() else {
            eprintln!("skipping: no ffmpeg on PATH");
            return;
        };
        let dir = fixtures::dir("settle-remux");
        let file = dir.join("game.mp4");
        if fixtures::fragmented(&ffmpeg, &file, 2).is_none() {
            return;
        }
        let db = Arc::new(Db::open_temporary().unwrap());
        let id = row(
            &db,
            &file.display().to_string(),
            1,
            owing(
                StepState::Pending,
                StepState::NotNeeded,
                StepState::NotNeeded,
            ),
        );
        let (publish, seen) = collector();
        let settler = Settler::new(Arc::clone(&db), publish, Some(ffmpeg), Handle::current());

        settler.settle(id, None).await;

        let after = fixtures::summary(&file);
        assert!(!after.mvex && after.moov_offset < after.first_mdat_offset);
        assert_eq!(
            db.settle_row(id).unwrap().unwrap().states.remux,
            StepState::Done
        );
        assert_eq!(settled_ids(&seen), vec![id]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
