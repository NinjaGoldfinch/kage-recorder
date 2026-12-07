//! SQLite-backed VOD library: `recordings` + `markers` tables, with
//! migrations from the first schema onward. DEVELOPMENT.md §4.
//!
//! MP4s on disk are the source of truth for video; these rows are
//! metadata. `reconcile` (submodule) is what keeps the two in sync when a
//! user touches the recordings folder directly.

pub mod adopt;
pub mod documents;
pub mod finalize;
mod in_use;
pub mod pool;
pub mod reconcile;
pub mod review;
pub mod review_import;

use crate::warn;
use rusqlite::{params, Connection, OptionalExtension};
use rusqlite_migration::{Migrations, M};
use crate::recorder::audio::AudioPreset;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("migration error: {0}")]
    Migration(#[from] rusqlite_migration::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// The file on disk is at a higher schema version than this build
    /// knows about — it was written by a newer build (in practice: another
    /// branch, or a downgrade). Migrations only run forward, so there is
    /// nothing this build can do with it. Detected explicitly rather than
    /// left to `rusqlite_migration`, whose `DatabaseTooFarAhead` surfaces
    /// as an opaque nested enum with no room to say which file or what to
    /// do about it.
    #[error(
        "database schema is v{found}, but this build only knows v{expected} —          it was created by a newer build of the app"
    )]
    SchemaTooNew { found: i64, expected: i64 },
    /// A value we were asked to persist couldn't be turned into JSON. Only
    /// reachable for the audio preset, and only if `serde_json` fails on a
    /// type that derives `Serialize` — i.e. effectively never, but it isn't
    /// worth an `unwrap` on the write path for a user preference.
    #[error("could not encode a setting: {0}")]
    Encode(String),
    /// A request the data refuses rather than a failure of the database: a
    /// missing row, an empty body, a split at a block's first game. The
    /// message is the user's answer, so it says what was wrong, not where.
    #[error("{0}")]
    Refused(String),
}

/// The migration list, paired with its own length. Bundled rather than
/// kept as a separate constant so the "how many migrations does this build
/// know about" number can't drift from the list it describes — that number
/// is what `init` compares `PRAGMA user_version` against.
/// `settings_kv` key holding the JSON `AudioPreset`. Lives in the same
/// unseeded store as `theme` — a missing key means "use the default", which
/// is what keeps adding a preference a zero-migration change.
const AUDIO_PRESET_KEY: &str = "audio_preset";

static MIGRATIONS: LazyLock<(Migrations<'static>, i64)> = LazyLock::new(|| {
    let migrations = vec![M::up(
        "
        CREATE TABLE recordings (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            path        TEXT NOT NULL UNIQUE,
            started_at  INTEGER NOT NULL, -- unix millis
            duration_s  REAL,
            game_id     INTEGER,
            queue       INTEGER,
            champion    TEXT,
            role        TEXT,
            win         INTEGER, -- 0/1, nullable (unknown until match data is fetched)
            kda_k       INTEGER,
            kda_d       INTEGER,
            kda_a       INTEGER,
            patch       TEXT,
            pinned      INTEGER NOT NULL DEFAULT 0,
            size_bytes  INTEGER NOT NULL DEFAULT 0
        );

        CREATE TABLE markers (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            recording_id  INTEGER NOT NULL REFERENCES recordings(id) ON DELETE CASCADE,
            game_time_s   REAL NOT NULL,
            video_time_s  REAL NOT NULL,
            kind          TEXT NOT NULL, -- kill|death|assist|dragon|baron|herald|voidgrubs|turret|ace|first_blood|custom
            payload_json  TEXT NOT NULL DEFAULT '{}'
        );

        CREATE INDEX idx_markers_recording_id ON markers(recording_id);
        ",
    ), M::up(
        "
        -- Single-row settings table (DEVELOPMENT.md §6). Defaults
        -- to 50 GiB / 30 days rather than unlimited: disk retention is a
        -- launch feature specifically because unbounded capture fills an
        -- SSD in weeks, so it should protect the user out of the box, not
        -- only once they find a settings screen.
        CREATE TABLE settings (
            id               INTEGER PRIMARY KEY CHECK (id = 1),
            max_total_bytes  INTEGER DEFAULT 53687091200, -- 50 GiB
            max_age_days     INTEGER DEFAULT 30
        );

        INSERT INTO settings (id) VALUES (1);
        ",
    ), M::up(
        "
        -- Per-poll time series behind the review timeline's advantage curve
        -- (1 Hz, so ~2100 rows for a 35-minute game — trivial for SQLite;
        -- downsampling happens at render time, not here).
        --
        -- The diffs are stored pre-signed from the recording player's point
        -- of view (positive = their team ahead) with `our_team` alongside,
        -- so the sign convention stays auditable rather than being an
        -- unwritten frontend assumption. `our_team` is NULL when the active
        -- player couldn't be matched in `allPlayers`; the UI renders that
        -- as a team-side-unknown state instead of a possibly-inverted line.
        --
        -- `gold_diff_est` is an ESTIMATE. The Live Client Data API exposes
        -- no per-player gold, so it's derived from summed item prices plus
        -- our own unspent gold (see `live_client::events::team_diff`).
        -- `kill_diff` and `cs_diff` are exact.
        CREATE TABLE samples (
            id             INTEGER PRIMARY KEY AUTOINCREMENT,
            recording_id   INTEGER NOT NULL REFERENCES recordings(id) ON DELETE CASCADE,
            game_time_s    REAL NOT NULL,
            video_time_s   REAL NOT NULL,
            our_team       TEXT,    -- ORDER|CHAOS, NULL if we couldn't be matched
            gold_diff_est  REAL,    -- signed, + = our team ahead. Estimated.
            kill_diff      INTEGER, -- signed, exact
            cs_diff        INTEGER, -- signed, exact
            our_gold       REAL,    -- activePlayer.currentGold, unspent
            our_level      INTEGER
        );

        CREATE INDEX idx_samples_recording_id ON samples(recording_id);
        ",
    ), M::up(
        "
        -- Generic key/value store for UI preferences (theme, default sort).
        -- Deliberately unseeded, unlike migration 2's single-row `settings`:
        -- retention has to protect the user out of the box, but a missing UI
        -- pref just means 'use the frontend default', which keeps adding a
        -- new pref a zero-migration change.
        CREATE TABLE settings_kv (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        ",
    ), M::up(
        "
        -- Which audio source landed on which mp4 audio track, as the JSON
        -- form of `recorder::audio::AudioLayout`: track 0 is the combined
        -- mix, tracks after it are isolated stems (DEVELOPMENT.md §2.5).
        --
        -- Nullable, and that is the interesting case: every row that
        -- predates this column, plus anything `reconcile` imports from a
        -- file it did not record, genuinely has an unknown layout. NULL
        -- means 'unknown', which the review player renders as no stem
        -- picker rather than as a guess.
        --
        -- Stored as JSON rather than a child table because it is read-only,
        -- always read whole, never queried by predicate, and at most six
        -- rows long.
        ALTER TABLE recordings ADD COLUMN audio_tracks_json TEXT;
        ",
    ), M::up(
        "
        -- The Live Client Data API's `gameData.gameMode` — \"CLASSIC\",
        -- \"ARAM\", \"PRACTICETOOL\". Deliberately NOT folded into `queue`,
        -- which is an INTEGER holding Riot's real queue id: the live API
        -- never exposes a queue id, and the LCU never exposes a mode
        -- string, so the two columns come from different sources and are
        -- known at different times (mode during the game, queue only
        -- post-game). Storing a made-up queue id for \"ARAM\" would put a
        -- guess in a column the rest of the app treats as authoritative.
        --
        -- Nullable: rows predating this column, anything `reconcile`
        -- imported, and any game where the poller never got a snapshot.
        ALTER TABLE recordings ADD COLUMN game_mode TEXT;
        ",
    ), M::up(
        "
        -- What the app *observed* while making this recording, as opposed
        -- to what the recording contains. How many Live Client Data polls
        -- landed, whether we were ever found in `allPlayers`, the
        -- alignment the markers were mapped through, which capture backend
        -- was live.
        --
        -- None of it is derivable after the fact: the API is gone the
        -- moment the game ends, and a recording whose champion came out
        -- NULL or whose markers landed twenty seconds out otherwise leaves
        -- nothing behind that says why.
        --
        -- JSON rather than a child table, for the same reasons as
        -- `audio_tracks_json`: always read whole, never queried by
        -- predicate, one per recording. A column also means retention and
        -- `delete_recording` dispose of it with the row, with no cascade
        -- to get wrong.
        --
        -- Nullable, and NULL for every row that predates this, everything
        -- `reconcile` imported, and any finalize where serializing failed.
        ALTER TABLE recordings ADD COLUMN diagnostics_json TEXT;
        ",
    ), M::up(
        "
        -- The gold series is Riot's own accounting now, not ours, so the
        -- column stops claiming to be an estimate.
        --
        -- What it held was the summed price of the items each team was
        -- carrying plus our own unspent gold, and that is not a gold
        -- difference by any coefficient: the enemy's unspent gold is
        -- invisible while ours is not, sold and consumed items subtract
        -- from it but not from gold earned, and wards and trinkets price at
        -- zero. See DEVELOPMENT.md 5 and `lcu::timeline`.
        --
        -- The existing values are cleared rather than carried across. Every
        -- one of them is that estimate, and leaving them under a column now
        -- named `gold_diff` would relabel a known-wrong number as Riot's.
        -- NULL renders as 'no gold data for this recording', which is true;
        -- a flat line near zero reads as 'you were even', which was the
        -- bug. Nothing is lost that was worth keeping, and the backfill can
        -- recover the real series for any game still in match history.
        ALTER TABLE samples RENAME COLUMN gold_diff_est TO gold_diff;
        UPDATE samples SET gold_diff = NULL;
        ",
    ), M::up(
        "
        -- The end-of-game scoreboard: all ten champions, their KDA and CS,
        -- the items and spells they finished with, and our own rune page.
        -- JSON rather than a child table for the same three reasons as
        -- `audio_tracks_json` and `diagnostics_json` — always read whole,
        -- never queried by predicate, one per recording — plus a fourth:
        -- a column is disposed of with its row, so retention and
        -- `delete_recording` need no cascade to get wrong.
        --
        -- Nothing filters or sorts on the other nine players. The five
        -- filters the library offers (queue, role, result, patch,
        -- champion) are all columns that already exist.
        ALTER TABLE recordings ADD COLUMN scoreboard_json TEXT;

        -- Our own creep score, which the scoreboard also carries. A real
        -- column because it is shown on the row and is worth sorting by,
        -- and because CS per minute needs it beside `duration_s` rather
        -- than inside a blob every query would have to parse.
        ALTER TABLE recordings ADD COLUMN cs INTEGER;
        ",
    ), M::up(
        "
        -- What rank this game was played at (#149).
        --
        -- Real columns rather than a blob, on the `cs` precedent: they are
        -- shown on the row and are the natural thing to filter a climb by.
        -- `division` is NULL at Master and above, where divisions do not
        -- exist, which is a real distinction rather than a gap.
        ALTER TABLE recordings ADD COLUMN tier TEXT;
        ALTER TABLE recordings ADD COLUMN division TEXT;

        -- LP once the game had settled. Stored rather than a *change*,
        -- because no endpoint reports one: the end-of-game block carries no
        -- LP field at all (captured from a real ranked game and checked),
        -- and both ranked endpoints answer with current state. Subtracting
        -- two readings would misattribute a dodge, a remake, decay, a
        -- promotion series or a game played on another device, and
        -- DEVELOPMENT.md 5.2 settled that argument for the gold curve.
        -- A delta column can be appended the day something reports one.
        ALTER TABLE recordings ADD COLUMN lp_after INTEGER;
        ",
    ), M::up(
        "
        -- The other end of the measurement (#164).
        --
        -- `lp_before` is read when the game *starts*, which is the whole
        -- reason a delta is defensible at all: the two readings bracket one
        -- game, so there is no room between them for another game, a dodge
        -- or decay. Nothing Riot sends reports a change; this measures one.
        ALTER TABLE recordings ADD COLUMN lp_before INTEGER;

        -- Stored rather than derived on read, so the guards are evaluated
        -- once at the moment both readings are known good instead of being
        -- re-litigated by every reader. NULL therefore means one specific
        -- thing: nothing here could stand behind a number. It is *ours*
        -- rather than Riot's, and an endpoint that ever reports a change
        -- directly should win over it.
        ALTER TABLE recordings ADD COLUMN lp_delta INTEGER;
        ",
    ), M::up(
        "
        -- A recording exists before it finishes (#150).
        --
        -- Markers used to live in the supervisor's memory for the whole game
        -- and reach SQLite once, at finalize. A daemon killed mid-game took
        -- every one of them with it, and the *next* recording inherited them,
        -- because the Live Client Data API serves the whole game's event list
        -- rather than the events since the last poll. The file survived; its
        -- markers did not.
        --
        -- So a row is inserted when recording starts and markers are written
        -- as they arrive. That needs a way to say a row is not finished yet,
        -- and `duration_s IS NULL` cannot be it: reconcile leaves that null
        -- for a file it imported but could not probe, which is a different
        -- state that must stay visible.
        --
        -- NULL means recording is still in progress, or was interrupted and
        -- has not yet been reconciled. `list_recordings` hides those: a row
        -- with no duration, no champion and a growing file is not something
        -- to show in a library, and one left behind by a crash would sit
        -- there forever looking broken.
        ALTER TABLE recordings ADD COLUMN finished_at INTEGER;

        -- **Every existing row is finished by definition**, because until
        -- this migration a row was only ever written at finalize or by
        -- reconcile. Backfilling is not tidiness: without it the column is
        -- NULL everywhere and the filter above empties every library that
        -- upgrades.
        UPDATE recordings SET finished_at = started_at WHERE finished_at IS NULL;
        ",
    ), M::up(
        "
        -- VOD review (WS9). docs/data-model.md has the diagram; the plan
        -- repository's ws9.md §3 is the specification.
        --
        -- A review hangs off `games`, not `recordings`. A recording row is
        -- deleted with its file (reconcile, retention, the user's Delete) and
        -- a review has to outlive its VOD, so `games.recording_id` is
        -- SET NULL rather than CASCADE. The spreadsheet importer also creates
        -- games that were never recorded at all.
        --
        -- Events are not a new table: `markers` already holds them, with the
        -- raw payload and the aligned seek position (#249).
        --
        -- Every enum is a CHECK. A NULL passes a CHECK, which is what lets a
        -- rating be unset.
        CREATE TABLE blocks (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            started_at  INTEGER NOT NULL, -- unix millis, first game's start
            ended_at    INTEGER NOT NULL  -- unix millis, last game's end
        );

        CREATE TABLE games (
            id                   INTEGER PRIMARY KEY AUTOINCREMENT,
            recording_id         INTEGER UNIQUE REFERENCES recordings(id) ON DELETE SET NULL,
            riot_game_id         INTEGER UNIQUE,
            started_at           INTEGER NOT NULL, -- unix millis
            ended_at             INTEGER,          -- unix millis; NULL while in progress, or unknown
            block_id             INTEGER REFERENCES blocks(id) ON DELETE SET NULL,
            champion             TEXT,
            matchup              TEXT,
            result               TEXT CHECK (result IN ('win', 'loss')),
            recording_offset_ms  INTEGER -- recording start relative to game clock zero; P1 fills it
        );

        CREATE INDEX idx_games_started_at ON games(started_at);
        CREATE INDEX idx_games_block_id ON games(block_id);

        CREATE TABLE game_reviews (
            game_id          INTEGER PRIMARY KEY REFERENCES games(id) ON DELETE CASCADE,
            game_rating      TEXT CHECK (game_rating IN ('win', 'loss')),
            lane_rating      TEXT CHECK (lane_rating IN ('win', 'neutral', 'loss')),
            mental_rating    TEXT CHECK (mental_rating IN ('good', 'neutral', 'bad')),
            first_clear_ms   INTEGER,
            smites_at_clear  INTEGER,
            deaths           INTEGER, -- NULL: show the count of death markers instead
            free_notes       TEXT NOT NULL DEFAULT ''
        );

        CREATE TABLE objectives (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            body        TEXT NOT NULL,
            category    TEXT NOT NULL DEFAULT 'other'
                        CHECK (category IN ('macro', 'lane', 'mental', 'mechanics', 'other')),
            status      TEXT NOT NULL DEFAULT 'active'
                        CHECK (status IN ('active', 'paused', 'retired')),
            created_at  INTEGER NOT NULL, -- unix millis
            retired_at  INTEGER           -- unix millis, set when status becomes 'retired'
        );

        CREATE INDEX idx_objectives_status ON objectives(status);

        -- Which objectives were active when the game started. A snapshot, so
        -- retiring an objective later does not rewrite what a game was
        -- reviewed against.
        CREATE TABLE game_objectives (
            game_id       INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
            objective_id  INTEGER NOT NULL REFERENCES objectives(id) ON DELETE CASCADE,
            ticked        INTEGER NOT NULL DEFAULT 0 CHECK (ticked IN (0, 1)),
            PRIMARY KEY (game_id, objective_id)
        );

        CREATE TABLE notes (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            game_id       INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
            ts_ms         INTEGER NOT NULL, -- game time
            kind          TEXT NOT NULL CHECK (kind IN ('mistake', 'good', 'question', 'takeaway')),
            body          TEXT NOT NULL,
            objective_id  INTEGER REFERENCES objectives(id) ON DELETE SET NULL,
            marker_id     INTEGER REFERENCES markers(id) ON DELETE SET NULL
        );

        CREATE INDEX idx_notes_game_id_ts_ms ON notes(game_id, ts_ms);

        -- Exactly one owner: a game's takeaway or a block's.
        CREATE TABLE takeaways (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            game_id         INTEGER REFERENCES games(id) ON DELETE CASCADE,
            block_id        INTEGER REFERENCES blocks(id) ON DELETE CASCADE,
            body            TEXT NOT NULL,
            objective_id    INTEGER REFERENCES objectives(id) ON DELETE SET NULL,
            promoted_to_id  INTEGER REFERENCES objectives(id) ON DELETE SET NULL,
            created_at      INTEGER NOT NULL, -- unix millis
            CHECK ((game_id IS NULL) <> (block_id IS NULL))
        );

        CREATE INDEX idx_takeaways_game_id ON takeaways(game_id);
        CREATE INDEX idx_takeaways_block_id ON takeaways(block_id);
        ",
    ), M::up(
        "
        -- Timed notes (WS9 P1, #258).
        --
        -- `note` joins the four kinds as the neutral default (#251): a note
        -- made without picking a kind, and every `6:36 ...` stamp converted
        -- out of the free notes, has to be something. SQLite cannot alter a
        -- CHECK, so the table is rebuilt. Nothing wrote to it before this
        -- migration, but the copy keeps any rows all the same. `created_at`
        -- orders two notes at the same game time.
        CREATE TABLE notes_new (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            game_id       INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
            ts_ms         INTEGER NOT NULL, -- game time
            kind          TEXT NOT NULL
                          CHECK (kind IN ('note', 'mistake', 'good', 'question', 'takeaway')),
            body          TEXT NOT NULL,
            objective_id  INTEGER REFERENCES objectives(id) ON DELETE SET NULL,
            marker_id     INTEGER REFERENCES markers(id) ON DELETE SET NULL,
            created_at    INTEGER NOT NULL DEFAULT 0 -- unix millis
        );
        INSERT INTO notes_new (id, game_id, ts_ms, kind, body, objective_id, marker_id)
            SELECT id, game_id, ts_ms, kind, body, objective_id, marker_id FROM notes;
        DROP TABLE notes;
        ALTER TABLE notes_new RENAME TO notes;
        CREATE INDEX idx_notes_game_id_ts_ms ON notes(game_id, ts_ms);

        -- Whether this review's `m:ss` stamps have been turned into notes.
        -- Before P1's notes, `n` wrote a stamp into the free notes; now it
        -- makes a note. Existing reviews are converted once, on the next
        -- open (`Db::open_game_for_review`). A review made from now on starts
        -- converted, so a time typed into its free notes stays text.
        ALTER TABLE game_reviews ADD COLUMN stamps_converted INTEGER NOT NULL DEFAULT 1;
        UPDATE game_reviews SET stamps_converted = 0;
        ",
    ), M::up(
        "
        -- The raw documents a recording's data is derived from (#349): the
        -- match-history game, its timeline, the end-of-game block, the
        -- current summoner they were read as, and the last live snapshot.
        -- Everything the library and review show is extracted from these,
        -- so a change to an extraction can be re-run over them rather than
        -- needing the League client again.
        --
        -- Gzipped JSON text. One row per kind per recording, replaced when
        -- a kind is fetched again. CASCADE, like markers and samples: the
        -- documents describe this recording, and go with it.
        CREATE TABLE game_documents (
            recording_id  INTEGER NOT NULL REFERENCES recordings(id) ON DELETE CASCADE,
            kind          TEXT NOT NULL
                          CHECK (kind IN ('match', 'timeline', 'eog', 'summoner', 'live')),
            fetched_at    INTEGER NOT NULL, -- unix millis
            body          BLOB NOT NULL,    -- gzip of the JSON text as received
            PRIMARY KEY (recording_id, kind)
        );
        ",
    ), M::up(
        "
        -- Re-deriving from the archive (#349).
        --
        -- `scoreboard_version` is the version of the extraction that wrote a
        -- recording's scoreboard (`derive::SCOREBOARD_VERSION`). NULL is
        -- every row written before this migration, and every row a write path
        -- other than the re-derivation wrote since: both are re-derived on
        -- the next start, which rewrites them the same way or better.
        --
        -- `champion_names` is the client's id-to-name table, kept whenever it
        -- is read, because the match document names champions by id and a
        -- re-derivation must not need the client to read them.
        ALTER TABLE recordings ADD COLUMN scoreboard_version INTEGER;
        CREATE TABLE champion_names (
            id    INTEGER PRIMARY KEY,
            name  TEXT NOT NULL
        );
        ",
    ), M::up(
        "
        -- The fetch-once catch-up (#349): recordings from before the archive
        -- have no documents, and the daemon fetches them from the client
        -- when it is connected and no game is on. This is the last attempt
        -- for each, so a game the client no longer has is asked about once
        -- per app version rather than on every connect.
        CREATE TABLE archive_attempts (
            recording_id  INTEGER PRIMARY KEY REFERENCES recordings(id) ON DELETE CASCADE,
            app_version   TEXT NOT NULL,
            attempted_at  INTEGER NOT NULL, -- unix millis
            outcome       TEXT NOT NULL CHECK (outcome IN ('archived', 'missing', 'failed'))
        );
        ",
    ), M::up(
        "
        -- Whether this review's free notes have been moved into a takeaway.
        -- The review rail's Notes panel is gone: anything about one moment is
        -- a timed note, and anything about the game is a takeaway. Existing
        -- reviews are converted once, on the next open
        -- (`Db::open_game_for_review`), after their stamps; a review made
        -- from now on starts converted, so a later use of the column is not
        -- swept into a takeaway.
        ALTER TABLE game_reviews ADD COLUMN notes_converted INTEGER NOT NULL DEFAULT 1;
        UPDATE game_reviews SET notes_converted = 0;
        ",
    ), M::up(
        "
        -- What a recording still owes after its row is written (`settle`).
        -- The default is `not_needed`, so every row that exists before this
        -- migration, and every row a path that does not run the pipeline
        -- inserts (an import, an adoption, the hidden row a recording opens),
        -- reads as settled. The finalize and startup recovery write the real
        -- states.
        ALTER TABLE recordings ADD COLUMN remux_state TEXT NOT NULL DEFAULT 'not_needed'
            CHECK (remux_state IN ('pending', 'done', 'failed', 'not_needed'));
        ALTER TABLE recordings ADD COLUMN trim_state TEXT NOT NULL DEFAULT 'not_needed'
            CHECK (trim_state IN ('pending', 'done', 'failed', 'not_needed'));
        ALTER TABLE recordings ADD COLUMN summary_state TEXT NOT NULL DEFAULT 'not_needed'
            CHECK (summary_state IN ('pending', 'done', 'failed', 'not_needed'));
        ",
    ), M::up(
        "
        -- The match document's top-level `platformId`, as the client spells
        -- it. With `game_id` it names a match outside this machine. NULL
        -- means no platform: a custom game, a recording whose summary never
        -- landed, an import, or a document that has none. Only the column is
        -- added here, because SQL cannot read the gzipped documents; the
        -- daemon fills older rows from them at start (`derive`).
        ALTER TABLE recordings ADD COLUMN platform TEXT;
        ",
    )];
    let count = migrations.len() as i64;
    (Migrations::new(migrations), count)
});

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
}

/// Disk retention policy (DEVELOPMENT.md §6): `None` means that
/// dimension is unbounded. Mirrors the single-row `settings` table.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ts_rs::TS)]
pub struct RetentionPolicy {
    pub max_total_bytes: Option<i64>,
    pub max_age_days: Option<i64>,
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
    })
}

pub struct Db {
    pool: pool::Pool,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        Ok(Self { pool: pool::Pool::open(path, Self::init)? })
    }

    /// The same library, opened by a process that must not write to it.
    ///
    /// The UI's connection since WS3.4: it reads the library directly and
    /// forwards everything else to the daemon, which owns every write and every
    /// migration. See `pool::Pool::open_read_only` for why the writer is handed
    /// out as a `query_only` connection rather than withheld.
    pub fn open_read_only(path: &Path) -> Result<Self, DbError> {
        Ok(Self { pool: pool::Pool::open_read_only(path)? })
    }

    /// `pub(crate)` rather than private: other modules' tests (e.g.
    /// `state_machine::supervisor`) need this too, but it must never be
    /// reachable outside `#[cfg(test)]` builds.
    #[cfg(test)]
    pub(crate) fn open_temporary() -> Result<Self, DbError> {
        Ok(Self { pool: pool::Pool::open_temporary(Self::init)? })
    }

    /// Raw connection access for the dev portal's SQL console and table
    /// browser (`dev::sql`). Deliberately feature-gated rather than
    /// `pub(crate)` outright: everything reachable through this bypasses
    /// the typed `NewRecording`/`NewMarker` API, the migrations, and the
    /// `path` upsert rule above, so it must not exist at all in a shipped
    /// build. Panics on a poisoned lock, matching every other method here.
    #[cfg(feature = "devtools")]
    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        // The writer, not a reader: the SQL console runs `UPDATE` and `DELETE`
        // as readily as `SELECT`, and a `query_only` connection would refuse
        // them with an error that looks like a bug in the console rather than
        // the deliberate split it is.
        self.pool.write()
    }

    fn init(conn: &mut Connection) -> Result<(), DbError> {
        conn.pragma_update(None, "foreign_keys", "ON")?;

        // `rusqlite_migration` would catch this too, but only as
        // `MigrationDefinition(DatabaseTooFarAhead)` — which reaches the
        // user as a Rust panic and a backtrace, from inside Tauri's setup
        // hook. Checking first lets the failure carry both version numbers
        // and lets `lib.rs` say what to do about it.
        let (migrations, expected) = &*MIGRATIONS;
        let found: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if found > *expected {
            return Err(DbError::SchemaTooNew {
                found,
                expected: *expected,
            });
        }

        migrations.to_latest(conn)?;
        Ok(())
    }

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
                    tier, division, lp_after, lp_before, lp_delta, platform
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
    /// Touches only the columns a file can answer for. Everything the
    /// Live Client Data polls had established died with the daemon, and
    /// writing defaults over those columns would replace "not known" with a
    /// confident wrong answer. The markers written during the game stay
    /// exactly as they are; they are the thing this whole path exists to keep.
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
                audio_tracks_json = COALESCE(audio_tracks_json, ?5)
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
                scoreboard_json = ?12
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
            ],
        )?;
        Ok(())
    }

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

    pub fn list_recordings(&self) -> Result<Vec<RecordingRow>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare(
            "SELECT id, path, started_at, duration_s, game_id, queue, champion, role,
                    win, kda_k, kda_d, kda_a, patch, pinned, size_bytes,
                    audio_tracks_json, game_mode, diagnostics_json, scoreboard_json, cs,
                    tier, division, lp_after, lp_before, lp_delta, platform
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

    /// Sum of `size_bytes` across every recording, pinned or not — this is
    /// disk *usage*, which pinned files still count toward even though
    /// they're exempt from retention deletion.
    pub fn total_size_bytes(&self) -> Result<i64, DbError> {
        let conn = self.pool.read();
        conn.query_row("SELECT COALESCE(SUM(size_bytes), 0) FROM recordings", [], |r| {
            r.get(0)
        })
        .map_err(DbError::from)
    }

    pub fn get_retention_policy(&self) -> Result<RetentionPolicy, DbError> {
        let conn = self.pool.read();
        conn.query_row(
            "SELECT max_total_bytes, max_age_days FROM settings WHERE id = 1",
            [],
            |row| {
                Ok(RetentionPolicy {
                    max_total_bytes: row.get(0)?,
                    max_age_days: row.get(1)?,
                })
            },
        )
        .map_err(DbError::from)
    }

    pub fn set_retention_policy(&self, policy: &RetentionPolicy) -> Result<(), DbError> {
        let conn = self.pool.write();
        conn.execute(
            "UPDATE settings SET max_total_bytes = ?1, max_age_days = ?2 WHERE id = 1",
            params![policy.max_total_bytes, policy.max_age_days],
        )?;
        Ok(())
    }

    /// One recording by id. `find_by_path`'s counterpart — used by the
    /// user-initiated delete, which needs the row's `path` and `size_bytes`
    /// before it can remove the file.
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
            "DELETE FROM samples
             WHERE recording_id = ?1
               AND gold_diff IS NOT NULL
               AND kill_diff IS NULL
               AND cs_diff IS NULL",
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
            &format!(
                "SELECT NOT ({SUMMARY_INCOMPLETE_SQL}) FROM recordings WHERE id = ?1"
            ),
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
    /// `None` when there are no samples, which is the same answer as the head
    /// end gives and means the same thing: nothing knows, so touch nothing.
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

    /// The game-time to video-time offset this recording's samples were
    /// written with, if it has any.
    ///
    /// Recovered from a sample rather than recomputed. The timeline's
    /// frames carry a game clock and have to land on the same video
    /// positions the 1 Hz samples did, but the alignment that produced
    /// those is gone by the time the timeline arrives — the API it came
    /// from stops answering the moment the game ends. Reading it back off a
    /// row that already went through it is that same alignment, not a
    /// second one.
    ///
    /// `None` when the recording has no samples at all, which is what a
    /// game whose live poller never came up looks like. The caller writes
    /// no gold in that case: frames placed through a guessed offset would
    /// draw the right curve at the wrong times.
    pub fn sample_alignment_offset(&self, recording_id: i64) -> Result<Option<f64>, DbError> {
        let conn = self.pool.read();
        conn.query_row(
            "SELECT video_time_s - game_time_s FROM samples
             WHERE recording_id = ?1 ORDER BY game_time_s LIMIT 1",
            [recording_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(DbError::from)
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
    pub fn recordings_awaiting_summary(
        &self,
        since_ms: i64,
    ) -> Result<Vec<(i64, i64)>, DbError> {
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
        // anything when there are none. And it needs a mode with an enemy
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

    pub fn get_recording(&self, id: i64) -> Result<Option<RecordingRow>, DbError> {
        let conn = self.pool.read();
        conn.query_row(
            "SELECT id, path, started_at, duration_s, game_id, queue, champion, role,
                    win, kda_k, kda_d, kda_a, patch, pinned, size_bytes,
                    audio_tracks_json, game_mode, diagnostics_json, scoreboard_json, cs,
                    tier, division, lp_after, lp_before, lp_delta, platform
             FROM recordings WHERE id = ?1",
            [id],
            row_to_recording,
        )
        .optional()
        .map_err(DbError::from)
    }

    /// Every UI preference in one round trip — the frontend reads the whole
    /// set once at boot, so N separate `get_ui_pref` calls would just be
    /// N times the IPC for the same data.
    pub fn get_ui_prefs(&self) -> Result<HashMap<String, String>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare("SELECT key, value FROM settings_kv")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(DbError::from)
    }

    pub fn set_ui_pref(&self, key: &str, value: &str) -> Result<(), DbError> {
        let conn = self.pool.write();
        conn.execute(
            "INSERT INTO settings_kv (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// The audio capture preset, read through `serde` rather than as a raw
    /// `settings_kv` string.
    ///
    /// Unlike `theme`, a value we can't parse here doesn't just look wrong —
    /// it decides what gets recorded, including whether a microphone is
    /// live. So the fallback is explicit and loud rather than silent: an
    /// unreadable row records game audio only, which is the safe answer, and
    /// says so on stderr.
    pub fn get_audio_preset(&self) -> Result<AudioPreset, DbError> {
        let conn = self.pool.read();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM settings_kv WHERE key = ?1",
                [AUDIO_PRESET_KEY],
                |row| row.get(0),
            )
            .optional()?;

        Ok(match raw {
            None => AudioPreset::default(),
            Some(json) => serde_json::from_str(&json).unwrap_or_else(|e| {
                warn!(
                    "db",
                    "unreadable {AUDIO_PRESET_KEY} preference ({e}), recording game audio only: {json}"
                );
                AudioPreset::default()
            }),
        })
    }

    pub fn set_audio_preset(&self, preset: &AudioPreset) -> Result<(), DbError> {
        let json = serde_json::to_string(preset).map_err(|e| DbError::Encode(e.to_string()))?;
        self.set_ui_pref(AUDIO_PRESET_KEY, &json)
    }
}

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
        params![id, states.remux.as_str(), states.trim.as_str(), states.summary.as_str()],
    )?;
    Ok(())
}

/// The upsert behind `insert_recording`, on a connection the caller holds so
/// that the finalize can run it inside its own transaction.
///
/// Upserts on `path` rather than a plain `INSERT`, so that two writers naming
/// the same file converge on one row instead of failing the `UNIQUE`
/// constraint and dropping it.
fn insert_recording_in(conn: &Connection, new: &NewRecording) -> Result<i64, DbError> {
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
fn finish_recording_in(conn: &Connection, id: i64, new: &NewRecording) -> Result<(), DbError> {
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

/// Drops every marker for one recording.
///
/// The finalize deletes and re-inserts rather than appending, because the
/// markers written during the game were resolved against whatever alignment
/// was known at the time. Most were resolved against the first proven
/// alignment and will not move; the ones captured during the loading screen,
/// before game time ever advanced, were resolved against a 1:1 fallback and
/// need the final answer. Re-inserting is how they get it.
fn delete_markers_in(conn: &Connection, recording_id: i64) -> Result<(), DbError> {
    conn.execute("DELETE FROM markers WHERE recording_id = ?1", [recording_id])?;
    Ok(())
}

/// Drops every advantage-curve sample for one recording. The counterpart to
/// `delete_markers_in`, for the identical reason: the samples written during
/// the game were resolved against whatever alignment was known then.
fn delete_samples_in(conn: &Connection, recording_id: i64) -> Result<(), DbError> {
    conn.execute("DELETE FROM samples WHERE recording_id = ?1", [recording_id])?;
    Ok(())
}

fn insert_markers_in(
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

fn insert_samples_in(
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

#[cfg(test)]
mod tests {
    use super::*;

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
            Err(DbError::SchemaTooNew { found, expected: known }) => {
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
        let id = db.begin_recording("C:/vods/layout.mp4", 1_000, Some(begun)).unwrap();
        assert_eq!(db.unfinished_recordings().unwrap()[0].audio_tracks_json.as_deref(), Some(begun));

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
        assert_eq!(db.get_recording(id).unwrap().unwrap().audio_tracks_json.as_deref(), Some(finished));
    }

    /// Recovery fills a missing layout and never replaces one the start
    /// stored, which came from the backend rather than a track count.
    #[test]
    fn recovery_fills_a_missing_layout_but_keeps_a_stored_one() {
        let db = Db::open_temporary().unwrap();
        let stored = r#"{"sources":[],"tracks":[{"label":"Game","sources":[]}]}"#;
        let guessed = r#"{"sources":[],"tracks":[{"label":"Track 1","sources":[]}]}"#;

        let kept = db.begin_recording("C:/vods/kept.mp4", 1_000, Some(stored)).unwrap();
        db.recover_recording(kept, None, 1, 2_000, Some(guessed), &crate::settle::States::SETTLED).unwrap();
        assert_eq!(db.get_recording(kept).unwrap().unwrap().audio_tracks_json.as_deref(), Some(stored));

        let filled = db.begin_recording("C:/vods/filled.mp4", 1_000, None).unwrap();
        db.recover_recording(filled, None, 1, 2_000, Some(guessed), &crate::settle::States::SETTLED).unwrap();
        assert_eq!(db.get_recording(filled).unwrap().unwrap().audio_tracks_json.as_deref(), Some(guessed));
    }

    /// A path reused by a new recording takes that recording's layout, and
    /// an unknown one is unknown rather than the old file's.
    #[test]
    fn beginning_over_an_old_row_replaces_its_layout() {
        let db = Db::open_temporary().unwrap();
        let old = r#"{"sources":[],"tracks":[{"label":"Game","sources":[]}]}"#;
        let first = db.begin_recording("C:/vods/reused.mp4", 1_000, Some(old)).unwrap();
        let second = db.begin_recording("C:/vods/reused.mp4", 5_000, None).unwrap();
        assert_eq!(first, second, "the same row");
        assert_eq!(db.unfinished_recordings().unwrap()[0].audio_tracks_json, None);
    }

    #[test]
    fn a_begun_recording_is_hidden_until_it_is_finished() {
        let db = Db::open_temporary().unwrap();
        let id = db.begin_recording("C:/vods/recording-1.mp4", 1_000, None).unwrap();

        assert!(db.list_recordings().unwrap().is_empty(), "not a library entry yet");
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
        let id = db.begin_recording("C:/vods/predicted.mp4", 1_000, None).unwrap();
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
        let id = db.begin_recording("C:/vods/recording-3.mp4", 1_000, None).unwrap();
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
        assert_eq!(rows[0].duration_s, Some(1800.0), "the session clock, not the probe");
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

        let id = db.begin_recording("C:/vods/recording-4.mp4", 9_000, None).unwrap();
        assert_eq!(id, existing, "reclaimed, not duplicated");
        assert!(db.list_recordings().unwrap().is_empty(), "hidden again while it records");
        assert_eq!(db.unfinished_recordings().unwrap()[0].started_at, 9_000);
    }

    #[test]
    fn deleting_markers_leaves_the_recording_alone() {
        let db = Db::open_temporary().unwrap();
        let id = db.begin_recording("C:/vods/recording-5.mp4", 1_000, None).unwrap();
        db.insert_markers(id, &[marker("kill", 10.0), marker("death", 20.0)])
            .unwrap();
        assert_eq!(db.get_markers(id).unwrap().len(), 2);

        db.delete_markers(id).unwrap();
        assert!(db.get_markers(id).unwrap().is_empty());
        assert_eq!(db.unfinished_recordings().unwrap().len(), 1, "the row is still there");
    }

    /// The samples' half of the same rule. The finalize clears the curve it
    /// wrote during the game before re-inserting it against the alignment the
    /// whole game proved, and clearing it must not take the row with it.
    #[test]
    fn deleting_samples_leaves_the_recording_alone() {
        let db = Db::open_temporary().unwrap();
        let id = db.begin_recording("C:/vods/recording-5a.mp4", 1_000, None).unwrap();
        db.insert_samples(id, &[sample(10.0, 100.0, 1), sample(20.0, 200.0, 2)])
            .unwrap();
        assert_eq!(db.get_samples(id).unwrap().len(), 2);

        db.delete_samples(id).unwrap();
        assert!(db.get_samples(id).unwrap().is_empty());
        assert_eq!(db.unfinished_recordings().unwrap().len(), 1, "the row is still there");
    }

    /// The live summary writes the row it owns, without merging. Unlike
    /// `update_match_metadata`, which protects what is already there, this is
    /// the source of those columns writing while it is still the source: a
    /// `role` that resolved late or a `win` at the end has to be able to reach
    /// a column that already held something.
    #[test]
    fn the_live_summary_overwrites_rather_than_merging() {
        let db = Db::open_temporary().unwrap();
        let id = db.begin_recording("C:/vods/recording-5b.mp4", 1_000, None).unwrap();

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
        let id = db.begin_recording("C:/vods/recording-5d.mp4", 1_000, None).unwrap();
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
        let id = db.begin_recording("C:/vods/recording-5e.mp4", 1_000, None).unwrap();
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
        db.recover_recording(id, Some(42.0), 4_096, 5_000, None, &crate::settle::States::SETTLED).unwrap();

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
        let id = db.begin_recording("C:/vods/recording-5f.mp4", 1_000, None).unwrap();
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
        db.recover_recording(id, Some(42.0), 4_096, 5_000, None, &crate::settle::States::SETTLED).unwrap();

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
        let id = db.begin_recording("C:/vods/recording-5c.mp4", 1_000, None).unwrap();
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
        let id = db.begin_recording("C:/vods/recording-6.mp4", 1_000, None).unwrap();

        db.recover_recording(id, Some(42.0), 4_096, 5_000, None, &crate::settle::States::SETTLED).unwrap();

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
        assert_eq!(prefs.get("defaultSort").map(String::as_str), Some("champion"));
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
            db.get_ui_prefs().unwrap().get("capture_backend").map(String::as_str),
            Some("libobs")
        );
    }

    #[test]
    fn audio_tracks_json_round_trips_through_insert_and_list() {
        let db = Db::open_temporary().unwrap();
        let layout = AudioPreset::GameMic { mic_device_id: None }.layout();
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
        let json = serde_json::to_string(&AudioPreset::GameMic { mic_device_id: None }.layout())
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
                &MatchMetadata { platform: platform.map(str::to_string), ..Default::default() },
            )
            .unwrap();
            db.get_recording(id).unwrap().unwrap().platform
        };
        assert_eq!(write(Some("OC1")).as_deref(), Some("OC1"));
        assert_eq!(write(None).as_deref(), Some("OC1"), "a None does not erase it");
        assert_eq!(write(Some("EUW1")).as_deref(), Some("EUW1"), "the later document wins");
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
        db.write_derived_scoreboard(id, "{\"players\":[]}", Some(197), 1).unwrap();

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
        assert_eq!((row.kda_k, row.kda_d, row.kda_a), (Some(7), Some(2), Some(5)));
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
        assert!(db.get_recording(id).unwrap().unwrap().audio_tracks_json.is_none());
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
        let id = db.begin_recording("C:/vods/in-flight.mp4", 1_000, None).unwrap();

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
        db.replace_gold_samples(1, &[gold_sample(60.0, 100.0)]).unwrap();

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

        let failed = States { trim: StepState::Done, summary: StepState::Failed, ..pending };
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
            &MatchMetadata { patch: Some("14.1".into()), ..Default::default() },
        )
        .unwrap();
        assert!(db.summary_complete(id).unwrap());
        assert!(db.complete_failed_summary(id).unwrap());
        assert_eq!(summary_state(&db), StepState::Done);
        assert!(!db.complete_failed_summary(id).unwrap(), "a done state is left alone");
        assert!(!db.summary_complete(id + 100).unwrap(), "a recording that is gone");
    }

    #[test]
    fn a_row_from_before_the_settle_columns_reads_as_settled() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        let (migrations, latest) = &*MIGRATIONS;
        migrations.to_version(&mut conn, (*latest - 1) as usize).unwrap();
        conn.execute("INSERT INTO recordings (path, started_at, finished_at) VALUES ('a.mp4', 1, 1)", [])
            .unwrap();

        Db::init(&mut conn).unwrap();

        let states: (String, String, String) = conn
            .query_row(
                "SELECT remux_state, trim_state, summary_state FROM recordings",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(states, ("not_needed".into(), "not_needed".into(), "not_needed".into()));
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
            States { remux: StepState::Done, trim: StepState::Pending, summary: StepState::NotNeeded },
        );
        assert_eq!(db.unsettled_recordings().unwrap(), vec![id]);
        assert_eq!(db.pending_trim_paths().unwrap(), vec!["/a.mp4".to_string()]);

        db.apply_trim(id, 10.0, 50.0, 1_000).unwrap();

        assert_eq!(db.settle_row(id).unwrap().unwrap().states.trim, StepState::Done);
        assert!(db.unsettled_recordings().unwrap().is_empty());
        assert!(db.pending_trim_paths().unwrap().is_empty());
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
        assert_eq!(db.recordings_awaiting_summary(0).unwrap().len(), 1, "no curve yet");

        db.replace_gold_samples(1, &[gold_sample(60.0, 100.0)]).unwrap();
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
        db.insert_samples(1, &[live_sample(30.0), live_sample(31.0)]).unwrap();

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
        db.replace_gold_samples(1, &[gold_sample(60.0, 100.0)]).unwrap();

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
        assert!(!db.fill_scoreboard(1, r#"{"from":"lcu"}"#, Some(262)).unwrap());
        assert!(db.replace_scoreboard(1, r#"{"from":"lcu"}"#, Some(262)).unwrap());

        let row = db.get_recording(1).unwrap().unwrap();
        assert_eq!(row.scoreboard_json.as_deref(), Some(r#"{"from":"lcu"}"#));
        assert_eq!(row.cs, Some(262), "the settled figure wins over the live one");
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
        db.insert_samples(1, &[live_sample(30.0), live_sample(31.0)]).unwrap();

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
            &[sample(30.0, 900.0, 2), sample(10.0, 100.0, 0), sample(20.0, -400.0, -1)],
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
        let id = db.insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        }).unwrap();

        assert!(db.fill_ranked(id, "EMERALD", Some("III"), 38, Some(18), Some(20)).unwrap());
        assert!(
            !db.fill_ranked(id, "DIAMOND", Some("IV"), 5, Some(80), Some(-75)).unwrap(),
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
        let id = db.insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        }).unwrap();

        // Gold IV 98 → Gold III 8: a win worth ten, which the raw numbers
        // would have called minus ninety.
        db.fill_ranked(id, "GOLD", Some("III"), 8, Some(98), Some(10)).unwrap();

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
        let id = db.insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        }).unwrap();

        db.fill_ranked(id, "EMERALD", Some("III"), 38, None, None).unwrap();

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
        let id = db.insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        }).unwrap();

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
        let id = db.insert_recording(&NewRecording {
            path: "/a.mp4".into(),
            started_at: 1,
            finished_at: Some(1),
            ..Default::default()
        }).unwrap();
        db.fill_ranked(id, "GOLD", Some("II"), 44, Some(24), Some(20)).unwrap();

        db.update_match_metadata(id, &MatchMetadata {
            win: Some(true),
            champion: Some("Viego".into()),
            role: Some("Jungle".into()),
            ..Default::default()
        }).unwrap();

        let row = db.get_recording(id).unwrap().unwrap();
        assert_eq!(row.champion.as_deref(), Some("Viego"), "the patch still works");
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
        assert_eq!(db.get_recording(id).unwrap().unwrap().champion.as_deref(), Some("Vi"));

        // What the client's own champion id resolves to.
        assert!(db.correct_champion(id, "Viego").unwrap());
        assert_eq!(db.get_recording(id).unwrap().unwrap().champion.as_deref(), Some("Viego"));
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
        assert_eq!(row.champion.as_deref(), Some("Viego"), "the backfill's path must not rename");
        assert_eq!(row.win, Some(true), "while still patching what it may");
    }
}
