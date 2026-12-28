//! Which columns Kage's own save functions fill, compared with `written.txt`.
//!
//! The test saves made-up rows through the functions the app runs, and looks at
//! every column after each call, because a later save can clear one. A column
//! is filled when it has held a value that is not NULL, not the column's
//! default, and not already there in a freshly migrated database. Nothing here
//! writes with SQL, or with a `Db` method only tests have.
//!
//! The migration guard runs this file from the change, and runs the test
//! `written_txt_matches_what_the_save_functions_fill` by that name. Renaming it
//! is a change to the guard.

use crate::cloud::account::AccountKey;
use crate::db::documents::{ArchiveOutcome, DocumentKind};
use crate::db::finalize::Finalize;
use crate::db::review::{
    GameFacts, GameResult, LaneRating, MentalRating, NoteKind, ObjectiveCategory, ObjectiveStatus,
    ReviewInput, TakeawayOwner,
};
use crate::db::{
    Db, Enqueue, LiveMatch, MatchMetadata, NewMarker, NewRecording, NewSample, RetentionPolicy,
    UploadReason, VodVisibility,
};
use crate::settle::{States, StepState};
use rusqlite::Connection;
use rusqlite::types::Value;
use std::collections::{BTreeSet, HashMap};

const WRITTEN: &str = include_str!("written.txt");
const FILE: &str = "src-tauri/src/db/migrations/written.txt";

struct Column {
    table: String,
    name: String,
    /// The column's default as SQL, when it has one.
    default: Option<String>,
    /// What a freshly migrated database already holds in it.
    fresh: Vec<Value>,
}

impl Column {
    fn full_name(&self) -> String {
        format!("{}.{}", self.table, self.name)
    }

    /// The values it holds that are neither NULL nor its default.
    fn values(&self, conn: &Connection) -> Vec<Value> {
        let Column { table, name, .. } = self;
        let not_default = match &self.default {
            Some(default) => format!("AND {name} IS NOT ({default})"),
            None => String::new(),
        };
        conn.prepare(&format!(
            "SELECT {name} FROM {table} WHERE {name} IS NOT NULL {not_default}"
        ))
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }
}

struct Watch {
    db: Db,
    columns: Vec<Column>,
    filled: BTreeSet<String>,
}

impl Watch {
    fn new() -> Self {
        let db = Db::open_temporary().unwrap();
        let columns = {
            let conn = db.pool.read();
            let mut columns: Vec<Column> = conn
                .prepare(
                    "SELECT m.name, c.name, c.dflt_value
                     FROM sqlite_master m, pragma_table_xinfo(m.name) c
                     WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                     ORDER BY m.name, c.cid",
                )
                .unwrap()
                .query_map([], |r| {
                    Ok(Column {
                        table: r.get(0)?,
                        name: r.get(1)?,
                        default: r.get(2)?,
                        fresh: Vec::new(),
                    })
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            for column in &mut columns {
                column.fresh = column.values(&conn);
            }
            columns
        };
        Self {
            db,
            columns,
            filled: BTreeSet::new(),
        }
    }

    /// Makes one save, then notes every column that now holds something.
    fn save<T>(&mut self, call: impl FnOnce(&Db) -> T) -> T {
        let result = call(&self.db);
        let conn = self.db.pool.read();
        for column in &self.columns {
            let values = column.values(&conn);
            if values.iter().any(|value| !column.fresh.contains(value)) {
                self.filled.insert(column.full_name());
            }
        }
        result
    }
}

fn recording(path: &str) -> NewRecording {
    NewRecording {
        path: path.to_string(),
        started_at: 1_000_000,
        duration_s: Some(1800.0),
        game_id: Some(501),
        queue: Some(420),
        champion: Some("Ahri".to_string()),
        role: Some("MIDDLE".to_string()),
        win: Some(true),
        kda_k: Some(7),
        kda_d: Some(2),
        kda_a: Some(9),
        patch: Some("14.1".to_string()),
        pinned: false,
        size_bytes: 123_456,
        audio_tracks_json: Some(r#"{"tracks":[]}"#.to_string()),
        game_mode: Some("CLASSIC".to_string()),
        diagnostics_json: Some(r#"{"polls":3}"#.to_string()),
        scoreboard_json: Some(r#"{"players":[]}"#.to_string()),
        cs: Some(210),
        finished_at: Some(2_800_000),
    }
}

/// A live sample, placed where `video_time_s` says.
fn sample(game_time_s: f64, video_time_s: f64) -> NewSample {
    NewSample {
        game_time_s,
        video_time_s,
        our_team: Some("ORDER".to_string()),
        gold_diff: Some(350.0),
        kill_diff: Some(1),
        cs_diff: Some(-4),
        our_gold: Some(500.5),
        our_level: Some(3),
    }
}

fn marker(game_time_s: f64, video_time_s: f64) -> NewMarker {
    NewMarker {
        game_time_s,
        video_time_s,
        kind: "death".to_string(),
        payload_json: r#"{"killer":"Zed"}"#.to_string(),
    }
}

fn settle(state: StepState) -> States {
    States {
        remux: state,
        trim: state,
        summary: state,
    }
}

/// A recording and everything saved against it, from the start of the game to
/// the archive.
fn save_recordings(watch: &mut Watch) -> i64 {
    let id = watch.save(|db| db.begin_recording("a.mp4", 1_000_000, Some("{}")).unwrap());
    let game = watch.save(|db| db.start_game(Some(id), 1_000_000).unwrap());
    watch.save(|db| {
        let live = LiveMatch {
            champion: Some("Ahri".to_string()),
            game_id: Some(501),
            queue: Some(420),
            skin_num: Some(14),
            ..Default::default()
        };
        db.update_live_summary(id, &live).unwrap()
    });
    watch.save(|db| db.insert_markers(id, &[marker(10.0, 11.5)]).unwrap());
    watch.save(|db| db.insert_samples(id, &[sample(1.0, 2.0)]).unwrap());
    watch.save(|db| {
        db.finalize_recording(&Finalize {
            opened: Some(id),
            game_id: Some(game),
            row: recording("a.mp4"),
            markers: vec![marker(10.0, 11.5)],
            samples: vec![sample(1.0, 2.0), sample(2.0, 3.0), sample(3.0, 4.0)],
            facts: GameFacts {
                recording_id: Some(id),
                riot_game_id: Some(501),
                champion: Some("Ahri".to_string()),
                matchup: Some("Zed".to_string()),
                result: Some(GameResult::Win),
                ended_at: Some(2_800_000),
            },
            settle: settle(StepState::Pending),
        })
        .unwrap()
    });
    watch.save(|db| db.set_pinned(id, true).unwrap());
    watch.save(|db| {
        db.fill_ranked(id, "GOLD", Some("II"), 55, Some(35), Some(20))
            .unwrap()
    });
    watch.save(|db| {
        let meta = MatchMetadata {
            platform: Some("OC1".to_string()),
            ..Default::default()
        };
        db.update_match_metadata(id, &meta).unwrap()
    });
    watch.save(|db| {
        db.put_document(id, DocumentKind::Live, "{}", 3_000_000)
            .unwrap()
    });
    watch.save(|db| db.write_derived_scoreboard(id, "{}", Some(211), 4).unwrap());
    watch.save(|db| {
        let names = HashMap::from([(103, "Ahri".to_string())]);
        db.put_champion_names(&names).unwrap()
    });
    watch.save(|db| {
        db.record_archive_attempt(id, "0.1.0", ArchiveOutcome::Archived, 3_000_000)
            .unwrap()
    });
    id
}

fn save_settings(watch: &mut Watch) {
    watch.save(|db| {
        let policy = RetentionPolicy {
            max_total_bytes: Some(1000),
            max_age_days: Some(7),
        };
        db.set_retention_policy(&policy).unwrap()
    });
    watch.save(|db| db.set_ui_pref("volume", "3").unwrap());
}

fn save_reviews(watch: &mut Watch, recording: i64) {
    let objective = watch.save(|db| {
        db.create_objective("Track the jungler", ObjectiveCategory::Macro, 500)
            .unwrap()
    });
    // A game started now is played against the objective.
    let game = watch.save(|db| db.start_game(None, 90_000_000).unwrap());
    watch.save(|db| db.set_objective_ticked(game, objective.id, true).unwrap());
    watch.save(|db| {
        db.set_objective_status(objective.id, ObjectiveStatus::Retired, 700)
            .unwrap()
    });
    let reviewed = watch.save(|db| db.open_game_for_review(recording, 800).unwrap());
    watch.save(|db| {
        let review = ReviewInput {
            game_rating: Some(GameResult::Win),
            lane_rating: Some(LaneRating::Neutral),
            mental_rating: Some(MentalRating::Good),
            first_clear_ms: Some(195_000),
            smites_at_clear: Some(2),
            deaths: Some(2),
            free_notes: "warded late".to_string(),
        };
        db.upsert_review(reviewed, &review).unwrap()
    });
    watch.save(|db| {
        db.add_note(reviewed, 10_000, NoteKind::Mistake, "Overstayed", 800)
            .unwrap()
    });
    let takeaway = watch.save(|db| {
        db.add_takeaway(TakeawayOwner::Game(reviewed), "Ward earlier", 800)
            .unwrap()
    });
    watch.save(|db| {
        db.promote_takeaway(takeaway.id, ObjectiveCategory::Lane, 900)
            .unwrap()
    });
    let block: i64 = watch
        .db
        .pool
        .read()
        .query_row("SELECT block_id FROM games WHERE id = ?1", [game], |r| {
            r.get(0)
        })
        .unwrap();
    watch.save(|db| {
        db.add_takeaway(TakeawayOwner::Block(block), "Stop after two", 900)
            .unwrap()
    });
}

fn account() -> AccountKey {
    AccountKey {
        api_base: "https://api.example".to_string(),
        user_id: "user-1".to_string(),
    }
}

fn enqueue(db: &Db, id: i64, client_vod_id: &str) {
    let with = Enqueue {
        candidate_id: client_vod_id,
        source_path: "a.mp4",
        source_bytes: 123_456,
        reason: UploadReason::Manual,
        now: 4_000_000,
        restart_done: false,
    };
    db.upload_enqueue_with(id, &with).unwrap();
}

fn save_uploads(watch: &mut Watch, id: i64) {
    watch.save(|db| enqueue(db, id, "client-a"));
    watch.save(|db| db.upload_begin_prepare(id, 123_456).unwrap());
    watch.save(|db| db.upload_created(id, "vod-a", "up-a", 5000).unwrap());
    watch.save(|db| db.upload_store_part(id, 1, "etag-1", "md5-1").unwrap());
    watch.save(|db| {
        db.upload_record_failure(id, 1, 5_000_000, "refused")
            .unwrap()
    });
    watch.save(|db| {
        db.upload_preflight_refused(id, "refused", Some((123_456, 1234)))
            .unwrap()
    });
    watch.save(|db| {
        db.upload_mark_done(id, 6_000_000, Some(&account()))
            .unwrap()
    });
    watch.save(|db| {
        db.upload_set_visibility(id, VodVisibility::Private)
            .unwrap()
    });
    watch.save(|db| db.upload_set_skin_sent(id, "vod-a").unwrap());
}

/// A recording startup recovery finished, placed through a tick while the game
/// loaded and already uploaded: the start repair owes its review data.
fn save_a_repair(watch: &mut Watch) {
    let id = watch.save(|db| db.begin_recording("b.mp4", 7_000_000, None).unwrap());
    watch.save(|db| {
        let points = [
            (0.0, 0.9),
            (0.1, 1.0),
            (1.0, 20.9),
            (2.0, 21.9),
            (3.0, 22.9),
        ];
        let samples = points.map(|(game, video)| sample(game, video));
        db.insert_samples(id, &samples).unwrap()
    });
    // The only save that leaves `start_checked` at other than its default.
    watch.save(|db| {
        db.recover_recording(
            id,
            Some(900.0),
            1000,
            7_900_000,
            None,
            &settle(StepState::NotNeeded),
        )
        .unwrap()
    });
    watch.save(|db| enqueue(db, id, "client-b"));
    watch.save(|db| db.upload_created(id, "vod-b", "up-b", 5000).unwrap());
    watch.save(|db| db.upload_mark_done(id, 8_000_000, None).unwrap());
    let repaired = watch.save(|db| db.repair_start(id).unwrap());
    assert!(repaired.is_some(), "the start repair moved nothing");
}

/// Every column, and whether the saves filled it.
fn filled_columns() -> Vec<(String, bool)> {
    let mut watch = Watch::new();
    let recording = save_recordings(&mut watch);
    save_settings(&mut watch);
    save_reviews(&mut watch, recording);
    save_uploads(&mut watch, recording);
    save_a_repair(&mut watch);
    watch
        .columns
        .iter()
        .map(|column| {
            let name = column.full_name();
            let filled = watch.filled.contains(&name);
            (name, filled)
        })
        .collect()
}

/// What is wrong with `saved` against the columns and whether each was filled,
/// or `None` when they agree.
fn problems(saved: &str, current: &[(String, bool)]) -> Option<String> {
    let mut report = Vec::new();
    let mut listed = BTreeSet::new();
    let lines = saved
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    for line in lines {
        let mut words = line.splitn(3, ' ');
        let state = words.next().unwrap_or_default();
        let column = words.next().unwrap_or_default();
        let reason = words.next().unwrap_or_default().trim();
        let filled = match state {
            "filled" if reason.is_empty() => true,
            "unfilled" => false,
            _ => {
                report.push(format!(
                    "Not `filled table.column` or `unfilled table.column <reason>`; change: {line}"
                ));
                continue;
            }
        };
        if !listed.insert(column) {
            report.push(format!("{column} is listed twice; remove: {line}"));
            continue;
        }
        match current.iter().find(|(name, _)| name == column) {
            None => report.push(format!("No such column; remove: {line}")),
            Some((_, true)) if !filled => report.push(format!(
                "{column} is now filled; replace `{line}` with:\nfilled {column}"
            )),
            Some((_, false)) if filled => report.push(format!(
                "{column} is no longer filled by any save in written.rs. Restore the save, or \
                 replace `{line}` with this, giving the reason:\nunfilled {column} <reason>"
            )),
            Some(_) if !filled && reason.is_empty() => report.push(format!(
                "{column} needs the reason it cannot be filled:\nunfilled {column} <reason>"
            )),
            Some(_) => {}
        }
    }
    for (column, filled) in current {
        if listed.contains(column.as_str()) {
            continue;
        }
        report.push(if *filled {
            format!("{column} is not in {FILE}. Add:\nfilled {column}")
        } else {
            format!(
                "{column} is not in {FILE}, and no save in written.rs fills it.\nMake \
                 written.rs save it through Kage's own functions, then add:\nfilled {column}\n\
                 If the test cannot fill it, add this line with the reason:\n\
                 unfilled {column} <reason>"
            )
        });
    }
    (!report.is_empty()).then(|| report.join("\n"))
}

#[test]
fn written_txt_matches_what_the_save_functions_fill() {
    if let Some(report) = problems(WRITTEN, &filled_columns()) {
        panic!("\n{report}");
    }
}

#[test]
fn each_difference_in_written_txt_gives_the_line_to_change() {
    let current = [("a.id".to_string(), true), ("a.note".to_string(), false)];
    let report = |saved: &str| problems(saved, &current).unwrap_or_default();

    assert_eq!(report("# x\nfilled a.id\nunfilled a.note no writer\n"), "");
    for (saved, expected) in [
        ("filled a.id\n", "a.note is not in"),
        ("unfilled a.note why\n", "Add:\nfilled a.id"),
        ("filled a.id\nfilled a.note\n", "no longer filled"),
        (
            "unfilled a.id why\nunfilled a.note why\n",
            "with:\nfilled a.id",
        ),
        ("filled a.gone\n", "remove: filled a.gone"),
        ("filled a.id\nfilled a.id\n", "listed twice"),
        ("filled a.id\nunfilled a.note\n", "needs the reason"),
        ("written a.id\n", "change: written a.id"),
    ] {
        assert!(
            report(saved).contains(expected),
            "{saved:?}: {}",
            report(saved)
        );
    }
}
