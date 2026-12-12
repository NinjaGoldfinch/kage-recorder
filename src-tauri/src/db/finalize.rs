//! The one write that finishes a recording.
//!
//! The decision of what to write is `state_machine::finalize::decide`, which
//! is pure. This is the thin side of it: the row, its markers and samples and
//! its game, in a single transaction on the writer connection.

use super::markers_samples::{
    delete_markers_in, delete_samples_in, insert_markers_in, insert_samples_in,
};
use super::recordings::{finish_recording_in, insert_recording_in};
use super::review::{self, GameFacts};
use super::settle_states::set_settle_states_in;
use super::{Db, DbError, NewMarker, NewRecording, NewSample};

/// Everything the finalize writes, owned so the decision can hand it over.
#[derive(Debug, Clone)]
pub struct Finalize {
    /// The row opened when recording started. `Some` finishes that row **by
    /// id**; `None` upserts by `row.path`.
    pub opened: Option<i64>,
    /// The game opened beside it. `None` makes the game from the recording.
    pub game_id: Option<i64>,
    pub row: NewRecording,
    pub markers: Vec<NewMarker>,
    pub samples: Vec<NewSample>,
    /// `recording_id` is filled in from the row that gets written.
    pub facts: GameFacts,
    /// What the recording still owes, written with the row.
    pub settle: crate::settle::States,
}

impl Db {
    /// Finishes a recording: its row, markers, samples and game, in **one
    /// transaction**, and returns the row's id.
    ///
    /// The row is written **by id** when the session opened one, because the
    /// path a recording starts with is only a prediction of the one it ends
    /// with; **by path** (an upsert) when it did not. The markers and samples
    /// are deleted and re-inserted rather than appended: those written during
    /// the game were resolved against the alignment known then, and these are
    /// resolved against the one the whole game proved. The game is made from
    /// the recording if the start never opened one, then completed.
    ///
    /// **A failure part-way rolls back all of it.** An opened row stays
    /// unfinished, and so hidden, with the markers and samples written during
    /// the game, which `reconcile::recover_unfinished` finishes at the next
    /// start. A recording written by path leaves no row at all. Nothing here
    /// touches the file.
    pub fn finalize_recording(&self, f: &Finalize) -> Result<i64, DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        let id = match f.opened {
            Some(id) => {
                finish_recording_in(&tx, id, &f.row)?;
                id
            }
            None => insert_recording_in(&tx, &f.row)?,
        };
        set_settle_states_in(&tx, id, &f.settle)?;
        delete_markers_in(&tx, id)?;
        insert_markers_in(&tx, id, &f.markers)?;
        delete_samples_in(&tx, id)?;
        insert_samples_in(&tx, id, &f.samples)?;
        let game = match f.game_id {
            Some(game) => game,
            None => review::ensure_game_in(&tx, id)?,
        };
        review::finish_game_in(
            &tx,
            game,
            &GameFacts {
                recording_id: Some(id),
                ..f.facts.clone()
            },
        )?;
        tx.commit()?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::LiveMatch;
    use crate::db::reconcile;
    use crate::settle::{States, StepState};

    fn marker(video: f64) -> NewMarker {
        NewMarker {
            game_time_s: video,
            video_time_s: video,
            kind: "kill".into(),
            payload_json: "{}".into(),
        }
    }

    fn sample(video: f64) -> NewSample {
        NewSample {
            game_time_s: video,
            video_time_s: video,
            our_gold: Some(500.0),
            ..Default::default()
        }
    }

    fn finalize(path: &str, opened: Option<i64>, game_id: Option<i64>) -> Finalize {
        Finalize {
            opened,
            game_id,
            row: NewRecording {
                path: path.into(),
                started_at: 1_000,
                duration_s: Some(60.0),
                champion: Some("Ahri".into()),
                size_bytes: 77,
                finished_at: Some(70_000),
                ..Default::default()
            },
            markers: vec![marker(20.0), marker(30.0)],
            samples: vec![sample(20.0), sample(30.0), sample(40.0)],
            facts: GameFacts {
                champion: Some("Ahri".into()),
                ended_at: Some(61_000),
                ..Default::default()
            },
            settle: States {
                remux: StepState::Done,
                trim: StepState::Pending,
                summary: StepState::Pending,
            },
        }
    }

    fn ended_at(db: &Db, game: i64) -> Option<i64> {
        db.pool
            .read()
            .query_row("SELECT ended_at FROM games WHERE id = ?1", [game], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn refuse_samples(db: &Db) {
        db.pool
            .write()
            .execute_batch(
                "CREATE TRIGGER no_samples BEFORE INSERT ON samples
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
    }

    #[test]
    fn by_id_it_finishes_the_opened_row_and_replaces_what_the_game_wrote() {
        let db = Db::open_temporary().unwrap();
        let id = db.begin_recording("expected.mp4", 1_000, None).unwrap();
        let game = db.start_game(Some(id), 1_000).unwrap();
        db.insert_markers(id, &[marker(1.0)]).unwrap();
        db.insert_samples(id, &[sample(1.0)]).unwrap();

        let written = db
            .finalize_recording(&finalize("actual.mp4", Some(id), Some(game)))
            .unwrap();

        assert_eq!(written, id);
        let rows = db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].id, rows[0].path.as_str()), (id, "actual.mp4"));
        let markers: Vec<f64> = db
            .get_markers(id)
            .unwrap()
            .iter()
            .map(|m| m.video_time_s)
            .collect();
        assert_eq!(markers, [20.0, 30.0], "replaced, not appended to");
        assert_eq!(db.get_samples(id).unwrap().len(), 3);
        assert_eq!(ended_at(&db, game), Some(61_000));
    }

    fn settle_of(db: &Db, id: i64) -> States {
        db.settle_row(id).unwrap().unwrap().states
    }

    #[test]
    fn the_settle_states_are_written_with_the_row() {
        let db = Db::open_temporary().unwrap();
        let id = db.begin_recording("expected.mp4", 1_000, None).unwrap();
        assert_eq!(
            settle_of(&db, id),
            States::SETTLED,
            "an open row owes nothing yet"
        );

        db.finalize_recording(&finalize("actual.mp4", Some(id), None))
            .unwrap();

        assert_eq!(
            settle_of(&db, id),
            States {
                remux: StepState::Done,
                trim: StepState::Pending,
                summary: StepState::Pending
            }
        );
        assert_eq!(db.unsettled_recordings().unwrap(), vec![id]);
    }

    #[test]
    fn the_settle_states_roll_back_with_the_finalize() {
        let db = Db::open_temporary().unwrap();
        let id = db.begin_recording("expected.mp4", 1_000, None).unwrap();
        refuse_samples(&db);

        assert!(
            db.finalize_recording(&finalize("actual.mp4", Some(id), None))
                .is_err()
        );

        assert_eq!(settle_of(&db, id), States::SETTLED);
        assert!(
            db.unsettled_recordings().unwrap().is_empty(),
            "and it is unfinished anyway"
        );
    }

    #[test]
    fn by_path_it_inserts_the_row_and_makes_and_completes_its_game() {
        let db = Db::open_temporary().unwrap();

        let id = db
            .finalize_recording(&finalize("only.mp4", None, None))
            .unwrap();

        assert_eq!(db.list_recordings().unwrap()[0].id, id);
        assert_eq!(db.get_markers(id).unwrap().len(), 2);
        let game: i64 = db
            .pool
            .read()
            .query_row("SELECT id FROM games WHERE recording_id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(ended_at(&db, game), Some(61_000));
    }

    #[test]
    fn a_failure_part_way_leaves_the_opened_row_for_recovery() {
        let db = Db::open_temporary().unwrap();
        let dir = std::env::temp_dir().join(format!("kage-finalize-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("game.mp4").display().to_string();
        std::fs::write(&path, "partial but playable").unwrap();
        let id = db.begin_recording(&path, 1_000, None).unwrap();
        let game = db.start_game(Some(id), 1_000).unwrap();
        db.insert_markers(id, &[marker(1.0)]).unwrap();
        db.insert_samples(id, &[sample(2.0)]).unwrap();
        db.update_live_summary(
            id,
            &LiveMatch {
                champion: Some("Ahri".into()),
                ..Default::default()
            },
        )
        .unwrap();
        refuse_samples(&db);

        assert!(
            db.finalize_recording(&finalize(&path, Some(id), Some(game)))
                .is_err()
        );

        assert!(db.list_recordings().unwrap().is_empty(), "still hidden");
        let unfinished = db.unfinished_recordings().unwrap();
        assert_eq!(unfinished.len(), 1);
        assert_eq!(unfinished[0].id, id);
        assert_eq!(unfinished[0].duration_s, None, "the row was not finished");
        assert_eq!(
            db.get_markers(id).unwrap().len(),
            1,
            "the live marker is as it was"
        );
        assert_eq!(
            db.get_samples(id).unwrap().len(),
            1,
            "the live sample is as it was"
        );
        assert_eq!(ended_at(&db, game), None);

        // What the next start gives back.
        db.pool
            .write()
            .execute_batch("DROP TRIGGER no_samples")
            .unwrap();
        let report = reconcile::recover_unfinished(&db, None).unwrap();
        assert_eq!(report.recovered, 1);
        let rows = db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id, "the same row");
        assert_eq!(
            rows[0].champion.as_deref(),
            Some("Ahri"),
            "the live summary"
        );
        assert_eq!(rows[0].diagnostics_json, None);
        let markers = db.get_markers(id).unwrap();
        assert_eq!((markers.len(), markers[0].video_time_s), (1, 1.0));
        let samples = db.get_samples(id).unwrap();
        assert_eq!((samples.len(), samples[0].video_time_s), (1, 2.0));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_failure_part_way_by_path_leaves_no_row() {
        let db = Db::open_temporary().unwrap();
        refuse_samples(&db);

        assert!(
            db.finalize_recording(&finalize("only.mp4", None, None))
                .is_err()
        );

        assert!(db.list_recordings().unwrap().is_empty());
        assert!(db.unfinished_recordings().unwrap().is_empty());
        let games: i64 = db
            .pool
            .read()
            .query_row("SELECT COUNT(*) FROM games", [], |r| r.get(0))
            .unwrap();
        assert_eq!(games, 0);
    }
}
