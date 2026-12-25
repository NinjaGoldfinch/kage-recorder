//! The repair, once for each recording, of rows stored with a wrong start:
//! docs/data-model.md ("The start repair").
//!
//! Rows written before the start was read from a running clock were placed
//! through a single tick while the game loaded, or through no alignment at all.
//! Each finished recording that is due (`recordings.start_checked`) is checked
//! once and those rows are moved to the measured start
//! ([`game_start::find_run`]). Due are the recordings stored before the
//! migration, and each one startup recovery has just finished, whose live rows
//! no finalize placed. The pass runs at every daemon start over whatever is
//! due.
//!
//! [`placed`] and [`moves`] are pure and decide what moves;
//! [`Db::repair_start`] does one recording in one transaction. Rows are updated
//! in place, never deleted and inserted again: `notes.marker_id` is
//! `ON DELETE SET NULL`.

use super::markers_samples::{GOLD_ONLY, live_points_in};
use super::review::recording_offset_ms;
use super::{Db, DbError};
use crate::game_start::{self, Run};
use crate::{info, warn};
use rusqlite::{Connection, OptionalExtension, params};

/// A row this close to its place stays.
const TOLERANCE_S: f64 = 1.0;

/// What the decision reads of a marker or a sample.
#[derive(Debug, Clone, Copy)]
struct Placed {
    id: i64,
    game_time_s: f64,
    video_time_s: f64,
    /// Placed through an earlier start whatever its game time.
    gold_only: bool,
}

/// Where a row belongs under `start_s`, or `None` when it is there already:
/// its game time plus the start, never before the video begins.
fn placed(game_time_s: f64, video_time_s: f64, start_s: f64) -> Option<f64> {
    if !game_time_s.is_finite() || !video_time_s.is_finite() {
        return None;
    }
    let target = (game_time_s + start_s).max(0.0);
    ((video_time_s - target).abs() > TOLERANCE_S).then_some(target)
}

/// The rows to move and where to: those from before the run, and the gold-only
/// ones at any time.
fn moves(run: Run, rows: &[Placed]) -> Vec<(i64, f64)> {
    rows.iter()
        .filter(|r| r.gold_only || r.game_time_s < run.from_game_s)
        .filter_map(|r| placed(r.game_time_s, r.video_time_s, run.start_s).map(|to| (r.id, to)))
        .collect()
}

/// What the repair of one recording moved.
#[derive(Debug, PartialEq)]
pub struct Repaired {
    /// The offset of the earliest live reading before the moves, which is
    /// where those rows had put the start.
    pub old_start_s: f64,
    /// The start measured after the moves.
    pub new_start_s: f64,
    pub markers: usize,
    pub samples: usize,
}

fn rows_in(conn: &Connection, sql: &str, recording_id: i64) -> Result<Vec<Placed>, DbError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([recording_id], |r| {
        Ok(Placed {
            id: r.get(0)?,
            game_time_s: r.get(1)?,
            video_time_s: r.get(2)?,
            gold_only: r.get(3)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
}

fn move_in(conn: &Connection, table: &str, moves: &[(i64, f64)]) -> Result<(), DbError> {
    let mut stmt = conn.prepare(&format!(
        "UPDATE {table} SET video_time_s = ?2 WHERE id = ?1"
    ))?;
    for &(id, video_time_s) in moves {
        stmt.execute(params![id, video_time_s])?;
    }
    Ok(())
}

impl Db {
    /// The finished recordings not yet checked.
    fn recordings_due_a_start_check(&self) -> Result<Vec<i64>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT id FROM recordings
             WHERE finished_at IS NOT NULL AND start_checked = 0 ORDER BY id",
        )?;
        let ids = stmt.query_map([], |r| r.get(0))?;
        ids.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Checks one recording, if it is still due, and moves its misplaced rows.
    /// One transaction, which also marks it checked. `None` when nothing moved.
    ///
    /// When rows moved, a stored `games.recording_offset_ms` is written again,
    /// and a `done` upload with a `vodId` is owed its review data. Nothing
    /// else of the recording or its upload is written.
    pub fn repair_start(&self, recording_id: i64) -> Result<Option<Repaired>, DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        let due = tx
            .query_row(
                "SELECT 1 FROM recordings
                 WHERE id = ?1 AND finished_at IS NOT NULL AND start_checked = 0",
                [recording_id],
                |_| Ok(()),
            )
            .optional()?;
        if due.is_none() {
            return Ok(None);
        }
        let points = live_points_in(&tx, recording_id)?;
        let mut repaired = None;
        if let (Some(run), Some(&(game, video))) = (game_start::find_run(&points), points.first()) {
            let markers = rows_in(
                &tx,
                "SELECT id, game_time_s, video_time_s, 0 FROM markers WHERE recording_id = ?1",
                recording_id,
            )?;
            let samples = rows_in(
                &tx,
                &format!(
                    "SELECT id, game_time_s, video_time_s, ({GOLD_ONLY}) FROM samples
                     WHERE recording_id = ?1"
                ),
                recording_id,
            )?;
            let markers = moves(run, &markers);
            let samples = moves(run, &samples);
            if !markers.is_empty() || !samples.is_empty() {
                move_in(&tx, "markers", &markers)?;
                move_in(&tx, "samples", &samples)?;
                // Read again: this is what the review data will be worked out
                // from.
                let after = live_points_in(&tx, recording_id)?;
                if let Some(offset) = recording_offset_ms(&after) {
                    tx.execute(
                        "UPDATE games SET recording_offset_ms = ?2
                         WHERE recording_id = ?1 AND recording_offset_ms IS NOT NULL",
                        params![recording_id, offset],
                    )?;
                }
                tx.execute(
                    "UPDATE cloud_uploads SET review_owed_for = vod_id
                     WHERE recording_id = ?1 AND state = 'done' AND vod_id IS NOT NULL",
                    [recording_id],
                )?;
                repaired = Some(Repaired {
                    old_start_s: video - game,
                    new_start_s: game_start::measure(&after).unwrap_or(run.start_s),
                    markers: markers.len(),
                    samples: samples.len(),
                });
            }
        }
        tx.execute(
            "UPDATE recordings SET start_checked = 1 WHERE id = ?1",
            [recording_id],
        )?;
        tx.commit()?;
        Ok(repaired)
    }
}

/// Repairs every recording that is due, and answers how many had rows moved.
/// One that fails stays due for the next start.
pub fn repair_starts(db: &Db) -> usize {
    let due = match db.recordings_due_a_start_check() {
        Ok(due) => due,
        Err(e) => {
            warn!(
                "library",
                "start repair: could not list the recordings: {e}"
            );
            return 0;
        }
    };
    if due.is_empty() {
        return 0;
    }
    let (mut checked, mut repaired) = (0, 0);
    for id in due {
        match db.repair_start(id) {
            Ok(moved) => {
                checked += 1;
                if let Some(r) = moved {
                    repaired += 1;
                    info!(
                        "library",
                        "start repair of recording {id}: old start {:.1}s, new start {:.1}s ({} markers and {} samples moved)",
                        r.old_start_s,
                        r.new_start_s,
                        r.markers,
                        r.samples
                    );
                }
            }
            Err(e) => warn!("library", "start repair of recording {id}: {e}"),
        }
    }
    info!(
        "library",
        "start repair: checked {checked} recordings, repaired {repaired}"
    );
    repaired
}

#[cfg(test)]
impl Db {
    /// Writes the debt a repair writes for a `done` row, for a queue test.
    pub(crate) fn owe_review_for_test(&self, recording_id: i64) {
        self.pool
            .write()
            .execute(
                "UPDATE cloud_uploads SET review_owed_for = vod_id WHERE recording_id = ?1",
                [recording_id],
            )
            .unwrap();
    }
}

#[cfg(test)]
mod tests;
