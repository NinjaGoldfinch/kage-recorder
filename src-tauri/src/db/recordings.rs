//! Recordings: the row types, and the queries that write and read them.

use super::settle_states::set_settle_states_in;
use super::{Db, DbError};
use crate::settle::{StepState, file_may_change};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

#[derive(Debug, Clone, Default)]
pub struct NewRecording {
    pub path: String,
    pub started_at: i64,
    pub duration_s: Option<f64>,
    pub game_id: Option<i64>,
    pub queue: Option<i64>,
    pub champion: Option<String>,
    pub role: Option<String>,
    pub win: Option<bool>,
    pub kda_k: Option<i64>,
    pub kda_d: Option<i64>,
    pub kda_a: Option<i64>,
    pub patch: Option<String>,
    pub pinned: bool,
    pub size_bytes: i64,
    /// JSON `recorder::audio::AudioLayout`. `None` = unknown, and stays
    /// unknown: the upsert COALESCEs rather than overwrites, so `reconcile`
    /// passing `None` here can't erase a layout the recorder already wrote.
    pub audio_tracks_json: Option<String>,
    /// Live Client Data's `gameMode`. Not a queue id — see migration 6.
    pub game_mode: Option<String>,
    /// JSON `state_machine::supervisor::RecordingDiagnostics` — what was observed
    /// while recording, not what the file contains. See migration 7.
    /// COALESCEd on upsert like `audio_tracks_json`, so a `reconcile`
    /// rescan cannot erase it.
    pub diagnostics_json: Option<String>,
    /// JSON `live_client::Scoreboard` — all ten champions as the game
    /// ended. See migration 9. COALESCEd on upsert for the same reason.
    pub scoreboard_json: Option<String>,
    /// Our own creep score, also carried inside `scoreboard_json`. A
    /// column of its own because the row sorts on it and CS per minute
    /// wants it beside `duration_s`.
    pub cs: Option<i64>,
    /// When the recording stopped, or `None` while it is still running.
    ///
    /// `None` is what keeps a row out of the library (#150). The supervisor
    /// inserts one of those the moment recording starts, so markers have
    /// somewhere to go as they arrive rather than living in memory until a
    /// finalize that a killed daemon never reaches.
    ///
    /// **`reconcile` must set this.** A file the user dropped into the folder
    /// is finished by the only definition available, and leaving it `None`
    /// would hide every imported recording.
    ///
    /// COALESCEd on upsert like the JSON columns: a rescan landing after a
    /// finalize must not un-finish the row it just wrote.
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct RecordingRow {
    pub id: i64,
    pub path: String,
    pub started_at: i64,
    pub duration_s: Option<f64>,
    pub game_id: Option<i64>,
    pub queue: Option<i64>,
    pub champion: Option<String>,
    pub role: Option<String>,
    pub win: Option<bool>,
    pub kda_k: Option<i64>,
    pub kda_d: Option<i64>,
    pub kda_a: Option<i64>,
    pub patch: Option<String>,
    pub pinned: bool,
    pub size_bytes: i64,
    /// JSON `recorder::audio::AudioLayout`. `None` = unknown, which is the
    /// right answer for a file we did not record.
    pub audio_tracks_json: Option<String>,
    /// Live Client Data's `gameMode`. The library card falls back to this
    /// for its Queue label when `queue` is NULL — see migration 6.
    pub game_mode: Option<String>,
    /// JSON `state_machine::supervisor::RecordingDiagnostics`. `None` for anything
    /// recorded before migration 7 and anything `reconcile` imported.
    pub diagnostics_json: Option<String>,
    /// JSON `live_client::Scoreboard`. `None` for a game whose poller
    /// never saw a player list, and for anything `reconcile` imported.
    pub scoreboard_json: Option<String>,
    /// Our own creep score. Also inside `scoreboard_json`; here as well
    /// because the row sorts on it.
    pub cs: Option<i64>,
    /// The ladder this game was played at (#149). `None` on everything that
    /// is not a ranked game, everything recorded before migration 10, and
    /// any patch that landed too late to be sure the rank still described
    /// this game — see `match_summary::RANK_FRESHNESS`.
    pub tier: Option<String>,
    /// `None` at Master and above, where divisions do not exist.
    pub division: Option<String>,
    /// LP once the game settled.
    pub lp_after: Option<i64>,
    /// LP when the game started. The other end of the measurement.
    pub lp_before: Option<i64>,
    /// What the game moved, measured across those two readings (#164).
    /// `None` wherever a number would have been wrong rather than merely
    /// unknown — see `lcu::ranked::lp_delta`.
    pub lp_delta: Option<i64>,
    /// The match document's `platformId`, as the client spells it. `None`
    /// until match history answers, and always `None` for a custom game.
    pub platform: Option<String>,
    /// Whether the daemon still owes this recording's file a remux or a trim,
    /// each of which renames a new file onto `path`. Derived from
    /// `remux_state` and `trim_state` by `settle::file_may_change`.
    ///
    /// **The window must not open the file while this is true**: the asset
    /// protocol opens the path again for every range request, so a player
    /// holding the old file's length and `moov` reads the new one's bytes.
    pub file_pending: bool,
}

/// The post-game columns `update_match_metadata` may fill in, once the LCU
/// has stats for a game that has already been finalized.
///
/// Separate from `NewRecording` because it is a strictly smaller thing: a
/// row already exists, and everything absent from this struct — the path,
/// the size, the pin, the duration, the audio layout, the live client's
/// game mode — must survive the patch untouched.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MatchMetadata {
    pub game_id: Option<i64>,
    pub queue: Option<i64>,
    /// Only written when the column is **NULL**, like `champion`.
    ///
    /// Live Client Data reports the position the game itself assigned;
    /// the LCU answers with `timeline.lane`/`role`, which is Riot working
    /// it out after the fact and is weakest exactly between top and
    /// jungle. The inference fills a gap, it does not correct.
    pub role: Option<String>,
    pub patch: Option<String>,
    pub win: Option<bool>,
    pub kda_k: Option<i64>,
    pub kda_d: Option<i64>,
    pub kda_a: Option<i64>,
    /// Only written when the column is **NULL**, unlike every other field
    /// here.
    ///
    /// `champion` is sorted on, filtered on and used as the card title, so
    /// the two paths that can write it have to agree byte for byte. Live
    /// Client Data writes a display name (`Wukong`); resolving an id gives
    /// the internal alias (`MonkeyKing`) unless it goes through the lookup
    /// in #54. Overwriting a good name with a second source's spelling
    /// would split one champion into two everywhere in the UI.
    pub champion: Option<String>,
    /// The match document's `platformId`. Written whenever it is `Some`, like
    /// `game_id`: with it, it names the match, so a write that sets one must
    /// bring the other from the same document. A `None` never erases it.
    pub platform: Option<String>,
}

/// What Live Client Data has established about a game *so far*, written to
/// the open row while it is still being recorded.
///
/// Smaller than `MatchMetadata` and pointed the other way in time: that one
/// patches a finished row from the LCU afterwards, this one keeps an
/// unfinished row current from the polls as they land, so a daemon killed
/// mid-game leaves a card that says what it was playing instead of a blank
/// one.
///
/// It carries only the columns the live client itself answers for. The
/// scoreboard is one of them: it is read off the polls exactly as the KDA is,
/// and a recovered card without it has no items, spells or runes (#200). The
/// audio layout and the diagnostics are not here, because each of those is a
/// product of the finalize rather than of a poll.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveMatch {
    pub champion: Option<String>,
    pub role: Option<String>,
    /// `None` until the game actually ends, never "lost".
    pub win: Option<bool>,
    pub kda_k: Option<i64>,
    pub kda_d: Option<i64>,
    pub kda_a: Option<i64>,
    pub game_mode: Option<String>,
    pub cs: Option<i64>,
    /// The last-good live scoreboard, already serialized. A string rather
    /// than the struct so the "did anything change" comparison is made on
    /// the same bytes the column would receive.
    pub scoreboard_json: Option<String>,
    /// From the gameflow session, not from Live Client Data, which never
    /// exposes either. Read once per game while it is still running.
    pub game_id: Option<i64>,
    pub queue: Option<i64>,
    /// Written with `COALESCE`, so a poll that cannot read it never clears
    /// what an earlier one did.
    pub skin_num: Option<i64>,
}

/// Shared row mapper for the `recordings` SELECT list used by
/// `list_recordings` and `get_recording` — the two must stay column-aligned,
/// so they read the tuple in one place.
fn row_to_recording(row: &rusqlite::Row) -> rusqlite::Result<RecordingRow> {
    Ok(RecordingRow {
        id: row.get(0)?,
        path: row.get(1)?,
        started_at: row.get(2)?,
        duration_s: row.get(3)?,
        game_id: row.get(4)?,
        queue: row.get(5)?,
        champion: row.get(6)?,
        role: row.get(7)?,
        win: row.get(8)?,
        kda_k: row.get(9)?,
        kda_d: row.get(10)?,
        kda_a: row.get(11)?,
        patch: row.get(12)?,
        pinned: row.get(13)?,
        size_bytes: row.get(14)?,
        audio_tracks_json: row.get(15)?,
        game_mode: row.get(16)?,
        diagnostics_json: row.get(17)?,
        scoreboard_json: row.get(18)?,
        cs: row.get(19)?,
        tier: row.get(20)?,
        division: row.get(21)?,
        lp_after: row.get(22)?,
        lp_before: row.get(23)?,
        lp_delta: row.get(24)?,
        platform: row.get(25)?,
        // Text that does not parse counts as not pending: the migration's
        // CHECK rules it out, and failing the list would hide the library.
        file_pending: {
            let state = |i: usize| -> rusqlite::Result<StepState> {
                let text: String = row.get(i)?;
                Ok(StepState::parse(&text).unwrap_or(StepState::NotNeeded))
            };
            file_may_change(state(26)?, state(27)?)
        },
    })
}

impl Db {
    /// Upserts on `path` rather than a plain `INSERT`, so that two writers
    /// naming the same file converge on one row instead of failing the
    /// `UNIQUE` constraint and silently dropping it (`stop_recording`'s
    /// `recording_id: None` case) even though the recording itself succeeded.
    ///
    /// This is the writer for `reconcile`'s imports, and the finalize's
    /// fallback (`finalize_recording`, run on the same SQL) for a recording
    /// that has no id: one already in flight when this version started, or one
    /// whose start-insert failed. A recording that has an id is finished **by
    /// id** instead, because the path it starts with is only a prediction of
    /// the one it ends with.
    pub fn insert_recording(&self, new: &NewRecording) -> Result<i64, DbError> {
        let conn = self.pool.write();
        insert_recording_in(&conn, new)
    }

    /// Opens a row for a recording that has just started, and returns its id.
    ///
    /// The row is **unfinished**: `finished_at` is NULL, so `list_recordings`
    /// hides it and retention will not consider it. It exists so that markers
    /// have an id to be written against as they arrive, rather than living in
    /// the supervisor's memory until a finalize that a killed daemon never
    /// reaches (#150).
    ///
    /// `path` is `RecordConfig::expected_output_path`, which is a prediction:
    /// only `Recorder::stop` knows what was really written. Storing it anyway
    /// is what lets `reconcile` recognise the growing file as ours and skip
    /// it, instead of importing a half-written recording as an "unknown
    /// recording". `finalize_recording` corrects it afterwards, **by id**.
    ///
    /// `audio_tracks_json` is the layout the backend reported when it started
    /// (`Recorder::current_audio`), or `None` if it cannot say. Written now
    /// rather than only at finalize (#311): a recording that startup recovery
    /// finishes never reaches the finalize, and without a layout the player
    /// offers no track but the first. The finalize still overwrites it with
    /// what `stop` reports.
    ///
    /// Upserts rather than failing on a duplicate `path`. A row already
    /// holding this path is either one `reconcile` imported from an earlier
    /// crash, or one abandoned by a daemon that died before its recovery pass
    /// ran; in both cases the file is about to be overwritten by this
    /// recording, so the row should become this recording. `started_at` moves
    /// with it and `finished_at` goes back to NULL, which is what re-hides a
    /// stale row that recovery had already finished. The layout moves too,
    /// NULL included: the old one described a file that is being replaced.
    pub fn begin_recording(
        &self,
        path: &str,
        started_at: i64,
        audio_tracks_json: Option<&str>,
    ) -> Result<i64, DbError> {
        let conn = self.pool.write();
        conn.query_row(
            "INSERT INTO recordings
                (path, started_at, pinned, size_bytes, finished_at, audio_tracks_json)
             VALUES (?1, ?2, 0, 0, NULL, ?3)
             ON CONFLICT(path) DO UPDATE SET
                started_at        = excluded.started_at,
                finished_at       = NULL,
                audio_tracks_json = excluded.audio_tracks_json
             RETURNING id",
            params![path, started_at, audio_tracks_json],
            |row| row.get(0),
        )
        .map_err(DbError::from)
    }

    /// Completes the row `begin_recording` opened, **by id**, in its own
    /// transaction. Nothing in production calls this: the finalize runs
    /// `finish_recording_in` inside `finalize_recording`'s transaction.
    #[cfg(test)]
    pub fn finish_recording(&self, id: i64, new: &NewRecording) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        finish_recording_in(&tx, id, new)?;
        tx.commit()?;
        Ok(())
    }

    /// Rows that no finalize ever completed: recording is in flight right now,
    /// or a daemon died before it could finish one.
    ///
    /// `list_recordings` cannot answer this, which is the point of a separate
    /// method rather than a filter at the call site: it hides exactly these
    /// rows, so **its orphan sweep cannot see them either**. Recovery is what
    /// stops an abandoned row from being permanently invisible, holding a file
    /// that `reconcile` will now skip because `find_by_path` finds it.
    pub fn unfinished_recordings(&self) -> Result<Vec<RecordingRow>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT id, path, started_at, duration_s, game_id, queue, champion, role,
                    win, kda_k, kda_d, kda_a, patch, pinned, size_bytes,
                    audio_tracks_json, game_mode, diagnostics_json, scoreboard_json, cs,
                    tier, division, lp_after, lp_before, lp_delta, platform,
                    remux_state, trim_state
             FROM recordings
             WHERE finished_at IS NULL
             ORDER BY started_at DESC",
        )?;
        let rows = stmt.query_map([], row_to_recording)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Finishes an abandoned row from what the file on disk can be made to
    /// say, which is all that is left once the session is gone.
    ///
    /// Of what describes the recording, touches only the columns a file can
    /// answer for. Everything the Live Client Data polls had established died
    /// with the daemon, and writing defaults over those columns would replace
    /// "not known" with a confident wrong answer. The markers written during
    /// the game stay exactly as they are; they are the thing this whole path
    /// exists to keep.
    ///
    /// The polls wrote the rows seen before the clock ran at live positions,
    /// and no finalize places them. So the row is also marked due for the
    /// start repair (`start_repair`), in the same transaction, and that places
    /// them.
    ///
    /// `audio_tracks_json` only fills a NULL. The layout `begin_recording`
    /// stored came from the backend and names the stems; the one recovery
    /// can offer is a guess from the file's track count, for a row begun by
    /// a build that did not store one (#311).
    pub fn recover_recording(
        &self,
        id: i64,
        duration_s: Option<f64>,
        size_bytes: i64,
        finished_at: i64,
        audio_tracks_json: Option<&str>,
        settle: &crate::settle::States,
    ) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE recordings SET duration_s = ?2, size_bytes = ?3, finished_at = ?4,
                audio_tracks_json = COALESCE(audio_tracks_json, ?5), start_checked = 0
             WHERE id = ?1",
            params![id, duration_s, size_bytes, finished_at, audio_tracks_json],
        )?;
        set_settle_states_in(&tx, id, settle)?;
        tx.commit()?;
        Ok(())
    }

    /// Keeps an unfinished row current with what the polls have established.
    ///
    /// **No `COALESCE`, unlike `update_match_metadata`.** That one merges a
    /// second source into a row the live client already filled and has to
    /// protect what is there. This one *is* the live client, writing the row
    /// it owns while it owns it, and `LiveSummary::absorb` guarantees a field
    /// it once knew is never handed back as `None` - so a plain assignment
    /// cannot erase anything. Writing it any other way would mean a value the
    /// game corrected mid-match, a `role` that resolved late or a `win` at the
    /// end, could not reach the row.
    ///
    /// The finalize overwrites all of these anyway, so this is not a second
    /// opinion about a finished recording. It is what a recording that never
    /// finishes gets to keep.
    ///
    /// `game_id` and `queue` come from the gameflow session rather than from
    /// the polls, and are held to the same rule by `GameIdentity::absorb`: the
    /// caller never hands back an id it once read, so the assignment is safe
    /// for them too. They are what promotes a recovered recording onto the
    /// exact-id patch path instead of the backfill's clock match (#193).
    ///
    /// `scoreboard_json` is held to the rule too: the session keeps the last
    /// poll that carried a player list rather than the last poll, so a
    /// scoreboard once known is never handed back as `None` (#200). It is a
    /// plain assignment and not `replace_scoreboard`, whose `cs` coalesces
    /// toward the LCU's figure, because while the row is open the live client
    /// is the only source there is.
    pub fn update_live_summary(&self, recording_id: i64, m: &LiveMatch) -> Result<(), DbError> {
        let conn = self.pool.write();
        conn.execute(
            "UPDATE recordings SET
                champion = ?2, role = ?3, win = ?4,
                kda_k = ?5, kda_d = ?6, kda_a = ?7,
                game_mode = ?8, cs = ?9,
                game_id = ?10, queue = ?11,
                scoreboard_json = ?12,
                skin_num = COALESCE(?13, skin_num)
             WHERE id = ?1",
            params![
                recording_id,
                m.champion,
                m.role,
                m.win,
                m.kda_k,
                m.kda_d,
                m.kda_a,
                m.game_mode,
                m.cs,
                m.game_id,
                m.queue,
                m.scoreboard_json,
                m.skin_num,
            ],
        )?;
        Ok(())
    }

    /// Patches the post-game columns of one existing row, and nothing
    /// else.
    ///
    /// Deliberately **not** `insert_recording`. That method upserts on
    /// `path` and takes `started_at`, `duration_s`, `pinned` and
    /// `size_bytes` straight from `excluded` — so re-upserting a summary
    /// would silently unpin the recording and zero its size. This is a
    /// plain `UPDATE` of the columns the LCU actually answers for.
    ///
    /// Every field COALESCEs, so a `None` never erases what is already
    /// there: the summary arrives seconds after the row, and the columns
    /// it cannot fill were filled by Live Client Data during the game.
    /// `champion` COALESCEs the *other way* — see `MatchMetadata`. `platform`
    /// goes with `game_id`: a new value replaces the old.
    ///
    /// Returns the number of rows changed. **Zero is a normal outcome, not
    /// an error**: retention runs during the same finalize, and the user
    /// can delete a card at any point, so the row can legitimately be gone
    /// by the time the patch lands.
    pub fn update_match_metadata(
        &self,
        recording_id: i64,
        meta: &MatchMetadata,
    ) -> Result<usize, DbError> {
        let conn = self.pool.write();
        let changed = conn.execute(
            "UPDATE recordings SET
                game_id  = COALESCE(?2, game_id),
                queue    = COALESCE(?3, queue),
                -- The other way round, like `champion` below: the live
                -- client reports where we actually played, and the LCU's
                -- `timeline.lane`/`role` is Riot inferring it afterwards
                -- from where we spent time. The inference is a fallback for
                -- a game the poller missed, never a correction.
                role     = COALESCE(role, ?4),
                patch    = COALESCE(?5, patch),
                win      = COALESCE(?6, win),
                kda_k    = COALESCE(?7, kda_k),
                kda_d    = COALESCE(?8, kda_d),
                kda_a    = COALESCE(?9, kda_a),
                -- Reversed on purpose: the existing value wins. See
                -- `MatchMetadata::champion`.
                champion = COALESCE(champion, ?10),
                platform = COALESCE(?11, platform)
             WHERE id = ?1",
            params![
                recording_id,
                meta.game_id,
                meta.queue,
                meta.role,
                meta.patch,
                meta.win,
                meta.kda_k,
                meta.kda_d,
                meta.kda_a,
                meta.champion,
                meta.platform,
            ],
        )?;
        Ok(changed)
    }

    pub fn list_recordings(&self) -> Result<Vec<RecordingRow>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT id, path, started_at, duration_s, game_id, queue, champion, role,
                    win, kda_k, kda_d, kda_a, patch, pinned, size_bytes,
                    audio_tracks_json, game_mode, diagnostics_json, scoreboard_json, cs,
                    tier, division, lp_after, lp_before, lp_delta, platform,
                    remux_state, trim_state
             FROM recordings
             -- **In-progress recordings are not library entries** (#150). A
             -- row exists from the moment recording starts so markers have
             -- somewhere to go, and one left behind by a killed daemon stays
             -- hidden until the next startup scan finishes it from the file.
             -- Showing either would put a card with no duration, no champion
             -- and a growing file in front of someone.
             WHERE finished_at IS NOT NULL
             ORDER BY started_at DESC",
        )?;
        let rows = stmt.query_map([], row_to_recording)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    pub fn find_by_path(&self, path: &str) -> Result<Option<i64>, DbError> {
        let conn = self.pool.read();
        conn.query_row("SELECT id FROM recordings WHERE path = ?1", [path], |r| {
            r.get(0)
        })
        .optional()
        .map_err(DbError::from)
    }

    pub fn delete_recording(&self, id: i64) -> Result<(), DbError> {
        let conn = self.pool.write();
        conn.execute("DELETE FROM recordings WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) -> Result<(), DbError> {
        let conn = self.pool.write();
        conn.execute(
            "UPDATE recordings SET pinned = ?1 WHERE id = ?2",
            params![pinned, id],
        )?;
        Ok(())
    }

    /// Replaces a recording's scoreboard, whatever it had before.
    ///
    /// The override half of #127. The live scoreboard is the only one that
    /// exists during a game, but the LCU's is strictly better once it does:
    /// champion **ids** rather than display names — so no `Mega Gnar` class
    /// of bug — and final numbers rather than the last poll before the
    /// endpoint went away.
    ///
    /// `cs` coalesces the *other* way round from `fill_scoreboard`: the LCU's
    /// figure wins when it has one, and only falls back to what was already
    /// there when it does not. A null must never erase a good live value.
    pub fn replace_scoreboard(
        &self,
        recording_id: i64,
        scoreboard_json: &str,
        cs: Option<i64>,
    ) -> Result<bool, DbError> {
        let conn = self.pool.write();
        let changed = conn.execute(
            "UPDATE recordings
                SET scoreboard_json = ?2,
                    cs = COALESCE(?3, cs)
             WHERE id = ?1",
            params![recording_id, scoreboard_json, cs],
        )?;
        Ok(changed > 0)
    }

    /// Fills in a recording's scoreboard, and nothing else.
    ///
    /// **Only when it has none.** A scoreboard captured live came from the
    /// game itself; one rebuilt from match history is Riot's account of it
    /// afterwards, and is missing what the live path had — spell names,
    /// and the position the game assigned. The rebuild fills a gap, it
    /// does not correct. Same rule, and the same reasoning, as `champion`
    /// and `role`.
    ///
    /// `cs` moves with it and under the same condition, because they are
    /// two views of one thing: a row whose scoreboard says 262 and whose
    /// column says something else is a row that contradicts itself.
    ///
    /// Returns whether anything was written.
    pub fn fill_scoreboard(
        &self,
        recording_id: i64,
        scoreboard_json: &str,
        cs: Option<i64>,
    ) -> Result<bool, DbError> {
        let conn = self.pool.write();
        let changed = conn.execute(
            "UPDATE recordings
                SET scoreboard_json = ?2,
                    cs = COALESCE(cs, ?3)
             WHERE id = ?1 AND scoreboard_json IS NULL",
            params![recording_id, scoreboard_json, cs],
        )?;
        Ok(changed > 0)
    }

    /// Replaces `champion` with a name resolved from a champion **id**.
    ///
    /// **Separate from `update_match_metadata`, and that is the whole point.**
    /// There, `champion` COALESCEs the other way so the existing value wins,
    /// because two writers aiming at the same display name must not end up
    /// disagreeing in the column. That reasoning assumed the live name might
    /// be spelled differently. It can also be *a different champion*: Live
    /// Client Data reports a possessed Viego as whoever he possessed, so a
    /// game that ends mid-possession lands the wrong champion on the row.
    ///
    /// An id cannot be possessed. `championId` stays 234 throughout, so a
    /// name resolved from it is right where the live name is wrong — and
    /// identical where the live name is right, since the resolver produces
    /// what Live Client Data writes (DEVELOPMENT.md §3.1).
    ///
    /// **Only the deferred patch may call this.** It knows the game by an
    /// exact `game_id` taken from the gameflow session while the game ran.
    /// The backfill matches recordings to games *on the clock*, so letting it
    /// overwrite a champion would let a mismatched game rename a row that was
    /// already correct — the failure #56 exists to refuse. That is why the
    /// correction is a method of its own rather than a flipped `COALESCE` in
    /// the shared one.
    pub fn correct_champion(&self, recording_id: i64, champion: &str) -> Result<bool, DbError> {
        let conn = self.pool.write();
        let changed = conn.execute(
            "UPDATE recordings SET champion = ?2 WHERE id = ?1",
            params![recording_id, champion],
        )?;
        Ok(changed > 0)
    }

    /// Writes the rank a game was played at, **only when the row has none**.
    ///
    /// Fill-only, like `fill_scoreboard`, and for a sharper reason: the first
    /// write is the one taken closest to the game, and every later one is
    /// staler. A row that already has a rank has the better answer, so an
    /// `UPDATE` that overwrote it would be a downgrade dressed as a repair.
    ///
    /// **Nothing else in the app writes these columns.** The backfill in
    /// particular must not: it matches recordings to games on the clock and
    /// the client only ever reports the rank held *now*, so filling an old
    /// row would stamp this season's rank onto a game played in another one
    /// — and it would look entirely plausible, which is the failure #56 was
    /// built to refuse.
    pub fn fill_ranked(
        &self,
        recording_id: i64,
        tier: &str,
        division: Option<&str>,
        lp_after: i64,
        lp_before: Option<i64>,
        lp_delta: Option<i64>,
    ) -> Result<bool, DbError> {
        let conn = self.pool.write();
        let changed = conn.execute(
            "UPDATE recordings
                SET tier = ?2, division = ?3, lp_after = ?4,
                    lp_before = ?5, lp_delta = ?6
             WHERE id = ?1 AND tier IS NULL",
            params![recording_id, tier, division, lp_after, lp_before, lp_delta],
        )?;
        Ok(changed > 0)
    }

    /// Rebases a recording's markers and samples after `removed_s` has been
    /// cut off the front of its file, and records the new length.
    ///
    /// **One transaction, because a partial apply is the worst outcome
    /// available here.** Markers shifted with samples left alone would put
    /// every seek target out by the length of a loading screen, and it
    /// would look exactly like a working recording — the failure this
    /// codebase keeps refusing elsewhere.
    ///
    /// Clamped at zero: a marker for an event backdated to before the cut
    /// belongs at the start of what is left, not at a negative time.
    ///
    /// `removed_s` is what actually came off, measured from the durations
    /// either side — never what was asked for. A stream copy cuts on a
    /// keyframe, so the two differ, and rebasing on the request would put
    /// every marker out by that difference.
    pub fn apply_trim(
        &self,
        recording_id: i64,
        removed_s: f64,
        new_duration_s: f64,
        new_size_bytes: i64,
    ) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        for table in ["markers", "samples"] {
            tx.execute(
                &format!(
                    "UPDATE {table} SET video_time_s = MAX(video_time_s - ?2, 0)
                     WHERE recording_id = ?1"
                ),
                params![recording_id, removed_s],
            )?;
        }
        // `size_bytes` moves with the file or the library over-reports its
        // own disk usage — and retention, which is driven by that total,
        // would delete recordings to free space that was already freed.
        // `trim_state` moves in the same transaction, so a kill after the
        // rebase cannot leave a cut file whose trim is still owed.
        tx.execute(
            "UPDATE recordings SET duration_s = ?2, size_bytes = ?3, trim_state = 'done'
              WHERE id = ?1",
            params![recording_id, new_duration_s, new_size_bytes],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Recordings missing anything the backfill can fill, newest first.
    ///
    /// **Every column it writes, not just two.** This asked for
    /// `win IS NULL OR champion IS NULL` while the backfill was only #56's
    /// metadata pass, and kept asking for it after the backfill learned to
    /// rebuild scoreboards — so a library whose rows all had a champion and
    /// a result selected nothing, and the button did nothing at all. A row
    /// with a champion can still be missing its scoreboard, its role, or
    /// its patch.
    ///
    /// The cost of casting wide is one pass over rows that turn out to be
    /// unfillable — a custom game never gets a queue id or a patch from
    /// match history, so it is selected every time and matched every time.
    /// That is a request the pass already makes and a comparison against a
    /// list already in hand, and it is much cheaper than the alternative
    /// failure, which is a button that silently does nothing.
    pub fn recordings_missing_metadata(&self) -> Result<Vec<crate::backfill::Candidate>, DbError> {
        let conn = self.pool.read();
        // `needs_gold` is computed here rather than inferred from the other
        // columns, because a recording can be complete in every other respect
        // and still have no curve: the gold series is written by a deferred
        // patch that lives only in memory, so an app restart inside its retry
        // window loses it with nothing else to show for the gap
        // (`match_summary::write_gold_series`).
        //
        // Deliberately narrow. "Has no gold samples" alone would select every
        // custom game, practice-tool run and poller-less recording forever,
        // since none of those can ever gain one — they would sit in the report
        // as permanent unmatched noise. Requiring a `game_id` limits it to
        // recordings that were matched to a real game and therefore *should*
        // have a curve.
        //
        // And narrower again, by the rule `recordings_awaiting_summary` has
        // used since #209, so the two cannot disagree about which rows owe a
        // curve. It needs live samples, because `write_gold_series` places
        // the curve through their alignment and gives up before asking for
        // anything when there are none. It also gives up on samples with no
        // measured start; such a row is still selected here, which is known and
        // left. And it needs a mode with an enemy
        // team: a Practice Tool game has none, so `lcu::timeline::gold_series`
        // returns no points for it, and every Fill in spent a sides request
        // and a timeline request on each such row to write nothing. That row
        // is still scanned, for the `role` it never has, which is the
        // cast-wide cost described above and asks the client for nothing of
        // its own.
        //
        // `finished_at IS NOT NULL` is the other half of being narrow, and it
        // is about the row rather than the column. A recording that is in
        // flight right now has an open row with almost nothing on it, so it
        // matches the gap test on every column, and it is the one recording
        // the LCU's match history cannot possibly know about: the game has not
        // ended. Without this it is scanned on every run and counted as
        // unmatched, which is the report describing the game being played as a
        // failure. It also cannot be patched into a *wrong* game this way: a
        // row with no duration falls back to "did it start inside this game's
        // window", and the finalize would overwrite the answer afterwards
        // anyway.
        let mut stmt = conn.prepare(
            "SELECT id, started_at, duration_s, game_id,
                    game_id IS NOT NULL
                    AND COALESCE(game_mode, '') <> 'PRACTICETOOL'
                    AND EXISTS (
                        SELECT 1 FROM samples
                         WHERE samples.recording_id = recordings.id
                    )
                    AND NOT EXISTS (
                        SELECT 1 FROM samples
                         WHERE samples.recording_id = recordings.id
                           AND samples.gold_diff IS NOT NULL
                    ) AS needs_gold
               FROM recordings
              WHERE finished_at IS NOT NULL
                AND (win IS NULL OR champion IS NULL OR role IS NULL
                 OR patch IS NULL OR queue IS NULL OR game_id IS NULL
                 OR scoreboard_json IS NULL OR cs IS NULL
                 OR needs_gold)
              ORDER BY started_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(crate::backfill::Candidate {
                id: row.get(0)?,
                started_at: row.get(1)?,
                duration_s: row.get(2)?,
                game_id: row.get(3)?,
                needs_gold: row.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// One recording by id. `find_by_path`'s counterpart — used by the
    /// user-initiated delete, which needs the row's `path` and `size_bytes`
    /// before it can remove the file.
    pub fn get_recording(&self, id: i64) -> Result<Option<RecordingRow>, DbError> {
        let conn = self.pool.read();
        conn.query_row(
            "SELECT id, path, started_at, duration_s, game_id, queue, champion, role,
                    win, kda_k, kda_d, kda_a, patch, pinned, size_bytes,
                    audio_tracks_json, game_mode, diagnostics_json, scoreboard_json, cs,
                    tier, division, lp_after, lp_before, lp_delta, platform,
                    remux_state, trim_state
             FROM recordings WHERE id = ?1",
            [id],
            row_to_recording,
        )
        .optional()
        .map_err(DbError::from)
    }
}

/// The upsert behind `insert_recording`, on a connection the caller holds so
/// that the finalize can run it inside its own transaction.
///
/// Upserts on `path` rather than a plain `INSERT`, so that two writers naming
/// the same file converge on one row instead of failing the `UNIQUE`
/// constraint and dropping it.
pub(super) fn insert_recording_in(conn: &Connection, new: &NewRecording) -> Result<i64, DbError> {
    conn.query_row(
        "INSERT INTO recordings
            (path, started_at, duration_s, game_id, queue, champion, role,
             win, kda_k, kda_d, kda_a, patch, pinned, size_bytes,
             audio_tracks_json, game_mode, diagnostics_json, scoreboard_json, cs,
             finished_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                 ?18, ?19, ?20)
         ON CONFLICT(path) DO UPDATE SET
            started_at = excluded.started_at,
            duration_s = excluded.duration_s,
            game_id    = excluded.game_id,
            queue      = excluded.queue,
            champion   = excluded.champion,
            role       = excluded.role,
            win        = excluded.win,
            kda_k      = excluded.kda_k,
            kda_d      = excluded.kda_d,
            kda_a      = excluded.kda_a,
            patch      = excluded.patch,
            pinned     = excluded.pinned,
            size_bytes = excluded.size_bytes,
            -- COALESCE, not a plain overwrite: `reconcile` upserts on
            -- `path` with an all-default row, so a rescan landing after
            -- a finalize would otherwise erase the track layout and the
            -- game mode the recorder just established. A NULL never
            -- wins for either of these two.
            audio_tracks_json =
                COALESCE(excluded.audio_tracks_json, recordings.audio_tracks_json),
            game_mode =
                COALESCE(excluded.game_mode, recordings.game_mode),
            diagnostics_json =
                COALESCE(excluded.diagnostics_json, recordings.diagnostics_json),
            scoreboard_json =
                COALESCE(excluded.scoreboard_json, recordings.scoreboard_json),
            cs = COALESCE(excluded.cs, recordings.cs),
            -- COALESCEd for the same reason as the columns above, with a
            -- sharper consequence: a reconcile rescan landing while a
            -- recording is in flight would otherwise mark it finished and
            -- put a half-written file in the library.
            finished_at = COALESCE(excluded.finished_at, recordings.finished_at)
         RETURNING id",
        params![
            new.path,
            new.started_at,
            new.duration_s,
            new.game_id,
            new.queue,
            new.champion,
            new.role,
            new.win,
            new.kda_k,
            new.kda_d,
            new.kda_a,
            new.patch,
            new.pinned,
            new.size_bytes,
            new.audio_tracks_json,
            new.game_mode,
            new.diagnostics_json,
            new.scoreboard_json,
            new.cs,
            new.finished_at,
        ],
        |row| row.get(0),
    )
    .map_err(DbError::from)
}

/// The by-id completion behind `finish_recording`, on a connection (or a
/// transaction) the caller holds. Both statements must land together, so the
/// caller supplies the transaction.
///
/// Deliberately not `insert_recording_in`. That upserts on `path`, and the
/// path a recording starts with is a prediction while the path it ends with is
/// a fact. If the two differ, upserting would leave the unfinished row
/// orphaned beside a new finished one: the markers written during the game
/// would stay attached to a row nothing ever shows. This updates the row that
/// already owns those markers.
///
/// Any **other** row holding `new.path` is deleted first. A folder scan can
/// import this file while the game is still running, and without the delete
/// the `UPDATE` would fail the `UNIQUE` constraint on `path`. Deleting the
/// imported row is right on the merits too, since it holds a guessed duration
/// and no metadata, and this one holds the session's.
///
/// Nothing here COALESCEs. The caller is the finalize, which knows more than
/// any other writer about every column it sets, so `None` means "not known"
/// and lands as NULL.
pub(super) fn finish_recording_in(
    conn: &Connection,
    id: i64,
    new: &NewRecording,
) -> Result<(), DbError> {
    conn.execute(
        "DELETE FROM recordings WHERE path = ?1 AND id != ?2",
        params![new.path, id],
    )?;
    conn.execute(
        "UPDATE recordings SET
            path = ?2, started_at = ?3, duration_s = ?4, game_id = ?5, queue = ?6,
            champion = ?7, role = ?8, win = ?9, kda_k = ?10, kda_d = ?11, kda_a = ?12,
            patch = ?13, size_bytes = ?14, audio_tracks_json = ?15, game_mode = ?16,
            diagnostics_json = ?17, scoreboard_json = ?18, cs = ?19, finished_at = ?20
         WHERE id = ?1",
        params![
            id,
            new.path,
            new.started_at,
            new.duration_s,
            new.game_id,
            new.queue,
            new.champion,
            new.role,
            new.win,
            new.kda_k,
            new.kda_d,
            new.kda_a,
            new.patch,
            new.size_bytes,
            new.audio_tracks_json,
            new.game_mode,
            new.diagnostics_json,
            new.scoreboard_json,
            new.cs,
            new.finished_at,
        ],
    )?;
    Ok(())
}
