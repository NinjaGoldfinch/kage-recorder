//! Markers and samples: the row types, and the queries behind them.

use super::{Db, DbError};
use crate::game_start;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

/// The shape `replace_gold_samples` writes, and no live sample has: gold and
/// neither of the live diffs. `SampleRow::is_gold_only` is the same test.
pub(super) const GOLD_ONLY: &str =
    "gold_diff IS NOT NULL AND kill_diff IS NULL AND cs_diff IS NULL";

#[derive(Debug, Clone)]
pub struct NewMarker {
    pub game_time_s: f64,
    pub video_time_s: f64,
    pub kind: String,
    pub payload_json: String,
}

/// One 1 Hz sample of the team-advantage series. Every metric is optional
/// because a poll can arrive before we've worked out which side we're on
/// (or at all, if the active player never matches an `allPlayers` entry).
#[derive(Debug, Clone, Default)]
pub struct NewSample {
    pub game_time_s: f64,
    pub video_time_s: f64,
    pub our_team: Option<String>,
    pub gold_diff: Option<f64>,
    pub kill_diff: Option<i64>,
    pub cs_diff: Option<i64>,
    pub our_gold: Option<f64>,
    pub our_level: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct MarkerRow {
    pub id: i64,
    pub recording_id: i64,
    pub game_time_s: f64,
    pub video_time_s: f64,
    pub kind: String,
    pub payload_json: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct SampleRow {
    pub id: i64,
    pub recording_id: i64,
    pub game_time_s: f64,
    pub video_time_s: f64,
    pub our_team: Option<String>,
    pub gold_diff: Option<f64>,
    pub kill_diff: Option<i64>,
    pub cs_diff: Option<i64>,
    pub our_gold: Option<f64>,
    pub our_level: Option<i64>,
}

impl SampleRow {
    /// Whether this row carries only the post-game gold curve. It was placed
    /// through an offset measured earlier, so it says nothing about the clock.
    pub fn is_gold_only(&self) -> bool {
        self.gold_diff.is_some() && self.kill_diff.is_none() && self.cs_diff.is_none()
    }
}

impl Db {
    /// `delete_markers_in` on its own connection. Nothing in production calls
    /// this: the finalize runs the helper inside its own transaction.
    #[cfg(test)]
    pub fn delete_markers(&self, recording_id: i64) -> Result<(), DbError> {
        let conn = self.pool.write();
        delete_markers_in(&conn, recording_id)
    }

    /// `delete_samples_in` on its own connection. Nothing in production calls
    /// this: the finalize runs the helper inside its own transaction.
    #[cfg(test)]
    pub fn delete_samples(&self, recording_id: i64) -> Result<(), DbError> {
        let conn = self.pool.write();
        delete_samples_in(&conn, recording_id)
    }

    /// Inserts all `markers` for `recording_id` in one transaction.
    pub fn insert_markers(&self, recording_id: i64, markers: &[NewMarker]) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        insert_markers_in(&tx, recording_id, markers)?;
        tx.commit()?;
        Ok(())
    }

    /// Inserts all `samples` for `recording_id` in one transaction. A game
    /// runs ~2100 rows, so the single-transaction batching matters here.
    pub fn insert_samples(&self, recording_id: i64, samples: &[NewSample]) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        insert_samples_in(&tx, recording_id, samples)?;
        tx.commit()?;
        Ok(())
    }

    /// Advantage-curve samples for one recording, ordered by position in
    /// the video — what the review timeline's graph plots.
    pub fn get_samples(&self, recording_id: i64) -> Result<Vec<SampleRow>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT id, recording_id, game_time_s, video_time_s, our_team,
                    gold_diff, kill_diff, cs_diff, our_gold, our_level
             FROM samples WHERE recording_id = ?1 ORDER BY video_time_s ASC",
        )?;
        let rows = stmt.query_map([recording_id], |row| {
            Ok(SampleRow {
                id: row.get(0)?,
                recording_id: row.get(1)?,
                game_time_s: row.get(2)?,
                video_time_s: row.get(3)?,
                our_team: row.get(4)?,
                gold_diff: row.get(5)?,
                kill_diff: row.get(6)?,
                cs_diff: row.get(7)?,
                our_gold: row.get(8)?,
                our_level: row.get(9)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Markers for one recording, ordered by position in the video —
    /// what the review timeline renders.
    pub fn get_markers(&self, recording_id: i64) -> Result<Vec<MarkerRow>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT id, recording_id, game_time_s, video_time_s, kind, payload_json
             FROM markers WHERE recording_id = ?1 ORDER BY video_time_s ASC",
        )?;
        let rows = stmt.query_map([recording_id], |row| {
            Ok(MarkerRow {
                id: row.get(0)?,
                recording_id: row.get(1)?,
                game_time_s: row.get(2)?,
                video_time_s: row.get(3)?,
                kind: row.get(4)?,
                payload_json: row.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Replaces this recording's gold-only samples with `samples`.
    ///
    /// The gold series arrives after the finalize has already written the
    /// 1 Hz rows, at its own sparser cadence — one frame a minute against
    /// one sample a second — so it comes in as rows of its own rather than
    /// being interpolated onto the existing ones. The frontend builds each
    /// metric's series by dropping the rows that are NULL for it, so the
    /// two densities coexist without either knowing about the other.
    ///
    /// Deleting first makes the write idempotent: the patch can be run
    /// again (`dev_patch_match_summary` does exactly that) and a second run
    /// must replace the curve, not draw it twice. "Gold-only" is the
    /// predicate because it is precisely the shape this method writes — the
    /// live path never sets `gold_diff` and always sets the diffs when it
    /// knows a side.
    pub fn replace_gold_samples(
        &self,
        recording_id: i64,
        samples: &[NewSample],
    ) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        tx.execute(
            &format!("DELETE FROM samples WHERE recording_id = ?1 AND {GOLD_ONLY}"),
            [recording_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO samples
                    (recording_id, game_time_s, video_time_s, our_team,
                     gold_diff, kill_diff, cs_diff, our_gold, our_level)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for s in samples {
                stmt.execute(params![
                    recording_id,
                    s.game_time_s,
                    s.video_time_s,
                    s.our_team,
                    s.gold_diff,
                    s.kill_diff,
                    s.cs_diff,
                    s.our_gold,
                    s.our_level,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// How many markers and gold-bearing samples one recording carries.
    ///
    /// Counted rather than fetched: the inspector wants to know whether a
    /// recording *has* a timeline, and reading fifteen hundred sample rows to
    /// find out would be the expensive way to ask.
    ///
    /// Gold samples are counted separately from all samples because they come
    /// from a different source on a different schedule — the LCU's match
    /// timeline at one frame a minute, against the live poller's 1 Hz — so
    /// "1500 samples, 0 with gold" is a diagnosis rather than a contradiction
    /// (#137).
    ///
    /// Only the dev portal's inspector calls this, and clippy runs without
    /// `--all-targets`, so in a shipped build it is genuinely dead code
    /// (CLAUDE.md). Same shape as `command_names`'s allow.
    #[cfg_attr(not(feature = "devtools"), allow(dead_code))]
    pub fn recording_counts(&self, recording_id: i64) -> Result<(i64, i64, i64), DbError> {
        let conn = self.pool.read();
        conn.query_row(
            "SELECT
               (SELECT COUNT(*) FROM markers WHERE recording_id = ?1),
               (SELECT COUNT(*) FROM samples WHERE recording_id = ?1),
               (SELECT COUNT(*) FROM samples
                 WHERE recording_id = ?1 AND gold_diff IS NOT NULL)",
            [recording_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(DbError::from)
    }

    /// Where the game last reported itself, in video time.
    ///
    /// The other end of `sample_alignment_offset`. Capture outlives the game
    /// window — nothing stops it at the instant the game ends — and a window
    /// that no longer exists captures as black under WGC, so this is where
    /// the black begins (#120).
    ///
    /// `None` when there are no samples: nothing knows, so touch nothing. The
    /// trim asks only once the head end has a measured start.
    pub fn last_sample_video_time_s(&self, recording_id: i64) -> Result<Option<f64>, DbError> {
        let conn = self.pool.read();
        conn.query_row(
            "SELECT MAX(video_time_s) FROM samples WHERE recording_id = ?1",
            [recording_id],
            |row| row.get::<_, Option<f64>>(0),
        )
        .optional()
        .map(Option::flatten)
        .map_err(DbError::from)
    }

    /// The `(game_time_s, video_time_s)` of every live sample, gold-only rows
    /// left out: what the game's start is measured from.
    pub fn live_points(&self, recording_id: i64) -> Result<Vec<(f64, f64)>, DbError> {
        let conn = self.pool.read();
        live_points_in(&conn, recording_id)
    }

    /// Where the game starts in this recording's video, as the offset from
    /// game time to video time (`game_start::measure`).
    ///
    /// Recovered from the rows rather than kept from the recording: the
    /// gold timeline arrives after the API the live alignment came from has
    /// stopped answering.
    ///
    /// `None` is "not measured": no samples, or no running clock among them.
    /// The caller cuts and places nothing then, because a guessed offset would
    /// draw the right curve at the wrong times.
    pub fn sample_alignment_offset(&self, recording_id: i64) -> Result<Option<f64>, DbError> {
        Ok(game_start::measure(&self.live_points(recording_id)?))
    }
}

pub(super) fn live_points_in(
    conn: &Connection,
    recording_id: i64,
) -> Result<Vec<(f64, f64)>, DbError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT game_time_s, video_time_s FROM samples
         WHERE recording_id = ?1 AND NOT ({GOLD_ONLY})
         ORDER BY game_time_s, id"
    ))?;
    let rows = stmt.query_map([recording_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
}

/// Drops every marker for one recording.
///
/// The finalize deletes and re-inserts rather than appending, because the
/// markers written during the game were resolved against whatever alignment
/// was known at the time. Those seen once the start was proven will not move;
/// the ones seen before, during the loading screen, were resolved against a
/// tick's alignment or a 1:1 fallback and need the final answer. Re-inserting
/// is how they get it.
pub(super) fn delete_markers_in(conn: &Connection, recording_id: i64) -> Result<(), DbError> {
    conn.execute(
        "DELETE FROM markers WHERE recording_id = ?1",
        [recording_id],
    )?;
    Ok(())
}

/// Drops every advantage-curve sample for one recording. The counterpart to
/// `delete_markers_in`, for the identical reason: the samples written during
/// the game were resolved against whatever alignment was known then.
pub(super) fn delete_samples_in(conn: &Connection, recording_id: i64) -> Result<(), DbError> {
    conn.execute(
        "DELETE FROM samples WHERE recording_id = ?1",
        [recording_id],
    )?;
    Ok(())
}

pub(super) fn insert_markers_in(
    conn: &Connection,
    recording_id: i64,
    markers: &[NewMarker],
) -> Result<(), DbError> {
    let mut stmt = conn.prepare(
        "INSERT INTO markers (recording_id, game_time_s, video_time_s, kind, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for m in markers {
        stmt.execute(params![
            recording_id,
            m.game_time_s,
            m.video_time_s,
            m.kind,
            m.payload_json
        ])?;
    }
    Ok(())
}

pub(super) fn insert_samples_in(
    conn: &Connection,
    recording_id: i64,
    samples: &[NewSample],
) -> Result<(), DbError> {
    let mut stmt = conn.prepare(
        "INSERT INTO samples
            (recording_id, game_time_s, video_time_s, our_team,
             gold_diff, kill_diff, cs_diff, our_gold, our_level)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for s in samples {
        stmt.execute(params![
            recording_id,
            s.game_time_s,
            s.video_time_s,
            s.our_team,
            s.gold_diff,
            s.kill_diff,
            s.cs_diff,
            s.our_gold,
            s.our_level,
        ])?;
    }
    Ok(())
}
