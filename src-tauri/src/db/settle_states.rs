//! The settle step states of a recording, and the summary-completeness rule.

use super::{Db, DbError};
use rusqlite::{Connection, OptionalExtension, params};

/// The rule for "the post-game summary has not fully landed", written once for
/// `recordings_awaiting_summary` and `summary_complete`. A fragment over the
/// `recordings` table, not aliased. The platform is not part of it: a row
/// that lacks only a platform owes nothing, and asking about every old row and
/// custom game on each connect would be wrong.
const SUMMARY_INCOMPLETE_SQL: &str = "(patch IS NULL
                     OR (COALESCE(game_mode, '') <> 'PRACTICETOOL'
                         AND EXISTS (
                             SELECT 1 FROM samples
                              WHERE samples.recording_id = recordings.id
                         )
                         AND NOT EXISTS (
                             SELECT 1 FROM samples
                              WHERE samples.recording_id = recordings.id
                                AND samples.gold_diff IS NOT NULL
                         )))";

/// What `settle` reads of a recording.
#[derive(Debug, Clone)]
pub struct SettleRow {
    pub states: crate::settle::States,
    pub path: String,
    pub audio_tracks_json: Option<String>,
}

/// Writes the three step states of a recording, inside the caller's
/// transaction.
pub(crate) fn set_settle_states_in(
    conn: &Connection,
    id: i64,
    states: &crate::settle::States,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE recordings SET remux_state = ?2, trim_state = ?3, summary_state = ?4
          WHERE id = ?1",
        params![
            id,
            states.remux.as_str(),
            states.trim.as_str(),
            states.summary.as_str()
        ],
    )?;
    Ok(())
}

impl Db {
    /// What `settle` needs to know about one recording, or `None` when it is
    /// gone (retention, or the user, deleted it).
    pub fn settle_row(&self, id: i64) -> Result<Option<SettleRow>, DbError> {
        let conn = self.pool.read();
        conn.query_row(
            "SELECT remux_state, trim_state, summary_state, path, audio_tracks_json
               FROM recordings WHERE id = ?1",
            [id],
            |row| {
                let state = |i: usize| -> rusqlite::Result<crate::settle::StepState> {
                    let text: String = row.get(i)?;
                    crate::settle::StepState::parse(&text).ok_or_else(|| {
                        rusqlite::Error::FromSqlConversionFailure(
                            i,
                            rusqlite::types::Type::Text,
                            format!("not a step state: {text}").into(),
                        )
                    })
                };
                Ok(SettleRow {
                    states: crate::settle::States {
                        remux: state(0)?,
                        trim: state(1)?,
                        summary: state(2)?,
                    },
                    path: row.get(3)?,
                    audio_tracks_json: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    /// Records one step's state. A recording deleted meanwhile changes no row,
    /// which is not an error.
    pub fn record_settle_step(
        &self,
        id: i64,
        step: crate::settle::Step,
        state: crate::settle::StepState,
    ) -> Result<(), DbError> {
        let conn = self.pool.write();
        // The column name comes from a closed enum, never from input.
        conn.execute(
            &format!("UPDATE recordings SET {} = ?2 WHERE id = ?1", step.column()),
            params![id, state.as_str()],
        )?;
        Ok(())
    }

    /// Finished recordings with a step still pending: what a start picks up.
    pub fn unsettled_recordings(&self) -> Result<Vec<i64>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT id FROM recordings
              WHERE finished_at IS NOT NULL
                AND 'pending' IN (remux_state, trim_state, summary_state)
              ORDER BY started_at",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// The paths of finished recordings whose trim is still owed, for
    /// `trim::restore_interrupted_trims`.
    pub fn pending_trim_paths(&self) -> Result<Vec<String>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT path FROM recordings WHERE finished_at IS NOT NULL AND trim_state = 'pending'",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Whether the row has everything the post-game summary fills in: the
    /// per-row form of the rule `recordings_awaiting_summary` selects by.
    /// A recording that is gone is not complete.
    pub fn summary_complete(&self, id: i64) -> Result<bool, DbError> {
        let conn = self.pool.read();
        conn.query_row(
            &format!("SELECT NOT ({SUMMARY_INCOMPLETE_SQL}) FROM recordings WHERE id = ?1"),
            [id],
            |row| row.get(0),
        )
        .optional()
        .map(|complete| complete.unwrap_or(false))
        .map_err(DbError::from)
    }

    /// Turns a summary that the first pass left `failed` into `done` once the
    /// row is complete, which is what the connect sweep may achieve later.
    /// Returns whether it changed the row.
    pub fn complete_failed_summary(&self, id: i64) -> Result<bool, DbError> {
        let conn = self.pool.write();
        let changed = conn.execute(
            &format!(
                "UPDATE recordings SET summary_state = 'done'
                  WHERE id = ?1 AND summary_state = 'failed' AND NOT ({SUMMARY_INCOMPLETE_SQL})"
            ),
            [id],
        )?;
        Ok(changed > 0)
    }

    /// Recordings that were matched to a game but never finished being
    /// patched, newest first.
    ///
    /// The deferred patch lives only in memory on a bounded retry, so an app
    /// exit inside its window loses whatever it had not written yet — and the
    /// row shows nothing to say so, because champion, KDA and outcome all
    /// come from the live path at finalize (#137). This is how a restart
    /// finds them again.
    ///
    /// **Bounded by age, deliberately.** The LCU only keeps recent games, so
    /// a recording old enough to have fallen out of match history can never
    /// be completed — and without a bound it would be retried on every single
    /// client start, forever. `since_ms` is what stops the sweep growing a
    /// permanent tail of work that cannot succeed. The backfill button
    /// remains the unbounded, deliberate version of this.
    ///
    /// `game_id IS NOT NULL` for the same reason it appears in
    /// `recordings_missing_metadata`: a recording that never reached match
    /// history has nothing to ask for. `finished_at IS NOT NULL` for the
    /// reason #192 gave it there: a recording in flight is the one game
    /// match history cannot know about yet, and a client reconnecting
    /// mid-game would otherwise spend a request on it.
    ///
    /// **Unfinished means "match history has not answered", not "a column
    /// is empty"** (#201). This used to ask whether any of `role`, `patch`,
    /// `queue` or `win` was NULL, and a Practice Tool game never gets a
    /// `role` from anyone: match history answers, the patch lands, and the
    /// row still matched, so it was re-fetched and re-written at every
    /// client connection for the whole window. ARAM and Arena are the same.
    /// Two signals replace that, and the patch can clear both:
    ///
    /// - `patch IS NULL`. Nothing but a match-history answer writes `patch`:
    ///   the live path has no version to give it, and the gameflow session
    ///   supplies `game_id` and `queue` but not this. So it is the column
    ///   whose absence means the summary never landed, and once it has,
    ///   `role`, `queue` and `win` are whatever that answer said.
    /// - A gold curve that is missing *and could be drawn*. The series is
    ///   placed through the alignment the live samples were written with
    ///   (`sample_alignment_offset`), so a recording with no samples at all
    ///   can never gain one, and asking again only repeats the request.
    ///   A Practice Tool game cannot either, samples or not: it has no
    ///   enemy team, so every timeline frame has nothing to subtract from
    ///   ours and `lcu::timeline::gold_series` returns no points. It is the
    ///   one mode like that, and `game_mode` is written by the same poller
    ///   that wrote the samples, so a row this branch can select always
    ///   says which it was.
    ///
    ///   The branch exists for the curve that *could* be drawn and was not:
    ///   `patch` swallows a timeline failure and writes the metadata anyway,
    ///   because the timeline is the slower half and can lag the summary.
    ///   That row has its `patch` and no curve, and only this finds it.
    ///
    ///   A recording with samples but no measured start can gain no curve
    ///   either. This rule still selects it, so it is asked about again on
    ///   each connect until it ages out of the window. Known, and left.
    pub fn recordings_awaiting_summary(&self, since_ms: i64) -> Result<Vec<(i64, i64)>, DbError> {
        let conn = self.pool.read();
        // `'pending' NOT IN (...)`: a recording whose first pass is still
        // running is that pass's, so the sweep never races its trim.
        let mut stmt = conn.prepare(&format!(
            "SELECT id, game_id FROM recordings
              WHERE game_id IS NOT NULL
                AND finished_at IS NOT NULL
                AND started_at >= ?1
                AND 'pending' NOT IN (remux_state, trim_state, summary_state)
                AND {SUMMARY_INCOMPLETE_SQL}
              ORDER BY started_at DESC"
        ))?;
        let rows = stmt.query_map([since_ms], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }
}
