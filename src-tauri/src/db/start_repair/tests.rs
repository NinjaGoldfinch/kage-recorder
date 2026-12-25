use super::*;
use crate::db::finalize::Finalize;
use crate::db::review::GameFacts;
use crate::db::{
    MIGRATIONS, NewMarker, NewRecording, NewSample, UploadReason, UploadState, reconcile,
};
use crate::settle::{States, StepState};
use std::path::{Path, PathBuf};

/// The schema version just before the start repair's migration.
const BEFORE_THE_REPAIR: usize = 26;

/// `(game_time_s, video_time_s)`.
type Point = (f64, f64);

fn sample(&(game_time_s, video_time_s): &Point, gold_diff: Option<f64>) -> NewSample {
    NewSample {
        game_time_s,
        video_time_s,
        gold_diff,
        ..Default::default()
    }
}

fn markers_at(points: &[Point]) -> Vec<NewMarker> {
    points
        .iter()
        .map(|&(game_time_s, video_time_s)| NewMarker {
            game_time_s,
            video_time_s,
            kind: "kill".into(),
            payload_json: "{}".into(),
        })
        .collect()
}

/// A finished recording as one stored before the repair: due a check.
fn due(db: &Db, path: &str, live: &[Point], gold: &[Point], markers: &[Point]) -> i64 {
    let id = db
        .insert_recording(&NewRecording {
            path: path.into(),
            started_at: 1,
            finished_at: Some(2),
            duration_s: Some(900.0),
            size_bytes: 10,
            ..Default::default()
        })
        .unwrap();
    let samples: Vec<NewSample> = live
        .iter()
        .map(|p| sample(p, None))
        .chain(gold.iter().map(|p| sample(p, Some(100.0))))
        .collect();
    db.insert_samples(id, &samples).unwrap();
    db.insert_markers(id, &markers_at(markers)).unwrap();
    sql(
        db,
        &format!("UPDATE recordings SET start_checked = 0 WHERE id = {id}"),
    );
    id
}

fn sql(db: &Db, sql: &str) {
    db.pool.write().execute_batch(sql).unwrap();
}

fn number(db: &Db, sql: &str) -> Option<i64> {
    db.pool.write().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Every stored row of a recording, by id.
fn rows(db: &Db, table: &str, id: i64) -> Vec<(i64, f64, f64)> {
    let conn = db.pool.read();
    let mut stmt = conn
        .prepare(&format!(
            "SELECT id, game_time_s, video_time_s FROM {table}
             WHERE recording_id = ?1 ORDER BY id"
        ))
        .unwrap();
    stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn videos(db: &Db, table: &str, id: i64) -> Vec<f64> {
    rows(db, table, id).iter().map(|r| r.2).collect()
}

#[track_caller]
fn close(got: &[f64], want: &[f64]) {
    assert_eq!(got.len(), want.len(), "{got:?} != {want:?}");
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 1e-6, "{got:?} != {want:?}");
    }
}

/// A tick while loading placed two readings and a marker at 0.9s; the game
/// starts 19.9s into the video.
fn stored_on_a_tick(db: &Db, path: &str) -> i64 {
    due(
        db,
        path,
        &[
            (0.0, 0.9),
            (0.1, 1.0),
            (1.0, 20.9),
            (2.0, 21.9),
            (3.0, 22.9),
        ],
        &[(0.0, 0.9), (60.0, 60.9), (120.0, 120.9)],
        &[(0.5, 1.4), (30.0, 49.9)],
    )
}

#[test]
fn a_row_moves_only_past_the_tolerance_and_never_below_zero() {
    assert_eq!(placed(10.0, 10.0, 19.9), Some(29.9));
    assert_eq!(placed(10.0, 29.0, 19.9), None);
    assert_eq!(placed(10.0, 30.9, 19.9), None);
    assert_eq!(placed(10.0, 31.0, 19.9), Some(29.9));
    assert_eq!(placed(598.0, 598.0, -600.0), Some(0.0));
    assert_eq!(placed(598.0, 0.0, -600.0), None);
    assert_eq!(placed(f64::NAN, 5.0, 10.0), None);
}

#[test]
fn rows_placed_through_a_tick_move_to_the_measured_start() {
    let db = Db::open_temporary().unwrap();
    let id = stored_on_a_tick(&db, "a.mp4");
    let run = game_start::find_run(&db.live_points(id).unwrap()).unwrap();
    let ids_before: Vec<i64> = rows(&db, "samples", id).iter().map(|r| r.0).collect();

    let repaired = db.repair_start(id).unwrap().unwrap();

    close(
        &[repaired.old_start_s, repaired.new_start_s],
        &[0.9, run.start_s],
    );
    assert_eq!((repaired.markers, repaired.samples), (1, 5));
    close(
        &videos(&db, "samples", id),
        &[19.9, 20.0, 20.9, 21.9, 22.9, 19.9, 79.9, 139.9],
    );
    close(&videos(&db, "markers", id), &[20.4, 49.9]);
    for (_, game, video) in rows(&db, "samples", id) {
        assert!((video - game - repaired.new_start_s).abs() < 1e-6);
    }
    let ids_after: Vec<i64> = rows(&db, "samples", id).iter().map(|r| r.0).collect();
    assert_eq!(ids_after, ids_before);
}

#[test]
fn a_recording_that_is_right_or_unmeasured_is_left_as_it_was() {
    let db = Db::open_temporary().unwrap();
    let right = due(
        &db,
        "right.mp4",
        &[(0.0, 19.9), (1.0, 20.9), (2.0, 21.9), (3.0, 22.9)],
        &[(60.0, 79.9)],
        &[(0.5, 20.4)],
    );
    let trimmed = due(
        &db,
        "trimmed.mp4",
        &[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0), (3.0, 3.0)],
        &[(0.0, 0.0), (60.0, 60.0)],
        &[(0.5, 0.5)],
    );
    let reconnect = due(
        &db,
        "reconnect.mp4",
        &[(600.0, 0.0), (601.0, 1.0), (602.0, 2.0)],
        &[(60.0, 0.0), (660.0, 60.0)],
        &[(598.0, 0.0)],
    );
    let unmeasured = due(
        &db,
        "frozen.mp4",
        &[(0.0, 0.9), (0.1, 1.0), (0.1, 30.0)],
        &[(60.0, 60.9)],
        &[(0.5, 1.4)],
    );
    for id in [right, trimmed, reconnect, unmeasured] {
        let before = (rows(&db, "samples", id), rows(&db, "markers", id));
        assert_eq!(db.repair_start(id).unwrap(), None, "recording {id}");
        assert_eq!((rows(&db, "samples", id), rows(&db, "markers", id)), before);
    }
    assert_eq!(
        number(
            &db,
            "SELECT COUNT(*) FROM recordings WHERE start_checked = 0"
        ),
        Some(0)
    );
}

#[test]
fn live_rows_and_markers_after_a_pause_stay() {
    let db = Db::open_temporary().unwrap();
    // The game is paused for 30s at 3s: what follows sits 30s further into the
    // video, and that is right.
    let id = due(
        &db,
        "a.mp4",
        &[
            (0.0, 0.9),
            (0.1, 1.0),
            (1.0, 20.9),
            (2.0, 21.9),
            (3.0, 22.9),
            (4.0, 53.9),
        ],
        &[],
        &[(0.5, 1.4), (4.0, 53.9)],
    );
    assert_eq!(repair_starts(&db), 1);
    close(
        &videos(&db, "samples", id),
        &[19.9, 20.0, 20.9, 21.9, 22.9, 53.9],
    );
    close(&videos(&db, "markers", id), &[20.4, 53.9]);
}

#[test]
fn an_unfinished_recording_stays_due() {
    let db = Db::open_temporary().unwrap();
    let id = stored_on_a_tick(&db, "a.mp4");
    sql(&db, "UPDATE recordings SET finished_at = NULL");
    let before = rows(&db, "samples", id);
    assert_eq!(repair_starts(&db), 0);
    assert_eq!(db.repair_start(id).unwrap(), None);
    assert_eq!(rows(&db, "samples", id), before);
    assert_eq!(number(&db, "SELECT start_checked FROM recordings"), Some(0));
}

#[test]
fn a_recording_trimmed_on_a_wrong_start_is_repaired() {
    let db = Db::open_temporary().unwrap();
    // The tick's rows, 0.9s cut from the front.
    let id = due(
        &db,
        "a.mp4",
        &[
            (0.0, 0.0),
            (0.1, 0.1),
            (1.0, 20.0),
            (2.0, 21.0),
            (3.0, 22.0),
        ],
        &[(60.0, 60.0)],
        &[],
    );
    assert_eq!(repair_starts(&db), 1);
    close(
        &videos(&db, "samples", id),
        &[19.0, 19.1, 20.0, 21.0, 22.0, 79.0],
    );
}

#[test]
fn rows_a_killed_daemon_left_move_too() {
    let db = Db::open_temporary().unwrap();
    let from_loading = due(
        &db,
        "a.mp4",
        &[
            (0.0, 0.0),
            (0.1, 1.0),
            (1.0, 21.0),
            (2.0, 22.0),
            (3.0, 23.0),
        ],
        &[],
        &[],
    );
    let mid_game = due(
        &db,
        "b.mp4",
        &[(600.0, 600.0), (601.0, 1.0), (602.0, 2.0), (603.0, 3.0)],
        &[],
        &[(598.0, 598.0)],
    );
    assert_eq!(repair_starts(&db), 2);
    close(
        &videos(&db, "samples", from_loading),
        &[20.0, 20.1, 21.0, 22.0, 23.0],
    );
    close(&videos(&db, "samples", mid_game), &[0.0, 1.0, 2.0, 3.0]);
    close(&videos(&db, "markers", mid_game), &[0.0]);
}

#[test]
fn a_note_keeps_its_marker_and_a_stored_offset_is_written_again() {
    let db = Db::open_temporary().unwrap();
    let id = stored_on_a_tick(&db, "a.mp4");
    let other = stored_on_a_tick(&db, "b.mp4");
    let game = db.ensure_game_for_recording(id).unwrap();
    let empty = db.ensure_game_for_recording(other).unwrap();
    let marker = rows(&db, "markers", id)[0].0;
    sql(
        &db,
        &format!(
            "UPDATE games SET recording_offset_ms = -900 WHERE id = {game};
             UPDATE games SET recording_offset_ms = NULL WHERE id = {empty};
             INSERT INTO notes (game_id, ts_ms, kind, body, marker_id)
                VALUES ({game}, 500, 'mistake', 'x', {marker});"
        ),
    );

    assert_eq!(repair_starts(&db), 2);

    assert_eq!(number(&db, "SELECT marker_id FROM notes"), Some(marker));
    let sent = crate::cloud::review::document(
        &db.get_markers(id).unwrap(),
        &db.get_samples(id).unwrap(),
        None,
    )
    .recording_offset_ms;
    assert_eq!(sent, Some(-19_900));
    let stored = |game: i64| {
        number(
            &db,
            &format!("SELECT recording_offset_ms FROM games WHERE id = {game}"),
        )
    };
    assert_eq!(stored(game), sent);
    assert_eq!(stored(empty), None);
}

#[test]
fn only_a_done_upload_with_a_vod_is_owed_and_nothing_else_is_written() {
    let db = Db::open_temporary().unwrap();
    let upload = |path: &str, state: UploadState, vod: Option<&str>| {
        let id = stored_on_a_tick(&db, path);
        db.upload_enqueue(id, &format!("client-{id}"), path, 10, UploadReason::Auto, 1)
            .unwrap();
        db.upload_set_state(id, state).unwrap();
        if let Some(vod) = vod {
            db.upload_set_vod_id(id, vod).unwrap();
        }
        id
    };
    let done = upload("a.mp4", UploadState::Done, Some("vod-a"));
    let queued = upload("b.mp4", UploadState::Queued, Some("vod-b"));
    let bare = upload("c.mp4", UploadState::Done, None);
    sql(&db, "UPDATE recordings SET trim_state = 'done'");
    let before = db.upload_row(done).unwrap();

    assert_eq!(repair_starts(&db), 3);

    let owed: Vec<(i64, Option<String>)> = db
        .upload_queue_rows()
        .unwrap()
        .into_iter()
        .map(|r| (r.upload.recording_id, r.review_owed_for))
        .collect();
    for (id, want) in [(done, Some("vod-a")), (queued, None), (bare, None)] {
        assert!(owed.contains(&(id, want.map(str::to_string))), "{owed:?}");
    }
    assert_eq!(db.upload_row(done).unwrap(), before);
    assert_eq!(
        number(
            &db,
            "SELECT COUNT(*) FROM recordings
             WHERE trim_state = 'done' AND duration_s = 900 AND size_bytes = 10"
        ),
        Some(3)
    );
}

#[test]
fn a_recording_is_checked_once_and_a_new_one_never() {
    let db = Db::open_temporary().unwrap();
    let id = stored_on_a_tick(&db, "a.mp4");
    assert_eq!(repair_starts(&db), 1);
    sql(
        &db,
        "UPDATE samples SET video_time_s = 0.5 WHERE game_time_s < 1",
    );
    let spoiled = rows(&db, "samples", id);
    assert_eq!(repair_starts(&db), 0);
    assert_eq!(rows(&db, "samples", id), spoiled);

    db.insert_recording(&NewRecording {
        path: "new.mp4".into(),
        started_at: 1,
        finished_at: Some(2),
        ..Default::default()
    })
    .unwrap();
    assert!(db.recordings_due_a_start_check().unwrap().is_empty());
}

#[test]
fn the_migration_marks_only_the_rows_already_there() {
    let mut conn = Connection::open_in_memory().unwrap();
    MIGRATIONS
        .0
        .to_version(&mut conn, BEFORE_THE_REPAIR)
        .unwrap();
    conn.execute_batch(
        "INSERT INTO recordings (path, started_at, finished_at) VALUES ('a.mp4', 1, 2);",
    )
    .unwrap();
    Db::init(&mut conn).unwrap();
    conn.execute_batch(
        "INSERT INTO recordings (path, started_at, finished_at) VALUES ('b.mp4', 1, 2);",
    )
    .unwrap();
    let checked: Vec<i64> = conn
        .prepare("SELECT start_checked FROM recordings ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(checked, vec![0, 1]);
}

/// A directory of its own for one test, under the system's.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kage-start-repair-test-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn start_checked(db: &Db, id: i64) -> Option<i64> {
    number(
        db,
        &format!("SELECT start_checked FROM recordings WHERE id = {id}"),
    )
}

/// The ids and times of every sample and every marker of a recording.
type Rows = Vec<(i64, f64, f64)>;

fn all_rows(db: &Db, id: i64) -> (Rows, Rows) {
    (rows(db, "samples", id), rows(db, "markers", id))
}

/// A recording whose daemon was killed: opened, written by the polls, and
/// finished by startup recovery.
fn recovered(db: &Db, dir: &Path, name: &str, live: &[Point], markers: &[Point]) -> i64 {
    let file = dir.join(name);
    std::fs::write(&file, b"partial").unwrap();
    let id = db
        .begin_recording(&file.to_string_lossy(), 1_000, None)
        .unwrap();
    let samples: Vec<NewSample> = live.iter().map(|p| sample(p, None)).collect();
    db.insert_samples(id, &samples).unwrap();
    db.insert_markers(id, &markers_at(markers)).unwrap();
    assert_eq!(start_checked(db, id), Some(1));
    let before = all_rows(db, id);

    reconcile::recover_unfinished(db, None).unwrap();

    assert_eq!(start_checked(db, id), Some(0));
    assert!(db.recordings_due_a_start_check().unwrap().contains(&id));
    assert_eq!(all_rows(db, id), before);
    id
}

#[test]
fn a_recovered_recordings_loading_screen_rows_move_to_the_measured_start() {
    let db = Db::open_temporary().unwrap();
    let dir = temp_dir("loading");
    let id = recovered(
        &db,
        &dir,
        "a.mp4",
        &[
            (0.0, 0.0),
            (0.1, 1.0),
            (1.0, 21.0),
            (2.0, 22.0),
            (3.0, 23.0),
        ],
        &[(30.0, 50.0)],
    );
    let (samples, markers) = all_rows(&db, id);

    assert_eq!(repair_starts(&db), 1);

    close(&videos(&db, "samples", id), &[20.0, 20.1, 21.0, 22.0, 23.0]);
    assert_eq!(rows(&db, "markers", id), markers);
    let ids = |rows: &Rows| rows.iter().map(|r| r.0).collect::<Vec<_>>();
    assert_eq!(ids(&rows(&db, "samples", id)), ids(&samples));
    assert_eq!(start_checked(&db, id), Some(1));
    assert_eq!(repair_starts(&db), 0);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_recovered_mid_game_recordings_first_rows_move_and_not_below_zero() {
    let db = Db::open_temporary().unwrap();
    let dir = temp_dir("mid-game");
    let id = recovered(
        &db,
        &dir,
        "a.mp4",
        &[(595.0, 595.0), (596.0, 6.0), (597.0, 7.0), (598.0, 8.0)],
        &[(592.0, 592.0), (589.0, 589.0)],
    );

    assert_eq!(repair_starts(&db), 1);

    close(&videos(&db, "samples", id), &[5.0, 6.0, 7.0, 8.0]);
    close(&videos(&db, "markers", id), &[2.0, 0.0]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_recovered_recording_that_is_right_or_unmeasured_is_checked_once_and_left() {
    let db = Db::open_temporary().unwrap();
    let dir = temp_dir("left");
    // The first row is half a second off, inside the tolerance.
    let right = recovered(
        &db,
        &dir,
        "right.mp4",
        &[(0.0, 20.5), (1.0, 21.0), (2.0, 22.0), (3.0, 23.0)],
        &[(30.0, 50.0)],
    );
    // Killed before the samples held a run.
    let unmeasured = recovered(&db, &dir, "unmeasured.mp4", &[(0.0, 0.0), (0.1, 1.0)], &[]);
    let before = [right, unmeasured].map(|id| all_rows(&db, id));

    assert_eq!(repair_starts(&db), 0);

    for (id, before) in [right, unmeasured].into_iter().zip(before) {
        assert_eq!(all_rows(&db, id), before, "recording {id}");
        assert_eq!(start_checked(&db, id), Some(1));
    }
    assert!(db.recordings_due_a_start_check().unwrap().is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_recording_that_finalizes_is_never_due() {
    let db = Db::open_temporary().unwrap();
    let live: Vec<NewSample> = [
        (0.0, 0.0),
        (0.1, 1.0),
        (1.0, 21.0),
        (2.0, 22.0),
        (3.0, 23.0),
    ]
    .iter()
    .map(|p| sample(p, None))
    .collect();
    let markers = markers_at(&[(0.5, 1.4)]);
    let finalize = |path: &str, opened: Option<i64>| {
        db.finalize_recording(&Finalize {
            opened,
            game_id: None,
            row: NewRecording {
                path: path.into(),
                started_at: 1,
                finished_at: Some(2),
                ..Default::default()
            },
            markers: markers.clone(),
            samples: live.clone(),
            facts: GameFacts::default(),
            settle: States {
                remux: StepState::Done,
                trim: StepState::NotNeeded,
                summary: StepState::NotNeeded,
            },
        })
        .unwrap()
    };
    let opened = db.begin_recording("opened.mp4", 1, None).unwrap();
    db.insert_samples(opened, &live).unwrap();
    db.insert_markers(opened, &markers).unwrap();
    let ids = [
        finalize("opened.mp4", Some(opened)),
        finalize("by-path.mp4", None),
    ];
    let before = ids.map(|id| all_rows(&db, id));

    for id in ids {
        assert_eq!(start_checked(&db, id), Some(1));
    }
    assert!(db.recordings_due_a_start_check().unwrap().is_empty());
    assert_eq!(repair_starts(&db), 0);
    assert_eq!(ids.map(|id| all_rows(&db, id)), before);
}
