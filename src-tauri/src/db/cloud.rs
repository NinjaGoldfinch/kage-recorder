//! The cloud upload queue's group: the states and reasons `cloud_uploads`
//! holds, spelled as its `CHECK`s spell them. docs/cloud.md has the state
//! machine. The queries `cloud::transfer` and `cloud::queue` make are here.

/// Generates an enum from one list of `Variant => "spelling"`, with the list
/// of all its values, its database spelling and the parse from it. One list
/// means no variant can be missing from `ALL`, which the drift test relies on.
macro_rules! spelled_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            /// Every value, in the order the `CHECK` lists them. Only the
            /// drift test reads it, and clippy runs without `--all-targets`.
            #[cfg_attr(not(test), allow(dead_code))]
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

spelled_enum! {
    /// Who can open a VOD, as the server lists it. `Unknown` is the
    /// recorder's own value for a visibility this build does not know.
    VodVisibility {
        Private => "private",
        Unlisted => "unlisted",
        Shared => "shared",
        Public => "public",
        Unknown => "unknown",
    }
}

/// One row of `cloud_uploads`, as `cloud::transfer` reads it.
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
    /// As of the last sync; `None` until one has read it.
    pub visibility: Option<VodVisibility>,
}

/// A stored visibility. Text this build cannot parse reads as `Unknown`, so
/// one odd value cannot stop the queue.
fn stored_visibility(text: Option<String>) -> Option<VodVisibility> {
    text.map(|t| VodVisibility::parse(&t).unwrap_or(VodVisibility::Unknown))
}

/// What a pre-flight refusal remembers of the file it refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedStamp {
    pub bytes: i64,
    /// The modified time in unix millis.
    pub mtime_ms: i64,
    /// The stored reason, as the row's `last_error` says it.
    pub why: String,
}

/// One row of `cloud_upload_parts`: a part the store has, with its ETag as the
/// store returned it and the MD5 the recorder computed, in lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadPart {
    pub part_number: u32,
    pub etag: String,
    pub md5: String,
}

/// A row of `cloud_uploads` with the facts of its recording that the queue's
/// plan reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRow {
    pub upload: UploadRow,
    pub reason: UploadReason,
    pub queued_at: i64,
    /// When the row was marked `done`, unix milliseconds. `None` before.
    pub done_at: Option<i64>,
    /// `recordings.finished_at IS NOT NULL`.
    pub finished: bool,
    pub settle: crate::settle::States,
    /// `recordings.skin_num`: `None` when it was never read.
    pub skin_num: Option<i64>,
    /// The `vod_id` the skin call was settled for (`cloud_uploads.skin_sent_for`).
    pub skin_sent_for: Option<String>,
    /// A custom game, read as `upload_auto_facts` reads one
    /// (`custom_game`). No skin is sent for it.
    pub custom: bool,
}

/// Whether a recording's diagnostics JSON says it was a custom game. False
/// when there are none or they do not parse.
fn diagnostics_say_custom(diagnostics: Option<&str>) -> bool {
    #[derive(serde::Deserialize)]
    struct Diagnostics {
        #[serde(default)]
        is_custom: bool,
    }
    diagnostics
        .and_then(|j| serde_json::from_str::<Diagnostics>(j).ok())
        .is_some_and(|d| d.is_custom)
}

/// A custom game: the client's flag in the diagnostics, or queue 0. The one
/// rule the automatic upload (`cloud::auto::decide`) and the skin call share.
pub fn custom_game(queue: Option<i64>, diagnostics: Option<&str>) -> bool {
    diagnostics_say_custom(diagnostics) || queue == Some(0)
}

/// What `upload_enqueue` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub enum Enqueued {
    /// A row that did not exist.
    New,
    /// A `cancelled`, `failed` or `over_quota` row, queued again.
    Requeued,
    /// A row already live or done: nothing changed.
    AlreadyQueued,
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

impl Db {
    pub fn upload_row(&self, recording_id: i64) -> Result<Option<UploadRow>, DbError> {
        let conn = self.pool.read();
        let row = conn
            .query_row(
                "SELECT client_vod_id, vod_id, upload_id, state, source_path, source_bytes,
                        part_size, bytes_sent, attempts, next_attempt_at, last_error, visibility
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
                        visibility: stored_visibility(r.get(11)?),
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
            Ok(UploadPart {
                part_number: r.get(0)?,
                etag: r.get(1)?,
                md5: r.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Remembers that the skin call is settled for `vod_id` (a `204`, a `404`
    /// or a `400`). Matches on the row's current `vod_id` too, so a call that
    /// ends after a start over cannot mark the new one. Answers whether the
    /// row changed.
    pub fn upload_set_skin_sent(&self, recording_id: i64, vod_id: &str) -> Result<bool, DbError> {
        let n = self.pool.write().execute(
            "UPDATE cloud_uploads SET skin_sent_for = ?2
             WHERE recording_id = ?1 AND vod_id = ?2",
            rusqlite::params![recording_id, vod_id],
        )?;
        Ok(n > 0)
    }

    /// The skin number kept for a recording, `None` when it was never read or
    /// there is no such recording.
    pub fn recording_skin(&self, recording_id: i64) -> Result<Option<i64>, DbError> {
        let found = self.pool.read().query_row(
            "SELECT skin_num FROM recordings WHERE id = ?1",
            [recording_id],
            |r| r.get(0),
        );
        match found {
            Ok(skin) => Ok(skin),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(DbError::from(e)),
        }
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
        tx.execute(
            "DELETE FROM cloud_upload_parts WHERE recording_id = ?1",
            [recording_id],
        )?;
        tx.execute(
            "UPDATE cloud_uploads SET vod_id = ?2, upload_id = ?3, part_size = ?4,
                    bytes_sent = 0, state = 'uploading', visibility = NULL,
                    skin_sent_for = NULL
             WHERE recording_id = ?1",
            rusqlite::params![recording_id, vod_id, upload_id, part_size],
        )?;
        tx.commit().map_err(DbError::from)
    }

    /// What a sync read of a done row's VOD. Answers whether the row changed:
    /// only a done row takes it, and the same value is no change.
    pub fn upload_set_visibility(
        &self,
        recording_id: i64,
        visibility: VodVisibility,
    ) -> Result<bool, DbError> {
        let n = self.pool.write().execute(
            "UPDATE cloud_uploads SET visibility = ?2
             WHERE recording_id = ?1 AND state = 'done' AND visibility IS NOT ?2",
            rusqlite::params![recording_id, visibility.as_str()],
        )?;
        Ok(n > 0)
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
        tx.execute(
            "DELETE FROM cloud_upload_parts WHERE recording_id = ?1",
            [recording_id],
        )?;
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
        tx.execute(
            "DELETE FROM cloud_upload_parts WHERE recording_id = ?1",
            [recording_id],
        )?;
        tx.execute(
            "UPDATE cloud_uploads SET vod_id = NULL, upload_id = NULL, part_size = NULL,
                    bytes_sent = 0, state = 'preparing', visibility = NULL,
                    skin_sent_for = NULL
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
            "UPDATE cloud_uploads SET state = ?2, last_error = ?3,
                    refused_bytes = NULL, refused_mtime = NULL
              WHERE recording_id = ?1",
            rusqlite::params![recording_id, state.as_str(), last_error],
        )?;
        Ok(())
    }

    /// `failed` because the recorder's own check refused the file before
    /// anything was sent. `stamp` is the file's (size, modified time in unix
    /// millis) as it was read, or `None` when it changed during the read: a
    /// row with no stamp can be retried at once.
    pub fn upload_preflight_refused(
        &self,
        recording_id: i64,
        last_error: &str,
        stamp: Option<(i64, i64)>,
    ) -> Result<(), DbError> {
        self.pool.write().execute(
            "UPDATE cloud_uploads SET state = 'failed', last_error = ?2,
                    refused_bytes = ?3, refused_mtime = ?4
              WHERE recording_id = ?1",
            rusqlite::params![
                recording_id,
                last_error,
                stamp.map(|s| s.0),
                stamp.map(|s| s.1)
            ],
        )?;
        Ok(())
    }

    /// The file stamp and the reason a pre-flight refusal stored, when the
    /// row has one.
    pub fn upload_refused_stamp(&self, recording_id: i64) -> Result<Option<RefusedStamp>, DbError> {
        let row = self.pool.read().query_row(
            "SELECT refused_bytes, refused_mtime, last_error FROM cloud_uploads
              WHERE recording_id = ?1 AND state = 'failed'",
            [recording_id],
            |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        );
        match row {
            Ok((Some(bytes), Some(mtime_ms), why)) => Ok(Some(RefusedStamp {
                bytes,
                mtime_ms,
                why: why.unwrap_or_default(),
            })),
            Ok(_) | Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Every row, oldest queued first, with the facts about its recording that
    /// `plan::next` reads. A row whose settle columns hold a spelling this
    /// build does not know is an error, not a guess.
    pub fn upload_queue_rows(&self) -> Result<Vec<QueueRow>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT u.recording_id, u.client_vod_id, u.vod_id, u.upload_id, u.state,
                    u.source_path, u.source_bytes, u.part_size, u.bytes_sent, u.attempts,
                    u.next_attempt_at, u.last_error, u.reason, u.queued_at,
                    r.finished_at IS NOT NULL, r.remux_state, r.trim_state, r.summary_state,
                    u.done_at, u.visibility, r.skin_num, u.skin_sent_for, r.queue,
                    r.diagnostics_json
             FROM cloud_uploads u JOIN recordings r ON r.id = u.recording_id
             ORDER BY u.queued_at, u.recording_id",
        )?;
        let rows = stmt.query_map([], |r| {
            fn bad(column: usize, what: &str) -> rusqlite::Error {
                rusqlite::Error::FromSqlConversionFailure(
                    column,
                    rusqlite::types::Type::Text,
                    format!("an unknown {what}").into(),
                )
            }
            let state: String = r.get(4)?;
            let reason: String = r.get(12)?;
            let step = |i: usize| -> rusqlite::Result<crate::settle::StepState> {
                let text: String = r.get(i)?;
                crate::settle::StepState::parse(&text).ok_or_else(|| bad(i, "step state"))
            };
            Ok(QueueRow {
                upload: UploadRow {
                    recording_id: r.get(0)?,
                    client_vod_id: r.get(1)?,
                    vod_id: r.get(2)?,
                    upload_id: r.get(3)?,
                    state: UploadState::parse(&state).ok_or_else(|| bad(4, "upload state"))?,
                    source_path: r.get(5)?,
                    source_bytes: r.get(6)?,
                    part_size: r.get(7)?,
                    bytes_sent: r.get(8)?,
                    attempts: r.get::<_, i64>(9)?.clamp(0, u32::MAX as i64) as u32,
                    next_attempt_at: r.get(10)?,
                    last_error: r.get(11)?,
                    visibility: stored_visibility(r.get(19)?),
                },
                reason: UploadReason::parse(&reason).ok_or_else(|| bad(12, "upload reason"))?,
                queued_at: r.get(13)?,
                done_at: r.get(18)?,
                finished: r.get(14)?,
                settle: crate::settle::States {
                    remux: step(15)?,
                    trim: step(16)?,
                    summary: step(17)?,
                },
                skin_num: r.get(20)?,
                skin_sent_for: r.get(21)?,
                custom: custom_game(r.get(22)?, r.get::<_, Option<String>>(23)?.as_deref()),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Where a recording's file is and whether it is finished, or `None` when
    /// there is no such recording.
    pub fn upload_source(&self, recording_id: i64) -> Result<Option<(String, bool)>, DbError> {
        let conn = self.pool.read();
        let found = conn.query_row(
            "SELECT path, finished_at IS NOT NULL FROM recordings WHERE id = ?1",
            [recording_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        );
        match found {
            Ok(found) => Ok(Some(found)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(DbError::from(e)),
        }
    }

    /// What the automatic upload decision needs of a recording, in one read.
    /// `None` when there is no such recording. `is_custom` comes from the
    /// diagnostics JSON, and counts as false when that is missing or does not
    /// parse.
    pub fn upload_auto_facts(
        &self,
        recording_id: i64,
    ) -> Result<Option<crate::cloud::auto::AutoFacts>, DbError> {
        let conn = self.pool.read();
        let found = conn.query_row(
            "SELECT r.finished_at IS NOT NULL, r.pinned, r.duration_s, r.queue, r.game_mode,
                    r.diagnostics_json, u.recording_id IS NOT NULL
               FROM recordings r
               LEFT JOIN cloud_uploads u ON u.recording_id = r.id
              WHERE r.id = ?1",
            [recording_id],
            |r| {
                let diagnostics: Option<String> = r.get(5)?;
                Ok(crate::cloud::auto::AutoFacts {
                    finished: r.get(0)?,
                    pinned: r.get(1)?,
                    duration_s: r.get(2)?,
                    queue: r.get(3)?,
                    game_mode: r.get(4)?,
                    is_custom: diagnostics_say_custom(diagnostics.as_deref()),
                    has_upload_row: r.get(6)?,
                })
            },
        );
        match found {
            Ok(facts) => Ok(Some(facts)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(DbError::from(e)),
        }
    }

    /// Queues a recording. No row: a new one. A `cancelled` row starts fresh
    /// under the same `client_vod_id`: nothing of its old upload is kept, so a
    /// recording trimmed after the cancel is measured again. A `failed` or
    /// `over_quota` row keeps its ids, as `upload_retry` does. A live or
    /// finished row is left alone.
    pub fn upload_enqueue(
        &self,
        recording_id: i64,
        client_vod_id: &str,
        source_path: &str,
        source_bytes: i64,
        reason: UploadReason,
        now: i64,
    ) -> Result<Enqueued, DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        let state: Option<String> = tx
            .query_row(
                "SELECT state FROM cloud_uploads WHERE recording_id = ?1",
                [recording_id],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        let outcome = match state.as_deref().map(UploadState::parse) {
            None => {
                tx.execute(
                    "INSERT INTO cloud_uploads
                        (recording_id, client_vod_id, state, source_path, source_bytes, reason, queued_at)
                     VALUES (?1, ?2, 'queued', ?3, ?4, ?5, ?6)",
                    rusqlite::params![recording_id, client_vod_id, source_path, source_bytes, reason.as_str(), now],
                )?;
                Enqueued::New
            }
            Some(Some(UploadState::Cancelled)) => {
                tx.execute(
                    "DELETE FROM cloud_upload_parts WHERE recording_id = ?1",
                    [recording_id],
                )?;
                tx.execute(
                    "UPDATE cloud_uploads SET state = 'queued', vod_id = NULL, upload_id = NULL,
                            part_size = NULL, bytes_sent = 0, attempts = 0, next_attempt_at = NULL,
                            last_error = NULL, done_at = NULL, refused_bytes = NULL,
                            refused_mtime = NULL, visibility = NULL, skin_sent_for = NULL, source_path = ?2, source_bytes = ?3,
                            reason = ?4, queued_at = ?5
                     WHERE recording_id = ?1",
                    rusqlite::params![
                        recording_id,
                        source_path,
                        source_bytes,
                        reason.as_str(),
                        now
                    ],
                )?;
                Enqueued::Requeued
            }
            Some(Some(UploadState::Failed | UploadState::OverQuota)) => {
                tx.execute(
                    "UPDATE cloud_uploads SET state = 'queued', attempts = 0, next_attempt_at = NULL,
                            refused_bytes = NULL, refused_mtime = NULL
                     WHERE recording_id = ?1",
                    [recording_id],
                )?;
                Enqueued::Requeued
            }
            Some(_) => Enqueued::AlreadyQueued,
        };
        tx.commit()?;
        Ok(outcome)
    }

    /// Preparing begins. Written before anything is sent, so a create that
    /// keeps failing is counted as a row that was tried. While the row has no
    /// upload on the server its size is read again, because a trim that
    /// settled after the row was queued replaced the file; once the server
    /// has an upload the size stays what it was told.
    pub fn upload_begin_prepare(
        &self,
        recording_id: i64,
        source_bytes: i64,
    ) -> Result<(), DbError> {
        self.pool.write().execute(
            "UPDATE cloud_uploads SET state = 'preparing',
                    source_bytes = CASE WHEN upload_id IS NULL THEN ?2 ELSE source_bytes END
             WHERE recording_id = ?1",
            rusqlite::params![recording_id, source_bytes],
        )?;
        Ok(())
    }

    /// Points the row at the file it sends: its upload copy, or the recording
    /// again. The size is that file's.
    pub fn upload_set_source(
        &self,
        recording_id: i64,
        source_path: &str,
        source_bytes: i64,
    ) -> Result<(), DbError> {
        self.pool.write().execute(
            "UPDATE cloud_uploads SET source_path = ?2, source_bytes = ?3 WHERE recording_id = ?1",
            rusqlite::params![recording_id, source_path, source_bytes],
        )?;
        Ok(())
    }

    pub fn upload_mark_done(&self, recording_id: i64, now: i64) -> Result<(), DbError> {
        self.pool.write().execute(
            "UPDATE cloud_uploads SET state = 'done', done_at = ?2 WHERE recording_id = ?1",
            rusqlite::params![recording_id, now],
        )?;
        Ok(())
    }

    pub fn upload_mark_paused(&self, recording_id: i64) -> Result<(), DbError> {
        self.upload_set_state(recording_id, UploadState::Paused)
    }

    pub fn upload_mark_cancelled(&self, recording_id: i64) -> Result<(), DbError> {
        self.upload_set_state(recording_id, UploadState::Cancelled)
    }

    /// The user asks again. A `failed` or `over_quota` row goes back to
    /// `queued` with no failures counted; a live row only loses its wait.
    /// A row in any other state is left alone. Answers whether a row changed.
    pub fn upload_retry(&self, recording_id: i64) -> Result<bool, DbError> {
        let conn = self.pool.write();
        let changed = conn.execute(
            "UPDATE cloud_uploads
                SET state = CASE WHEN state IN ('failed', 'over_quota') THEN 'queued' ELSE state END,
                    attempts = CASE WHEN state IN ('failed', 'over_quota') THEN 0 ELSE attempts END,
                    next_attempt_at = NULL,
                    refused_bytes = CASE WHEN state IN ('failed', 'over_quota') THEN NULL ELSE refused_bytes END,
                    refused_mtime = CASE WHEN state IN ('failed', 'over_quota') THEN NULL ELSE refused_mtime END
              WHERE recording_id = ?1
                AND state IN ('queued', 'preparing', 'uploading', 'paused', 'completing',
                              'failed', 'over_quota')",
            [recording_id],
        )?;
        Ok(changed > 0)
    }

    /// Removes a `done` row that the cloud no longer lists, with its parts (the
    /// cascade). Only a row marked done strictly before `listed_at`: one done
    /// after the listing began may be missing from it only because the
    /// listing is older. A row with no `done_at` is kept. Nothing else is
    /// touched: the recording and its file stay. Answers whether a row went.
    pub fn upload_remove_done(&self, recording_id: i64, listed_at: i64) -> Result<bool, DbError> {
        let removed = self.pool.write().execute(
            "DELETE FROM cloud_uploads
              WHERE recording_id = ?1 AND state = 'done'
                AND done_at IS NOT NULL AND done_at < ?2",
            rusqlite::params![recording_id, listed_at],
        )?;
        Ok(removed > 0)
    }

    /// A queued row, as a test sets one up without going through the queue.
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
    use crate::db::{Db, DbError, MIGRATIONS, NewRecording, reconcile};
    use rusqlite::Connection;
    use rusqlite::types::Value;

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

    fn put_upload(
        db: &Db,
        id: i64,
        client_vod_id: &str,
        state: &str,
        reason: &str,
    ) -> rusqlite::Result<usize> {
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

    #[test]
    fn the_auto_facts_read_the_row_and_its_upload() {
        let db = db();
        assert_eq!(db.upload_auto_facts(99).unwrap(), None);

        let plain = db
            .insert_recording(&NewRecording {
                path: "a.mp4".into(),
                started_at: 1,
                finished_at: Some(2),
                duration_s: Some(1800.0),
                queue: Some(420),
                game_mode: Some("CLASSIC".into()),
                pinned: true,
                ..Default::default()
            })
            .unwrap();
        let f = db.upload_auto_facts(plain).unwrap().unwrap();
        assert!(f.finished && f.pinned && !f.is_custom && !f.has_upload_row);
        assert_eq!(f.duration_s, Some(1800.0));
        assert_eq!(f.queue, Some(420));
        assert_eq!(f.game_mode.as_deref(), Some("CLASSIC"));

        let custom = db
            .insert_recording(&NewRecording {
                path: "b.mp4".into(),
                started_at: 1,
                queue: Some(0),
                diagnostics_json: Some(r#"{"is_custom":true,"polls":3}"#.into()),
                ..Default::default()
            })
            .unwrap();
        let f = db.upload_auto_facts(custom).unwrap().unwrap();
        assert!(!f.finished && f.is_custom);
        assert_eq!(f.queue, Some(0));

        let broken = db
            .insert_recording(&NewRecording {
                path: "c.mp4".into(),
                started_at: 1,
                diagnostics_json: Some("{not json".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(!db.upload_auto_facts(broken).unwrap().unwrap().is_custom);

        put_upload(&db, plain, "c1", "cancelled", "manual").unwrap();
        assert!(db.upload_auto_facts(plain).unwrap().unwrap().has_upload_row);
    }

    #[test]
    fn a_preflight_refusal_keeps_the_file_stamp_until_the_row_is_queued_again() {
        let db = db();
        let id = seed(&db, "a.mp4");
        assert_eq!(db.upload_refused_stamp(id).unwrap(), None);
        db.upload_preflight_refused(id, "why", Some((10, 99)))
            .unwrap();
        let stamp = db.upload_refused_stamp(id).unwrap().unwrap();
        assert_eq!(
            (stamp.bytes, stamp.mtime_ms, stamp.why.as_str()),
            (10, 99, "why")
        );
        assert_eq!(
            db.upload_row(id).unwrap().unwrap().state,
            UploadState::Failed
        );

        // A file that changed while it was read has no stamp to hold it by.
        db.upload_preflight_refused(id, "why", None).unwrap();
        assert_eq!(db.upload_refused_stamp(id).unwrap(), None);

        db.upload_preflight_refused(id, "why", Some((10, 99)))
            .unwrap();
        db.upload_refused(id, UploadState::Failed, "other").unwrap();
        assert_eq!(
            db.upload_refused_stamp(id).unwrap(),
            None,
            "another refusal drops it"
        );

        db.upload_preflight_refused(id, "why", Some((10, 99)))
            .unwrap();
        assert!(db.upload_retry(id).unwrap());
        assert_eq!(db.upload_refused_stamp(id).unwrap(), None);
        db.upload_preflight_refused(id, "why", Some((10, 99)))
            .unwrap();
        db.upload_enqueue(id, "x", "a.mp4", 10, UploadReason::Manual, 5)
            .unwrap();
        let (b, m): (Option<i64>, Option<i64>) = db
            .pool
            .read()
            .query_row(
                "SELECT refused_bytes, refused_mtime FROM cloud_uploads",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((b, m), (None, None));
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
            count(
                db,
                &format!("SELECT COUNT(*) FROM cloud_uploads WHERE recording_id = {id}"),
            ),
            count(
                db,
                &format!("SELECT COUNT(*) FROM cloud_upload_parts WHERE recording_id = {id}"),
            ),
        )
    }

    type Column = (String, String, i64, Option<String>, i64);

    fn columns(db: &Db, table: &str) -> Vec<Column> {
        let conn = db.pool.write();
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows
    }

    fn col(name: &str, ty: &str, notnull: i64, default: Option<&str>, pk: i64) -> Column {
        (
            name.into(),
            ty.into(),
            notnull,
            default.map(String::from),
            pk,
        )
    }

    /// (table, from, to, on_delete) of each foreign key.
    fn foreign_keys(db: &Db, table: &str) -> Vec<(String, String, String, String)> {
        let conn = db.pool.write();
        let mut stmt = conn
            .prepare(&format!("PRAGMA foreign_key_list({table})"))
            .unwrap();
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
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = ?1",
                [table],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// The quoted values of the list after `marker`, in order.
    fn list_after(sql: &str, marker: &str) -> Vec<String> {
        let start = sql
            .find(marker)
            .unwrap_or_else(|| panic!("no {marker} in {sql}"))
            + marker.len();
        let rest = &sql[start..];
        rest[..rest.find(')').unwrap()]
            .split(',')
            .map(|v| {
                v.trim_matches(|c: char| c.is_whitespace() || c == '\'')
                    .to_string()
            })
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
                col("refused_bytes", "INTEGER", 0, None, 0),
                col("refused_mtime", "INTEGER", 0, None, 0),
                col("visibility", "TEXT", 0, None, 0),
                col("skin_sent_for", "TEXT", 0, None, 0),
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
            vec![(
                "recordings".into(),
                "recording_id".into(),
                "id".into(),
                "CASCADE".into()
            )]
        );
        assert_eq!(
            foreign_keys(&db, "cloud_upload_parts"),
            vec![(
                "cloud_uploads".into(),
                "recording_id".into(),
                "recording_id".into(),
                "CASCADE".into()
            )]
        );
        assert!(unique_indexes(&db).contains(&vec!["client_vod_id".to_string()]));

        let uploads = table_sql(&db, "cloud_uploads");
        assert_eq!(
            list_after(&uploads, "CHECK (state IN ("),
            [
                "queued",
                "preparing",
                "uploading",
                "paused",
                "completing",
                "done",
                "failed",
                "over_quota",
                "cancelled"
            ]
        );
        assert_eq!(
            list_after(&uploads, "CHECK (reason IN ("),
            ["auto", "manual"]
        );
        assert_eq!(
            list_after(&uploads, "CHECK (visibility IN ("),
            ["private", "unlisted", "shared", "public", "unknown"]
        );
        assert!(
            table_sql(&db, "cloud_upload_parts")
                .contains("CHECK (part_number BETWEEN 1 AND 10000)")
        );
    }

    #[test]
    fn the_enums_are_the_check_lists() {
        let sql = table_sql(&db(), "cloud_uploads");
        let states: Vec<&str> = UploadState::ALL.iter().map(|s| s.as_str()).collect();
        let reasons: Vec<&str> = UploadReason::ALL.iter().map(|r| r.as_str()).collect();
        assert_eq!(list_after(&sql, "CHECK (state IN ("), states);
        assert_eq!(list_after(&sql, "CHECK (reason IN ("), reasons);
        let visibilities: Vec<&str> = VodVisibility::ALL.iter().map(|v| v.as_str()).collect();
        assert_eq!(list_after(&sql, "CHECK (visibility IN ("), visibilities);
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
    fn the_wire_spelling_is_the_stored_spelling() {
        for s in UploadState::ALL {
            assert_eq!(
                serde_json::to_string(s).unwrap(),
                format!("\"{}\"", s.as_str())
            );
        }
        for r in UploadReason::ALL {
            assert_eq!(
                serde_json::to_string(r).unwrap(),
                format!("\"{}\"", r.as_str())
            );
        }
        assert_eq!(
            serde_json::to_string(&Enqueued::AlreadyQueued).unwrap(),
            "\"alreadyQueued\""
        );
        assert_eq!(serde_json::to_string(&Enqueued::New).unwrap(), "\"new\"");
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
            assert!(
                is_constraint_error(put_upload(&db, id, "c-x", state, "auto")),
                "{state}"
            );
        }
        assert!(is_constraint_error(put_upload(
            &db,
            id,
            "c-x",
            "queued",
            "automatic"
        )));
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
        assert!(is_constraint_error(put_upload(
            &db, id, "same", "queued", "auto"
        )));

        for n in [0, 10001] {
            assert!(is_constraint_error(put_part(&db, first, n)), "part {n}");
        }
        put_part(&db, first, 1).unwrap();
        put_part(&db, first, 10000).unwrap();
        assert!(
            is_constraint_error(put_part(&db, id, 1)),
            "a part needs its upload"
        );
    }

    fn snapshot(conn: &Connection, table: &str) -> Vec<Vec<Value>> {
        // The columns the version-20 schema had, so a column added since does
        // not count as a changed row.
        let columns = if table == "recordings" {
            "id, path, started_at, finished_at, duration_s, champion, win"
        } else {
            "*"
        };
        let mut stmt = conn
            .prepare(&format!("SELECT {columns} FROM {table} ORDER BY rowid"))
            .unwrap();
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
        MIGRATIONS
            .0
            .to_version(&mut conn, BEFORE_UPLOAD_TABLES)
            .unwrap();
        let present: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'cloud_upload%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(present, 0);

        conn.execute_batch(
            "INSERT INTO recordings (path, started_at, finished_at, duration_s, champion, win)
                VALUES ('a.mp4', 1000, 2000, 30.5, 'Ahri', 1), ('b.mp4', 3000, 4000, 12.0, 'Zed', 0);
             INSERT INTO markers (recording_id, game_time_s, video_time_s, kind, payload_json)
                VALUES (1, 10.0, 11.0, 'kill', '{}'), (2, 20.0, 21.0, 'dragon', '{}');
             UPDATE settings SET max_total_bytes = 1000, max_age_days = 7;
             INSERT INTO settings_kv (key, value) VALUES ('defaultSort', '\"oldest\"'), ('volume', '3');",
        )
        .unwrap();
        let tables = ["recordings", "markers", "settings", "settings_kv"];
        let before: Vec<_> = tables.iter().map(|t| snapshot(&conn, t)).collect();
        assert_eq!(before[0].len(), 2);
        assert_eq!(before[3].len(), 2);

        Db::init(&mut conn).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.1);
        let after: Vec<_> = tables.iter().map(|t| snapshot(&conn, t)).collect();
        assert_eq!(before, after);
        for t in ["cloud_uploads", "cloud_upload_parts"] {
            assert!(snapshot(&conn, t).is_empty());
        }

        conn.pragma_update(None, "user_version", MIGRATIONS.1 + 1)
            .unwrap();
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
        exec(
            &db,
            &format!("DELETE FROM cloud_uploads WHERE recording_id = {a}"),
        )
        .unwrap();
        assert_eq!(rows_of(&db, a), (0, 0));
        assert_eq!(rows_of(&db, b), (1, 3));
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) FROM recordings WHERE id = {a}")
            ),
            1
        );
    }

    #[test]
    fn the_orphan_sweep_removes_upload_rows() {
        let dir =
            std::env::temp_dir().join(format!("kage-cloud-test-sweep-{}", std::process::id()));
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
        assert_eq!(
            db.upload_row(id).unwrap().unwrap().state,
            UploadState::Queued
        );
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
        assert_eq!(
            (row.bytes_sent, row.attempts, row.next_attempt_at),
            (2500, 0, None)
        );
        assert_eq!(row.last_error.as_deref(), Some("why"));

        db.upload_refused(id, UploadState::OverQuota, "no room")
            .unwrap();
        assert_eq!(
            db.upload_row(id).unwrap().unwrap().state,
            UploadState::OverQuota
        );

        // Starting over leaves a row that is prepared.
        db.upload_clear_for_start_over(id).unwrap();
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!(
            (
                row.state,
                row.upload_id,
                row.vod_id,
                row.part_size,
                row.bytes_sent
            ),
            (UploadState::Preparing, None, None, None, 0)
        );
        assert!(db.upload_parts(id).unwrap().is_empty());
    }

    fn queue_row(db: &Db, id: i64) -> QueueRow {
        db.upload_queue_rows()
            .unwrap()
            .into_iter()
            .find(|r| r.upload.recording_id == id)
            .unwrap()
    }

    #[test]
    fn the_skin_is_remembered_for_one_vod_id_and_forgotten_with_it() {
        let db = db();
        let id = recording(&db, "a.mp4");
        db.put_upload_row(id, "client-1", "a.mp4", 2500);
        // Nothing is marked while the row has no `vod_id`, or another one.
        assert!(!db.upload_set_skin_sent(id, "vod-a").unwrap());
        db.upload_created(id, "vod-a", "up", 1000).unwrap();
        assert!(!db.upload_set_skin_sent(id, "vod-stale").unwrap());
        assert!(db.upload_set_skin_sent(id, "vod-a").unwrap());
        assert_eq!(queue_row(&db, id).skin_sent_for.as_deref(), Some("vod-a"));

        // A new attempt, even under the same id, sends again.
        db.upload_created(id, "vod-a", "up2", 1000).unwrap();
        assert_eq!(queue_row(&db, id).skin_sent_for, None);

        db.upload_set_skin_sent(id, "vod-a").unwrap();
        db.upload_clear_for_start_over(id).unwrap();
        assert_eq!(queue_row(&db, id).skin_sent_for, None);

        db.upload_created(id, "vod-b", "up3", 1000).unwrap();
        db.upload_set_skin_sent(id, "vod-b").unwrap();
        db.upload_mark_cancelled(id).unwrap();
        enqueue(&db, id, UploadReason::Manual, 10);
        assert_eq!(queue_row(&db, id).skin_sent_for, None);
    }

    #[test]
    fn a_queue_row_carries_the_skin_and_whether_the_game_was_custom() {
        let db = db();
        let id = recording(&db, "a.mp4");
        db.put_upload_row(id, "client-1", "a.mp4", 2500);
        let row = queue_row(&db, id);
        assert_eq!((row.skin_num, row.custom), (None, false));

        db.fill_skin(id, 23).unwrap();
        exec(&db, "UPDATE recordings SET queue = 0").unwrap();
        let row = queue_row(&db, id);
        assert_eq!((row.skin_num, row.custom), (Some(23), true));

        exec(
            &db,
            "UPDATE recordings SET queue = 420, diagnostics_json = '{\"is_custom\":true}'",
        )
        .unwrap();
        assert!(queue_row(&db, id).custom);
        exec(&db, "UPDATE recordings SET diagnostics_json = 'not json'").unwrap();
        assert!(!queue_row(&db, id).custom);
    }

    fn enqueue(db: &Db, id: i64, reason: UploadReason, bytes: i64) -> Enqueued {
        db.upload_enqueue(id, "client-new", "new.mp4", bytes, reason, 77)
            .unwrap()
    }

    #[test]
    fn the_source_is_the_path_and_whether_the_recording_is_finished() {
        let db = db();
        let id = recording(&db, "a.mp4");
        assert_eq!(
            db.upload_source(id).unwrap(),
            Some(("a.mp4".to_string(), true))
        );
        exec(
            &db,
            &format!("UPDATE recordings SET finished_at = NULL WHERE id = {id}"),
        )
        .unwrap();
        assert_eq!(
            db.upload_source(id).unwrap(),
            Some(("a.mp4".to_string(), false))
        );
        assert_eq!(db.upload_source(id + 1).unwrap(), None);
    }

    #[test]
    fn enqueue_makes_a_row_and_leaves_a_live_one_alone() {
        let db = db();
        let id = recording(&db, "a.mp4");
        assert_eq!(enqueue(&db, id, UploadReason::Manual, 10), Enqueued::New);
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!(
            (row.state, row.client_vod_id.as_str(), row.source_bytes),
            (UploadState::Queued, "client-new", 10)
        );
        assert_eq!(
            enqueue(&db, id, UploadReason::Manual, 99),
            Enqueued::AlreadyQueued
        );
        assert_eq!(db.upload_row(id).unwrap().unwrap().source_bytes, 10);
        for state in [UploadState::Done, UploadState::Uploading] {
            db.upload_set_state(id, state).unwrap();
            assert_eq!(
                enqueue(&db, id, UploadReason::Manual, 99),
                Enqueued::AlreadyQueued
            );
            assert_eq!(db.upload_row(id).unwrap().unwrap().state, state);
        }
    }

    #[test]
    fn enqueue_over_a_cancelled_row_starts_it_fresh_under_the_same_id() {
        let db = db();
        let id = seed(&db, "a.mp4");
        db.upload_created(id, "VOD", "UP", 4).unwrap();
        db.upload_record_failure(id, 4, 99, "why").unwrap();
        db.upload_mark_cancelled(id).unwrap();
        assert_eq!(
            enqueue(&db, id, UploadReason::Manual, 55),
            Enqueued::Requeued
        );
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!(row.state, UploadState::Queued);
        assert_eq!(row.client_vod_id, format!("client-{id}"));
        assert_eq!(
            (row.vod_id, row.upload_id, row.part_size),
            (None, None, None)
        );
        assert_eq!(
            (
                row.bytes_sent,
                row.attempts,
                row.next_attempt_at,
                row.last_error
            ),
            (0, 0, None, None)
        );
        assert_eq!(
            (row.source_path.as_str(), row.source_bytes),
            ("new.mp4", 55)
        );
        assert!(db.upload_parts(id).unwrap().is_empty());
        let rows = db.upload_queue_rows().unwrap();
        assert_eq!(
            (rows[0].reason, rows[0].queued_at),
            (UploadReason::Manual, 77)
        );
    }

    #[test]
    fn enqueue_over_a_failed_row_keeps_its_ids() {
        let db = db();
        let id = seed(&db, "a.mp4");
        db.upload_created(id, "VOD", "UP", 4).unwrap();
        db.upload_record_failure(id, 10, 99, "why").unwrap();
        db.upload_refused(id, UploadState::Failed, "why").unwrap();
        assert_eq!(
            enqueue(&db, id, UploadReason::Manual, 55),
            Enqueued::Requeued
        );
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!(
            (
                row.state,
                row.upload_id.as_deref(),
                row.attempts,
                row.next_attempt_at
            ),
            (UploadState::Queued, Some("UP"), 0, None)
        );
        assert_eq!(row.source_bytes, 10);
    }

    #[test]
    fn the_queue_rows_carry_the_recording_facts_in_queued_order() {
        let db = db();
        let (a, b) = (recording(&db, "a.mp4"), recording(&db, "b.mp4"));
        db.upload_enqueue(b, "cb", "b.mp4", 1, UploadReason::Manual, 5)
            .unwrap();
        db.upload_enqueue(a, "ca", "a.mp4", 1, UploadReason::Auto, 9)
            .unwrap();
        exec(
            &db,
            &format!(
                "UPDATE recordings SET trim_state = 'pending', finished_at = NULL WHERE id = {a}"
            ),
        )
        .unwrap();
        let rows = db.upload_queue_rows().unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| r.upload.recording_id)
                .collect::<Vec<_>>(),
            vec![b, a]
        );
        assert!(rows[0].finished && rows[0].settle.is_settled());
        assert!(!rows[1].finished && !rows[1].settle.is_settled());
        assert_eq!(rows[1].reason, UploadReason::Auto);
    }

    #[test]
    fn begin_prepare_measures_again_only_before_the_server_has_an_upload() {
        let db = db();
        let id = recording(&db, "a.mp4");
        enqueue(&db, id, UploadReason::Manual, 10);
        db.upload_begin_prepare(id, 20).unwrap();
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!((row.state, row.source_bytes), (UploadState::Preparing, 20));
        db.upload_created(id, "VOD", "UP", 4).unwrap();
        db.upload_set_state(id, UploadState::Queued).unwrap();
        db.upload_begin_prepare(id, 30).unwrap();
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!((row.state, row.source_bytes), (UploadState::Preparing, 20));
    }

    #[test]
    fn done_paused_and_cancelled_are_written() {
        let db = db();
        let id = recording(&db, "a.mp4");
        enqueue(&db, id, UploadReason::Manual, 10);
        db.upload_mark_paused(id).unwrap();
        assert_eq!(
            db.upload_row(id).unwrap().unwrap().state,
            UploadState::Paused
        );
        db.upload_mark_cancelled(id).unwrap();
        assert_eq!(
            db.upload_row(id).unwrap().unwrap().state,
            UploadState::Cancelled
        );
        db.upload_mark_done(id, 1234).unwrap();
        assert_eq!(db.upload_row(id).unwrap().unwrap().state, UploadState::Done);
        assert_eq!(count(&db, "SELECT done_at FROM cloud_uploads"), 1234);
    }

    #[test]
    fn retry_requeues_a_refused_row_and_only_clears_the_wait_of_a_live_one() {
        let db = db();
        let id = recording(&db, "a.mp4");
        enqueue(&db, id, UploadReason::Manual, 10);
        db.upload_set_state(id, UploadState::Uploading).unwrap();
        db.upload_record_failure(id, 3, 99, "why").unwrap();
        assert!(db.upload_retry(id).unwrap());
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!(
            (row.state, row.attempts, row.next_attempt_at),
            (UploadState::Uploading, 3, None)
        );
        db.upload_refused(id, UploadState::OverQuota, "no room")
            .unwrap();
        assert!(db.upload_retry(id).unwrap());
        let row = db.upload_row(id).unwrap().unwrap();
        assert_eq!((row.state, row.attempts), (UploadState::Queued, 0));
        db.upload_mark_cancelled(id).unwrap();
        assert!(!db.upload_retry(id).unwrap());
        assert_eq!(
            db.upload_row(id).unwrap().unwrap().state,
            UploadState::Cancelled
        );
        assert!(!db.upload_retry(id + 100).unwrap());
    }

    #[test]
    fn remove_done_takes_the_row_and_its_parts_and_nothing_else() {
        let db = db();
        let id = recording(&db, "a.mp4");
        enqueue(&db, id, UploadReason::Manual, 10);
        db.upload_created(id, "VOD", "UP", 4).unwrap();
        db.upload_store_part(id, 1, "etag", "md5").unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) FROM cloud_upload_parts"), 1);
        // Not done yet.
        assert!(!db.upload_remove_done(id, i64::MAX).unwrap());
        db.upload_mark_done(id, 100).unwrap();
        // Done at the moment the listing began: kept. Before it: removed.
        assert!(!db.upload_remove_done(id, 100).unwrap());
        assert!(!db.upload_remove_done(id, 50).unwrap());
        assert!(db.upload_remove_done(id, 101).unwrap());
        assert_eq!(count(&db, "SELECT COUNT(*) FROM cloud_uploads"), 0);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM cloud_upload_parts"), 0);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM recordings"), 1);
        assert!(!db.upload_remove_done(id, 101).unwrap());
    }

    #[test]
    fn remove_done_keeps_a_done_row_with_no_done_at_and_rows_in_other_states() {
        let db = db();
        let id = recording(&db, "a.mp4");
        enqueue(&db, id, UploadReason::Manual, 10);
        db.upload_set_state(id, UploadState::Done).unwrap();
        assert!(!db.upload_remove_done(id, i64::MAX).unwrap());
        for state in [
            UploadState::Queued,
            UploadState::Uploading,
            UploadState::Failed,
            UploadState::OverQuota,
        ] {
            db.upload_set_state(id, state).unwrap();
            db.upload_mark_done(id, 1).unwrap();
            db.upload_set_state(id, state).unwrap();
            assert!(!db.upload_remove_done(id, i64::MAX).unwrap(), "{state:?}");
        }
        assert_eq!(count(&db, "SELECT COUNT(*) FROM cloud_uploads"), 1);
    }

    #[test]
    fn the_queue_rows_carry_done_at() {
        let db = db();
        let id = recording(&db, "a.mp4");
        enqueue(&db, id, UploadReason::Manual, 10);
        assert_eq!(db.upload_queue_rows().unwrap()[0].done_at, None);
        db.upload_mark_done(id, 77).unwrap();
        assert_eq!(db.upload_queue_rows().unwrap()[0].done_at, Some(77));
    }

    fn visibility_of(db: &Db, id: i64) -> Option<VodVisibility> {
        db.upload_row(id).unwrap().unwrap().visibility
    }

    #[test]
    fn visibility_is_written_only_to_a_done_row_and_only_when_it_differs() {
        let db = db();
        let id = recording(&db, "a.mp4");
        enqueue(&db, id, UploadReason::Manual, 10);
        assert_eq!(visibility_of(&db, id), None);
        assert!(!db.upload_set_visibility(id, VodVisibility::Public).unwrap());
        assert_eq!(visibility_of(&db, id), None);
        db.upload_mark_done(id, 1).unwrap();
        assert!(db.upload_set_visibility(id, VodVisibility::Public).unwrap());
        assert!(!db.upload_set_visibility(id, VodVisibility::Public).unwrap());
        assert_eq!(visibility_of(&db, id), Some(VodVisibility::Public));
        assert_eq!(
            db.upload_queue_rows().unwrap()[0].upload.visibility,
            Some(VodVisibility::Public)
        );
        assert!(
            db.upload_set_visibility(id, VodVisibility::Unknown)
                .unwrap()
        );
        assert_eq!(visibility_of(&db, id), Some(VodVisibility::Unknown));
    }

    #[test]
    fn a_new_or_absent_vod_clears_the_visibility() {
        let db = db();
        let id = recording(&db, "a.mp4");
        enqueue(&db, id, UploadReason::Manual, 10);
        db.upload_mark_done(id, 1).unwrap();
        let set = |db: &Db| {
            db.upload_set_state(id, UploadState::Done).unwrap();
            assert!(db.upload_set_visibility(id, VodVisibility::Shared).unwrap());
        };
        set(&db);
        db.upload_created(id, "VOD", "UP", 4).unwrap();
        assert_eq!(visibility_of(&db, id), None);
        set(&db);
        db.upload_clear_for_start_over(id).unwrap();
        assert_eq!(visibility_of(&db, id), None);
        set(&db);
        db.upload_mark_cancelled(id).unwrap();
        enqueue(&db, id, UploadReason::Manual, 10);
        assert_eq!(visibility_of(&db, id), None);
    }
}
