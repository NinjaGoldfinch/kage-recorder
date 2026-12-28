use super::settings::AUDIO_PRESET_KEY;
use super::settle_states::set_settle_states_in;
use super::*;
use crate::recorder::audio::AudioPreset;

/// A database written by a *newer* build must be refused with a
/// diagnosable error rather than the library's opaque
/// `DatabaseTooFarAhead`. This is reachable just by switching to an
/// older branch, and before it was handled it aborted the whole app
/// from inside Tauri's setup hook.
#[test]
fn refuses_a_schema_from_a_newer_build() {
    let mut conn = Connection::open_in_memory().unwrap();
    Db::init(&mut conn).unwrap();

    let (_, expected) = &*MIGRATIONS;
    let ahead = *expected + 1;
    conn.pragma_update(None, "user_version", ahead).unwrap();

    match Db::init(&mut conn) {
        Err(DbError::SchemaTooNew {
            found,
            expected: known,
        }) => {
            assert_eq!(found, ahead);
            assert_eq!(known, *expected);
        }
        other => panic!("expected SchemaTooNew, got {other:?}"),
    }
}

/// The check is one-sided: an older file is exactly what migrations
/// are for, and must still be brought forward.
#[test]
fn still_migrates_a_database_from_an_older_build() {
    let mut conn = Connection::open_in_memory().unwrap();
    Db::init(&mut conn).unwrap();

    let (_, expected) = &*MIGRATIONS;
    assert_eq!(
        conn.query_row::<i64, _, _>("PRAGMA user_version", [], |r| r.get(0))
            .unwrap(),
        *expected,
        "a fresh database should land on the newest schema"
    );

    // Re-running against an already-current file is also a no-op.
    Db::init(&mut conn).unwrap();
}

/// The migration that deleted the light theme's stored preference was the 23rd.
const BEFORE_THEME_REMOVAL: usize = 22;

#[test]
fn the_stored_theme_is_deleted_and_every_other_preference_stays() {
    let mut conn = Connection::open_in_memory().unwrap();
    MIGRATIONS
        .0
        .to_version(&mut conn, BEFORE_THEME_REMOVAL)
        .unwrap();
    conn.execute_batch(
        "INSERT INTO settings_kv (key, value) VALUES
            ('theme', '\"light\"'), ('defaultSort', '\"oldest\"'), ('closeAction', '\"hide\"');",
    )
    .unwrap();

    Db::init(&mut conn).unwrap();

    let mut stmt = conn
        .prepare("SELECT key, value FROM settings_kv ORDER BY key")
        .unwrap();
    let rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![
            ("closeAction".to_string(), "\"hide\"".to_string()),
            ("defaultSort".to_string(), "\"oldest\"".to_string()),
        ]
    );
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, MIGRATIONS.1);
}

fn marker(kind: &str, game_time_s: f64) -> NewMarker {
    NewMarker {
        game_time_s,
        video_time_s: game_time_s + 5.0,
        kind: kind.to_string(),
        payload_json: "{}".to_string(),
    }
}

// --- A row exists before the recording finishes (#150) ----------------

/// #311: the layout goes in with the row, so a recording recovery
/// finishes has one, and the finalize still replaces it.
#[test]
fn a_begun_recording_carries_its_layout_until_the_finalize_replaces_it() {
    let db = Db::open_temporary().unwrap();
    let begun = r#"{"sources":[],"tracks":[{"label":"Everything","sources":[]}]}"#;
    let id = db
        .begin_recording("C:/vods/layout.mp4", 1_000, Some(begun))
        .unwrap();
    assert_eq!(
        db.unfinished_recordings().unwrap()[0]
            .audio_tracks_json
            .as_deref(),
        Some(begun)
    );

    let finished = r#"{"sources":[],"tracks":[]}"#;
    db.finish_recording(
        id,
        &NewRecording {
            path: "C:/vods/layout.mp4".into(),
            started_at: 1_000,
            audio_tracks_json: Some(finished.into()),
            finished_at: Some(2_000),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        db.get_recording(id)
            .unwrap()
            .unwrap()
            .audio_tracks_json
            .as_deref(),
        Some(finished)
    );
}

/// Recovery fills a missing layout and never replaces one the start
/// stored, which came from the backend rather than a track count.
#[test]
fn recovery_fills_a_missing_layout_but_keeps_a_stored_one() {
    let db = Db::open_temporary().unwrap();
    let stored = r#"{"sources":[],"tracks":[{"label":"Game","sources":[]}]}"#;
    let guessed = r#"{"sources":[],"tracks":[{"label":"Track 1","sources":[]}]}"#;

    let kept = db
        .begin_recording("C:/vods/kept.mp4", 1_000, Some(stored))
        .unwrap();
    db.recover_recording(
        kept,
        None,
        1,
        2_000,
        Some(guessed),
        &crate::settle::States::SETTLED,
    )
    .unwrap();
    assert_eq!(
        db.get_recording(kept)
            .unwrap()
            .unwrap()
            .audio_tracks_json
            .as_deref(),
        Some(stored)
    );

    let filled = db
        .begin_recording("C:/vods/filled.mp4", 1_000, None)
        .unwrap();
    db.recover_recording(
        filled,
        None,
        1,
        2_000,
        Some(guessed),
        &crate::settle::States::SETTLED,
    )
    .unwrap();
    assert_eq!(
        db.get_recording(filled)
            .unwrap()
            .unwrap()
            .audio_tracks_json
            .as_deref(),
        Some(guessed)
    );
}

/// A path reused by a new recording takes that recording's layout, and
/// an unknown one is unknown rather than the old file's.
#[test]
fn beginning_over_an_old_row_replaces_its_layout() {
    let db = Db::open_temporary().unwrap();
    let old = r#"{"sources":[],"tracks":[{"label":"Game","sources":[]}]}"#;
    let first = db
        .begin_recording("C:/vods/reused.mp4", 1_000, Some(old))
        .unwrap();
    let second = db
        .begin_recording("C:/vods/reused.mp4", 5_000, None)
        .unwrap();
    assert_eq!(first, second, "the same row");
    assert_eq!(
        db.unfinished_recordings().unwrap()[0].audio_tracks_json,
        None
    );
}

#[test]
fn a_begun_recording_is_hidden_until_it_is_finished() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-1.mp4", 1_000, None)
        .unwrap();

    assert!(
        db.list_recordings().unwrap().is_empty(),
        "not a library entry yet"
    );
    let open = db.unfinished_recordings().unwrap();
    assert_eq!(open.len(), 1);
    // No `finished_at` assertion: the column is not on `RecordingRow`,
    // which crosses the IPC boundary and has no reason to carry it while
    // unfinished rows are hidden. Being returned by a method whose whole
    // filter is `finished_at IS NULL` is the assertion.
    assert_eq!(open[0].id, id);

    db.finish_recording(
        id,
        &NewRecording {
            path: "C:/vods/recording-1.mp4".into(),
            started_at: 1_000,
            duration_s: Some(1800.0),
            champion: Some("Ahri".into()),
            finished_at: Some(2_000),
            ..Default::default()
        },
    )
    .unwrap();

    assert!(db.unfinished_recordings().unwrap().is_empty());
    let rows = db.list_recordings().unwrap();
    assert_eq!(rows.len(), 1, "finished, and the same row");
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].champion.as_deref(), Some("Ahri"));
}

/// The reason the finalize updates by id rather than upserting on
/// `path`. The path a recording starts with is a prediction of where the
/// backend will write; only `Recorder::stop` knows the truth. An upsert
/// on a path that moved would finish a *different* row and strand the
/// game's markers on an unfinished one nothing ever shows.
#[test]
fn finishing_by_id_follows_a_path_that_changed() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/predicted.mp4", 1_000, None)
        .unwrap();
    db.insert_markers(id, &[marker("kill", 210.5)]).unwrap();

    db.finish_recording(
        id,
        &NewRecording {
            path: "C:/vods/actual.mp4".into(),
            started_at: 1_000,
            finished_at: Some(2_000),
            ..Default::default()
        },
    )
    .unwrap();

    let rows = db.list_recordings().unwrap();
    assert_eq!(rows.len(), 1, "one row, not an orphan plus a new one");
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].path, "C:/vods/actual.mp4");
    assert_eq!(
        db.get_markers(id).unwrap().len(),
        1,
        "the markers stayed with the row that owns them"
    );
}

/// The `reconcile` race the old upsert used to absorb: a folder scan can
/// import the in-progress file while the game is still running. Without
/// the delete, the finalize's `UPDATE` would fail the `UNIQUE` constraint
/// on `path` and lose the whole row.
#[test]
fn finishing_removes_a_row_reconcile_imported_for_the_same_file() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-3.mp4", 1_000, None)
        .unwrap();
    db.insert_markers(id, &[marker("kill", 210.5)]).unwrap();

    // Reconcile, mid-game, importing the growing file under a path that
    // turns out to be the one the finalize reports.
    let imported = db
        .insert_recording(&NewRecording {
            path: "C:/vods/recording-3.mp4-imported".into(),
            started_at: 1_500,
            duration_s: Some(12.0),
            finished_at: Some(1_500),
            ..Default::default()
        })
        .unwrap();
    assert_ne!(imported, id);

    db.finish_recording(
        id,
        &NewRecording {
            path: "C:/vods/recording-3.mp4-imported".into(),
            started_at: 1_000,
            duration_s: Some(1800.0),
            champion: Some("Ahri".into()),
            finished_at: Some(2_000),
            ..Default::default()
        },
    )
    .unwrap();

    let rows = db.list_recordings().unwrap();
    assert_eq!(rows.len(), 1, "the guessed row gave way to the real one");
    assert_eq!(rows[0].id, id);
    assert_eq!(
        rows[0].duration_s,
        Some(1800.0),
        "the session clock, not the probe"
    );
    assert_eq!(db.get_markers(id).unwrap().len(), 1);
}

/// A row already holding this path is a leftover: an earlier crash's
/// import, or an abandoned row recovery already finished. The file is
/// about to be overwritten by this recording, so the row should become
/// this recording, and go back to being hidden while it runs.
#[test]
fn beginning_reclaims_a_row_that_already_holds_the_path() {
    let db = Db::open_temporary().unwrap();
    let existing = db
        .insert_recording(&NewRecording {
            path: "C:/vods/recording-4.mp4".into(),
            started_at: 1,
            finished_at: Some(2),
            ..Default::default()
        })
        .unwrap();

    let id = db
        .begin_recording("C:/vods/recording-4.mp4", 9_000, None)
        .unwrap();
    assert_eq!(id, existing, "reclaimed, not duplicated");
    assert!(
        db.list_recordings().unwrap().is_empty(),
        "hidden again while it records"
    );
    assert_eq!(db.unfinished_recordings().unwrap()[0].started_at, 9_000);
}

#[test]
fn deleting_markers_leaves_the_recording_alone() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-5.mp4", 1_000, None)
        .unwrap();
    db.insert_markers(id, &[marker("kill", 10.0), marker("death", 20.0)])
        .unwrap();
    assert_eq!(db.get_markers(id).unwrap().len(), 2);

    db.delete_markers(id).unwrap();
    assert!(db.get_markers(id).unwrap().is_empty());
    assert_eq!(
        db.unfinished_recordings().unwrap().len(),
        1,
        "the row is still there"
    );
}

/// The samples' half of the same rule. The finalize clears the curve it
/// wrote during the game before re-inserting it against the alignment the
/// whole game proved, and clearing it must not take the row with it.
#[test]
fn deleting_samples_leaves_the_recording_alone() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-5a.mp4", 1_000, None)
        .unwrap();
    db.insert_samples(id, &[sample(10.0, 100.0, 1), sample(20.0, 200.0, 2)])
        .unwrap();
    assert_eq!(db.get_samples(id).unwrap().len(), 2);

    db.delete_samples(id).unwrap();
    assert!(db.get_samples(id).unwrap().is_empty());
    assert_eq!(
        db.unfinished_recordings().unwrap().len(),
        1,
        "the row is still there"
    );
}

/// The live summary writes the row it owns, without merging. Unlike
/// `update_match_metadata`, which protects what is already there, this is
/// the source of those columns writing while it is still the source: a
/// `role` that resolved late or a `win` at the end has to be able to reach
/// a column that already held something.
#[test]
fn the_live_summary_overwrites_rather_than_merging() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-5b.mp4", 1_000, None)
        .unwrap();

    db.update_live_summary(
        id,
        &LiveMatch {
            champion: Some("Ahri".into()),
            game_mode: Some("CLASSIC".into()),
            kda_k: Some(1),
            ..Default::default()
        },
    )
    .unwrap();

    let mid = &db.unfinished_recordings().unwrap()[0];
    assert_eq!(mid.champion.as_deref(), Some("Ahri"));
    assert_eq!(mid.kda_k, Some(1));
    assert_eq!(mid.win, None);

    // The game ends: a third kill and an outcome, both landing on columns
    // that are no longer empty.
    db.update_live_summary(
        id,
        &LiveMatch {
            champion: Some("Ahri".into()),
            game_mode: Some("CLASSIC".into()),
            kda_k: Some(3),
            win: Some(true),
            ..Default::default()
        },
    )
    .unwrap();

    let end = &db.unfinished_recordings().unwrap()[0];
    assert_eq!(end.kda_k, Some(3), "a merge would have kept the 1");
    assert_eq!(end.win, Some(true));
}

/// The identity reaches the row through the same write, so a recovered
/// recording carries the id the gameflow session gave it. That is what
/// puts it on the backfill's exact path rather than its clock match.
#[test]
fn the_live_summary_carries_the_game_identity() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-5d.mp4", 1_000, None)
        .unwrap();
    db.update_live_summary(
        id,
        &LiveMatch {
            champion: Some("Ahri".into()),
            game_id: Some(5147823901),
            queue: Some(420),
            ..Default::default()
        },
    )
    .unwrap();

    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(row.game_id, Some(5147823901));
    assert_eq!(row.queue, Some(420));
}

/// And a row that carries one is still a backfill candidate, because
/// `role`, `patch` and `win` come from a finalize that never ran. That is
/// the case `backfill::resolve_game` exists to answer.
#[test]
fn a_recovered_row_with_an_id_is_still_a_candidate_and_carries_it() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-5e.mp4", 1_000, None)
        .unwrap();
    db.update_live_summary(
        id,
        &LiveMatch {
            champion: Some("Ahri".into()),
            game_id: Some(5147823901),
            queue: Some(420),
            ..Default::default()
        },
    )
    .unwrap();
    // The daemon restarts and finishes the abandoned row from the file.
    db.recover_recording(
        id,
        Some(42.0),
        4_096,
        5_000,
        None,
        &crate::settle::States::SETTLED,
    )
    .unwrap();

    let candidates = db.recordings_missing_metadata().unwrap();
    assert_eq!(candidates.len(), 1, "role, patch and win are still missing");
    assert_eq!(
        candidates[0].game_id,
        Some(5147823901),
        "and the pass is told which game, rather than having to work it out"
    );
}

/// The scoreboard reaches the row through the same write, and survives
/// the recovery, which sets only what the file answers for. A recovered
/// card has items, spells and runes rather than a champion alone (#200).
#[test]
fn the_live_summary_carries_the_scoreboard_through_a_recovery() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-5f.mp4", 1_000, None)
        .unwrap();
    db.update_live_summary(
        id,
        &LiveMatch {
            champion: Some("Ahri".into()),
            cs: Some(42),
            scoreboard_json: Some(r#"{"players":[]}"#.into()),
            ..Default::default()
        },
    )
    .unwrap();
    // The daemon is killed; the next one finishes the row from the file.
    db.recover_recording(
        id,
        Some(42.0),
        4_096,
        5_000,
        None,
        &crate::settle::States::SETTLED,
    )
    .unwrap();

    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(row.scoreboard_json.as_deref(), Some(r#"{"players":[]}"#));
    assert_eq!(row.cs, Some(42));
}

/// And it does not finish the row. A card with a champion on it is still
/// not a library entry until a finalize or a recovery sets `finished_at`,
/// which is what keeps a growing file out of the grid.
#[test]
fn the_live_summary_does_not_put_the_row_in_the_library() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-5c.mp4", 1_000, None)
        .unwrap();
    db.update_live_summary(
        id,
        &LiveMatch {
            champion: Some("Ahri".into()),
            ..Default::default()
        },
    )
    .unwrap();

    assert!(db.list_recordings().unwrap().is_empty());
    assert_eq!(db.unfinished_recordings().unwrap().len(), 1);
}

/// Recovery writes only what a file can answer for. Everything the
/// Live Client Data polls had established died with the daemon, and a
/// default would be a confident wrong answer where NULL is a true one.
#[test]
fn recovering_a_row_sets_only_what_the_file_knows() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/recording-6.mp4", 1_000, None)
        .unwrap();

    db.recover_recording(
        id,
        Some(42.0),
        4_096,
        5_000,
        None,
        &crate::settle::States::SETTLED,
    )
    .unwrap();

    let rows = db.list_recordings().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].duration_s, Some(42.0));
    assert_eq!(rows[0].size_bytes, 4_096);
    assert_eq!(rows[0].champion, None, "nothing was there to learn it from");
    assert_eq!(rows[0].game_id, None);
}

#[test]
fn insert_and_list_recording() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/recordings/one.mp4".into(),
            started_at: 1000,
            size_bytes: 12345,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    let rows = db.list_recordings().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].path, "/recordings/one.mp4");
    assert_eq!(rows[0].size_bytes, 12345);
    assert!(!rows[0].pinned);
    assert_eq!(rows[0].champion, None);
}

#[test]
fn list_recordings_orders_newest_first() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/a.mp4".into(),
        started_at: 100,
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    db.insert_recording(&NewRecording {
        path: "/b.mp4".into(),
        started_at: 200,
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    let rows = db.list_recordings().unwrap();
    assert_eq!(rows[0].path, "/b.mp4");
    assert_eq!(rows[1].path, "/a.mp4");
}

/// Reconcile (folder-scan) and a recording's own finalize can both
/// try to insert the same path — reconcile can't distinguish a
/// not-yet-finalized in-progress file from a genuinely untracked one,
/// so it may import it first. The later insert must win with its
/// (more authoritative) data instead of erroring and losing the row
/// finalize needs to attach markers to.
#[test]
fn duplicate_path_upserts_instead_of_erroring() {
    let db = Db::open_temporary().unwrap();
    let first_id = db
        .insert_recording(&NewRecording {
            path: "/dup.mp4".into(),
            started_at: 1,
            champion: None,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    let second_id = db
        .insert_recording(&NewRecording {
            path: "/dup.mp4".into(),
            started_at: 2,
            champion: Some("Ahri".into()),
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    assert_eq!(first_id, second_id, "upsert should keep the same row id");
    let rows = db.list_recordings().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].started_at, 2);
    assert_eq!(rows[0].champion, Some("Ahri".to_string()));
}

#[test]
fn insert_and_count_markers() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/game.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    db.insert_markers(id, &[marker("kill", 10.0), marker("death", 20.0)])
        .unwrap();

    let conn = db.pool.read();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM markers WHERE recording_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
}

#[test]
fn get_markers_returns_them_ordered_by_video_time() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/game.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    // Inserted out of order — get_markers must sort them.
    db.insert_markers(id, &[marker("death", 20.0), marker("kill", 10.0)])
        .unwrap();

    let markers = db.get_markers(id).unwrap();
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[0].kind, "kill");
    assert_eq!(markers[0].game_time_s, 10.0);
    assert_eq!(markers[1].kind, "death");
}

#[test]
fn get_markers_for_recording_with_none_is_empty() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/quiet-game.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    assert!(db.get_markers(id).unwrap().is_empty());
}

#[test]
fn deleting_recording_cascades_to_its_markers() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/game.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();
    db.insert_markers(id, &[marker("kill", 10.0)]).unwrap();

    db.delete_recording(id).unwrap();

    let conn = db.pool.read();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM markers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn find_by_path_distinguishes_present_and_absent() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/known.mp4".into(),
        started_at: 1,
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    assert!(db.find_by_path("/known.mp4").unwrap().is_some());
    assert!(db.find_by_path("/unknown.mp4").unwrap().is_none());
}

#[test]
fn get_recording_returns_the_whole_row_or_none() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/vod.mp4".into(),
            started_at: 42,
            champion: Some("Ahri".into()),
            size_bytes: 1234,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    let row = db.get_recording(id).unwrap().expect("row should exist");
    assert_eq!(row.path, "/vod.mp4");
    assert_eq!(row.champion.as_deref(), Some("Ahri"));
    assert_eq!(row.size_bytes, 1234);

    assert!(db.get_recording(id + 999).unwrap().is_none());
}

#[test]
fn ui_pref_round_trips_and_overwrites() {
    let db = Db::open_temporary().unwrap();

    db.set_ui_pref("theme", "dark").unwrap();
    let prefs = db.get_ui_prefs().unwrap();
    assert_eq!(prefs.get("theme").map(String::as_str), Some("dark"));

    // Upsert, not a second row — the frontend saves on every toggle.
    db.set_ui_pref("theme", "light").unwrap();
    let prefs = db.get_ui_prefs().unwrap();
    assert_eq!(prefs.get("theme").map(String::as_str), Some("light"));
    assert_eq!(prefs.len(), 1);
}

#[test]
fn a_deleted_ui_pref_is_absent_and_an_empty_one_is_not() {
    let db = Db::open_temporary().unwrap();
    db.set_ui_pref("a", "").unwrap();
    db.set_ui_pref("b", "x").unwrap();
    assert!(db.get_ui_prefs().unwrap().contains_key("a"));

    db.delete_ui_pref("a").unwrap();
    let prefs = db.get_ui_prefs().unwrap();
    assert!(!prefs.contains_key("a"));
    assert_eq!(prefs.get("b").map(String::as_str), Some("x"));
    // Deleting what is not there is not an error.
    db.delete_ui_pref("a").unwrap();
}

#[test]
fn missing_ui_pref_is_absent_not_an_error() {
    let db = Db::open_temporary().unwrap();
    assert!(!db.get_ui_prefs().unwrap().contains_key("never-set"));
}

#[test]
fn get_ui_prefs_returns_every_pref_and_starts_empty() {
    let db = Db::open_temporary().unwrap();
    // Migration 4 deliberately seeds nothing: a missing pref means
    // "use the frontend default".
    assert!(db.get_ui_prefs().unwrap().is_empty());

    db.set_ui_pref("theme", "dark").unwrap();
    db.set_ui_pref("defaultSort", "champion").unwrap();

    let prefs = db.get_ui_prefs().unwrap();
    assert_eq!(prefs.get("theme").map(String::as_str), Some("dark"));
    assert_eq!(
        prefs.get("defaultSort").map(String::as_str),
        Some("champion")
    );
}

#[test]
fn audio_preset_defaults_to_game_when_unset() {
    let db = Db::open_temporary().unwrap();
    assert_eq!(db.get_audio_preset().unwrap(), AudioPreset::Game);
}

#[test]
fn audio_preset_round_trips_through_settings_kv() {
    let db = Db::open_temporary().unwrap();
    let preset = AudioPreset::GameMicDiscord {
        mic_device_id: Some("{0.0.1.00000000}.{abc}".into()),
        mic_name: Some("Blue Yeti".into()),
        mic_container_id: Some("{c1}".into()),
    };
    db.set_audio_preset(&preset).unwrap();
    assert_eq!(db.get_audio_preset().unwrap(), preset);
}

/// A hand-edited or corrupt row must not decide to record a microphone,
/// and must not take the app down either — it falls back to the default.
#[test]
fn an_unparseable_audio_preset_falls_back_to_the_default() {
    let db = Db::open_temporary().unwrap();
    db.set_ui_pref(AUDIO_PRESET_KEY, "{not json").unwrap();
    assert_eq!(db.get_audio_preset().unwrap(), AudioPreset::Game);
}

#[test]
fn video_quality_is_standard_when_unset_and_reads_each_level() {
    use crate::recorder::video::VideoQuality;
    let db = Db::open_temporary().unwrap();
    assert_eq!(db.get_video_quality().unwrap(), VideoQuality::Standard);
    for (word, level) in [
        ("smaller", VideoQuality::Smaller),
        ("standard", VideoQuality::Standard),
        ("sharper", VideoQuality::Sharper),
    ] {
        db.set_ui_pref("videoQuality", word).unwrap();
        assert_eq!(db.get_video_quality().unwrap(), level);
    }
}

#[test]
fn an_unrecognised_or_empty_video_quality_is_standard() {
    use crate::recorder::video::VideoQuality;
    let db = Db::open_temporary().unwrap();
    for value in ["", "high", "Sharper"] {
        db.set_ui_pref("videoQuality", value).unwrap();
        assert_eq!(
            db.get_video_quality().unwrap(),
            VideoQuality::Standard,
            "{value:?}"
        );
    }
}

/// Earlier releases let a person choose between two capture backends and
/// stored the choice under `capture_backend`. One backend is left, and
/// nothing reads the key, so a library that still carries `libobs` there
/// opens and reads like any other: the row is an unknown preference.
#[test]
fn a_capture_backend_row_from_an_earlier_release_is_inert() {
    let db = Db::open_temporary().unwrap();
    db.set_ui_pref("capture_backend", "libobs").unwrap();
    assert_eq!(db.get_audio_preset().unwrap(), AudioPreset::Game);
    assert_eq!(
        db.get_ui_prefs()
            .unwrap()
            .get("capture_backend")
            .map(String::as_str),
        Some("libobs")
    );
}

#[test]
fn audio_tracks_json_round_trips_through_insert_and_list() {
    let db = Db::open_temporary().unwrap();
    let layout = AudioPreset::GameMic {
        mic_device_id: None,
        mic_name: None,
        mic_container_id: None,
    }
    .layout();
    let json = serde_json::to_string(&layout).unwrap();

    db.insert_recording(&NewRecording {
        path: "/game.mp4".into(),
        started_at: 1,
        audio_tracks_json: Some(json.clone()),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    let rows = db.list_recordings().unwrap();
    assert_eq!(rows[0].audio_tracks_json.as_deref(), Some(json.as_str()));

    let parsed: crate::recorder::audio::AudioLayout =
        serde_json::from_str(rows[0].audio_tracks_json.as_ref().unwrap()).unwrap();
    assert_eq!(parsed, layout);
}

/// `reconcile` upserts on `path` with an all-default row. If the upsert
/// overwrote instead of COALESCEing, a rescan landing after a finalize
/// would erase the track layout and the review player would lose its
/// stem picker for that VOD.
#[test]
fn a_rescan_upsert_cannot_erase_a_known_audio_layout() {
    let db = Db::open_temporary().unwrap();
    let json = serde_json::to_string(
        &AudioPreset::GameMic {
            mic_device_id: None,
            mic_name: None,
            mic_container_id: None,
        }
        .layout(),
    )
    .unwrap();

    let id = db
        .insert_recording(&NewRecording {
            path: "/game.mp4".into(),
            started_at: 1,
            audio_tracks_json: Some(json.clone()),
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    // Exactly what reconcile writes for a file it re-imports.
    let same_id = db
        .insert_recording(&NewRecording {
            path: "/game.mp4".into(),
            started_at: 2,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    assert_eq!(same_id, id);
    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(row.started_at, 2, "the rest of the row should still update");
    assert_eq!(row.audio_tracks_json.as_deref(), Some(json.as_str()));
}

/// Same COALESCE, same reason: the game mode is captured live and a
/// rescan knows nothing about it, so an overwriting upsert would blank
/// the Queue label on every card the moment someone pressed Rescan.
#[test]
fn a_rescan_upsert_cannot_erase_a_known_game_mode() {
    let db = Db::open_temporary().unwrap();

    let id = db
        .insert_recording(&NewRecording {
            path: "/game.mp4".into(),
            started_at: 1,
            game_mode: Some("ARAM".into()),
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    db.insert_recording(&NewRecording {
        path: "/game.mp4".into(),
        started_at: 2,
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(row.game_mode.as_deref(), Some("ARAM"));
}

// --- update_match_metadata -------------------------------------------

/// The row the LCU summary patch lands on: already finalized, already
/// carrying what Live Client Data established, already pinned by a
/// user who liked the game.
fn a_finalized_row(db: &Db) -> i64 {
    db.insert_recording(&NewRecording {
        path: "/game.mp4".into(),
        started_at: 1,
        duration_s: Some(1830.5),
        champion: Some("Wukong".into()),
        win: Some(true),
        kda_k: Some(7),
        kda_d: Some(2),
        kda_a: Some(5),
        game_mode: Some("CLASSIC".into()),
        pinned: true,
        size_bytes: 4_200_000_000,
        audio_tracks_json: Some(r#"{"tracks":[]}"#.into()),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap()
}

/// The whole reason this isn't `insert_recording`: that method's
/// `ON CONFLICT(path)` takes `pinned`, `size_bytes`, `started_at` and
/// `duration_s` from `excluded`, so re-upserting a summary would unpin
/// the recording and zero its size.
#[test]
fn patching_a_summary_leaves_everything_it_does_not_own_alone() {
    let db = Db::open_temporary().unwrap();
    let id = a_finalized_row(&db);

    let changed = db
        .update_match_metadata(
            id,
            &MatchMetadata {
                game_id: Some(5147823901),
                queue: Some(420),
                role: Some("Middle".into()),
                patch: Some("15.3.412.9873".into()),
                win: Some(true),
                kda_k: Some(7),
                kda_d: Some(2),
                kda_a: Some(5),
                champion: Some("MonkeyKing".into()),
                platform: Some("OC1".into()),
            },
        )
        .unwrap();
    assert_eq!(changed, 1);

    let row = db.get_recording(id).unwrap().unwrap();
    assert!(row.pinned);
    assert_eq!(row.size_bytes, 4_200_000_000);
    assert_eq!(row.duration_s, Some(1830.5));
    assert_eq!(row.started_at, 1);
    assert_eq!(row.game_mode.as_deref(), Some("CLASSIC"));
    assert_eq!(row.audio_tracks_json.as_deref(), Some(r#"{"tracks":[]}"#));
    // And the columns it does own are now filled in.
    assert_eq!(row.game_id, Some(5147823901));
    assert_eq!(row.queue, Some(420));
    assert_eq!(row.role.as_deref(), Some("Middle"));
    assert_eq!(row.patch.as_deref(), Some("15.3.412.9873"));
}

/// `champion` COALESCEs the other way round from every other column.
/// The live path wrote a display name; an id-derived one would be
/// `MonkeyKing`, and one champion under two spellings splits its games
/// in two everywhere the library sorts or filters.
///
/// **This is what keeps the backfill from renaming a row.** It shares
/// this method and matches games on the clock, so a mismatch must not be
/// able to overwrite a champion. The deferred patch corrects one through
/// `correct_champion` instead, which the backfill never calls.
#[test]
fn a_champion_the_live_client_already_named_is_never_overwritten() {
    let db = Db::open_temporary().unwrap();
    let id = a_finalized_row(&db);

    db.update_match_metadata(
        id,
        &MatchMetadata {
            champion: Some("MonkeyKing".into()),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(
        db.get_recording(id).unwrap().unwrap().champion.as_deref(),
        Some("Wukong")
    );
}

#[test]
fn a_platform_is_written_replaced_and_never_erased_by_a_none() {
    let db = Db::open_temporary().unwrap();
    let id = a_finalized_row(&db);
    assert_eq!(db.get_recording(id).unwrap().unwrap().platform, None);
    let write = |platform: Option<&str>| {
        db.update_match_metadata(
            id,
            &MatchMetadata {
                platform: platform.map(str::to_string),
                ..Default::default()
            },
        )
        .unwrap();
        db.get_recording(id).unwrap().unwrap().platform
    };
    assert_eq!(write(Some("OC1")).as_deref(), Some("OC1"));
    assert_eq!(
        write(None).as_deref(),
        Some("OC1"),
        "a None does not erase it"
    );
    assert_eq!(
        write(Some("EUW1")).as_deref(),
        Some("EUW1"),
        "the later document wins"
    );
}

/// A row that lacks only a platform owes nothing: neither the summary rule
/// nor the backfill's list changes with it.
#[test]
fn a_missing_platform_makes_a_recording_owe_nothing() {
    let db = Db::open_temporary().unwrap();
    let id = a_finalized_row(&db);
    // Every column the backfill's list asks for, so that the platform is
    // the only thing the row lacks.
    db.update_match_metadata(
        id,
        &MatchMetadata {
            game_id: Some(9),
            queue: Some(420),
            role: Some("Middle".into()),
            patch: Some("14.1".into()),
            ..Default::default()
        },
    )
    .unwrap();
    db.write_derived_scoreboard(id, "{\"players\":[]}", Some(197), 1)
        .unwrap();

    assert_eq!(db.get_recording(id).unwrap().unwrap().platform, None);
    assert_eq!(db.list_recordings().unwrap()[0].platform, None);
    assert!(db.summary_complete(id).unwrap());
    assert!(db.recordings_awaiting_summary(0).unwrap().is_empty());
    assert!(db.recordings_missing_metadata().unwrap().is_empty());
}

/// The other half of that rule: a game whose Live Client Data poller
/// never came up has no name at all, and then the LCU's is the only
/// one there is.
#[test]
fn a_null_champion_is_filled_in_by_the_patch() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/game.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    db.update_match_metadata(
        id,
        &MatchMetadata {
            champion: Some("Ahri".into()),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(
        db.get_recording(id).unwrap().unwrap().champion.as_deref(),
        Some("Ahri")
    );
}

/// The summary answers for some columns and not others, and the ones
/// it can't answer for were filled in during the game. A `None` must
/// not erase them.
#[test]
fn a_field_the_summary_could_not_establish_does_not_null_the_column() {
    let db = Db::open_temporary().unwrap();
    let id = a_finalized_row(&db);

    db.update_match_metadata(
        id,
        &MatchMetadata {
            queue: Some(420),
            ..Default::default()
        },
    )
    .unwrap();

    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(row.win, Some(true));
    assert_eq!(
        (row.kda_k, row.kda_d, row.kda_a),
        (Some(7), Some(2), Some(5))
    );
}

/// Retention runs during the same finalize, and the user can delete a
/// card at any point — so by the time a patch lands its row may be
/// gone. That is a no-op, not a failure worth surfacing.
#[test]
fn patching_a_row_that_no_longer_exists_changes_nothing_and_is_not_an_error() {
    let db = Db::open_temporary().unwrap();
    let changed = db
        .update_match_metadata(
            404,
            &MatchMetadata {
                queue: Some(420),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(changed, 0);
}

/// A row that predates migration 5, or any file `reconcile` imported,
/// genuinely has an unknown layout — NULL, not a guess.
#[test]
fn a_recording_with_no_known_audio_layout_reads_back_as_none() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/imported.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert!(
        db.get_recording(id)
            .unwrap()
            .unwrap()
            .audio_tracks_json
            .is_none()
    );
}

#[test]
fn set_pinned_updates_the_row() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/game.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    db.set_pinned(id, true).unwrap();
    assert!(db.list_recordings().unwrap()[0].pinned);

    db.set_pinned(id, false).unwrap();
    assert!(!db.list_recordings().unwrap()[0].pinned);
}

#[test]
fn total_size_bytes_sums_across_recordings() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/a.mp4".into(),
        started_at: 1,
        size_bytes: 100,
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    db.insert_recording(&NewRecording {
        path: "/b.mp4".into(),
        started_at: 2,
        size_bytes: 250,
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    assert_eq!(db.total_size_bytes().unwrap(), 350);
}

#[test]
fn retention_policy_defaults_and_round_trips() {
    let db = Db::open_temporary().unwrap();

    // Seeded defaults from the migration — 50 GiB / 30 days, not
    // unlimited (see the migration's comment for why).
    let defaults = db.get_retention_policy().unwrap();
    assert_eq!(defaults.max_total_bytes, Some(53_687_091_200));
    assert_eq!(defaults.max_age_days, Some(30));

    let updated = RetentionPolicy {
        max_total_bytes: None,
        max_age_days: Some(7),
    };
    db.set_retention_policy(&updated).unwrap();
    assert_eq!(db.get_retention_policy().unwrap(), updated);
}

fn sample(video_time_s: f64, gold: f64, kills: i64) -> NewSample {
    NewSample {
        game_time_s: video_time_s - 5.0,
        video_time_s,
        our_team: Some("ORDER".into()),
        gold_diff: Some(gold),
        kill_diff: Some(kills),
        cs_diff: Some(0),
        our_gold: Some(450.0),
        our_level: Some(11),
    }
}

/// The bug this exists to stop coming back: the backfill selected rows
/// missing `win` or `champion` only, so a library where every row had
/// both — which is every library, once the live path is working —
/// selected nothing, and the button did nothing at all.
#[test]
fn a_row_with_a_champion_and_a_result_still_needs_its_scoreboard() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/labelled.mp4".into(),
            started_at: 1,
            champion: Some("Shyvana".into()),
            win: Some(true),
            role: Some("Jungle".into()),
            patch: Some("16.17".into()),
            queue: Some(420),
            game_id: Some(7),
            // Everything the LCU answers for, and no scoreboard.
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    let candidates = db.recordings_missing_metadata().unwrap();
    assert_eq!(candidates.len(), 1, "a missing scoreboard is worth a pass");
    assert_eq!(candidates[0].id, id);
}

/// The recording being made right now is not a backfill candidate.
///
/// Its row is open and almost empty, so it matches the gap test on every
/// column, and it is the one game the LCU's match history cannot know
/// about, because it has not ended. Scanning it means reporting the game
/// in progress as an unmatched failure on every run.
#[test]
fn a_recording_still_in_flight_is_not_a_candidate() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .begin_recording("C:/vods/in-flight.mp4", 1_000, None)
        .unwrap();

    assert!(
        db.recordings_missing_metadata().unwrap().is_empty(),
        "an unfinished row is not something the LCU can complete"
    );

    // The same row, once a finalize has been through it and left the
    // columns only the LCU can answer for.
    db.finish_recording(
        id,
        &NewRecording {
            path: "C:/vods/in-flight.mp4".into(),
            started_at: 1_000,
            champion: Some("Shyvana".into()),
            finished_at: Some(2_000),
            ..Default::default()
        },
    )
    .unwrap();

    let candidates = db.recordings_missing_metadata().unwrap();
    assert_eq!(candidates.len(), 1, "now it is worth a pass");
    assert_eq!(candidates[0].id, id);
}

#[test]
fn a_row_with_everything_is_left_alone() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/complete.mp4".into(),
        started_at: 1,
        champion: Some("Shyvana".into()),
        win: Some(true),
        role: Some("Jungle".into()),
        patch: Some("16.17".into()),
        queue: Some(420),
        game_id: Some(7),
        scoreboard_json: Some("{}".into()),
        cs: Some(262),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    // "Everything" now includes a gold curve. A recording matched to a
    // game and missing one is a candidate, because the curve is written
    // by a deferred patch that an app restart can lose (#137).
    db.replace_gold_samples(1, &[gold_sample(60.0, 100.0)])
        .unwrap();

    assert!(db.recordings_missing_metadata().unwrap().is_empty());
}

/// The window is what stops the resume sweep growing a permanent tail:
/// the LCU forgets old games, so a recording it can never complete must
/// drop out rather than be retried on every client start forever.
#[test]
fn the_resume_sweep_only_looks_at_recent_recordings() {
    let db = Db::open_temporary().unwrap();
    for (path, started_at) in [("/new.mp4", 10_000i64), ("/old.mp4", 1_000i64)] {
        db.insert_recording(&NewRecording {
            path: path.into(),
            started_at,
            game_id: Some(7),
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();
    }

    let recent = db.recordings_awaiting_summary(5_000).unwrap();
    assert_eq!(recent.len(), 1, "only the recording inside the window");
    assert_eq!(recent[0].1, 7, "and it carries the game id to ask about");

    assert_eq!(db.recordings_awaiting_summary(0).unwrap().len(), 2);
}

fn owing_row(db: &Db, path: &str, states: crate::settle::States) -> i64 {
    let id = db
        .insert_recording(&NewRecording {
            path: path.into(),
            started_at: 10_000,
            game_id: Some(7),
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();
    set_settle_states_in(&db.pool.write(), id, &states).unwrap();
    id
}

/// The first pass owns a recording until it ends: a sweep that ran meanwhile
/// would race the trim's rebase against the gold series.
#[test]
fn the_resume_sweep_skips_a_row_whose_first_pass_is_still_running() {
    use crate::settle::{States, StepState};
    let db = Db::open_temporary().unwrap();
    let pending = States {
        remux: StepState::Done,
        trim: StepState::Pending,
        summary: StepState::Pending,
    };
    let id = owing_row(&db, "/a.mp4", pending);
    assert!(db.recordings_awaiting_summary(0).unwrap().is_empty());

    let failed = States {
        trim: StepState::Done,
        summary: StepState::Failed,
        ..pending
    };
    set_settle_states_in(&db.pool.write(), id, &failed).unwrap();
    assert_eq!(db.recordings_awaiting_summary(0).unwrap(), vec![(id, 7)]);
}

#[test]
fn a_failed_summary_becomes_done_only_once_the_row_is_complete() {
    use crate::settle::{States, StepState};
    let db = Db::open_temporary().unwrap();
    let failed = States {
        remux: StepState::Done,
        trim: StepState::NotNeeded,
        summary: StepState::Failed,
    };
    let id = owing_row(&db, "/a.mp4", failed);
    let summary_state = |db: &Db| db.settle_row(id).unwrap().unwrap().states.summary;
    assert!(!db.summary_complete(id).unwrap());

    assert!(!db.complete_failed_summary(id).unwrap(), "still no patch");
    assert_eq!(summary_state(&db), StepState::Failed);

    db.update_match_metadata(
        id,
        &MatchMetadata {
            patch: Some("14.1".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(db.summary_complete(id).unwrap());
    assert!(db.complete_failed_summary(id).unwrap());
    assert_eq!(summary_state(&db), StepState::Done);
    assert!(
        !db.complete_failed_summary(id).unwrap(),
        "a done state is left alone"
    );
    assert!(
        !db.summary_complete(id + 100).unwrap(),
        "a recording that is gone"
    );
}

/// The migration that added the settle columns was the 19th.
const BEFORE_THE_SETTLE_COLUMNS: usize = 18;

#[test]
fn a_row_from_before_the_settle_columns_reads_as_settled() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    MIGRATIONS
        .0
        .to_version(&mut conn, BEFORE_THE_SETTLE_COLUMNS)
        .unwrap();
    conn.execute(
        "INSERT INTO recordings (path, started_at, finished_at) VALUES ('a.mp4', 1, 1)",
        [],
    )
    .unwrap();

    Db::init(&mut conn).unwrap();

    let states: (String, String, String) = conn
        .query_row(
            "SELECT remux_state, trim_state, summary_state FROM recordings",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        states,
        (
            "not_needed".into(),
            "not_needed".into(),
            "not_needed".into()
        )
    );
    let refused = conn.execute("UPDATE recordings SET trim_state = 'running'", []);
    assert!(refused.is_err(), "a state outside the four is refused");
}

#[test]
fn a_trim_that_lands_records_itself_as_done_in_the_same_transaction() {
    use crate::settle::{States, StepState};
    let db = Db::open_temporary().unwrap();
    let id = owing_row(
        &db,
        "/a.mp4",
        States {
            remux: StepState::Done,
            trim: StepState::Pending,
            summary: StepState::NotNeeded,
        },
    );
    assert_eq!(db.unsettled_recordings().unwrap(), vec![id]);
    assert_eq!(db.pending_trim_paths().unwrap(), vec!["/a.mp4".to_string()]);

    db.apply_trim(id, 10.0, 50.0, 1_000).unwrap();

    assert_eq!(
        db.settle_row(id).unwrap().unwrap().states.trim,
        StepState::Done
    );
    assert!(db.unsettled_recordings().unwrap().is_empty());
    assert!(db.pending_trim_paths().unwrap().is_empty());
}

/// The window opens the file only when this is false, so it must follow the
/// two steps that rename a file onto the path, and from both readers.
#[test]
fn the_row_says_whether_its_file_may_still_change() {
    use crate::settle::{States, Step, StepState};
    let db = Db::open_temporary().unwrap();
    let pending = |id: i64| {
        let listed = db
            .list_recordings()
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
            .file_pending;
        assert_eq!(db.get_recording(id).unwrap().unwrap().file_pending, listed);
        listed
    };
    let owing = |path: &str, trim: StepState| {
        owing_row(
            &db,
            path,
            States {
                remux: StepState::Done,
                trim,
                summary: StepState::NotNeeded,
            },
        )
    };

    let waiting = owing("/waiting.mp4", StepState::Pending);
    assert!(pending(waiting));
    for (path, state) in [
        ("/done.mp4", StepState::Done),
        ("/failed.mp4", StepState::Failed),
        ("/not_needed.mp4", StepState::NotNeeded),
    ] {
        let id = owing(path, StepState::Pending);
        db.record_settle_step(id, Step::Trim, state).unwrap();
        assert!(!pending(id), "{state:?}");
    }
    let cut = owing("/cut.mp4", StepState::Pending);
    db.apply_trim(cut, 10.0, 50.0, 1_000).unwrap();
    assert!(!pending(cut));
    assert!(pending(waiting), "another row is unaffected");
}

/// A recording that never reached match history has nothing to ask for,
/// so it must not sit in the sweep being retried at every client start.
#[test]
fn the_resume_sweep_skips_recordings_with_no_game_id() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/custom.mp4".into(),
        started_at: 10_000,
        game_id: None,
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    assert!(db.recordings_awaiting_summary(0).unwrap().is_empty());
}

/// A row that is complete *and* has its curve is finished, and the sweep
/// must stop offering it — otherwise every client start re-fetches every
/// game the user has ever recorded.
#[test]
fn the_resume_sweep_leaves_a_finished_recording_alone() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/done.mp4".into(),
        started_at: 10_000,
        game_id: Some(7),
        win: Some(true),
        role: Some("Jungle".into()),
        patch: Some("16.17".into()),
        queue: Some(420),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    // The live poller ran, so there is an alignment to draw a curve
    // through, and the curve is what is still owed.
    db.insert_samples(1, &[live_sample(30.0)]).unwrap();
    assert_eq!(
        db.recordings_awaiting_summary(0).unwrap().len(),
        1,
        "no curve yet"
    );

    db.replace_gold_samples(1, &[gold_sample(60.0, 100.0)])
        .unwrap();
    assert!(db.recordings_awaiting_summary(0).unwrap().is_empty());
}

/// A 1 Hz sample from the live poller, which carries no gold.
fn live_sample(game_time_s: f64) -> NewSample {
    NewSample {
        game_time_s,
        video_time_s: game_time_s + 5.0,
        our_team: Some("ORDER".into()),
        kill_diff: Some(0),
        ..Default::default()
    }
}

/// #201. A Practice Tool game gets its summary and never a role or a
/// gold curve, because it has no lane and no enemy team: the poller
/// wrote its samples, the timeline had nothing to subtract, and no
/// gold sample ever lands. Asking "is anything missing" kept it in the
/// sweep for two days, re-fetched at every client connection.
#[test]
fn the_resume_sweep_does_not_wait_for_what_a_practice_tool_game_never_has() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/practice.mp4".into(),
        started_at: 10_000,
        game_id: Some(7),
        queue: Some(3140),
        game_mode: Some("PRACTICETOOL".into()),
        win: Some(false),
        role: None,
        patch: Some("16.18.123.4567".into()),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    db.insert_samples(1, &[live_sample(30.0), live_sample(31.0)])
        .unwrap();

    assert!(db.recordings_awaiting_summary(0).unwrap().is_empty());
}

/// `patch` is the column only match history writes, so a row without
/// one is a row the summary never reached — whatever the live path and
/// the gameflow session already put on it.
#[test]
fn the_resume_sweep_waits_for_match_history_to_answer() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/interrupted.mp4".into(),
        started_at: 10_000,
        game_id: Some(7),
        queue: Some(420),
        win: Some(true),
        role: Some("Jungle".into()),
        patch: None,
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    db.replace_gold_samples(1, &[gold_sample(60.0, 100.0)])
        .unwrap();

    assert_eq!(db.recordings_awaiting_summary(0).unwrap(), vec![(1, 7)]);
}

/// The case the curve branch is for: `patch` swallows a timeline that
/// is not ready yet and writes the summary anyway, so the row has its
/// `patch` and no curve. A Practice Tool exemption must not reach it.
#[test]
fn the_resume_sweep_still_waits_for_a_curve_the_timeline_owed() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/ranked.mp4".into(),
        started_at: 10_000,
        game_id: Some(7),
        queue: Some(420),
        game_mode: Some("CLASSIC".into()),
        win: Some(true),
        role: Some("Jungle".into()),
        patch: Some("16.18.123.4567".into()),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    db.insert_samples(1, &[live_sample(30.0)]).unwrap();

    assert_eq!(db.recordings_awaiting_summary(0).unwrap(), vec![(1, 7)]);
}

/// The curve is placed through the live samples' alignment, so a
/// recording whose poller never came up can never gain one. Its summary
/// has landed; asking again would only repeat the request.
#[test]
fn the_resume_sweep_does_not_wait_for_a_curve_that_cannot_be_drawn() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/no-poller.mp4".into(),
        started_at: 10_000,
        game_id: Some(7),
        patch: Some("16.18".into()),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    assert!(db.recordings_awaiting_summary(0).unwrap().is_empty());
}

/// #192's guard, on the path it was missing from: a recording in flight
/// is the one game match history cannot know about yet.
#[test]
fn the_resume_sweep_skips_a_recording_still_in_flight() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/live.mp4".into(),
        started_at: 10_000,
        game_id: Some(7),
        finished_at: None,
        ..Default::default()
    })
    .unwrap();
    db.insert_samples(1, &[live_sample(30.0)]).unwrap();

    assert!(db.recordings_awaiting_summary(0).unwrap().is_empty());
}

/// The override in #127: the LCU's board replaces the live one, where
/// `fill_scoreboard` deliberately would not.
#[test]
fn replacing_a_scoreboard_overwrites_one_that_is_already_there() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/live.mp4".into(),
        started_at: 1,
        scoreboard_json: Some(r#"{"from":"live"}"#.into()),
        cs: Some(100),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    // The fill-only writer refuses, which is what it is for.
    assert!(
        !db.fill_scoreboard(1, r#"{"from":"lcu"}"#, Some(262))
            .unwrap()
    );
    assert!(
        db.replace_scoreboard(1, r#"{"from":"lcu"}"#, Some(262))
            .unwrap()
    );

    let row = db.get_recording(1).unwrap().unwrap();
    assert_eq!(row.scoreboard_json.as_deref(), Some(r#"{"from":"lcu"}"#));
    assert_eq!(
        row.cs,
        Some(262),
        "the settled figure wins over the live one"
    );
}

/// `cs` coalesces the opposite way round from `fill_scoreboard`, and a
/// null must never erase a good live value.
#[test]
fn replacing_a_scoreboard_without_a_cs_keeps_the_one_already_there() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/live.mp4".into(),
        started_at: 1,
        scoreboard_json: Some(r#"{"from":"live"}"#.into()),
        cs: Some(100),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    assert!(db.replace_scoreboard(1, r#"{"from":"lcu"}"#, None).unwrap());
    assert_eq!(db.get_recording(1).unwrap().unwrap().cs, Some(100));
}

/// The case #137 is about: complete in every other respect, no curve.
#[test]
fn a_row_matched_to_a_game_but_missing_its_gold_curve_is_a_candidate() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/no-curve.mp4".into(),
        started_at: 1,
        champion: Some("Shyvana".into()),
        win: Some(true),
        role: Some("Jungle".into()),
        patch: Some("16.17".into()),
        queue: Some(420),
        game_id: Some(7),
        scoreboard_json: Some("{}".into()),
        cs: Some(262),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    // The live poller ran, so there is an alignment to draw a curve
    // through.
    db.insert_samples(1, &[live_sample(30.0)]).unwrap();

    let candidates = db.recordings_missing_metadata().unwrap();
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].needs_gold);
}

/// #209's rule, on the backfill. A Practice Tool game reaches match
/// history, so it has a `game_id`, a `queue` and a `patch`, and its
/// poller wrote samples; but it has no enemy team, so its timeline
/// yields no gold and it never gets a curve. It never gets a `role`
/// either, which is what still selects it.
#[test]
fn the_backfill_does_not_ask_a_practice_tool_game_for_a_gold_curve() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/practice.mp4".into(),
        started_at: 1,
        champion: Some("Shyvana".into()),
        win: Some(false),
        role: None,
        patch: Some("16.18.123.4567".into()),
        queue: Some(3140),
        game_mode: Some("PRACTICETOOL".into()),
        game_id: Some(7),
        scoreboard_json: Some("{}".into()),
        cs: Some(40),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    db.insert_samples(1, &[live_sample(30.0), live_sample(31.0)])
        .unwrap();

    let candidates = db.recordings_missing_metadata().unwrap();
    assert_eq!(candidates.len(), 1, "scanned for the role it never has");
    assert!(!candidates[0].needs_gold);
}

/// The exemption is by mode, not by shape: the same row from a game
/// with an enemy team still owes its curve.
#[test]
fn the_backfill_still_asks_a_classic_game_for_its_gold_curve() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/ranked.mp4".into(),
        started_at: 1,
        champion: Some("Shyvana".into()),
        win: Some(false),
        role: None,
        patch: Some("16.18.123.4567".into()),
        queue: Some(420),
        game_mode: Some("CLASSIC".into()),
        game_id: Some(7),
        scoreboard_json: Some("{}".into()),
        cs: Some(40),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();
    db.insert_samples(1, &[live_sample(30.0)]).unwrap();

    let candidates = db.recordings_missing_metadata().unwrap();
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].needs_gold);
}

/// A recording whose poller never came up has no alignment, so
/// `write_gold_series` gives up before asking. Complete in every other
/// column, it is not a candidate at all.
#[test]
fn the_backfill_does_not_ask_for_a_curve_that_cannot_be_drawn() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/no-poller.mp4".into(),
        started_at: 1,
        champion: Some("Shyvana".into()),
        win: Some(true),
        role: Some("Jungle".into()),
        patch: Some("16.17".into()),
        queue: Some(420),
        game_id: Some(7),
        scoreboard_json: Some("{}".into()),
        cs: Some(262),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    assert!(db.recordings_missing_metadata().unwrap().is_empty());
}

/// The narrowing that keeps the report honest. A recording with no
/// `game_id` never reached match history — a custom game, a practice-tool
/// run, or one whose poller never came up — so it can never gain a curve
/// and must not sit in the candidate list forever asking to be retried.
#[test]
fn a_recording_that_never_reached_match_history_is_not_asked_for_gold() {
    let db = Db::open_temporary().unwrap();
    db.insert_recording(&NewRecording {
        path: "/practice.mp4".into(),
        started_at: 1,
        champion: Some("Shyvana".into()),
        win: Some(true),
        role: Some("Jungle".into()),
        patch: Some("16.17".into()),
        queue: Some(420),
        game_id: None,
        scoreboard_json: Some("{}".into()),
        cs: Some(262),
        finished_at: Some(1),
        ..Default::default()
    })
    .unwrap();

    let candidates = db.recordings_missing_metadata().unwrap();
    // Selected for its missing `game_id`, but not asked for a curve.
    assert_eq!(candidates.len(), 1);
    assert!(!candidates[0].needs_gold);
}

fn gold_sample(game_time_s: f64, gold: f64) -> NewSample {
    NewSample {
        game_time_s,
        video_time_s: game_time_s + 5.0,
        our_team: Some("ORDER".into()),
        gold_diff: Some(gold),
        ..Default::default()
    }
}

/// The patch can be run again — `dev_patch_match_summary` exists to do
/// exactly that — so a second run has to replace the curve rather than
/// draw a second one on top of it.
#[test]
fn replacing_the_gold_series_is_idempotent() {
    let db = Db::open_temporary().unwrap();
    let id = recording_with_samples(&db, &[sample(10.0, 100.0, 1), sample(20.0, 200.0, 2)]);

    for gold in [500.0, 900.0] {
        db.replace_gold_samples(id, &[gold_sample(0.0, gold), gold_sample(60.0, gold)])
            .unwrap();
    }

    let rows = db.get_samples(id).unwrap();
    let gold_only: Vec<_> = rows.iter().filter(|r| r.kill_diff.is_none()).collect();
    assert_eq!(gold_only.len(), 2, "the second run replaced the first");
    assert!(gold_only.iter().all(|r| r.gold_diff == Some(900.0)));

    // And the live 1 Hz rows are untouched by any of it.
    assert_eq!(rows.iter().filter(|r| r.kill_diff.is_some()).count(), 2);
}

fn recording_with_samples(db: &Db, samples: &[NewSample]) -> i64 {
    let id = db
        .insert_recording(&NewRecording {
            path: "/game.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();
    db.insert_samples(id, samples).unwrap();
    id
}

#[test]
fn get_samples_returns_them_ordered_by_video_time() {
    let db = Db::open_temporary().unwrap();
    // Inserted out of order — get_samples must sort them, since the
    // graph renderer walks the series assuming monotonic time.
    let id = recording_with_samples(
        &db,
        &[
            sample(30.0, 900.0, 2),
            sample(10.0, 100.0, 0),
            sample(20.0, -400.0, -1),
        ],
    );

    let rows = db.get_samples(id).unwrap();
    let times: Vec<f64> = rows.iter().map(|r| r.video_time_s).collect();
    assert_eq!(times, vec![10.0, 20.0, 30.0]);
}

/// Negative diffs are the whole point of the metric — a column typed or
/// bound wrongly would clamp "behind" to zero and the curve would only
/// ever show good news.
#[test]
fn sample_diffs_round_trip_with_their_sign_intact() {
    let db = Db::open_temporary().unwrap();
    let id = recording_with_samples(&db, &[sample(10.0, -2750.5, -3)]);

    let row = &db.get_samples(id).unwrap()[0];
    assert_eq!(row.gold_diff, Some(-2750.5));
    assert_eq!(row.kill_diff, Some(-3));
    assert_eq!(row.our_team, Some("ORDER".to_string()));
    assert_eq!(row.our_gold, Some(450.0));
}

/// A poll where the active player couldn't be matched in `allPlayers`
/// still gets a row, with the metrics NULL rather than a guessed side.
#[test]
fn sample_with_unknown_team_stores_nulls() {
    let db = Db::open_temporary().unwrap();
    let id = recording_with_samples(
        &db,
        &[NewSample {
            game_time_s: 5.0,
            video_time_s: 10.0,
            ..Default::default()
        }],
    );

    let row = &db.get_samples(id).unwrap()[0];
    assert_eq!(row.our_team, None);
    assert_eq!(row.gold_diff, None);
    assert_eq!(row.kill_diff, None);
}

#[test]
fn get_samples_for_recording_with_none_is_empty() {
    let db = Db::open_temporary().unwrap();
    let id = recording_with_samples(&db, &[]);
    assert!(db.get_samples(id).unwrap().is_empty());
}

#[test]
fn deleting_recording_cascades_to_its_samples() {
    let db = Db::open_temporary().unwrap();
    let id = recording_with_samples(&db, &[sample(10.0, 100.0, 1)]);

    db.delete_recording(id).unwrap();

    let conn = db.pool.read();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM samples", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

/// `fill_ranked` fills and never overwrites.
///
/// The first write is the one taken closest to the game; every later one
/// is staler, so a second call must lose.
#[test]
fn a_rank_is_written_once_and_never_replaced() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    assert!(
        db.fill_ranked(id, "EMERALD", Some("III"), 38, Some(18), Some(20))
            .unwrap()
    );
    assert!(
        !db.fill_ranked(id, "DIAMOND", Some("IV"), 5, Some(80), Some(-75))
            .unwrap(),
        "a later, staler answer must not overwrite the first"
    );

    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(row.tier.as_deref(), Some("EMERALD"));
    assert_eq!(row.division.as_deref(), Some("III"));
    assert_eq!(row.lp_after, Some(38));
}

/// A measured game stores both ends and the movement between them, so a
/// reader never has to re-derive it — and a NULL delta beside a real
/// `lp_after` says the measurement was refused rather than forgotten.
#[test]
fn a_measured_game_stores_both_ends_and_the_movement() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    // Gold IV 98 → Gold III 8: a win worth ten, which the raw numbers
    // would have called minus ninety.
    db.fill_ranked(id, "GOLD", Some("III"), 8, Some(98), Some(10))
        .unwrap();

    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(row.lp_before, Some(98));
    assert_eq!(row.lp_after, Some(8));
    assert_eq!(row.lp_delta, Some(10));
}

/// A game the app only saw the end of keeps its rank and measures
/// nothing. The columns are independent on purpose: a missing delta must
/// not cost the row the standing it does know.
#[test]
fn a_game_with_no_before_keeps_its_rank_and_no_delta() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    db.fill_ranked(id, "EMERALD", Some("III"), 38, None, None)
        .unwrap();

    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(row.tier.as_deref(), Some("EMERALD"));
    assert_eq!(row.lp_after, Some(38));
    assert_eq!(row.lp_before, None);
    assert_eq!(row.lp_delta, None);
}

/// Master and above have no division, and NULL is how that is said.
#[test]
fn an_apex_rank_stores_no_division() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

    db.fill_ranked(id, "MASTER", None, 412, None, None).unwrap();
    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(row.tier.as_deref(), Some("MASTER"));
    assert_eq!(row.division, None);
}

/// **The claim Decision 2 rests on.** The backfill writes through
/// `update_match_metadata`, which must not reach the rank columns — it
/// matches games on the clock and the client only reports the rank held
/// *now*, so filling an old row would stamp this season's rank onto a
/// game played in another one, and it would look entirely plausible.
#[test]
fn the_metadata_patch_cannot_touch_the_rank_columns() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();
    db.fill_ranked(id, "GOLD", Some("II"), 44, Some(24), Some(20))
        .unwrap();

    db.update_match_metadata(
        id,
        &MatchMetadata {
            win: Some(true),
            champion: Some("Viego".into()),
            role: Some("Jungle".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(
        row.champion.as_deref(),
        Some("Viego"),
        "the patch still works"
    );
    assert_eq!(row.tier.as_deref(), Some("GOLD"), "and left the rank alone");
    assert_eq!(row.lp_after, Some(44));
}

/// **The Viego case.** Live Client Data reports a possessed Viego as
/// whoever he possessed, so a game ending mid-possession wrote the wrong
/// champion. The id the LCU answers with cannot be possessed, and the
/// deferred patch is allowed to correct the row from it.
#[test]
fn a_champion_the_game_got_wrong_is_corrected_from_the_id() {
    let db = Db::open_temporary().unwrap();
    let id = a_finalized_row(&db);

    // What the live path wrote while possessing a Vi.
    db.correct_champion(id, "Vi").unwrap();
    assert_eq!(
        db.get_recording(id).unwrap().unwrap().champion.as_deref(),
        Some("Vi")
    );

    // What the client's own champion id resolves to.
    assert!(db.correct_champion(id, "Viego").unwrap());
    assert_eq!(
        db.get_recording(id).unwrap().unwrap().champion.as_deref(),
        Some("Viego")
    );
}

/// The correction is a method of its own precisely so the shared patch
/// stays incapable of it — the backfill goes through that one, and it
/// matches games on the clock rather than by id.
#[test]
fn the_shared_patch_still_cannot_rename_a_champion() {
    let db = Db::open_temporary().unwrap();
    let id = a_finalized_row(&db);
    db.correct_champion(id, "Viego").unwrap();

    db.update_match_metadata(
        id,
        &MatchMetadata {
            champion: Some("Vi".into()),
            win: Some(true),
            ..Default::default()
        },
    )
    .unwrap();

    let row = db.get_recording(id).unwrap().unwrap();
    assert_eq!(
        row.champion.as_deref(),
        Some("Viego"),
        "the backfill's path must not rename"
    );
    assert_eq!(row.win, Some(true), "while still patching what it may");
}

#[test]
fn the_capture_check_report_round_trips_and_a_garbled_one_reads_as_none() {
    use crate::capture_check::{CAPTURE_CHECK_KEY, CaptureCheckReport};
    let db = Db::open_temporary().unwrap();
    assert_eq!(db.get_capture_check().unwrap(), None);
    let report = CaptureCheckReport {
        ran_at_ms: 1_700_000_000_000,
        app_version: "2.0.0".into(),
        windows_build: Some(26100),
        level: "standard".into(),
        bitrate_bps: 8_000_000,
        audio_preset: "game".into(),
        seconds: 10,
        verdict: "No problems".into(),
        parts: Vec::new(),
    };
    db.set_capture_check(&report).unwrap();
    assert_eq!(db.get_capture_check().unwrap(), Some(report));
    db.set_ui_pref(CAPTURE_CHECK_KEY, "{not json").unwrap();
    assert_eq!(db.get_capture_check().unwrap(), None);
}

#[test]
fn the_uploads_paused_flag_round_trips_and_an_unrecognised_value_reads_as_not_paused() {
    use super::settings::{UPLOADS_PAUSED_KEY, uploads_paused_from};
    let db = Db::open_temporary().unwrap();
    assert!(!db.get_uploads_paused().unwrap());
    db.set_uploads_paused(true).unwrap();
    assert!(db.get_uploads_paused().unwrap());
    assert_eq!(db.get_ui_prefs().unwrap()[UPLOADS_PAUSED_KEY], "true");
    db.set_uploads_paused(false).unwrap();
    assert!(!db.get_uploads_paused().unwrap());
    assert_eq!(db.get_ui_prefs().unwrap()[UPLOADS_PAUSED_KEY], "false");
    db.set_ui_pref(UPLOADS_PAUSED_KEY, "maybe").unwrap();
    assert!(!db.get_uploads_paused().unwrap());

    assert_eq!(uploads_paused_from(None), Some(false));
    assert_eq!(uploads_paused_from(Some("")), Some(false));
    assert_eq!(uploads_paused_from(Some("false")), Some(false));
    assert_eq!(uploads_paused_from(Some("true")), Some(true));
    assert_eq!(uploads_paused_from(Some("yes")), None);
}

#[test]
fn the_cloud_policy_round_trips_and_an_unrecognised_value_reads_as_its_default() {
    use super::settings::{
        CLOUD_AUDIO_KEY, CLOUD_INCLUDE_CUSTOM_KEY, CLOUD_MAX_UPLOAD_KBPS_KEY, CLOUD_METERED_KEY,
        CLOUD_MIN_DURATION_KEY, CLOUD_POLICY_KEY, cloud_policy_from,
    };
    use crate::cloud::auto::{AudioChoice, CloudPolicy, MeteredChoice, UploadTrigger};
    let db = Db::open_temporary().unwrap();
    assert_eq!(db.get_cloud_policy().unwrap(), CloudPolicy::default());
    let policy = CloudPolicy {
        trigger: UploadTrigger::Ranked,
        min_duration_s: 90,
        include_custom: true,
        max_upload_kbps: Some(2500),
        metered: MeteredChoice::Upload,
        audio: AudioChoice::Game,
    };
    db.set_cloud_policy(&policy).unwrap();
    assert_eq!(db.get_cloud_policy().unwrap(), policy);
    let kv = db.get_ui_prefs().unwrap();
    assert_eq!(kv[CLOUD_POLICY_KEY], "ranked");
    assert_eq!(kv[CLOUD_MIN_DURATION_KEY], "90");
    assert_eq!(kv[CLOUD_INCLUDE_CUSTOM_KEY], "true");
    assert_eq!(kv[CLOUD_MAX_UPLOAD_KBPS_KEY], "2500");
    assert_eq!(kv[CLOUD_METERED_KEY], "upload");
    assert_eq!(kv[CLOUD_AUDIO_KEY], "game");

    // No cap deletes its key.
    let uncapped = CloudPolicy {
        max_upload_kbps: None,
        ..policy
    };
    db.set_cloud_policy(&uncapped).unwrap();
    assert_eq!(db.get_cloud_policy().unwrap(), uncapped);
    assert!(
        !db.get_ui_prefs()
            .unwrap()
            .contains_key(CLOUD_MAX_UPLOAD_KBPS_KEY)
    );

    db.set_ui_pref(CLOUD_POLICY_KEY, "always").unwrap();
    db.set_ui_pref(CLOUD_MIN_DURATION_KEY, "-4").unwrap();
    db.set_ui_pref(CLOUD_INCLUDE_CUSTOM_KEY, "yes").unwrap();
    db.set_ui_pref(CLOUD_MAX_UPLOAD_KBPS_KEY, "999").unwrap();
    db.set_ui_pref(CLOUD_METERED_KEY, "sometimes").unwrap();
    db.set_ui_pref(CLOUD_AUDIO_KEY, "everything").unwrap();
    assert_eq!(db.get_cloud_policy().unwrap(), CloudPolicy::default());
    db.set_ui_pref(CLOUD_MAX_UPLOAD_KBPS_KEY, "1000001")
        .unwrap();
    assert_eq!(db.get_cloud_policy().unwrap().max_upload_kbps, None);

    let (p, warnings) = cloud_policy_from(None, Some(""), None, Some(""), None, Some(""));
    assert_eq!(p, CloudPolicy::default());
    assert!(warnings.is_empty());
    let (_, warnings) = cloud_policy_from(
        Some("x"),
        Some("y"),
        Some("z"),
        Some("w"),
        Some("v"),
        Some("u"),
    );
    assert_eq!(warnings.len(), 6);
}

#[test]
fn a_poll_that_cannot_read_the_skin_never_clears_it() {
    let db = Db::open_temporary().unwrap();
    let id = db.begin_recording("C:/vods/skin.mp4", 1_000, None).unwrap();
    assert_eq!(db.recording_skin(id).unwrap(), None);

    let poll = |skin_num| LiveMatch {
        champion: Some("Nasus".into()),
        skin_num,
        ..Default::default()
    };
    db.update_live_summary(id, &poll(Some(23))).unwrap();
    db.update_live_summary(id, &poll(None)).unwrap();
    assert_eq!(db.recording_skin(id).unwrap(), Some(23));
    db.update_live_summary(id, &poll(Some(0))).unwrap();
    assert_eq!(db.recording_skin(id).unwrap(), Some(0));
}
