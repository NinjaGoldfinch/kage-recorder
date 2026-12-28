//! SQLite-backed VOD library. The schema is the list in `migrations`; the
//! queries are grouped by what they store, each group a module holding an
//! `impl Db` block and its row types, which are re-exported here.
//!
//! MP4s on disk are the source of truth for video; these rows are
//! metadata. `reconcile` (submodule) is what keeps the two in sync when a
//! user touches the recordings folder directly.

pub mod adopt;
pub mod backup;
mod cloud;
pub mod documents;
pub mod finalize;
mod in_use;
mod markers_samples;
mod migrations;
pub mod pool;
pub mod reconcile;
mod recordings;
mod retention;
pub mod review;
pub mod review_import;
mod settings;
mod settle_states;
pub mod start_repair;
#[cfg(test)]
mod tests;

pub use cloud::{
    Adopted, AdoptionRow, Enqueue, Enqueued, HeldRow, QueueRow, UploadPart, UploadReason,
    UploadRow, UploadState, VodVisibility,
};
pub use markers_samples::{MarkerRow, NewMarker, NewSample, SampleRow};
pub use recordings::{LiveMatch, MatchMetadata, NewRecording, RecordingRow};
pub use retention::RetentionPolicy;
pub use settings::read_ui_prefs;
pub use settle_states::SettleRow;

use migrations::MIGRATIONS;
use rusqlite::Connection;
use std::path::Path;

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
    /// The library could not be copied before migrating it, so nothing was
    /// migrated. See [`backup`].
    #[error("cannot copy the library into {}: {reason}", folder.display())]
    Copy {
        folder: std::path::PathBuf,
        reason: String,
    },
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

pub struct Db {
    pool: pool::Pool,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        Ok(Self {
            pool: pool::Pool::open(path, |conn| {
                // Here and not in `init`, which adoption runs on a temporary
                // file and many tests run on a throwaway one.
                let copy = backup::before_migrating(conn, path)?;
                Self::init(conn)?;
                if let Some(copy) = copy {
                    backup::prune(path, copy);
                }
                Ok(())
            })?,
        })
    }

    /// The same library, opened by a process that must not write to it.
    ///
    /// The UI's connection since WS3.4: it reads the library directly and
    /// forwards everything else to the daemon, which owns every write and every
    /// migration. See `pool::Pool::open_read_only` for why the writer is handed
    /// out as a `query_only` connection rather than withheld.
    pub fn open_read_only(path: &Path) -> Result<Self, DbError> {
        Ok(Self {
            pool: pool::Pool::open_read_only(path)?,
        })
    }

    /// `pub(crate)` rather than private: other modules' tests (e.g.
    /// `state_machine::supervisor`) need this too, but it must never be
    /// reachable outside `#[cfg(test)]` builds.
    #[cfg(test)]
    pub(crate) fn open_temporary() -> Result<Self, DbError> {
        Ok(Self {
            pool: pool::Pool::open_temporary(Self::init)?,
        })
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
}
