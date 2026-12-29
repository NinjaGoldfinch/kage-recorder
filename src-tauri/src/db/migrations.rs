//! The schema, as a list of migrations applied in order.
//!
//! A new migration goes last in `list`, and its checksum line goes in
//! `migrations/checksums.txt`. An existing one is never edited: shipped builds
//! have already run it, and `user_version` follows from the list's length.
//!
//! Its columns go in `migrations/schema.txt` and `migrations/written.txt`,
//! which `migrations/records.rs` and `migrations/written.rs` compare with the
//! code. The migration guard compares all of them with `main`, and
//! `migrations/exceptions.txt` is its only way through.

use rusqlite_migration::{M, Migrations};
use std::sync::LazyLock;

/// Every migration, oldest first. A function, so the tests can read the
/// entries, which `Migrations` does not expose.
pub(super) fn list() -> Vec<M<'static>> {
    vec![M::up(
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
    ), M::up(
        "
        -- One row for each recording that is or was queued for the cloud, and
        -- the parts of its transfer. The cascade from `recordings` means a
        -- local delete removes the upload rows and never the cloud copy.
        -- The parts hang off the upload, not the recording: no part exists
        -- without its upload, and an upload row can be removed on its own
        -- (the cloud copy is gone and the local row is done), which takes
        -- its parts with it. A recording's removal reaches both through that
        -- chain. The parts are only a hint for resuming, because the
        -- server's list is the truth. Part numbers stop at the server's
        -- limit of 10,000 parts. The state machine is in docs/cloud.md.
        CREATE TABLE cloud_uploads (
            recording_id     INTEGER PRIMARY KEY REFERENCES recordings(id) ON DELETE CASCADE,
            client_vod_id    TEXT NOT NULL UNIQUE,
            vod_id           TEXT,
            upload_id        TEXT,
            state            TEXT NOT NULL
                CHECK (state IN ('queued', 'preparing', 'uploading', 'paused', 'completing', 'done', 'failed', 'over_quota', 'cancelled')),
            source_path      TEXT NOT NULL,
            source_bytes     INTEGER NOT NULL,
            part_size        INTEGER,
            bytes_sent       INTEGER NOT NULL DEFAULT 0,
            attempts         INTEGER NOT NULL DEFAULT 0,
            next_attempt_at  INTEGER, -- unix millis
            last_error       TEXT,
            reason           TEXT NOT NULL CHECK (reason IN ('auto', 'manual')),
            queued_at        INTEGER NOT NULL, -- unix millis
            done_at          INTEGER -- unix millis
        );
        CREATE TABLE cloud_upload_parts (
            recording_id  INTEGER NOT NULL REFERENCES cloud_uploads(recording_id) ON DELETE CASCADE,
            part_number   INTEGER NOT NULL CHECK (part_number BETWEEN 1 AND 10000),
            etag          TEXT NOT NULL,
            md5           TEXT NOT NULL,
            PRIMARY KEY (recording_id, part_number)
        );
        ",
    ), M::up(
        "
        -- What the file looked like when the recorder's own check refused it
        -- before upload: its size, and its modified time in unix millis. A
        -- refused row is not requeued while the file still matches. NULL on
        -- every other row, and on a refusal the file changed under.
        ALTER TABLE cloud_uploads ADD COLUMN refused_bytes INTEGER;
        ALTER TABLE cloud_uploads ADD COLUMN refused_mtime INTEGER;
        ",
    ),
    M::up(
        "
        -- The light theme is gone, so its stored preference is too. The table
        -- and every other row stay.
        DELETE FROM settings_kv WHERE key = 'theme';
        ",
    ),
    M::up(
        "
        -- Who can open the VOD, as the last sync read it from the server.
        -- NULL until a sync has read it, and on a row with no VOD. 'unknown'
        -- is the recorder's own spelling for a value it does not know.
        ALTER TABLE cloud_uploads ADD COLUMN visibility TEXT
            CHECK (visibility IN ('private', 'unlisted', 'shared', 'public', 'unknown'));
        ",
    ),
    M::up(
        "
        -- The recording player's skin number within the champion, 0 to 999,
        -- as the live client reported it (a chroma reports its own number).
        -- NULL when it was never read, which is not the base skin. The polls
        -- write it and never clear it; the daemon fills older rows from the
        -- archived `live` document.
        ALTER TABLE recordings ADD COLUMN skin_num INTEGER
            CHECK (skin_num BETWEEN 0 AND 999);
        -- The `vod_id` the skin call was settled for, by a 204, a 404 or a
        -- 400. A different `vod_id` sends it again; NULL has sent nothing.
        ALTER TABLE cloud_uploads ADD COLUMN skin_sent_for TEXT;
        ",
    ),
    M::up(
        "
        -- The recording's own `clientVodId`, minted the first time it is
        -- queued and kept after its upload row is removed. NULL until then.
        -- A row's `cloud_uploads.client_vod_id` always equals it.
        ALTER TABLE recordings ADD COLUMN client_vod_id TEXT;
        UPDATE recordings SET client_vod_id = (
            SELECT u.client_vod_id FROM cloud_uploads u
            WHERE u.recording_id = recordings.id
        );
        CREATE UNIQUE INDEX idx_recordings_client_vod_id
            ON recordings(client_vod_id) WHERE client_vod_id IS NOT NULL;
        -- The account the row was uploaded to: the stored link's address and
        -- the server's user id. Both set, or both NULL (not yet known).
        ALTER TABLE cloud_uploads ADD COLUMN account_api_base TEXT;
        ALTER TABLE cloud_uploads ADD COLUMN account_user_id TEXT;
        ",
    ),
    M::up(
        "
        -- Whether this recording's stored timeline has been checked against
        -- the start measured from a running clock (`start_repair`). Rows that
        -- exist before this migration are due once; a new row is never due.
        ALTER TABLE recordings ADD COLUMN start_checked INTEGER NOT NULL DEFAULT 1
            CHECK (start_checked IN (0, 1));
        UPDATE recordings SET start_checked = 0;
        -- The `vod_id` a re-send of the review data is owed for. NULL when
        -- nothing is owed. It counts only while it equals the row's `vod_id`.
        ALTER TABLE cloud_uploads ADD COLUMN review_owed_for TEXT;
        ",
    )]
}

/// The migration list, paired with its own length. Bundled rather than
/// kept as a separate constant so the "how many migrations does this build
/// know about" number can't drift from the list it describes — that number
/// is what `init` compares `PRAGMA user_version` against.
pub(super) static MIGRATIONS: LazyLock<(Migrations<'static>, i64)> = LazyLock::new(|| {
    let migrations = list();
    let count = migrations.len() as i64;
    (Migrations::new(migrations), count)
});

#[cfg(test)]
mod records;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod written;
