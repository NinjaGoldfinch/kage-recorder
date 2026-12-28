use super::{MIGRATIONS, list};
use crate::db::Db;
use md5::{Digest, Md5};
use rusqlite::Connection;
use rusqlite::types::Value;
use std::collections::BTreeMap;

// --- checksums ---------------------------------------------------------------

const SAVED: &str = include_str!("checksums.txt");
const FILE: &str = "src-tauri/src/db/migrations/checksums.txt";

/// The saved checksums, in the order of the migrations they belong to.
fn saved_checksums() -> Vec<&'static str> {
    SAVED
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .enumerate()
        .map(|(i, line)| {
            let (number, checksum) = line
                .split_once(' ')
                .unwrap_or_else(|| panic!("{FILE}: not `<number> <checksum>`: {line:?}"));
            assert_eq!(
                number,
                (i + 1).to_string(),
                "{FILE}: the numbers run 1, 2, 3 with no gap or repeat"
            );
            checksum
        })
        .collect()
}

fn current_checksums() -> Vec<String> {
    list()
        .iter()
        .map(|migration| {
            Md5::digest(migration.to_string().as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        })
        .collect()
}

/// The lines of the checksum file for the migrations from position `from`.
fn lines_from(current: &[String], from: usize) -> String {
    current
        .iter()
        .enumerate()
        .skip(from)
        .map(|(i, checksum)| format!("{} {checksum}\n", i + 1))
        .collect()
}

/// What is wrong with `current` against `saved`, or `None` when they agree.
fn problems(saved: &[&str], current: &[String]) -> Option<String> {
    if !saved.is_empty() && !current.iter().any(|c| saved.contains(&c.as_str())) {
        return Some(format!(
            "Every checksum differs, so the likely cause is a `rusqlite_migration` bump that \
             changed how it prints a migration. If `migrations.rs` has no changed SQL, replace \
             the lines of {FILE} in the bump's own change with these. Otherwise restore the \
             migrations.\n{}",
            lines_from(current, 0)
        ));
    }

    let mut missing = Vec::new();
    let mut moved = Vec::new();
    for (i, checksum) in saved.iter().enumerate() {
        if current.get(i).is_some_and(|c| c == checksum) {
            continue;
        }
        match current.iter().position(|c| c == checksum) {
            Some(at) => moved.push(format!("{} is now at position {}", i + 1, at + 1)),
            None => missing.push(i + 1),
        }
    }

    let mut report: Vec<String> = missing
        .iter()
        .map(|n| {
            format!(
                "Migration {n} was changed or removed. Restore it exactly as it was, and append \
                 another migration for the change. (Only a migration not yet on `main` may be \
                 edited, replacing its own line in {FILE}.)"
            )
        })
        .collect();

    if !moved.is_empty() {
        let moved = moved.join(", ");
        if missing.is_empty() {
            let unsaved: Vec<String> = current
                .iter()
                .enumerate()
                .filter(|(_, c)| !saved.contains(&c.as_str()))
                .map(|(i, _)| (i + 1).to_string())
                .collect();
            report.push(format!(
                "Migrations are out of order: {moved}. Restore the order, and put a new \
                 migration last."
            ));
            if !unsaved.is_empty() {
                report.push(format!(
                    "No saved checksum for the migration at position {}.",
                    unsaved.join(", ")
                ));
            }
        } else {
            report.push(format!("Also at another position: {moved}."));
        }
    }

    if report.is_empty() && current.len() > saved.len() {
        report.push(format!(
            "A migration has no saved checksum. Add to {FILE}:\n{}",
            lines_from(current, saved.len())
        ));
    }

    (!report.is_empty()).then(|| report.join("\n"))
}

#[test]
fn every_migration_matches_its_saved_checksum() {
    if let Some(report) = problems(&saved_checksums(), &current_checksums()) {
        panic!("\n{report}");
    }
}

// --- upgrades ----------------------------------------------------------------

// Made-up rows, as SQL the old schema accepts. Each block holds what its
// version added to the one before, so a database at version 13 gets the first
// three. `{gold}` is the gold column's name, which migration 8 changed.

const ROWS_1: &str = r#"
INSERT INTO recordings (path, started_at, duration_s, game_id, queue, champion, role, win,
                        kda_k, kda_d, kda_a, patch, pinned, size_bytes)
    VALUES ('a.mp4', 1000, 1830.5, 501, 420, 'Ahri', 'MIDDLE', 1, 7, 2, 9, '14.1', 1, 123456),
           ('b.mp4', 2000, 900.0, 502, 450, 'Zed', 'TOP', 0, 1, 8, 3, '14.2', 0, 654321),
           ('c.mp4', 3000, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 0, 10);
INSERT INTO markers (recording_id, game_time_s, video_time_s, kind, payload_json)
    VALUES (1, 10.0, 11.5, 'kill', '{"victim":"Zed"}'),
           (2, 20.0, 21.5, 'dragon', '{}');
"#;

const ROWS_7: &str = r#"
UPDATE settings SET max_total_bytes = 1000, max_age_days = 7;
INSERT INTO samples (recording_id, game_time_s, video_time_s, our_team, {gold}, kill_diff,
                     cs_diff, our_gold, our_level)
    VALUES (1, 1.0, 2.0, 'ORDER', 350.0, 1, -4, 500.5, 3),
           (2, 2.0, 3.0, 'CHAOS', -120.0, -2, 6, 75.0, 2);
INSERT INTO settings_kv (key, value)
    VALUES ('theme', '"light"'), ('defaultSort', '"oldest"'), ('volume', '3');
UPDATE recordings SET audio_tracks_json = '{"tracks":[]}', game_mode = 'CLASSIC',
                      diagnostics_json = '{"polls":3}' WHERE id = 1;
UPDATE recordings SET game_mode = 'ARAM' WHERE id = 2;
"#;

const ROWS_13: &str = r#"
UPDATE recordings SET scoreboard_json = '{"players":[]}', cs = 210, tier = 'GOLD',
                      division = 'II', lp_after = 55, lp_before = 35, lp_delta = 20,
                      finished_at = 1900 WHERE id = 1;
UPDATE recordings SET cs = 90, tier = 'MASTER', finished_at = 2900 WHERE id = 2;
INSERT INTO blocks (started_at, ended_at) VALUES (1000, 2900), (90000, 99000);
INSERT INTO games (recording_id, riot_game_id, started_at, ended_at, block_id, champion,
                   matchup, result, recording_offset_ms)
    VALUES (1, 501, 1000, 1900, 1, 'Ahri', 'Zed', 'win', 1500),
           (2, 502, 2000, 2900, 1, 'Zed', 'Ahri', 'loss', -200),
           (NULL, NULL, 90000, NULL, 2, NULL, NULL, NULL, NULL);
INSERT INTO game_reviews (game_id, game_rating, lane_rating, mental_rating, first_clear_ms,
                          smites_at_clear, deaths, free_notes)
    VALUES (1, 'win', 'neutral', 'good', 195000, 2, 2, '1:30 warded late'),
           (2, 'loss', 'loss', 'bad', NULL, NULL, NULL, '');
INSERT INTO objectives (body, category, status, created_at, retired_at)
    VALUES ('Track the jungler', 'macro', 'active', 500, NULL),
           ('Breathe', 'mental', 'retired', 600, 700);
INSERT INTO game_objectives (game_id, objective_id, ticked) VALUES (1, 1, 1), (2, 2, 0);
INSERT INTO notes (game_id, ts_ms, kind, body, objective_id, marker_id)
    VALUES (1, 10000, 'mistake', 'Overstayed', 1, 1),
           (2, 20000, 'good', 'Nice roam', NULL, NULL);
INSERT INTO takeaways (game_id, block_id, body, objective_id, promoted_to_id, created_at)
    VALUES (1, NULL, 'Ward earlier', 1, 2, 800),
           (NULL, 1, 'Stop after two losses', NULL, NULL, 900);
"#;

// Migration 23 had deleted the theme row by version 23.
const ROWS_23: &str = r#"
DELETE FROM settings_kv WHERE key = 'theme';
UPDATE notes SET created_at = id * 1000;
UPDATE game_reviews SET stamps_converted = 1, notes_converted = 0 WHERE game_id = 1;
UPDATE game_reviews SET stamps_converted = 0, notes_converted = 1 WHERE game_id = 2;
INSERT INTO game_documents (recording_id, kind, fetched_at, body)
    VALUES (1, 'match', 1950, X'1F8B0800FF00'), (2, 'live', 2950, X'00010203');
UPDATE recordings SET scoreboard_version = 4, remux_state = 'done', trim_state = 'failed',
                      summary_state = 'pending', platform = 'OC1' WHERE id = 1;
INSERT INTO champion_names (id, name) VALUES (103, 'Ahri'), (238, 'Zed');
INSERT INTO archive_attempts (recording_id, app_version, attempted_at, outcome)
    VALUES (1, '0.1.0', 3000, 'archived'), (2, '0.1.0', 3001, 'missing');
INSERT INTO cloud_uploads (recording_id, client_vod_id, vod_id, upload_id, state, source_path,
                           source_bytes, part_size, bytes_sent, attempts, next_attempt_at,
                           last_error, reason, queued_at, done_at, refused_bytes,
                           refused_mtime)
    VALUES (1, 'client-a', 'vod-a', 'up-a', 'done', 'a.mp4', 123456, 5000, 123456, 1, NULL,
            NULL, 'auto', 4000, 5000, NULL, NULL),
           (2, 'client-b', NULL, NULL, 'failed', 'b.mp4', 654321, NULL, 0, 3, 9000,
            'refused', 'manual', 4001, NULL, 654321, 1234);
INSERT INTO cloud_upload_parts (recording_id, part_number, etag, md5)
    VALUES (1, 1, 'etag-1', 'md5-1'), (1, 2, 'etag-2', 'md5-2');
"#;

type Row = BTreeMap<String, Value>;
/// Each table's rows, in `rowid` order.
type Snapshot = BTreeMap<String, Vec<Row>>;

fn snapshot(conn: &Connection) -> Snapshot {
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    tables
        .into_iter()
        .map(|table| {
            let mut stmt = conn
                .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
                .unwrap();
            let columns: Vec<String> = stmt.column_names().map(str::to_string).collect();
            let rows = stmt
                .query_map([], |r| {
                    columns
                        .iter()
                        .enumerate()
                        .map(|(i, c)| Ok((c.clone(), r.get(i)?)))
                        .collect()
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            (table, rows)
        })
        .collect()
}

/// A table or column with nothing in it would pass any comparison.
fn assert_covers_every_column(old: &Snapshot) {
    for (table, rows) in old {
        assert!(!rows.is_empty(), "no made-up row in {table}");
        for column in rows[0].keys() {
            assert!(
                rows.iter().any(|row| row[column] != Value::Null),
                "{table}.{column} is NULL in every made-up row"
            );
        }
    }
}

/// Builds a database at `version`, opens it as the app does, and compares it
/// with the old rows once `changes` has applied to them what the migrations
/// after `version` change on purpose.
fn upgrade_from(version: usize, changes: impl FnOnce(&mut Snapshot)) {
    let dir = std::env::temp_dir().join(format!(
        "kage-upgrade-test-{}-v{version}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("library.sqlite3");

    let mut conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    MIGRATIONS.0.to_version(&mut conn, version).unwrap();
    let gold = if version < 8 {
        "gold_diff_est"
    } else {
        "gold_diff"
    };
    for (since, rows) in [(1, ROWS_1), (7, ROWS_7), (13, ROWS_13), (23, ROWS_23)] {
        if version >= since {
            conn.execute_batch(&rows.replace("{gold}", gold)).unwrap();
        }
    }
    let mut expected = snapshot(&conn);
    assert_covers_every_column(&expected);
    drop(conn);
    changes(&mut expected);

    let db = Db::open(&path).unwrap();
    {
        let conn = db.pool.read();
        let new = snapshot(&conn);
        for (table, rows) in &expected {
            let upgraded = &new[table];
            assert_eq!(upgraded.len(), rows.len(), "rows in {table}");
            for (i, (row, after)) in rows.iter().zip(upgraded).enumerate() {
                // Only the columns named here: one added since is not a
                // changed value.
                for (column, value) in row {
                    assert_eq!(
                        after.get(column),
                        Some(value),
                        "{table}, row {}, column {column}",
                        i + 1
                    );
                }
            }
        }

        let user_version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(user_version, MIGRATIONS.1);
        let broken = conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap();
        assert!(!broken, "a foreign key points nowhere after the upgrade");
    }
    drop(db);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn set(snapshot: &mut Snapshot, table: &str, column: &str, value: Value) {
    for row in snapshot.get_mut(table).unwrap() {
        row.insert(column.to_string(), value.clone());
    }
}

/// Migration 12: every row that existed was finished.
fn finished_when_started(snapshot: &mut Snapshot) {
    for row in snapshot.get_mut("recordings").unwrap() {
        row.insert("finished_at".to_string(), row["started_at"].clone());
    }
}

/// Migration 8: the estimated gold is renamed and cleared.
fn gold_cleared(snapshot: &mut Snapshot) {
    for row in snapshot.get_mut("samples").unwrap() {
        assert!(row.remove("gold_diff_est").is_some());
        row.insert("gold_diff".to_string(), Value::Null);
    }
}

/// Migration 23: the theme preference is deleted.
fn theme_deleted(snapshot: &mut Snapshot) {
    let rows = snapshot.get_mut("settings_kv").unwrap();
    let before = rows.len();
    rows.retain(|row| row["key"] != Value::Text("theme".to_string()));
    assert_eq!(rows.len(), before - 1);
}

/// Migration 19: a row from before the settle steps owes nothing.
fn settled(snapshot: &mut Snapshot) {
    for column in ["remux_state", "trim_state", "summary_state"] {
        let value = Value::Text("not_needed".to_string());
        set(snapshot, "recordings", column, value);
    }
}

/// Migrations 26 and 27, for a database with no upload rows.
fn never_queued_and_unchecked(snapshot: &mut Snapshot) {
    set(snapshot, "recordings", "client_vod_id", Value::Null);
    set(snapshot, "recordings", "start_checked", Value::Integer(0));
}

#[test]
fn an_upgrade_from_version_1_keeps_every_value() {
    upgrade_from(1, |expected| {
        finished_when_started(expected);
        settled(expected);
        never_queued_and_unchecked(expected);
    });
}

#[test]
fn an_upgrade_from_version_7_keeps_every_value() {
    upgrade_from(7, |expected| {
        gold_cleared(expected);
        finished_when_started(expected);
        theme_deleted(expected);
        settled(expected);
        never_queued_and_unchecked(expected);
    });
}

#[test]
fn an_upgrade_from_version_13_keeps_every_value() {
    upgrade_from(13, |expected| {
        set(expected, "notes", "created_at", Value::Integer(0));
        for column in ["stamps_converted", "notes_converted"] {
            set(expected, "game_reviews", column, Value::Integer(0));
        }
        theme_deleted(expected);
        settled(expected);
        never_queued_and_unchecked(expected);
    });
}

/// Version 23 is what the first Kage release had.
#[test]
fn an_upgrade_from_version_23_keeps_every_value() {
    upgrade_from(23, |expected| {
        set(expected, "recordings", "start_checked", Value::Integer(0));
        // Migration 26 copies each upload row's id to its recording.
        let uploads = expected["cloud_uploads"].clone();
        for row in expected.get_mut("recordings").unwrap() {
            let id = uploads
                .iter()
                .find(|upload| upload["recording_id"] == row["id"])
                .map_or(Value::Null, |upload| upload["client_vod_id"].clone());
            row.insert("client_vod_id".to_string(), id);
        }
    });
}
