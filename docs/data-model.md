# Data model

SQLite for metadata, MP4 files on disk for video. The files are the source of
truth: a row without its file is dropped on scan, and a file without a row is
imported. The library must survive the user rearranging their own folder.

One database per build, `library.sqlite3` in the app data directory
(`%APPDATA%\gg.kagerec`, or `gg.kagerec.devtools` for a
devtools build, #222), opened via `rusqlite` with the
`bundled` feature so no system SQLite is required. Kage's own recordings
folder sits beside it, so the files-as-truth rules below apply per build: the devtools
build's reconcile never sees the release build's files, and the reverse. The
exception is a library adopted from ninja-recorder, whose rows point into the
old folder (see "Adopting a ninja-recorder library"). Schema changes go through
`rusqlite_migration`: **append a migration, never edit an existing one**.

## Where the code is

`src-tauri/src/db/` is split by what each part stores.

| File | Holds |
|---|---|
| `mod.rs` | The front door: the `mod` declarations, the re-exports of the row and input types, `Db`, `DbError`, `init` and the pool wiring |
| `migrations.rs` | The migration list, paired with its length |
| `migrations/records.rs` | Lists each migration's checksum and every column with its type, and compares them with `checksums.txt` and `schema.txt`. The migration guard runs `main`'s copy of it |
| `migrations/written.rs` | Saves made-up rows through `Db`'s own functions, and compares which columns they fill with `written.txt` |
| `migrations/tests.rs` | Upgrades databases from older versions |
| `migrations/exceptions.txt` | The only way past the migration guard ("The migration guard") |
| `recordings.rs` | `NewRecording`, `RecordingRow`, `MatchMetadata`, `LiveMatch` and the queries that write and read recordings |
| `markers_samples.rs` | `NewMarker`, `NewSample`, `MarkerRow`, `SampleRow` and their queries |
| `settings.rs` | The `settings_kv` store: UI preferences and the audio preset |
| `retention.rs` | `RetentionPolicy` and the queries over the single-row `settings` table, which is not `settings_kv` |
| `settle_states.rs` | `SettleRow`, the settle step states, and the rule for a summary that has not fully landed |
| `cloud.rs` | `UploadState` and `UploadReason`: the spellings the `cloud_uploads` CHECKs hold, and the tests that keep them equal; and the queries the upload queue makes, including a pre-flight refusal and the file stamp it keeps (`upload_preflight_refused`, `upload_refused_stamp`) |
| `backup.rs` | The copy of the library made before it is migrated ("The copy made before a migration") |
| `start_repair.rs` | The repair, once for each recording, of rows stored with a wrong start ("The start repair") |
| `documents.rs`, `review.rs`, `review_import.rs`, `adopt.rs`, `finalize.rs`, `reconcile.rs`, `pool.rs`, `in_use.rs` | Their own subjects, as before |
| `tests.rs` | The tests written before the split, kept whole |

Adding to the database follows one recipe:

1. **A new migration** is the last `M::up` in `list()` in `db/migrations.rs`,
   and nowhere else. `user_version` follows from the list's length, so there is
   no number to update. An existing entry is never edited
   ([the rule](../CLAUDE.md#database-migrations)). It changes these files too,
   and the failing tests print the lines:
   - `src-tauri/src/db/migrations/checksums.txt`: its checksum. The checksum
     covers a migration's text as `rusqlite_migration` prints it. For a Rust
     hook that shows only that there is one, not what it does.
   - `src-tauri/src/db/migrations/schema.txt`: a line for each new column.
   - `src-tauri/src/db/migrations/written.txt`: a line for each new column,
     `filled` or `unfilled` with the reason.
   - `src-tauri/src/db/migrations/written.rs`: the save that fills it.
   - `src-tauri/src/db/migrations/exceptions.txt`: only when a column goes,
     changes type or is no longer filled ("The migration guard").
2. **A new group of queries** is a new file `db/<name>.rs` holding its types and
   an `impl Db` block, as `documents.rs` does. It is declared in `mod.rs` as a
   private `mod`, and its public types are re-exported there with `pub use`, so
   callers write `crate::db::Name`.
3. **Its tests** go in that module's own `#[cfg(test)] mod tests`, as
   `documents.rs` and `review.rs` have, not in `db/tests.rs`. Tests under `db/`
   can reach `Db::init`, `db.pool` and `crate::db::MIGRATIONS`.

---

## The migration guard

The tests compare the code with files in the same change, so a change that edits
both passes them. `.factory/stages/migration_guard/guard.mjs` compares a change
with its base commit instead: `main` in CI, which runs it
([ci-and-releases.md](ci-and-releases.md#migrations-compared-with-main)). Every
migration on `main` counts as shipped. It fails when:

- a checksum on the base is changed, moved or gone;
- a column on the base is missing or has another type;
- a column that was filled on the base no longer is;
- a line of the base's `exceptions.txt` is edited or removed, or a new line is
  malformed or excuses nothing.

A new migration, column or table passes. The script, and the `records.rs` that
lists checksums and columns, come from the base. `written.rs` and `list()` come
from the change, so it guards against mistakes and not against deception.

**Filled** means a save in `written.rs` has put a value in the column that is
not NULL, not the column's default and not there in a fresh database. The test
looks after every save, because a later one can clear a column.

### Exceptions

Only a line that the change itself adds to `exceptions.txt` excuses anything.

```text
unwritten samples.our_level replaced-by samples.our_rank since v0.2.0
dropped samples.our_level since v0.3.0
owner samples.our_level the reason, in the owner's words
```

- `unwritten`: `written.txt` at that release shows both columns filled, and the
  new one is still filled.
- `dropped`: `written.txt` at that release lists the column as unfilled.
- `owner`: not checked. The subject is a column, `migration.<n>` for one
  migration, or `migrations` when every checksum differs, as a
  `rusqlite_migration` bump can make them. It is the only way to change a type.

A release is a stable tag, `vX.Y.Z` with no suffix. A tag from before these
files existed fails, so `unwritten` and `dropped` can name only a release cut
after they did. An agent-factory stage has no tags: it passes such a line and
says that Windows CI checks its release.

### What it cannot see

- A caller that stops passing a value. The test calls the save functions itself.
- One of two places that write a column, when the other still does.
- A key in `settings_kv` or a field inside a JSON column.
- A column that keeps its type but changes meaning, or gains a stricter `CHECK`
  or `NOT NULL`.
- Whether anything still reads a column that is dropped.

---

## Connections

A single `Mutex<Connection>` is correct for one process and wrong for two: the UI's list query would block the daemon's marker write. So `db::pool::Pool` holds one writer and four readers.

| | Count | Pragmas | Who |
|---|---|---|---|
| Writer | 1 | `journal_mode=WAL`, `synchronous=NORMAL`, `busy_timeout=5s`, `foreign_keys=ON` | the daemon: every insert, update and delete |
| Readers | 4 | the same, plus `query_only=ON` | the daemon's own reads: status polls, retention preview |
| UI, all 5 | 1 + 4 | `query_only=ON` on every one | the library grid, the review timeline, the stats bar, the dev portal |

Two processes open the same file. The daemon opens a `Pool` and owns the writer;
the UI opens `Pool::open_read_only`, where even the connection `write()` hands
out is `query_only`.

**One writer, because SQLite allows exactly one.** A second write connection
would buy nothing and would turn a `Mutex` wait into an `SQLITE_BUSY` we have to
handle. Keeping the writer behind a mutex means writes queue in the process,
where waiting is free and ordered, rather than at the database, where it is an
error code.

**WAL is what makes the readers worth having.** Under the default rollback
journal a writer blocks every reader for the length of its transaction, so four
reader connections would queue exactly as one did. WAL lets reads run
concurrently with the writer and with each other, which leaves our own lock as
the only thing serialising them, and round-robin over four connections is what
turns that lock from a queue into a fast path. On disk it shows up as
`library.sqlite-wal` beside the database.

**`synchronous=NORMAL`, not `FULL`.** `FULL` fsyncs on every commit, a cost paid
at 1 Hz for the length of every game, to buy durability against power loss.
`NORMAL` is the documented pairing with WAL and loses at most the last commits
on a power cut. What it cannot lose is the *recording*: the file on disk is the
source of truth and reconciliation rebuilds a missing row from it.

**`query_only=ON` is a tripwire, not a formality.** A read path that tries to
write fails at the connection instead of quietly racing the writer, so a method
filed on the wrong side of the split is a test failure rather than a rare
interleaving nobody can reproduce.

**The UI gets it on every connection, including the writer**.
Withholding the writer and panicking when something asked for it would be a
crash in a shipped window for what is a programming error, and it would fire
before SQLite ever saw the statement. A `query_only` writer refuses the
statement instead, leaving the caller an error to report. The UI also runs **no
migrations**: those are writes, the daemon owns them, and a second process
running them would be a race as well as a contradiction. A UI that opens the
library before the daemon has created it sees no tables, and SQLite hands them
to that same open connection as soon as the daemon migrates.

Seven tests hold this up, in `db/pool.rs`: the file is in WAL mode, a write on a
reader is refused, a long-held read does not block a write, a writer and three
readers hammering the database together record zero `SQLITE_BUSY`, a read-only
pool refuses a write on every connection, it still sees what the writer commits,
and one opened before the schema existed recovers when it appears.

**Tests run against a real file, not `:memory:`.** Each pool gets a throwaway
directory that it removes when it drops. An in-memory database is private to its
connection, so a pool of them would leave the readers looking at no tables at
all, and WAL is a no-op in memory, which would make the concurrency test prove
nothing. Some tests used to open `Db::open(Path::new(":memory:"))` and only
worked because there was one connection; they now use `Db::open_temporary()`.

---

## Schema

```mermaid
erDiagram
    recordings ||--o{ markers : "has"
    recordings ||--o{ samples : "has"
    recordings ||--o{ game_documents : "derived from"
    recordings ||--o| archive_attempts : "fetched once"
    recordings ||--o| cloud_uploads : "uploaded as"
    cloud_uploads ||--o{ cloud_upload_parts : "has"
    recordings |o--o| games : "VOD of, SET NULL"
    blocks ||--o{ games : "groups"
    games ||--o| game_reviews : "has"
    games ||--o{ game_objectives : "snapshots"
    objectives ||--o{ game_objectives : "active in"
    games ||--o{ notes : "annotated by"
    markers |o--o{ notes : "linked"
    objectives |o--o{ notes : "tagged"
    games ||--o{ takeaways : "yields"
    blocks ||--o{ takeaways : "yields"
    takeaways |o--o| objectives : "promoted to"

    recordings {
        INTEGER id PK
        TEXT    client_vod_id UK "nullable, the recording's one clientVodId"
        INTEGER start_checked "0 while the start repair still has to check the row: one stored before it, or one recovered"
        TEXT    path UK "absolute path to the MP4"
        INTEGER started_at "unix millis"
        REAL    duration_s "nullable"
        INTEGER game_id "nullable"
        INTEGER queue "nullable"
        TEXT    champion "nullable"
        TEXT    role "nullable"
        INTEGER win "0 or 1, nullable"
        INTEGER kda_k "nullable"
        INTEGER kda_d "nullable"
        INTEGER kda_a "nullable"
        TEXT    patch "nullable"
        INTEGER pinned "default 0, exempt from retention"
        INTEGER size_bytes
        TEXT    audio_tracks_json "nullable, JSON AudioLayout"
        TEXT    game_mode "nullable, CLASSIC/ARAM/PRACTICETOOL"
        TEXT    diagnostics_json "nullable, JSON RecordingDiagnostics"
        TEXT    scoreboard_json "JSON, all ten players as the game ended"
        INTEGER cs "our own creep score"
        INTEGER scoreboard_version "extraction that wrote the board; NULL = re-derive"
        TEXT    remux_state "pending, done, failed or not_needed, default not_needed"
        TEXT    trim_state "same four states, set done by apply_trim"
        TEXT    summary_state "same four states, failed can still become done"
        TEXT    tier "ladder this game was played at; NULL unless ranked"
        TEXT    division "NULL at Master and above, where divisions do not exist"
        INTEGER lp_after "LP once the game settled, not a delta; nothing reports one"
        INTEGER lp_before "LP when the game started; the other end of the measurement"
        INTEGER lp_delta "what the game moved; NULL where a number would be wrong"
        TEXT    platform "nullable; match document's platformId, e.g. OC1"
        INTEGER skin_num "nullable, 0 to 999; the player's skin number, NULL if never read"
    }
    markers {
        INTEGER id PK
        INTEGER recording_id FK "ON DELETE CASCADE"
        REAL    game_time_s
        REAL    video_time_s "aligned seek target"
        TEXT    kind "kill, death, assist, dragon, baron, herald, voidgrubs, turret, inhibitor, ace, multikill, first_blood, custom"
        TEXT    payload_json "raw event detail"
    }
    champion_names {
        INTEGER id PK "the client's champion id"
        TEXT    name
    }
    archive_attempts {
        INTEGER recording_id PK "and FK, ON DELETE CASCADE"
        TEXT    app_version
        INTEGER attempted_at "unix millis"
        TEXT    outcome "archived, missing, failed"
    }
    cloud_uploads {
        INTEGER recording_id PK "and FK, ON DELETE CASCADE"
        TEXT    client_vod_id UK
        TEXT    vod_id "nullable"
        TEXT    upload_id "nullable"
        TEXT    state "CHECK: queued, preparing, uploading, paused, completing, done, failed, over_quota, cancelled"
        TEXT    source_path
        INTEGER source_bytes
        INTEGER part_size "nullable"
        INTEGER bytes_sent "default 0"
        INTEGER attempts "default 0"
        INTEGER next_attempt_at "nullable, unix millis"
        TEXT    last_error "nullable"
        TEXT    reason "CHECK: auto, manual"
        INTEGER queued_at "unix millis"
        INTEGER done_at "nullable, unix millis"
        INTEGER refused_bytes "nullable, the file's size when the pre-flight refused it"
        INTEGER refused_mtime "nullable, its modified time, unix millis"
        TEXT visibility "nullable, a CHECK over five spellings"
        TEXT skin_sent_for "nullable, the vod_id the skin call was settled for"
        TEXT account_api_base "nullable, the link's address the row was uploaded under"
        TEXT account_user_id "nullable, the user.id read under that link"
        TEXT review_owed_for "nullable, the vod_id a review re-send is owed for"
    }
    cloud_upload_parts {
        INTEGER recording_id PK "and FK to cloud_uploads, ON DELETE CASCADE"
        INTEGER part_number PK "CHECK: 1 to 10000"
        TEXT    etag
        TEXT    md5
    }
    game_documents {
        INTEGER recording_id PK "and FK, ON DELETE CASCADE"
        TEXT    kind PK "match, timeline, eog, summoner, live"
        INTEGER fetched_at "unix millis"
        BLOB    body "gzip of the JSON as received"
    }
    samples {
        INTEGER id PK
        INTEGER recording_id FK "ON DELETE CASCADE"
        REAL    game_time_s
        REAL    video_time_s
        TEXT    our_team "ORDER or CHAOS, NULL if unmatched"
        REAL    gold_diff "signed, + = our team ahead, from the match timeline"
        INTEGER kill_diff "signed, exact"
        INTEGER cs_diff "signed, exact"
        REAL    our_gold "unspent"
        INTEGER our_level
    }
    settings {
        INTEGER id PK "CHECK (id = 1)"
        INTEGER max_total_bytes "default 50 GiB, NULL = unbounded"
        INTEGER max_age_days "default 30, NULL = unbounded"
    }
    settings_kv {
        TEXT key PK
        TEXT value
    }
    games {
        INTEGER id PK
        INTEGER recording_id FK "UNIQUE, ON DELETE SET NULL"
        INTEGER riot_game_id UK "nullable"
        INTEGER started_at "unix millis"
        INTEGER ended_at "nullable; what the block gap is measured from"
        INTEGER block_id FK "ON DELETE SET NULL"
        TEXT    champion "nullable"
        TEXT    matchup "nullable"
        TEXT    result "win or loss, nullable"
        INTEGER recording_offset_ms "game clock at the first frame; filled on open, NULL if the start was not measured"
    }
    blocks {
        INTEGER id PK
        INTEGER started_at "unix millis"
        INTEGER ended_at "unix millis"
    }
    game_reviews {
        INTEGER game_id PK "and FK, ON DELETE CASCADE"
        TEXT    game_rating "win, loss"
        TEXT    lane_rating "win, neutral, loss"
        TEXT    mental_rating "good, neutral, bad"
        INTEGER first_clear_ms "entered by hand"
        INTEGER smites_at_clear
        INTEGER deaths "NULL = count the death markers"
        TEXT    free_notes "plain text"
        INTEGER stamps_converted "0 or 1; migration 14"
        INTEGER notes_converted "0 or 1; migration 18"
    }
    objectives {
        INTEGER id PK
        TEXT    body
        TEXT    category "macro, lane, mental, mechanics, other"
        TEXT    status "active, paused, retired"
        INTEGER created_at
        INTEGER retired_at "nullable"
    }
    game_objectives {
        INTEGER game_id PK "FK, CASCADE"
        INTEGER objective_id PK "FK, CASCADE"
        INTEGER ticked "0 or 1"
    }
    notes {
        INTEGER id PK
        INTEGER game_id FK "CASCADE"
        INTEGER ts_ms "game time"
        TEXT    kind "note, mistake, good, question, takeaway"
        TEXT    body "plain text"
        INTEGER objective_id FK "SET NULL"
        INTEGER marker_id FK "SET NULL"
        INTEGER created_at "unix millis; migration 14"
    }
    takeaways {
        INTEGER id PK
        INTEGER game_id FK "CASCADE; exactly one of game_id, block_id"
        INTEGER block_id FK "CASCADE"
        TEXT    body
        INTEGER objective_id FK "SET NULL"
        INTEGER promoted_to_id FK "SET NULL"
        INTEGER created_at
    }
```

`markers.kind` is an open TEXT column with no CHECK constraint, so adding a
kind needs no migration. The list above is the authority; the inline comment
in migration 1 is a frozen snapshot of what existed when that migration was
written and is deliberately left alone (migrations are append-only, comments
included).

### The review tables outlive the recording

Everything from `games` down is WS9's VOD review, specified in the plan
repository ([history.md](history.md#the-v1-to-v2-rewrite-and-its-workstreams)). A review hangs off
**`games`, not `recordings`**, because a `recordings` row is deleted whenever
its file goes: by `reconcile`, by retention and by the user's Delete. Deleting
a recording therefore sets `games.recording_id` to NULL and leaves the game,
its review, its takeaways and its objective snapshot in place; a note loses
its `marker_id` and keeps its text. A `games` row with no recording is also
what the spreadsheet importer creates for a game that was never recorded.

Events are not a table of their own: a note links to a `markers` row, which
already carries the raw Live Client payload and the aligned seek position.
The enums are `CHECK` constraints, and a NULL passes one, which is how a
rating is left unset. The three provisional defaults the schema carries are
recorded in [decision 0027](decisions/0027-review-belongs-to-a-game.md).

### Importing the review spreadsheet

`db::review_import` is the database half of WS9's one-off importer. The CSV is
parsed in the webview (`src/lib/reviewform/sheet.ts`), because that is where
the file is chosen and where the local timezone lives: a row's "16/09/2026,
5:23pm" only becomes a moment through the machine's own clock rules, DST
included. The daemon receives typed `ImportRow`s through `import_review_rows`
and writes them in one transaction.

**Importing the same file twice changes nothing**, and a re-import cannot
undo work done in the app:

| A row's… | Becomes | Deduplicated by |
|---|---|---|
| date and time | the game whose start is nearest, within 5 minutes; failing that, the game of a recording from before WS9 in that window, made now; failing that, a new `games` row with no recording | the match itself |
| ratings, clear time, smites, deaths | its `game_reviews` row, **filling only what is empty** | the review is 1:1 with the game |
| learning objectives | `objectives`, linked through `game_objectives`; those the latest row lists are active, the rest retired as of the last game that listed them | text compared case-, spacing- and bullet-insensitively, against existing objectives too |
| key takeaways | `takeaways` on the game | exact text per game |
| block label | one block for every row that shares it, merging what the gap rule split | the merge is a no-op once done |
| block takeaways | `takeaways` on that block | exact text per block |

The spreadsheet's block column wins over the 2-hour rule because it is the
user's own account of their sessions.

### Migration history

| # | Adds | Why it is shaped that way |
|---|---|---|
| 1 | `recordings`, `markers`, `idx_markers_recording_id` | The original library |
| 2 | `settings` (single row, seeded) | Retention has to protect the user out of the box, so it ships with real defaults rather than "unlimited until configured" |
| 3 | `samples`, `idx_samples_recording_id` | 1 Hz advantage series behind the review timeline. ~2100 rows for a 35-minute game; downsampling happens at render time |
| 4 | `settings_kv` (unseeded) | UI preferences. A missing key means "use the frontend default", which makes adding a preference a zero-migration change |
| 5 | `recordings.audio_tracks_json` (nullable) | Which audio source landed on which MP4 track. Nullable because NULL is the honest answer twice over: every row predating multi-track audio, and anything `reconcile` imported from a file we didn't record. The review player renders NULL as no stem picker rather than as a guess |
| 6 | `recordings.game_mode` (nullable) | Live Client Data's `gameData.gameMode`. Kept out of `queue`, which holds Riot's real *queue id* as an INTEGER: the live API never exposes a queue id and the LCU never exposes a mode string, so the two arrive from different sources at different times (mode during the game, queue only post-game). A row can carry either, both or neither, and the card's Queue label falls back from one to the other |
| 11 | `recordings.lp_before`, `recordings.lp_delta` (both nullable) | The other end of the measurement, and what it measured (#164). `lp_before` is read when the game **starts** (the only moment it is true) which is what makes a delta defensible: the two readings bracket one game, so the interval has no room for another game, a dodge or decay. `lp_delta` is stored rather than derived on read so the guards run once, at the moment both readings are known good, instead of being re-litigated by every reader; NULL therefore means one specific thing, that nothing could stand behind a number. It is **ours, not Riot's**: an endpoint that ever reports a change directly should win over it |
| 10 | `recordings.tier`, `recordings.division`, `recordings.lp_after` (all nullable) | What rank a game was played at (#149). Real columns on the `cs` precedent: shown on the row, and the natural thing to filter a climb by. `division` is NULL at Master and above, where divisions do not exist: a distinction, not a gap. **`lp_after`, not a delta**: no endpoint reports a change. The end-of-game block carries no LP field at all (captured from a real ranked game and checked) and both ranked endpoints answer with current state, so subtracting two readings would misattribute a dodge, a remake, decay, a promotion series or a game played on another device. A delta column can be appended the day something reports one |
| 9 | `recordings.scoreboard_json` (nullable), `recordings.cs` (nullable) | The end-of-game scoreboard: all ten champions, their KDA and CS, the items and spells they finished with, and their rune pages. Since #346 each player also carries the trinket on its own (it stays inside `items` too), match history's role-quest slot, a rune page of their own and, since version 4 of the extraction, the gold they earned and their damage to champions, which only match history has; those are additive keys in the JSON, read with serde defaults, so there was no migration and every older board reads back unchanged. `our_runes` is still written, because it is the only page older boards have. JSON for the same three reasons as `audio_tracks_json` and `diagnostics_json` (always read whole, never queried by predicate, one per recording) plus a fourth: a column is disposed of with its row, so retention needs no cascade. Nothing filters or sorts on the other nine players, and the five filters the library offers are all columns that already exist. **`cs` is the exception** and gets a real column: it is shown on the row, is worth sorting by, and CS per minute wants it beside `duration_s` rather than inside a blob every query would parse |
| 8 | `samples.gold_diff_est` → `gold_diff`, existing values cleared | The column stops claiming to be an estimate because it stops being one: gold now comes from the LCU's match timeline, which is Riot's own per-participant accounting. The old values are cleared rather than carried across: every one of them is the item-price estimate, and leaving them under a column named `gold_diff` would relabel a known-wrong number as Riot's. NULL renders as "no gold data", which is true; a flat line near zero read as "you were even", which was the bug |
| 7 | `recordings.diagnostics_json` (nullable) | What the app *observed* while making the recording, as against what the recording contains: how many Live Client Data polls landed, whether we were ever found in `allPlayers`, the alignment the markers were mapped through, which capture backend was live. None of it is derivable afterwards: the live API is gone the moment the game ends. JSON rather than a child table for the same reasons as `audio_tracks_json`, plus one more: a column is disposed of with its row, so retention and `delete_recording` need no cascade to get wrong |
| 13 | `games`, `blocks`, `game_reviews`, `objectives`, `game_objectives`, `notes`, `takeaways`, and six indexes | WS9's VOD review. Hung off `games` rather than `recordings` so a review survives its VOD (see "The review tables outlive the recording" above). Reuses `markers` for events instead of adding an event table (#249). `takeaways` enforces exactly one owner with `CHECK ((game_id IS NULL) <> (block_id IS NULL))` |
| 14 | `notes` rebuilt: `kind` gains `note`, and `created_at`; `game_reviews.stamps_converted` | WS9 P1's timed notes (#258). `note` is the neutral kind a note gets when none is picked, and every converted stamp's (#251). SQLite cannot alter a CHECK, so the table is rebuilt; nothing had written to it, but the copy keeps any rows. `stamps_converted` is a once-flag for turning the `m:ss` stamps P1's first `n` key wrote into the free notes into notes: existing reviews start at 0 and are converted on their next open (`Db::open_game_for_review`), and reviews made after the migration start at 1, so a time typed into their free notes stays text |
| 15 | `game_documents` | The raw League documents each recording's data is derived from (#349): the match-history game, its timeline, the end-of-game block when it was this game's, the current summoner that says which player was us, and the last live `allgamedata` poll that had players. Gzipped JSON as received, not re-serialised, so the fields no struct models are kept too. CASCADE, like `markers` and `samples`. See "Derived data is re-derived from the archive" below |
| 16 | `recordings.scoreboard_version` (nullable), `champion_names` | Versioned re-derivation (#349): which version of the scoreboard extraction wrote a row, so a newer one re-derives it from the archive at the next start; and the client's champion id-to-name table, so that can happen with no client running. NULL is every row from before the migration, which is re-derived once |
| 17 | `archive_attempts` | The fetch-once catch-up (#349): the last attempt to fetch a pre-archive recording's documents, with the app version that made it and whether the match document was `archived`, `missing` (the client answered 404) or `failed`. A missing game is asked about again only by a newer version, not on every connect |
| 18 | `game_reviews.notes_converted` | The review rail's free-notes box was removed: a moment is a timed note, the game is a takeaway. A once-flag like `stamps_converted`: existing reviews start at 0, and their next open (`Db::open_game_for_review`) moves what is left of the free notes, after the stamps, into one takeaway and empties them. Reviews made after the migration start at 1, so a later use of the column is never swept into a takeaway |
| 19 | `recordings.remux_state`, `trim_state`, `summary_state` | What a recording still owes after its row is written (`settle`, [recording-pipeline.md](recording-pipeline.md) section 4b): each is `pending`, `done`, `failed` or `not_needed`, checked by the column. The default is `not_needed`, so every row that exists before the migration reads as settled, and so does every row written by a path that does not run the pipeline (an import, an adoption, the hidden row a recording opens). The finalize and startup recovery write the real states. Rows from before it are still swept by the connect-time summary sweep: it skips only a row with a step still pending, and a migrated row has none |
| 20 | `recordings.platform` (nullable) | The match document's top-level `platformId` as the client spells it (`OC1` in both recorded fixtures), with no list of known values and no mapping. With `game_id` it names a match outside this machine. NULL means no platform: a custom game (it never reaches match history), a recording made before the migration whose document is not archived, one whose summary never landed, an import, or a document that has none. Only the column is added, because SQL cannot read the gzipped documents; older rows are filled at the daemon's start from the archive (see "Derived data is re-derived from the archive") |
| 21 | `cloud_uploads`, `cloud_upload_parts` | One row for each recording that is or was queued for the cloud, and the parts of its transfer. `state` and `reason` are CHECKs (the nine states and `auto`/`manual`; `db/cloud.rs` keeps the Rust spellings equal to them). CASCADE from `recordings`, so a local delete removes the upload rows and never the cloud copy. The parts' key points at `cloud_uploads`, not at `recordings`: no part exists without its upload, and an upload row can be removed on its own (docs/cloud.md, "Keeping the two libraries in step": the cloud copy is gone and the local row is `done`), which takes its parts with it. A new attempt keeps the upload row and clears its parts ("Expired or failed attempt"), so nothing cascades there. `part_number` is capped at the server's 10,000. No token is stored. Nothing reads or writes the tables yet; [cloud.md](cloud.md) has the state machine |
| 22 | `cloud_uploads.refused_bytes`, `refused_mtime` (nullable) | The size and modified time (unix millis) of the file the recorder's own pre-flight check refused, so the row is not queued again until the file changes. Written by a pre-flight refusal, cleared by every other refusal and whenever the row is queued again. NULL on every other row ([cloud.md](cloud.md#the-shape-check-run-first-by-the-recorder)) |
| 23 | `settings_kv` row `theme` (deleted) | The light theme is gone, so its stored preference is too: `DELETE FROM settings_kv WHERE key = 'theme'`. The table and every other row stay. The window also removes `kage.theme` from `localStorage` once at start |
| 24 | `cloud_uploads.visibility` (nullable) | Who can open the row's VOD, as the last sync read it from the server: a `CHECK` over `private`, `unlisted`, `shared`, `public` and `unknown` (the recorder's own spelling for a value it does not know; `db/cloud.rs` keeps the Rust spellings equal to it). NULL means no sync has read it, and is what a new VOD, a start over and a cancelled row queued again hold. Written only for a `done` row ([cloud.md](cloud.md#keeping-the-two-libraries-in-step)) |
| 25 | `recordings.skin_num` (nullable), `cloud_uploads.skin_sent_for` (nullable) | The recording player's skin number within the champion, a `CHECK` between 0 and 999, as the Live Client Data reported it (a chroma reports its own number). NULL means never read, which is not the base skin. The polls write the last value read through `update_live_summary` with `COALESCE`, so a poll that cannot read it never clears it; the finalize does not touch it. Older rows are filled at the daemon's start from the archive (below). `skin_sent_for` is the `vod_id` the skin call was settled for, NULL when nothing was sent ([cloud.md](cloud.md#sending-the-skin)) |
| 26 | `recordings.client_vod_id` (nullable, unique where set), `cloud_uploads.account_api_base`, `cloud_uploads.account_user_id` (nullable) | The recording's one `clientVodId`, minted the first time it is queued and kept when its upload row is removed; the migration copies every existing row's id to its recording, and `cloud_uploads.client_vod_id` (still `UNIQUE`) always equals it. The two account columns record the account a row was uploaded to: the stored link's address and the `user.id` of a `/v1/me` answer read under it. Both set, or both NULL, which is what every row from before the migration holds until a sync claims it ([cloud.md](cloud.md#tables)) |
| 27 | `recordings.start_checked`, `cloud_uploads.review_owed_for` (nullable) | `start_checked` is 1 for every new row and set to 0 by the migration for every row that exists, and by startup recovery for each row it finishes, so those are checked once ("The start repair"). `review_owed_for` is the `vod_id` a re-send of the review data is owed for, NULL when nothing is ([cloud.md](cloud.md#sending-the-review-data)) |

### The start repair

A recording stored before the start was measured from a running clock can hold
its early rows and its gold curve in the wrong place. A recording recovered
after its daemon was killed holds its early rows where the polls wrote them,
because no finalize placed them. At every start the daemon checks each finished
recording that is due, once (`db::start_repair`), off the start-up path, with no
client and no video read. Due are every recording stored before migration 27,
and from then on each recording that startup recovery finishes: it is marked in
the transaction that finishes it, and repaired later in the same start.

- The start is measured with the live samples' first run
  (`game_start::find_run`). Where there is none, nothing changes.
- What can move: the samples and markers from before the run, and the gold-only
  rows at any time. A row moves to its game time plus the measured start, never
  below 0, and only when it sits more than 1 s from there. The 1 s is the
  task's and is not measured. A position is worked out from the game time, so a
  row a trim clamped to 0 is placed again and not lost.
- Rows are updated in place, because `notes.marker_id` is `ON DELETE SET NULL`.
  Each recording is one transaction, which also sets `start_checked`, writes a
  stored `games.recording_offset_ms` again (an empty one stays empty), and owes
  the review data of a `done` upload.
- The video is not cut again, so it keeps its loading screen; the player skips
  to the measured start. Nothing is uploaded again.
- A recording that is unfinished, or whose repair failed, stays due for a later
  start.
- The log has one line for each repaired recording, with the old and the new
  start, and one with the total.

What is not repaired:

- A recovered recording whose stored samples hold no run (the daemon was killed
  within about three polls of the clock starting to run, or of capture starting
  mid-game) is checked once and keeps its rows where the polls wrote them.
- A VOD whose local recording is gone: its samples went with it.
- A timed note is stored in game time and is not moved.

### Derived data is re-derived from the archive

Everything the library and the review show about a game is **extracted** from
a few raw documents, and since migration 15 those documents are kept
(`game_documents`, `db::documents`). The live snapshot is archived by the
supervisor as polls arrive (at most once a minute) and again at finalize. The
post-game documents are archived by the deferred patch and the resume sweep
(`match_summary::archive_lcu_documents`), each fetched as the text it arrived
as.

**Re-deriving is versioned and automatic.** `derive::SCOREBOARD_VERSION` names
the scoreboard extraction, and `recordings.scoreboard_version` records which
one wrote each board. At every daemon start, after the folder reconcile and
retention, `derive::rederive_outdated` re-derives each finished recording whose
version is older (or NULL) and that has documents, off the async runtime, and
rows update in the open library through `library-changed`. The derivation is
the live path's own: the live snapshot's board, replaced by the match-history
board where there is one, taking what only the live capture knew through
`carry_live_fields`. The archived `eog` document is a source too: it gives
the board's positions (below). Champion ids resolve through `champion_names`, kept
whenever the client's table is read; a champion nothing can name leaves the row
as it is rather than writing a blank.

**The platform is read from the archive too, and is not part of any rule of
what a recording owes.** `recordings.platform` is the match document's
top-level `platformId`. The document exists only after the game, so a row has no
platform from the finalize until the post-game summary lands. These write it:
the deferred patch (`match_summary::patch`) and the connect-time sweep, both
through `to_metadata` and `update_match_metadata`, where a new value replaces
the old one, as `game_id` does, and a `None` never erases it; the backfill
button (`backfill::run_for`), where the list's entry carries one, which no
fixture shows; and `derive::rederive_outdated`, at the daemon's start and after
a catch-up. That last pass selects finished rows with a game id, no platform and
an archived match document (`Db::recordings_missing_platform`), reads the
document's top-level key (`lcu::platform_from_match_document`, which also
requires the document's `gameId` to be the row's) and fills only where the
column is NULL (`Db::fill_platform`). It needs no League client. A document
with no platform, or of another game, is read again at each start, a few
milliseconds a row. The recording's start, the finalize, startup recovery,
imports, adoption and a summary that has only the end-of-game block do not write
it. A missing platform is not in `SUMMARY_INCOMPLETE_SQL` nor in the backfill's
list: if it were, every old row and every custom game would be asked about again
on each connect. **Unknown:** only an OC1 client has been seen, so whether every
platform's client sends the field is not known. A client that omits it leaves
the column empty and nothing else waits on it.

**The skin is read from the archive too.** `recordings.skin_num` is the
recording player's skin number, and the polls write it while the game runs. The
same pass selects finished rows with no skin and an archived `live` document
(`Db::recordings_missing_skin`), reads our entry with the function the polls use
(`live_client::skin::our_skin`, matched on the Riot ID) and fills only where the
column is NULL (`Db::fill_skin`). A document that yields none is read again at
each start. It runs after the platform pass and before the upload queue plans,
and is not counted as a change, because no view shows a skin. **A recording
finalised by path, with no row opened during the game, has no polled skin: it
gets one only from this pass, which runs at the daemon's start and after a
catch-up, and only if its `live` document was archived.**

**Recordings from before the archive are caught up once, automatically.**
They have no documents, so nothing can re-derive them. Whenever the League
client connects, after the resume sweep, `catch_up::run` fetches the documents
for every finished recording that has a game id and no match document, a few
seconds apart, and only while the supervisor is `Idle` or `ClientRunning` (the
updater's rule): it stops the moment a game starts, and the next connect picks
it up. It then re-derives. `archive_attempts` keeps the last try for each. A
game the client answers 404 for (past its history's reach, or a custom game) is
`missing` and is asked about again only by a newer app version; a `failed` try
is retried on the next connect.

**New documents make a derived board stale.** `put_document` clears
`scoreboard_version` for the kinds a scoreboard is derived from, so a board
derived from the live snapshot alone is re-derived when the match document
arrives later, from the patch, the resume sweep or the catch-up.

The point is that an extraction can change after a game is recorded. With only
the extracted columns kept, a new field (the opponent's runes, the trinket's
box) needs the League client again, and the client's match history only
reaches back so far. With the documents kept, it is a re-run over local data.
[decision 0028](decisions/0028-keep-raw-league-documents.md) has the decision.

### The audio layout is JSON, not a child table

`recordings.audio_tracks_json` holds a serialized `AudioLayout`: the ordered
track list and the sources feeding each one ([capture.md](capture.md#audio-tracks)).
A `recording_audio_tracks` table would be the orthodox shape, and it would buy
nothing here: the value is always read whole, never queried by predicate, and
at most six rows long.

It is written when the row is opened, from the layout the backend reports once
`start` returns (`Recorder::current_audio`), and rewritten at finalize from
what `stop` reports, which wins where the two differ (#311). Before that it was
written only at finalize, so a recording finished by startup recovery had no
layout, and the review player offered only its first track. Recovery fills a
layout that is still NULL, for a row begun by a build that stored none, from
the file's audio track count: the current preset's labels when its layout has
that many tracks, otherwise `Everything` and `Track 2`, `Track 3`, and so on,
with no sources. It never replaces one the start stored.

The upsert in `insert_recording` treats it specially:

```sql
audio_tracks_json = COALESCE(excluded.audio_tracks_json, recordings.audio_tracks_json)
game_mode         = COALESCE(excluded.game_mode,         recordings.game_mode)
```

`reconcile` upserts on `path` with an all-default row. Without the `COALESCE`,
a rescan landing after a finalize would overwrite a known layout with NULL and
the VOD would silently lose its stem picker. A NULL never wins.

`game_mode` gets the same treatment for the same reason: it is only knowable
while the game is running, so a rescan has nothing to say about it and must
not be allowed to say NULL.

### What `diagnostics_json` is for, and what it is not

The other columns describe the recording. This one describes **making** it.

A card whose champion is NULL, whose markers sit twenty seconds off, or
whose recording stopped early is a question the row cannot answer, because
everything that would answer it: the Live Client Data payloads, the poll
cadence, the alignment as it was derived: is gone the moment the game
ends. `DevSessionView` carries some of the same numbers in memory and does
not survive a restart.

So a finalize records:

| Field | Answers |
|---|---|
| `game_id`, `queue_id`, `is_custom` | Whether the client ever told us which game this was. `game_id: null` *is* the reason `queue` is NULL |
| `polls`, `first_game_time_s`, `last_game_time_s` | How much of the game the poller actually saw. Fewer `polls` than `samples` means the clock was frozen; far fewer than the duration means it was failing |
| `ever_matched` | Whether we were ever found in `allPlayers`. `false` is the entire explanation for a NULL champion, a NULL KDA and an empty advantage curve |
| `alignment_offset_s` | The offset in force at the clock's last advance, or `null` if it never advanced. Not the measured start: a single tick while loading gives one. A marker that seeks to the wrong moment may be this number being wrong |
| `backend` | Which capture backend was live: on Windows possibly `FailedRecorder` carrying its init error |
| `markers`, `samples` | What the finalize wrote, in the same transaction as the row. A later difference from the tables is something written afterwards, such as the gold series |
| `capture_problems` | What the recording lost to a capture failure (#10): a list of tagged `CaptureProblem`s (`sourceFailed`, `sourceEnded`, `endedEarly`), each with the failing call's own message and HRESULT, and, when the backend recognised it (#296), an `explained` object: the plain words, fix and whether a report is wanted that the UI and the notification say instead. **Left out when empty**, so a clean recording's JSON is what it was before, and a row from before it reads as empty. A source the preset names that simply was not there (Discord not running) is not in it |
| `windows_build` | The Windows build the recording was made on, without which a capture problem is not a bug report. Left out when it could not be read, and off Windows |
| `unreadable_polls` | Polls the Live Client endpoint answered but that could not be read as a snapshot (#305), not counted in `polls`. Left out when zero |
| `unreadable_at_end` | Whether an unreadable poll came **after the last sample**, which is whether the stretch from the last sample to the end of the file was still game (#305). **Read by two things**: the trim cuts a post-game tail only when this is `false` (`trim::TailEvidence`), and the review player does not clip the tail when it is `true`. Absent on a row from before it existed, which the trim reads as "not known" and cuts no tail from |
| `video_bitrate_bps` | The video bitrate the encoder was asked for, in bits per second: the daemon's figure, sent in `Start`. Not a measurement of the file, and an encoder can refuse the `ICodecAPI` property, which the worker's start line in `worker.log` then names. Left out when unknown (a row from before it existed, or a backend that wrote no video), which is never to be read as 8 Mbps |

**Deliberately not a copy of the row.** Everything here is something the
columns cannot say. Duration, size, path and the audio layout are already
columns and are not repeated.

It is written in release builds (the failures happen there). The dev portal
reads all of it (#72), and since #10 the main UI reads one field:
`capture_problems` is the library row's "Recorded without game audio" line and
the review page's fuller one (`src/lib/library/problems.ts`), which tolerates
a missing field, a missing blob and a malformed one alike. No migration: the
column is JSON, and both fields are optional within it.

**Still missing:** the encoder actually selected, the negotiated resolution
and frame rate, and dropped-frame counts. Those live in the capture worker,
a separate process (#69), and `RecordingOutput` does not report them yet. The LCU summary patch's outcome is also absent, because it lands
seconds to minutes *after* this record is written.

### Who writes the match-metadata columns, and when

Three sources fill them, at three different times, and no two of them can
answer for the same thing. A row can legitimately have any subset.

| Column | Source | When |
|---|---|---|
| `duration_s`, `size_bytes`, `path`, `started_at` | The recorder session | At finalize |
| `champion`, `kda_*`, `win`, `game_mode` | Live Client Data, folded in over the game | At finalize |
| `game_id`, `queue` | The gameflow session, read once at `InProgress` | At finalize |
| `role`, `patch`, and `queue`/`win`/`kda_*` confirmed | The LCU's post-game endpoints | Seconds to a minute *after* finalize |

That last row is `match_summary::patch`, and it is a plain `UPDATE`, never a
re-`insert_recording`: the upsert above takes `pinned`, `size_bytes`,
`started_at` and `duration_s` from `excluded`, so re-upserting a summary
would unpin the recording and zero its size. Every column it writes
COALESCEs so a value the LCU could not establish never erases one the live
client did.

`role` and `champion` both COALESCE the other way round: the existing value
wins:

```sql
role     = COALESCE(role, ?)
champion = COALESCE(champion, ?)
```

**`champion` has one exception, and it is not a flipped `COALESCE`.** Live
Client Data reports a possessed Viego as whoever he possessed, so a game that
ends mid-possession writes a real champion who is the wrong one, and no rename
table can catch that, because the name it wrote is a genuine champion. An id
cannot be possessed, so the deferred patch corrects the column from the id the
client answers with, through `Db::correct_champion`.

That correction runs only where the patch runs and establishes an id, which a
custom game did not reliably do (#203), so the live path no longer depends on
it: `LiveSummary::absorb` keeps a Viego a Viego however the last poll names
him ([recording-pipeline.md](recording-pipeline.md)). The correction remains
for the one case the live data cannot tell apart, a recording that saw only
the possession.

That correction is a separate method precisely so the shared patch stays
incapable of it. The backfill goes through `update_match_metadata` and matches
games *on the clock*; letting it rename a row would let a mismatched game
overwrite a champion that was already right. **The exact-id path may correct;
the heuristic path may only fill.**

`role` is the same argument in a different place: Live Client Data reports the
position the game assigned, and the LCU answers with `timeline.lane`/`role`,
which is Riot inferring it afterwards from where a player spent time. The
inference is weakest between top and jungle, so it fills a gap for a game the
poller missed and never corrects one.

`champion` is sorted on, filtered on and used as the card title, so one
champion under two spellings would split its games in two everywhere in the
UI. Two writers can reach the column: Live Client Data during the game, and
the id `lcu::champions` resolves after it, and both aim at the same display
name (`Wukong`, never the internal `MonkeyKing` alias). Filling only when the
column is NULL means they cannot disagree in it even if they ever disagree
with each other.

Zero rows changed is a no-op, not an error: retention runs during the same
finalize, and the user can delete a card at any point, so the row can
legitimately be gone by the time the patch lands.

**The rank columns have exactly one writer, and that is the point.**
`match_summary::write_ranked_standing` fills `tier`, `division` and `lp_after`
and nothing else ever does: `update_match_metadata` does not reach them, which
a test pins. The backfill in particular must not: it matches recordings to
games *on the clock* and the client only ever reports the rank held **now**, so
filling an old row would stamp this season's rank onto a game played in
another, and it would look entirely plausible. That is the failure this whole
subsystem was built to refuse.

The gate is a **freshness window**, not a rule about which code path may write.
`rank_still_describes` asks whether a reading taken now would still be about a
game that ended then; the live patch always passes it, and the resume sweep
which looks back two days, never does. Expressing it as elapsed time means a
third caller cannot get it wrong by existing. Fill-only at the database on top
of that, so the reading taken closest to the game wins over any later one.

**The backfill is the third writer of these columns**, and it goes through the
same `UPDATE` rather than a path of its own. It exists for the rows that
predate the whole pipeline, which have no `game_id` to ask about: a game id is
captured during the game, so it matches on the clock instead and refuses to
write anything when more than one game overlaps a recording. See
[decision 0017](decisions/0017-backfill-matches-on-the-clock.md) and
[recording-pipeline.md §4a](recording-pipeline.md).

**The LCU's scoreboard replaces the live one** on the two paths that know a
game id exactly: the deferred patch and the resume sweep. The live board is
the only one that exists during a game, but the LCU's is better the moment it
does: champion *ids* rather than display names, so nothing in the
`Mega Gnar` class can reach it, and settled numbers rather than the last poll
before the endpoint went away.

Replacing it must not erase what only the live board knew, so
`match_summary::prefer_live_fields` carries three things across. Our own entry
is matched by `is_us` first, because a Viego mid-possession is named as the
possessed champion; everyone else is matched on team and champion together. An
ambiguous match carries nothing:

| Field | Rule | Why |
|---|---|---|
| `position` | the live value wins where both exist; on the LCU side the end-of-game block's `detectedTeamPosition`, joined by `puuid`, comes first and Riot's `lane`/`role` inference is the last fallback | the inference is sometimes wrong, not just absent; the block carries what the game assigned |
| `trinket`, `runes` | the live value fills a gap only | both sources read the same slot and page, so the LCU's is not wrong where it exists |
| `role_item` | the LCU's alone | the Live Client has no role-quest slot, so there is nothing to carry |

Two guards, and both matter more than the feature:

- **Empty participants writes nothing.** `fetch_participants` returns empty
  when it could not find us in the document, and a scoreboard that cannot say
  which half is ours renders with the teams inverted: strictly worse than the
  live one it would replace.
- **The backfill still only fills.** It matches recordings to games *on the
  clock*, so a confident-looking single match is still a heuristic. Filling a
  gap on a guess is fair; overwriting good data on one is not.
- **A recording still in flight is not a candidate.** The candidate query
  requires `finished_at IS NOT NULL`. An open row is almost empty, so it
  matches the gap test on every column, and it is the one game match history
  cannot know about, because it has not ended. Without the filter every run
  scans it and reports the game being played as unmatched.
- **A row that knows its own game is not matched on the clock at all.**
  `backfill::resolve_game` uses the `game_id` the row carries where there is
  one, and consults the clock only when there is not. That id was read from
  the gameflow session while the game was running; a clock match is an
  inference drawn afterwards from two timestamps, and letting it override the
  id would be the inference winning. Recovered recordings are what have one:
  the identity survives a killed daemon, while `role`, `patch` and `win` do
  not, so the row needs a pass and already knows what to ask about.

**It also rewrites the gold series**, which is the one thing it recovers that
is not a column on `recordings`. The curve is written by the deferred patch,
which lives only in memory on a bounded retry, so a quit, a crash or an
in-app update inside that window loses it, and nothing else on the row shows
the gap (#137). A candidate is asked for a curve only when it has a `game_id`
*and* no `gold_diff` samples: without the `game_id` test, every custom game
and practice-tool run would sit in the candidate list forever asking to be
retried for a timeline that cannot exist.

### What lives in `settings_kv`

Every key, and which side owns the default. There is no schema and no
migration for a key (a missing key means "use the default"; the one exception
is migration 23, which deleted `theme` when the light theme went) so the **two sides have to
agree**, because either can be the one reading a key the other never wrote.

| Key | Values | Default | Read by |
|---|---|---|---|
| `defaultSort` | `newest` / `oldest` / `longest` / `champion` | `newest` | `src/prefs.ts` |
| `audio_preset` | JSON `AudioPreset` | `Game` | `db::get_audio_preset` |
| `videoQuality` | `smaller` / `standard` / `sharper` | `standard` | `db::get_video_quality`, at each recording's start. Missing, empty or unrecognised is `standard` (5, 8 and 12 Mbps) |
| `captureCheck` | JSON `CaptureCheckReport` | none | `db::get_capture_check`. Written by the daemon only (`capture_check`); the window reads it and never writes it. Unparseable reads as none |
| `cloud.paused` | `true` / `false` | `false` | `db::get_uploads_paused`, by the queue at start and by every `CloudStatus`. Written by the daemon only (`cloud::queue`); the window reads it through `cloud_status` and never writes it. Unrecognised reads as not paused |
| `cloud.policy` | `off` / `pinned` / `ranked` / `everything` | `off` | `db::get_cloud_policy`, by the queue at each settle and pin and by `cloud_get_policy`. Written by the daemon only, through `cloud_set_policy`. Unrecognised reads as `off` |
| `cloud.min_duration_s` | whole seconds | `300` | `db::get_cloud_policy`, as above. Written by the daemon only, through `cloud_set_policy`, which refuses a value over 3600. Unrecognised reads as `300` |
| `cloud.include_custom` | `true` / `false` | `false` | `db::get_cloud_policy`, as above. Written by the daemon only, through `cloud_set_policy`. Unrecognised reads as `false` |
| `cloud.firstUpload.seen` | `1`, absent | absent | `daemon::notify::on_upload_done`, through `core::notice_seen`: an empty or absent value reads as not yet shown. Written by the daemon only; the window never reads or writes it |
| `cloud.storageFull.said` | `1`, empty, absent | absent | `daemon::notify::on_storage_full`, through `core::notice_seen`: an empty or absent value reads as not yet said. Written by the daemon only (`on_storage_full` writes `1`, `on_upload_finished` blanks it); the window never reads or writes it. "Reset one-time notices" does not blank it |
| `capture_backend` | whatever an earlier release stored | none | nothing. Earlier releases chose between two capture backends with it; one is left, and a row still there is ignored |
| `closeAction` | `close-window` / `hide` / `quit` | `close-window` | `core::CloseAction` |
| `notifications` | `on` / `off` | `on` | `core::NotificationPrefs` |
| `notifyRecordingStarted` | `on` / `off` | `off` | `core::NotificationPrefs` |
| `notifyRecordingFinished` | `on` / `off` | `on` | `core::NotificationPrefs` |
| `notifyRecordingFailed` | `on` / `off` | `on` | `core::NotificationPrefs` |
| `notice.closeToTray.seen` | any non-empty string | empty (unseen) | `core::notice_seen` |
| `cloud.api_base` | `https://` or loopback `http://` address with no path, at most 255 characters | `https://api.kagerec.gg` | `cloud::account::api_base_from_prefs`, on every call. An empty or unusable value means the default, except when linking, which refuses an unusable one so a link meant for another server is not made with the default one; a trailing slash is trimmed. A token is stored with the address it was issued by and is sent nowhere else, so changing this means linking again |
| `cloud.display_name` | the account's display name | empty (unset) | `cloud::account`, for showing when the server cannot be asked. The daemon writes it and the window could overwrite it, so it is a cache: nothing decides anything from it, and whether this PC is linked is the credential store's answer alone |

The device token is **not in this table or anywhere in SQLite**. It lives in
Windows Credential Manager ([daemon.md](daemon.md#the-device-account)).

Two conventions worth knowing before adding one:

- **Unrecognised values fall back to the default, never error.** This table is
  shared across versions, so a downgrade will read a value a newer build wrote.
  `CloseAction::from_pref` and `NotificationPrefs::from_prefs` both do this, and
  both have a test for it.
- **An empty value means "unset".** `set_ui_pref` can only write: there is no
  delete command, so blanking a key is how "Reset one-time notices" re-arms
  `notice.closeToTray.seen`. Treating a present-but-empty key as *set* would
  make that button silently do nothing.

### Two settings tables, on purpose

`settings` is seeded and single-row because a missing retention policy would
mean *unbounded disk usage*. `settings_kv` is unseeded because a missing preference
just means "use the default". Same word, opposite failure modes.

### `samples` holds two densities, not one

Kill and CS diffs are sampled live at 1 Hz. **Gold is not a live number at
all**: it comes from the LCU's match timeline after the game, one frame a
minute, and lands as rows of its own with every other metric NULL. The
frontend builds each metric's series by dropping the rows that are NULL for
it, so the two coexist without either knowing about the other, and a game
with no timeline (a custom, a practice game) simply has no gold rows.

Writing it as rows rather than interpolating onto the 1 Hz ones keeps the
frames' own timestamps, and means a recording can carry a gold curve even
when the live poller never came up.

The one gold row that is not a frame is the first: when the recording started
between two frames, as it always does by a fraction of a second, a row at
`video_time_s = 0` is interpolated between them so the curve reaches the left
edge (#292; see `docs/recording-pipeline.md`). Its `video_time_s - game_time_s`
is the alignment offset exactly. `sample_alignment_offset` leaves gold-only
rows out, so a rerun measures the same start whatever was placed here.

Every diff is stored **pre-signed from the recording player's point of
view**, with `our_team` alongside, so the sign convention is auditable in the
data rather than being an unwritten frontend assumption. `our_team` is `NULL`
when the player could not be matched; the UI renders that as team-unknown
rather than risk drawing an inverted line.

## A recording row outlives the process that opened it

A `recordings` row is written **when recording starts**, not when it finishes,
and `finished_at` is what says which of those has happened. NULL means the
recording is still running, or was interrupted and has not been recovered yet.
`list_recordings` hides those rows, so an in-progress recording is not a
library entry and neither is one a killed daemon left behind (#150).

```mermaid
stateDiagram-v2
    [*] --> Open: begin_recording<br/>finished_at = NULL
    Open --> Finished: finalize_recording<br/><small>by id, at finalize</small>
    Open --> Open: finalize_recording fails<br/><small>rolled back, stays hidden</small>
    Open --> Recovered: recover_unfinished<br/><small>daemon startup, file still there</small>
    Open --> [*]: recover_unfinished<br/><small>daemon startup, file gone</small>
    Finished --> [*]: reconcile<br/><small>orphan sweep, file gone</small>
    Recovered --> [*]: reconcile
    note right of Open
        Hidden from the library.
        The audio layout is
        written at the start;
        markers, samples, the
        match summary and the
        scoreboard are written
        here, as the polls
        produce them.
    end note
```

**Why the row exists this early.** Markers used to live in the supervisor's
memory for the whole game and reach SQLite once, at finalize. A daemon killed
mid-game took every one of them with it, and the *next* recording to finish
inherited them, because the Live Client Data API serves the whole game's event
list rather than the events since the last poll. A partial MP4 is playable, and
before this its markers had no equivalent guarantee.

The advantage-curve samples were left behind by that change and fixed after it.
They were never at risk of being attributed to the wrong recording, since each
one is pushed from the poll that produced it, but they still reached SQLite
only at finalize: a recovered recording came back with its markers and a blank
graph. They are now written by the poll that produced them too.

The **match summary** was the third and the worst. Champion, KDA, game mode and
outcome are established by the polls and were held in memory until the
finalize, so a recovered recording came back as a card with no title on it. It
is now written as the polls establish it, through `update_live_summary`, which
is a plain assignment rather than a merge: this is the live client writing the
columns it owns while it still owns them, and it never hands back a field it
once knew.

The **scoreboard** was left out of that write and was the fourth (#200): a
recovered card had a champion and a score but no items, spells or runes,
because `scoreboard_json` was still written only at finalize. It now goes
through `update_live_summary` with the rest, under the same rule: the session
keeps the last poll that carried a player list, so the assignment cannot erase
one. A recovered recording's scoreboard is therefore the one standing when its
footage ends. The resume sweep's `replace_scoreboard` still supersedes it where
the LCU has a document; the backfill's `fill_scoreboard` fills only a NULL and
leaves it alone.

**Five writers, each with its own rule about `finished_at`.** The heading used to say three, and the table has had more than that since `recover_unfinished` landed.

| Writer | Method | `finished_at` |
|---|---|---|
| Supervisor, at start | `begin_recording` | NULL, and upserts on `path` so a leftover row is reclaimed. Writes the audio layout too |
| Supervisor, per poll | `update_live_summary` | untouched: the row stays hidden while it fills in, summary columns, scoreboard and game identity alike |
| Supervisor, at finalize | `finalize_recording` | set, and matched **by id**; in one transaction with the markers, samples and game |
| `reconcile`, importing | `insert_recording` | set from the file's mtime |
| `recover_unfinished` | `recover_recording` | set from the file's mtime. Fills a NULL audio layout from the file's track count, writes the three step states and marks the start check as due, in the same transaction |

**What a finished recording still owes** is written with it, and read by
`settle`. The finalize writes the remux outcome it was handed (`done`,
`failed` or `not_needed`), the trim as `pending` when there are samples and
`not_needed` otherwise, and the summary as `pending` when the game has an id.
Recovery writes the remux outcome of its own repair (`done` when it remuxed or
the file was already faststart, `failed` when the remux failed, there was no
ffmpeg or the file could not be read), the trim as `not_needed` (the start
repair does not cut the video either, so a recovered recording keeps its loading
screen and the player skips to the measured start)
and the summary as `pending` when the row has a game id. Either way the
`recordingSettled` comes from the pass that follows, and a finalize or a
recovery that leaves nothing pending sends none.

The finalize matches by id rather than upserting on `path` because the path a
recording starts with is a prediction (`RecordConfig::expected_output_path`)
and the path it ends with is a fact (`Recorder::stop`). Where the two differ,
an upsert would finish a different row and strand the game's markers on an
unfinished one that nothing ever shows.

The finalize also **deletes and re-inserts** the markers and the samples rather
than appending. Both were resolved during the game against whatever alignment
was known at the time; the ones from before game time first advanced used a 1:1
fallback, and the finalize is where they get the alignment the whole game
proved. See [recording-pipeline.md](recording-pipeline.md), "Timestamp
alignment".

## Adopting a ninja-recorder library

Kage's identifiers differ from ninja-recorder's, so its data folder is new. On
its first start the daemon adopts the library of the same build's old folder:
release from `%APPDATA%\com.ninjarecorder.app`, devtools from
`%APPDATA%\com.ninjarecorder.app.devtools`. Nothing else is read from it.
`db::adopt` does it, before `Db::open`.

**When.** The old folder has a non-empty `library.sqlite3` and Kage has no
database. "No database" is: no file; a zero-byte file (the window's read-only
open creates one when it gets there before the daemon); or a SQLite file with
`user_version` 0 and nothing in `sqlite_master`. Kage's file is opened
read-write, without create, to find out, so that a destination left by a
cut-off write is rolled back to empty and adopted. Anything else, including a
file that cannot be read, is a library and is never overwritten. The decision is
`adopt::decide`, a pure function.

**How.** (1) `VACUUM INTO` copies the old database to `library.sqlite3.adopting`
in Kage's folder, so the copy is consistent whether or not the old app is
running. The old database is opened read-only: with no `-wal` beside it, as an
`immutable=1` URI, which takes no lock and creates no file; with a `-wal` and a
`-shm`, as `mode=ro&readonly_shm=1`, which reads the WAL without writing to
the folder; with a `-wal` and no `-shm`, as `mode=ro`, and **this one case
creates a `-shm` in the old folder**. (2) The copy is checked (`quick_check`)
and migrated. (3) It is written into Kage's `library.sqlite3` with SQLite's
backup API in one transaction, after `decide` has been asked again with fresh
facts. A rename would fail on Windows while the window holds the file open; the
backup works, and the window's connections see the whole library or nothing.
The temporary file is removed whatever happens. Only a completed backup counts:
a busy destination is a failure.

**Failure.** A schema newer than Kage's migrations, an unreadable or corrupt
old file, or a busy destination is a failed adoption: Kage starts with an empty
library and `daemon.log` says why. It is not retried, because the empty library
Kage then creates has a schema. An adoption cut off by a crash is retried, since
Kage's file is still empty. It runs once: afterwards Kage has a library, so
every later start does nothing.

**Where the recordings are.** They are not moved or copied. The adopted rows keep
their absolute paths into the old folder's `recordings\`, and each build's
asset-protocol scope names its own old `recordings/*` so they play. After the
import they are ordinary rows, and act as any other:

- On the start that adopted, recovery runs first. An unfinished row whose file
  is gone is deleted from Kage's library; one whose file another process holds
  open is waited on for up to 10 seconds and left for a later start; any other
  is repaired in place, and a stale remux temp file beside it is removed. Then
  retention runs with the carried-over policy. A recording past the age limit
  or over the size cap is deleted from the old folder.
- Delete, trim and retention act on the file where it is. They can delete or
  rewrite files in the old folder.
- The reconcile's folder scan imports only from Kage's own `recordings\`.
- A new audio stem for an adopted recording goes to Kage's own
  `recordings\audio-tracks\`; the stems ninja-recorder extracted are not reused.
  Deleting an adopted recording, by hand or by retention, removes
  ninja-recorder's stems for it from the old folder and leaves Kage's stems for
  it behind.
- "Open recordings folder" opens Kage's own folder, which does not hold the
  adopted recordings.

**Adopting again by hand after a failure.** With Kage closed, remove Kage's
`library.sqlite3`, `-wal` and `-shm`. Kage's own recordings stay on disk and the
folder scan imports them again, without their markers.

## The copy made before a migration

An update brings its migrations with it, and the version before refuses a
library they have run on. So before the daemon runs any, it copies the library
(`db::backup`, called by `Db::open`). Why a failed copy stops the daemon is
[decision 0034](decisions/0034-failed-copy-stops-the-daemon.md).

**When.** The library has a schema and is behind this build: `user_version` is
above 0 and below the number of migrations. A new library, one that is up to
date and one from a newer version are not copied. One start makes one copy,
however many migrations it runs. An adopted library is already up to date when
`Db::open` sees it.

**Where.** `backups\` in the build's data folder, named by the schema version
the copy holds: `library-v26.sqlite3`.

**How.** `VACUUM INTO` writes `library-v26.sqlite3.part`, which includes the rows
still in the `-wal`. The copy must pass `quick_check`, hold the same schema
version and have the same tables with the same row counts. It is flushed to
disk and only then renamed, replacing an earlier copy of that version. A `.part`
is never a copy; the next start that copies removes it. A rename or removal that
another program's open handle refuses is tried again for about a second and a
half. If anything fails, no migration runs and the daemon does not start
([daemon.md](daemon.md#a-library-that-cannot-be-opened)). The next start tries
again. `daemon.log` records the versions, the path, the size and the time taken.

**How many.** Two: the one just made and the newest other, by the file's
modified time. The rest are deleted only after the migrations have succeeded. One
that cannot be deleted is logged and left.

**What a copy leaves out.** It holds the library's data and nothing else: not the
recordings, the device token (which is in Credential Manager), the logs or the
art cache, and nothing that changed after it was made.

### Restoring a copy

Going back is done by hand:

1. Quit Kage from the tray. If there is no tray icon, the recorder is not
   running, but a window that was closed still has a process holding the library
   open, and its Quit fails because it asks the recorder first: end every Kage
   process in Task Manager.
2. In the data folder, delete `library.sqlite3-wal` and `library.sqlite3-shm` if
   they are there. **This must come first.** SQLite replays an old `-wal` over
   the file put beside it, which undoes the restore without an error.
3. Copy the chosen file from `backups\` over `library.sqlite3`. Copy it, do not
   move it, so that it is still there for a second try.
4. Install the version that was installed before the update, and only then open
   Kage. The newer version would migrate the library again.

## Reconciliation

Runs at app start and on demand via `rescan_recordings`. A file with no row is imported as an unknown recording, and its duration is read from ffmpeg's header output, not ffprobe ([decision 0016](decisions/0016-import-duration-from-ffmpeg.md)); a recording still in flight is skipped by both halves ([decision 0018](decisions/0018-row-before-recording-finishes.md)).

`recover_unfinished` is the other half, and runs at **daemon startup only**.
The two passes cannot be merged: from the database an in-progress recording and
an abandoned one are the same thing, a row with no `finished_at` and a file on
disk, so a pass that finished them on demand would finish the recording the
supervisor was still writing. Startup is the moment when nothing is recording,
which is what makes the question safe to not ask.

Recovery is not optional alongside the start-insert. An abandoned row is hidden
from `list_recordings`, so reconcile's orphan sweep cannot see it, and its file
is skipped by the import pass because `find_by_path` finds the row. Without
recovery an interrupted recording would be **invisible**, which is worse than
the bug that motivated all of this.

Recovery also repairs the file (#233). A killed recording is a fragmented MP4
that never reached the faststart remux a clean stop runs, so it came back
playable but with no scrub bar. `recovery_action` decides from the file's own
boxes, which are the fact where the row's `audio_tracks_json` is a claim (and
NULL on a row an older build began), and the
remux runs before the duration probe so the probe reads the file the library
will play. A failed remux leaves the file as it was, and no failure along
the way stops the row being finished. The one change made without ffmpeg is
cutting off a half-written box that is not an `mdat`: a half `moof` stops
ffmpeg, and a player, opening the file at all, and it carries no media. The
remux is inline at startup, a copy of the whole file, so `daemon.log` records
how long it took.

**A file the own backend wrote is repaired in Rust before any of that**
(#239). `mp4::write::repair` cuts it to its last whole fragment, appends the
`mfra` the killed writer never wrote and fills in the `moov`'s duration, with
no ffmpeg at all, so a machine without one still gets a finished, indexed file
with every track. It understands only the files `mp4::write` makes and refuses
anything else, which is how a recording an earlier release's backend made
falls through to the path above unchanged. The repaired file is then remuxed like any other, as a clean
own-backend stop is, until the review player is shown to seek an `mfra` file
([capture.md](capture.md#the-own-mp4-writer)).
Either rewrite puts the mtime the kill left back afterwards.

**Nothing is rewritten while something still has the file open** (#307). A
capture worker that outlived its daemon went on writing the file recovery was
repairing, which cut live footage off its end and then failed the remux's
replace. Recovery now opens each file exclusively first (`db::in_use`, a
`share_mode(0)` open on Windows) and retries for up to ten seconds; a file
still held after that is left alone, row and all, and counted as
`still_writing`, so the next start recovers it once the writer is gone. Its
file is not imported meanwhile, because its row still exists.

**A remux temp file never outlives its remux.** `remux_faststart` deletes
`<stem>.faststart.tmp` on every failure, the final replace included, and the
folder scan deletes any `*.faststart.tmp` (or the older `*.faststart.tmp.mp4`)
it finds that nothing has open. The scan also runs on demand, and a clean
stop's remux may be writing its temp file right then; that one is open, so it
is left.

```mermaid
flowchart TB
    START["recover_unfinished(db, ffmpeg)<br/><small>daemon startup only</small>"] --> OPEN["unfinished_recordings()<br/><small>finished_at IS NULL</small>"]
    OPEN --> C0{"File still<br/>on disk?"}
    C0 -->|"no"| DROP0["Delete the row<br/><small>nothing to show, nothing to keep</small>"]
    C0 -->|"yes"| BUSY{"Still open elsewhere?<br/><small>exclusive open, retried<br/>for up to 10 s</small>"}
    BUSY -->|"yes"| LATER["Leave the row unfinished<br/><small>a worker the dead daemon left writing;<br/>the next start tries again</small>"]
    BUSY -->|"no"| MTIME["Read the mtime<br/><small>before anything rewrites the file</small>"]
    MTIME --> STALE["Delete a stale *.faststart.tmp beside it<br/><small>a remux the dead daemon never finished</small>"]
    STALE --> OWN{"mp4::write::repair<br/><small>ours? (the own backend's writer)</small>"}
    OWN -->|"yes: torn tail cut,<br/>mfra and mehd written,<br/>mtime put back"| READ
    OWN -->|"not ours (an earlier release's), or<br/>already complete: untouched"| READ
    READ["mp4::summarize<br/><small>top-level boxes only, no ffmpeg</small>"]
    READ --> ACT{"recovery_action"}
    ACT -->|"Remux<br/><small>fragmented, at least<br/>one whole fragment</small>"| CUT{"Kill landed in<br/>a box other<br/>than mdat?"}
    CUT -->|"yes"| TRUNC["Cut the file at that box<br/><small>a half moof stops ffmpeg opening it</small>"]
    CUT -->|"no"| FF{"ffmpeg?"}
    TRUNC --> FF
    FF -->|"yes"| REMUX["recorder::remux::remux_faststart<br/><small>audio track count from the moov;<br/>time taken logged; mtime put back</small>"]
    FF -->|"no"| PROBE0
    REMUX -->|"ok, or failed: original kept,<br/>temp file deleted"| PROBE0
    ACT -->|"Leave<br/><small>complete, unfragmented</small>"| PROBE0
    ACT -->|"Unplayable<br/><small>no whole fragment,<br/>or not an MP4</small>"| PROBE0
    PROBE0["probe::duration_s<br/><small>the session clock died with the daemon</small>"]
    PROBE0 --> LAYOUT{"Row has an<br/>audio layout?"}
    LAYOUT -->|"yes: begin_recording<br/>stored it"| FIN
    LAYOUT -->|"no: an older build<br/>began it"| GUESS["recovered_layout<br/><small>from the moov's audio track count:<br/>the preset's labels if the count matches,<br/>else Everything, Track 2 …; none if no audio<br/>or no whole moov</small>"]
    GUESS --> FIN
    FIN["recover_recording<br/><small>duration_s, size_bytes, finished_at from mtime,<br/>audio layout only where it was NULL,<br/>marks the start check as due.<br/>Markers untouched, champion and KDA stay NULL</small>"]
    DROP0 --> REP0["RecoveryReport<br/><small>recovered, abandoned_removed,<br/>still_writing</small>"]
    FIN --> REP0
    LATER --> REP0
```

```mermaid
flowchart TB
    START["reconcile(db, recordings_dir, ffmpeg)"] --> ROWS["list_recordings()<br/><small>finished rows only; unfinished ones<br/>are recover_unfinished's business</small>"]
    START --> FILES["List *.mp4 / *.mkv in the recordings dir<br/><small>never a remux temp file: *.faststart.tmp,<br/>or *.faststart.tmp.mp4 from older builds</small>"]
    START --> TMPS["List remux temp files<br/><small>*.faststart.tmp, *.faststart.tmp.mp4</small>"]
    TMPS --> C3{"Open elsewhere?<br/><small>a remux still writing it</small>"}
    C3 -->|"no"| SWEEP["Delete it<br/><small>a crash or a failed replace left it</small>"]
    C3 -->|"yes"| LEAVE["Leave it for the remux"]
    ROWS --> C1{"Row's file<br/>still exists?"}
    C1 -->|"no"| DROP["Delete the row<br/><small>user deleted the MP4</small>"]
    C1 -->|"yes"| KEEP["Leave the row alone"]
    FILES --> C2{"File has<br/>a row?"}
    C2 -->|"no"| PROBE["probe::duration_s<br/><small>ffmpeg -i, parse the Duration line;<br/>None on any failure</small>"]
    PROBE --> IMPORT["Insert as an unknown recording<br/><small>started_at from file mtime,<br/>duration_s from the probe,<br/>all match metadata NULL</small>"]
    C2 -->|"yes"| SKIP["Nothing to do<br/><small>includes a recording in flight:<br/>its row exists from the start now</small>"]
    DROP --> REP["ReconcileReport<br/><small>orphans_removed, imported</small>"]
    KEEP --> REP
    IMPORT --> REP
    SKIP --> REP
```

The duration probe runs **only on the import branch**, so a rescan of a folder
whose files all have rows spawns nothing. A first run against a large existing
folder is the case that costs: one ffmpeg per file, and startup reconcile is
inline in `lib.rs`'s `setup`. Every failure (no ffmpeg bundled, an unreadable
file, a file still being written, wording the parser doesn't recognize) leaves
`duration_s` NULL rather than failing the import; see
[decision 0016](decisions/0016-import-duration-from-ffmpeg.md).

Because imported files can be anything the user dropped in the folder, their
displayed names are **not** trusted markup: `src/dom.ts`'s `escapeHtml` /
`escapeAttr` exist for exactly this path.

## Retention

`retention::select_for_deletion` is pure: it takes the row set, the set of
uploaded recording ids, the policy and an injected "now", and returns what would be deleted. That is what makes both
the dry-run preview and the fabricated-clock tests possible.

```mermaid
flowchart TB
    IN["rows + uploaded set + policy + now"] --> AGE{"max_age_days set?"}
    AGE -->|"yes"| OLD["Select every non-pinned row<br/>older than the limit"]
    AGE -->|"no"| SIZE
    OLD --> SIZE{"max_total_bytes set?"}
    SIZE -->|"no"| OUT
    SIZE -->|"yes"| TOT["Total = ALL rows' size_bytes<br/><small>pinned included, they occupy disk</small>"]
    TOT --> UNDER{"Under the cap?"}
    UNDER -->|"yes"| OUT
    UNDER -->|"no"| EVICT["Remove non-pinned rows until under the cap:<br/>uploaded first, oldest first,<br/>then the rest, oldest first"]
    EVICT --> OUT["deletion list"]
    style OUT fill:#ede7f6,stroke:#5e35b1
```

Age is checked first: anything past the age limit goes regardless of how
much room there is, and whether or not it is uploaded. Pinned recordings count
toward usage but are never candidates. "Uploaded" means the recording's
`cloud_uploads` row is `done`, read by `Db::upload_done_ids`; a recorder that
was never linked has none, so its retention is unchanged. The preview and the
dev portal's preview read the same set. A `done` row can be stale: a sync
removes it only when the listing is from the account the row records, so a row
of another account, or one no sync has claimed, is never removed and still
counts as uploaded. That is accepted.

**When it runs:** app start (after reconcile), after every finalize, and
immediately when the policy is changed from the settings view, so a tightened
limit does not wait for the next game.

**Preview before save:** `preview_retention_policy` runs the same pure
function against the unsaved form values, so the settings view can say what
will be deleted before anything is.

**One deliberate asymmetry.** `delete_recording` (user-initiated) and
`enforce` (automatic sweep) share `delete_recording_and_file`, but diverge on
a file that will not delete: the user-initiated path reports the failure and
leaves the row alone, while the sweep logs and drops the row anyway, so an
unattended enforcement cannot stall on one locked file.
