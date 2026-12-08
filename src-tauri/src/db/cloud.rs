//! The cloud upload queue's group: the states and reasons `cloud_uploads`
//! holds, spelled as its `CHECK`s spell them. docs/cloud.md has the state
//! machine. The queries `cloud::transfer` makes are here; the queue's arrive
//! with the queue.

/// Generates an enum from one list of `Variant => "spelling"`, with the list
/// of all its values, its database spelling and the parse from it. One list
/// means no variant can be missing from `ALL`, which the drift test relies on.
macro_rules! spelled_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        // The tests are the only caller until the queue's reads and writes
        // land, and clippy runs without `--all-targets`.
        #[cfg_attr(not(test), allow(dead_code))]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        // Same reason as the enum: no caller outside the tests yet.
        #[cfg_attr(not(test), allow(dead_code))]
        impl $name {
            /// Every value, in the order the `CHECK` lists them.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The spelling the database holds.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            /// The value a stored spelling stands for, or `None`.
            pub fn parse(text: &str) -> Option<Self> {
                match text {
                    $($text => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

use super::{Db, DbError};

spelled_enum! {
    /// Where an upload is, as docs/cloud.md's state machine has it.
    UploadState {
        Queued => "queued",
        Preparing => "preparing",
        Uploading => "uploading",
        Paused => "paused",
        Completing => "completing",
        Done => "done",
        Failed => "failed",
        OverQuota => "over_quota",
        Cancelled => "cancelled",
    }
}

spelled_enum! {
    /// Why an upload was queued.
    UploadReason {
        Auto => "auto",
        Manual => "manual",
    }
}

/// One row of `cloud_uploads`, as `cloud::transfer` reads it.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadRow {
    pub recording_id: i64,
    pub client_vod_id: String,
    pub vod_id: Option<String>,
    pub upload_id: Option<String>,
    pub state: UploadState,
    pub source_path: String,
    pub source_bytes: i64,
    pub part_size: Option<i64>,
    pub bytes_sent: i64,
    pub attempts: u32,
    pub next_attempt_at: Option<i64>,
    pub last_error: Option<String>,
}

/// One row of `cloud_upload_parts`: a part the store has, with its ETag as the
/// store returned it and the MD5 the recorder computed, in lower-case hex.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadPart {
    pub part_number: u32,
    pub etag: String,
    pub md5: String,
}

/// `bytes_sent` is what the part rows add up to: every part is `part_size`
/// bytes but the last. Worked out from the rows inside the writing
/// transaction, so two parts finishing together cannot write a total that goes
/// backwards.
const RECOUNT_BYTES_SENT: &str = "UPDATE cloud_uploads SET bytes_sent = COALESCE((
        SELECT SUM(CASE WHEN p.part_number = (source_bytes + part_size - 1) / part_size
                        THEN source_bytes - (p.part_number - 1) * part_size
                        ELSE part_size END)
        FROM cloud_upload_parts p WHERE p.recording_id = cloud_uploads.recording_id), 0)
     WHERE recording_id = ?1 AND part_size > 0";

// No caller outside the tests until the queue lands, and clippy runs without
// `--all-targets`.
#[cfg_attr(not(test), allow(dead_code))]
impl Db {
    pub fn upload_row(&self, recording_id: i64) -> Result<Option<UploadRow>, DbError> {
        let conn = self.pool.read();
        let row = conn
            .query_row(
                "SELECT client_vod_id, vod_id, upload_id, state, source_path, source_bytes,
                        part_size, bytes_sent, attempts, next_attempt_at, last_error
                 FROM cloud_uploads WHERE recording_id = ?1",
                [recording_id],
                |r| {
                    let state: String = r.get(3)?;
                    let state = UploadState::parse(&state).ok_or_else(|| {
                        rusqlite::Error::FromSqlConversionFailure(
                            3,
                            rusqlite::types::Type::Text,
                            "an unknown upload state".into(),
                        )
                    })?;
                    Ok(UploadRow {
                        recording_id,
                        client_vod_id: r.get(0)?,
                        vod_id: r.get(1)?,
                        upload_id: r.get(2)?,
                        state,
                        source_path: r.get(4)?,
                        source_bytes: r.get(5)?,
                        part_size: r.get(6)?,
                        bytes_sent: r.get(7)?,
                        attempts: r.get::<_, i64>(8)?.clamp(0, u32::MAX as i64) as u32,
                        next_attempt_at: r.get(9)?,
                        last_error: r.get(10)?,
                    })
                },
            )
            .map(Some);
        match row {
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            other => other.map_err(DbError::from),
        }
    }

    /// The parts held locally, in part order.
    pub fn upload_parts(&self, recording_id: i64) -> Result<Vec<UploadPart>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT part_number, etag, md5 FROM cloud_upload_parts
             WHERE recording_id = ?1 ORDER BY part_number",
        )?;
        let rows = stmt.query_map([recording_id], |r| {
            Ok(UploadPart { part_number: r.get(0)?, etag: r.get(1)?, md5: r.get(2)? })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// The server made a new upload. A new upload has no parts, so whatever the
    /// table holds belongs to an older one and goes.
    pub fn upload_created(
        &self,
        recording_id: i64,
        vod_id: &str,
        upload_id: &str,
        part_size: i64,
    ) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM cloud_upload_parts WHERE recording_id = ?1", [recording_id])?;
        tx.execute(
            "UPDATE cloud_uploads SET vod_id = ?2, upload_id = ?3, part_size = ?4,
                    bytes_sent = 0, state = 'uploading'
             WHERE recording_id = ?1",
            rusqlite::params![recording_id, vod_id, upload_id, part_size],
        )?;
        tx.commit().map_err(DbError::from)
    }

    pub fn upload_set_state(&self, recording_id: i64, state: UploadState) -> Result<(), DbError> {
        self.pool.write().execute(
            "UPDATE cloud_uploads SET state = ?2 WHERE recording_id = ?1",
            rusqlite::params![recording_id, state.as_str()],
        )?;
        Ok(())
    }

    /// A part the store holds. Also the end of a run of failures: the count of
    /// attempts is failures in a row, so a stored part clears it and the wait.
    pub fn upload_store_part(
        &self,
        recording_id: i64,
        part_number: u32,
        etag: &str,
        md5: &str,
    ) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO cloud_upload_parts (recording_id, part_number, etag, md5)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(recording_id, part_number)
             DO UPDATE SET etag = excluded.etag, md5 = excluded.md5",
            rusqlite::params![recording_id, part_number, etag, md5],
        )?;
        tx.execute(RECOUNT_BYTES_SENT, [recording_id])?;
        tx.execute(
            "UPDATE cloud_uploads SET attempts = 0, next_attempt_at = NULL WHERE recording_id = ?1",
            [recording_id],
        )?;
        tx.commit().map_err(DbError::from)
    }

    /// Makes the server's list the local one.
    pub fn upload_replace_parts(
        &self,
        recording_id: i64,
        parts: &[UploadPart],
    ) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM cloud_upload_parts WHERE recording_id = ?1", [recording_id])?;
        for p in parts {
            tx.execute(
                "INSERT INTO cloud_upload_parts (recording_id, part_number, etag, md5)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![recording_id, p.part_number, p.etag, p.md5],
            )?;
        }
        tx.execute(RECOUNT_BYTES_SENT, [recording_id])?;
        tx.commit().map_err(DbError::from)
    }

    /// The upload expired. The row goes back to being prepared, so a create
    /// that then fails leaves a row the plan function prepares again and not
    /// one it would resume without an upload.
    pub fn upload_clear_for_start_over(&self, recording_id: i64) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM cloud_upload_parts WHERE recording_id = ?1", [recording_id])?;
        tx.execute(
            "UPDATE cloud_uploads SET vod_id = NULL, upload_id = NULL, part_size = NULL,
                    bytes_sent = 0, state = 'preparing'
             WHERE recording_id = ?1",
            [recording_id],
        )?;
        tx.commit().map_err(DbError::from)
    }

    pub fn upload_record_failure(
        &self,
        recording_id: i64,
        attempts: u32,
        next_attempt_at: i64,
        last_error: &str,
    ) -> Result<(), DbError> {
        self.pool.write().execute(
            "UPDATE cloud_uploads SET attempts = ?2, next_attempt_at = ?3, last_error = ?4
             WHERE recording_id = ?1",
            rusqlite::params![recording_id, attempts, next_attempt_at, last_error],
        )?;
        Ok(())
    }

    /// A refusal that is never retried: `failed` or `over_quota`.
    pub fn upload_refused(
        &self,
        recording_id: i64,
        state: UploadState,
        last_error: &str,
    ) -> Result<(), DbError> {
        self.pool.write().execute(
            "UPDATE cloud_uploads SET state = ?2, last_error = ?3 WHERE recording_id = ?1",
            rusqlite::params![recording_id, state.as_str(), last_error],
        )?;
        Ok(())
    }

    /// A queued row, as the queue will make one. `upload_enqueue` is not
    /// written yet.
    #[cfg(test)]
    pub(crate) fn put_upload_row(
        &self,
        recording_id: i64,
        client_vod_id: &str,
        source_path: &str,
        source_bytes: i64,
    ) {
        self.pool
            .write()
            .execute(
                "INSERT INTO cloud_uploads
                    (recording_id, client_vod_id, state, source_path, source_bytes, reason, queued_at)
                 VALUES (?1, ?2, 'queued', ?3, ?4, 'auto', 1)",
                rusqlite::params![recording_id, client_vod_id, source_path, source_bytes],
            )
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::finalize::Finalize;
    use crate::db::{reconcile, Db, DbError, NewRecording, MIGRATIONS};
    use rusqlite::types::Value;
    use rusqlite::Connection;

    /// The schema version before the upload tables.
    const BEFORE_UPLOAD_TABLES: usize = 20;

    fn db() -> Db {
        Db::open_temporary().unwrap()
    }

    fn exec(db: &Db, sql: &str) -> rusqlite::Result<usize> {
        db.pool.write().execute(sql, [])
    }

    fn count(db: &Db, sql: &str) -> i64 {
        db.pool.write().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn is_constraint_error(result: rusqlite::Result<usize>) -> bool {
        matches!(
            result,
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::ConstraintViolation
        )
    }

    fn recording(db: &Db, path: &str) -> i64 {
        db.insert_recording(&NewRecording {
            path: path.into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap()
    }

    fn put_upload(db: &Db, id: i64, client_vod_id: &str, state: &str, reason: &str) -> rusqlite::Result<usize> {
        db.pool.write().execute(
            "INSERT INTO cloud_uploads
                (recording_id, client_vod_id, state, source_path, source_bytes, reason, queued_at)
             VALUES (?1, ?2, ?3, 'a.mp4', 10, ?4, 1)",
            rusqlite::params![id, client_vod_id, state, reason],
        )
    }

    fn put_part(db: &Db, id: i64, n: i64) -> rusqlite::Result<usize> {
        db.pool.write().execute(
            "INSERT INTO cloud_upload_parts (recording_id, part_number, etag, md5) VALUES (?1, ?2, 'e', 'm')",
            rusqlite::params![id, n],
        )
    }

    /// A recording with an upload row and three parts.
    fn seed(db: &Db, path: &str) -> i64 {
        let id = recording(db, path);
        put_upload(db, id, &format!("client-{id}"), "uploading", "auto").unwrap();
        for n in 1..=3 {
            put_part(db, id, n).unwrap();
        }
        id
    }

    fn rows_of(db: &Db, id: i64) -> (i64, i64) {
        (
            count(db, &format!("SELECT COUNT(*) FROM cloud_uploads WHERE recording_id = {id}")),
            count(db, &format!("SELECT COUNT(*) FROM cloud_upload_parts WHERE recording_id = {id}")),
        )
    }

    type Column = (String, String, i64, Option<String>, i64);

    fn columns(db: &Db, table: &str) -> Vec<Column> {
        let conn = db.pool.write();
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows
    }

    fn col(name: &str, ty: &str, notnull: i64, default: Option<&str>, pk: i64) -> Column {
        (name.into(), ty.into(), notnull, default.map(String::from), pk)
    }

    /// (table, from, to, on_delete) of each foreign key.
    fn foreign_keys(db: &Db, table: &str) -> Vec<(String, String, String, String)> {
        let conn = db.pool.write();
        let mut stmt = conn.prepare(&format!("PRAGMA foreign_key_list({table})")).unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(2)?, r.get(3)?, r.get(4)?, r.get(6)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows
    }

    fn table_sql(db: &Db, table: &str) -> String {
        db.pool
            .write()
            .query_row("SELECT sql FROM sqlite_master WHERE name = ?1", [table], |r| r.get(0))
            .unwrap()
    }

    /// The quoted values of the list after `marker`, in order.
    fn list_after(sql: &str, marker: &str) -> Vec<String> {
        let start = sql.find(marker).unwrap_or_else(|| panic!("no {marker} in {sql}")) + marker.len();
        let rest = &sql[start..];
        rest[..rest.find(')').unwrap()]
            .split(',')
            .map(|v| v.trim_matches(|c: char| c.is_whitespace() || c == '\'').to_string())
            .collect()
    }

    /// The columns of each unique index on `cloud_uploads`.
    fn unique_indexes(db: &Db) -> Vec<Vec<String>> {
        let conn = db.pool.write();
        let mut stmt = conn.prepare("PRAGMA index_list(cloud_uploads)").unwrap();
        let indexes: Vec<(String, i64)> = stmt
            .query_map([], |r| Ok((r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        indexes
            .into_iter()
            .filter(|(_, unique)| *unique == 1)
            .map(|(name, _)| {
                let mut info = conn.prepare(&format!("PRAGMA index_info({name})")).unwrap();
                let names = info
                    .query_map([], |r| r.get::<_, String>(2))
                    .unwrap()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap();
                names
            })
            .collect()
    }

    #[test]
    fn a_fresh_database_has_the_upload_tables() {
        let db = db();
        assert_eq!(
            columns(&db, "cloud_uploads"),
            vec![
                col("recording_id", "INTEGER", 0, None, 1),
                col("client_vod_id", "TEXT", 1, None, 0),
                col("vod_id", "TEXT", 0, None, 0),
                col("upload_id", "TEXT", 0, None, 0),
                col("state", "TEXT", 1, None, 0),
                col("source_path", "TEXT", 1, None, 0),
                col("source_bytes", "INTEGER", 1, None, 0),
                col("part_size", "INTEGER", 0, None, 0),
                col("bytes_sent", "INTEGER", 1, Some("0"), 0),
                col("attempts", "INTEGER", 1, Some("0"), 0),
                col("next_attempt_at", "INTEGER", 0, None, 0),
                col("last_error", "TEXT", 0, None, 0),
                col("reason", "TEXT", 1, None, 0),
                col("queued_at", "INTEGER", 1, None, 0),
                col("done_at", "INTEGER", 0, None, 0),
            ]
        );
        assert_eq!(
            columns(&db, "cloud_upload_parts"),
            vec![
                col("recording_id", "INTEGER", 1, None, 1),
                col("part_number", "INTEGER", 1, None, 2),
                col("etag", "TEXT", 1, None, 0),
                col("md5", "TEXT", 1, None, 0),
            ]
        );

        assert_eq!(
            foreign_keys(&db, "cloud_uploads"),
            vec![("recordings".into(), "recording_id".into(), "id".into(), "CASCADE".into())]
        );
        assert_eq!(
            foreign_keys(&db, "cloud_upload_parts"),
            vec![("cloud_uploads".into(), "recording_id".into(), "recording_id".into(), "CASCADE".into())]
        );
        assert!(unique_indexes(&db).contains(&vec!["client_vod_id".to_string()]));

        let uploads = table_sql(&db, "cloud_uploads");
        assert_eq!(
            list_after(&uploads, "CHECK (state IN ("),
            ["queued", "preparing", "uploading", "paused", "completing", "done", "failed", "over_quota", "cancelled"]
        );
        assert_eq!(list_after(&uploads, "CHECK (reason IN ("), ["auto", "manual"]);
        assert!(table_sql(&db, "cloud_upload_parts").contains("CHECK (part_number BETWEEN 1 AND 10000)"));
    }

    #[test]
    fn the_enums_are_the_check_lists() {
        let sql = table_sql(&db(), "cloud_uploads");
        let states: Vec<&str> = UploadState::ALL.iter().map(|s| s.as_str()).collect();
        let reasons: Vec<&str> = UploadReason::ALL.iter().map(|r| r.as_str()).collect();
        assert_eq!(list_after(&sql, "CHECK (state IN ("), states);
        assert_eq!(list_after(&sql, "CHECK (reason IN ("), reasons);
        for s in UploadState::ALL {
            assert_eq!(UploadState::parse(s.as_str()), Some(*s));
        }
        for r in UploadReason::ALL {
            assert_eq!(UploadReason::parse(r.as_str()), Some(*r));
        }
        for text in ["over quota", "QUEUED", ""] {
            assert_eq!(UploadState::parse(text), None);
        }
        assert_eq!(UploadReason::parse("Auto"), None);
    }

    #[test]
    fn the_checks_refuse_what_the_lists_do_not_hold() {
        let db = db();
        for (i, state) in UploadState::ALL.iter().enumerate() {
            let id = recording(&db, &format!("s{i}.mp4"));
            put_upload(&db, id, &format!("c-s{i}"), state.as_str(), "auto").unwrap();
        }
        for (i, reason) in UploadReason::ALL.iter().enumerate() {
            let id = recording(&db, &format!("r{i}.mp4"));
            put_upload(&db, id, &format!("c-r{i}"), "queued", reason.as_str()).unwrap();
        }

        let id = recording(&db, "x.mp4");
        for state in ["uploaded", "over quota"] {
            assert!(is_constraint_error(put_upload(&db, id, "c-x", state, "auto")), "{state}");
        }
        assert!(is_constraint_error(put_upload(&db, id, "c-x", "queued", "automatic")));
        assert!(is_constraint_error(exec(
            &db,
            &format!(
                "INSERT INTO cloud_uploads (recording_id, client_vod_id, state, source_path, source_bytes, reason, queued_at)
                 VALUES ({id}, 'c-x', NULL, 'a', 1, 'auto', 1)"
            )
        )));
        assert!(
            is_constraint_error(put_upload(&db, 9999, "c-none", "queued", "auto")),
            "an upload needs its recording"
        );

        let first = recording(&db, "first.mp4");
        put_upload(&db, first, "same", "queued", "auto").unwrap();
        assert!(is_constraint_error(put_upload(&db, id, "same", "queued", "auto")));

        for n in [0, 10001] {
            assert!(is_constraint_error(put_part(&db, first, n)), "part {n}");
        }
        put_part(&db, first, 1).unwrap();
        put_part(&db, first, 10000).unwrap();
        assert!(is_constraint_error(put_part(&db, id, 1)), "a part needs its upload");
    }

    fn snapshot(conn: &Connection, table: &str) -> Vec<Vec<Value>> {
        let mut stmt = conn.prepare(&format!("SELECT * FROM {table} ORDER BY rowid")).unwrap();
        let n = stmt.column_count();
        let rows = stmt
            .query_map([], |r| (0..n).map(|i| r.get::<_, Value>(i)).collect())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows
    }

    #[test]
    fn an_upgrade_from_migration_20_keeps_every_row() {
        let mut conn = Connection::open_in_memory().unwrap();
        MIGRATIONS.0.to_version(&mut conn, BEFORE_UPLOAD_TABLES).unwrap();
        let present: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'cloud_upload%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(present, 0);

        conn.execute_batch(
            "INSERT INTO recordings (path, started_at, finished_at, duration_s, champion, win)
                VALUES ('a.mp4', 1000, 2000, 30.5, 'Ahri', 1), ('b.mp4', 3000, 4000, 12.0, 'Zed', 0);
             INSERT INTO markers (recording_id, game_time_s, video_time_s, kind, payload_json)
                VALUES (1, 10.0, 11.0, 'kill', '{}'), (2, 20.0, 21.0, 'dragon', '{}');
             UPDATE settings SET max_total_bytes = 1000, max_age_days = 7;
             INSERT INTO settings_kv (key, value) VALUES ('theme', '\"dark\"'), ('volume', '3');",
        )
        .unwrap();
        let tables = ["recordings", "markers", "settings", "settings_kv"];
        let before: Vec<_> = tables.iter().map(|t| snapshot(&conn, t)).collect();
        assert_eq!(before[0].len(), 2);
        assert_eq!(before[3].len(), 2);

        Db::init(&mut conn).unwrap();

        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, MIGRATIONS.1);
        let after: Vec<_> = tables.iter().map(|t| snapshot(&conn, t)).collect();
        assert_eq!(before, after);
        for t in ["cloud_uploads", "cloud_upload_parts"] {
            assert!(snapshot(&conn, t).is_empty());
        }

        conn.pragma_update(None, "user_version", MIGRATIONS.1 + 1).unwrap();
        match Db::init(&mut conn) {
            Err(DbError::SchemaTooNew { found, expected }) => {
                assert_eq!((found, expected), (MIGRATIONS.1 + 1, MIGRATIONS.1));
            }
            other => panic!("expected SchemaTooNew, got {other:?}"),
        }
    }

    #[test]
    fn deleting_a_recording_removes_its_upload_rows() {
        let db = db();
        let a = seed(&db, "a.mp4");
        let b = seed(&db, "b.mp4");
        db.delete_recording(a).unwrap();
        assert_eq!(rows_of(&db, a), (0, 0));
        assert_eq!(rows_of(&db, b), (1, 3));
    }

    #[test]
    fn deleting_an_upload_removes_its_parts() {
        let db = db();
        let a = seed(&db, "a.mp4");
        let b = seed(&db, "b.mp4");
        exec(&db, &format!("DELETE FROM cloud_uploads WHERE recording_id = {a}")).unwrap();
        assert_eq!(rows_of(&db, a), (0, 0));
        assert_eq!(rows_of(&db, b), (1, 3));
        assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM recordings WHERE id = {a}")), 1);
    }

    #[test]
    fn the_orphan_sweep_removes_upload_rows() {
        let dir = std::env::temp_dir().join(format!("kage-cloud-test-sweep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let kept_path = dir.join("kept.mp4");
        std::fs::write(&kept_path, b"fake video bytes").unwrap();

        let db = db();
        let gone = seed(&db, &dir.join("gone.mp4").to_string_lossy());
        let kept = seed(&db, &kept_path.to_string_lossy());

        let report = reconcile::reconcile(&db, &dir, None).unwrap();
        assert_eq!(report.orphans_removed, 1);
        assert_eq!(rows_of(&db, gone), (0, 0));
        assert_eq!(rows_of(&db, kept), (1, 3));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_finalize_removes_the_upload_rows_of_the_row_it_replaces() {
        use crate::settle::States;
        let db = db();
        let opened = db.begin_recording("expected.mp4", 1, None).unwrap();
        put_upload(&db, opened, "client-opened", "queued", "auto").unwrap();
        put_part(&db, opened, 1).unwrap();
        let imported = seed(&db, "actual.mp4");

        let id = db
            .finalize_recording(&Finalize {
                opened: Some(opened),
                game_id: None,
                row: NewRecording {
                    path: "actual.mp4".into(),
                    started_at: 1,
                    finished_at: Some(2),
                    ..Default::default()
                },
                markers: vec![],
                samples: vec![],
                facts: Default::default(),
                settle: States::SETTLED,
            })
            .unwrap();
        assert_eq!(id, opened);
        assert_eq!(rows_of(&db, imported), (0, 0));
        assert_eq!(rows_of(&db, opened), (1, 1));
    }

    #[test]
    fn the_transfer_queries_keep_the_rows_and_the_figures_in_step() {
        let db = db();
        let id = recording(&db, "a.mp4");
        db.put_upload_row(id, "client-1", "a.mp4", 2500);
        assert_eq!(db.upload_row(id).unwrap().unwrap().state, UploadState::Queued);
        assert_eq!(db.upload_row(id + 1).unwrap(), None);

        // A new upload has no parts, whatever an older one left.
        put_part(&db, id, 9).unwrap();
        db.upload_created(id, "vod", "up", 1000).unwrap();
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!(
            (row.state, row.upload_id.as_deref(), row.part_size),
            (UploadState::Uploading, Some("up"), Some(1000))
        );
        assert!(db.upload_parts(id).unwrap().is_empty());

        // The figure is the rows' sum: the last part is the short one.
        let part = |n: u32| UploadPart {
            part_number: n,
            etag: format!("\"{n}\""),
            md5: format!("{n}"),
        };
        db.upload_replace_parts(id, &[part(1), part(3)]).unwrap();
        assert_eq!(db.upload_row(id).unwrap().unwrap().bytes_sent, 1500);
        db.upload_record_failure(id, 3, 99, "why").unwrap();
        db.upload_store_part(id, 2, "\"2\"", "2").unwrap();
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!((row.bytes_sent, row.attempts, row.next_attempt_at), (2500, 0, None));
        assert_eq!(row.last_error.as_deref(), Some("why"));

        db.upload_refused(id, UploadState::OverQuota, "no room").unwrap();
        assert_eq!(db.upload_row(id).unwrap().unwrap().state, UploadState::OverQuota);

        // Starting over leaves a row that is prepared.
        db.upload_clear_for_start_over(id).unwrap();
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!(
            (row.state, row.upload_id, row.vod_id, row.part_size, row.bytes_sent),
            (UploadState::Preparing, None, None, None, 0)
        );
        assert!(db.upload_parts(id).unwrap().is_empty());
    }
}
