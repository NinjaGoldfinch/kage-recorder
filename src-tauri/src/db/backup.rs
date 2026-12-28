//! The copy of the library the daemon makes before it migrates it.
//!
//! A version of Kage refuses a library that a newer one has migrated, so going
//! back needs a copy from before. See `docs/data-model.md`, "The copy made
//! before a migration".
//!
//! Whether to copy ([`needs_copy`]) and which copies to delete ([`to_delete`])
//! are pure; the rest reads and writes files.

use super::DbError;
use super::migrations::MIGRATIONS;
use crate::{info, warn};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const PREFIX: &str = "library-v";
const SUFFIX: &str = ".sqlite3";
/// What a copy is called until it is complete and checked.
const PART: &str = ".part";

/// How long to wait before each further try at a file another program holds.
/// A virus scanner opens a new file for a moment.
const RETRY_AFTER: [Duration; 4] = [
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(800),
];

/// Only a library with a schema, and with migrations to run. A new one has
/// nothing to lose, and a newer one is not migrated.
pub fn needs_copy(found: i64, latest: i64) -> bool {
    0 < found && found < latest
}

/// A copy is named by the schema version it holds.
pub fn file_name(version: i64) -> String {
    format!("{PREFIX}{version}{SUFFIX}")
}

/// The version a finished copy holds. `None` for anything [`file_name`] would
/// not have produced, so a `.part` is never taken for a copy.
pub fn parse_name(name: &str) -> Option<i64> {
    let version = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let version: i64 = version.parse().ok()?;
    (version > 0 && file_name(version) == name).then_some(version)
}

/// The versions to delete from `copies` (version and when it was made): all
/// but the one just made and the newest other.
pub fn to_delete(copies: &[(i64, SystemTime)], just_made: i64) -> Vec<i64> {
    let mut others: Vec<(SystemTime, i64)> = copies
        .iter()
        .filter(|(version, _)| *version != just_made)
        .map(|&(version, made)| (made, version))
        .collect();
    others.sort_unstable_by(|a, b| b.cmp(a));
    others
        .into_iter()
        .skip(1)
        .map(|(_, version)| version)
        .collect()
}

/// Where the copies of the library at `db_path` are.
pub fn folder(db_path: &Path) -> PathBuf {
    db_path.with_file_name("backups")
}

/// Copies the library behind `conn` if it has migrations to run, and returns
/// the schema version the copy holds.
///
/// The copy takes its final name only once it is complete, checked and on disk,
/// so one cut off by a crash or a power cut is left as a `.part`.
pub fn before_migrating(conn: &Connection, db_path: &Path) -> Result<Option<i64>, DbError> {
    let latest = MIGRATIONS.1;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !needs_copy(version, latest) {
        return Ok(None);
    }

    let started = Instant::now();
    let folder = folder(db_path);
    let failed = |reason: String| DbError::Copy {
        folder: folder.clone(),
        reason,
    };
    let path = folder.join(file_name(version));
    let part = folder.join(format!("{}{PART}", file_name(version)));
    let part_text = part
        .to_str()
        .ok_or_else(|| failed("the folder's path is not valid Unicode".into()))?;

    std::fs::create_dir_all(&folder).map_err(|e| failed(format!("cannot create it: {e}")))?;
    remove_old_parts(&folder, version).map_err(&failed)?;

    let written = write_copy(conn, part_text, version).and_then(|()| {
        retry_locked(|| std::fs::rename(&part, &path))
            .map_err(|e| failed(format!("cannot name the copy: {e}")))
    });
    if let Err(e) = written {
        if let Err(left) = retry_locked(|| std::fs::remove_file(&part))
            && left.kind() != io::ErrorKind::NotFound
        {
            warn!("db", "could not remove {}: {left}", part.display());
        }
        return Err(match e {
            DbError::Copy { reason, .. } => failed(reason),
            other => other,
        });
    }

    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    info!(
        "db",
        "copied the library before migrating it: the copy holds schema v{version}, this build \
         uses v{latest}, {}, {bytes} bytes, {} ms",
        path.display(),
        started.elapsed().as_millis()
    );
    Ok(Some(version))
}

/// Writes, checks and flushes the copy at `part`.
fn write_copy(conn: &Connection, part: &str, version: i64) -> Result<(), DbError> {
    let failed = |reason: String| DbError::Copy {
        folder: PathBuf::new(),
        reason,
    };
    // `VACUUM INTO` reads what is still in the `-wal`, and its copy is not in
    // WAL mode, so opening it to check it leaves nothing beside it.
    if let Err(e) = conn.execute("VACUUM INTO ?1", [part]) {
        // A damaged library is not a matter of space or permissions.
        return Err(match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => DbError::Sqlite(e),
            _ => failed(format!("cannot write the copy: {e}")),
        });
    }
    check(conn, part, version).map_err(failed)?;
    // Windows flushes only a handle that can write.
    std::fs::OpenOptions::new()
        .write(true)
        .open(part)
        .and_then(|file| file.sync_all())
        .map_err(|e| failed(format!("cannot flush the copy: {e}")))
}

/// The copy is sound and holds what the library holds.
fn check(library: &Connection, part: &str, version: i64) -> Result<(), String> {
    let copy = Connection::open_with_flags(
        part,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("cannot open the copy: {e}"))?;
    let read = |e: rusqlite::Error| format!("cannot check the copy: {e}");
    let sound: String = copy
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(read)?;
    if sound != "ok" {
        return Err(format!("the copy failed its integrity check: {sound}"));
    }
    let held: i64 = copy
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(read)?;
    if held != version {
        return Err(format!("the copy holds schema v{held}, not v{version}"));
    }
    if row_counts(&copy).map_err(read)? != row_counts(library).map_err(read)? {
        return Err("the copy does not hold the same rows as the library".into());
    }
    Ok(())
}

/// Every table and how many rows it has.
fn row_counts(conn: &Connection) -> rusqlite::Result<Vec<(String, i64)>> {
    let names = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    names
        .into_iter()
        .map(|name| {
            let quoted = name.replace('"', "\"\"");
            let count = conn.query_row(&format!("SELECT count(*) FROM \"{quoted}\""), [], |r| {
                r.get(0)
            })?;
            Ok((name, count))
        })
        .collect()
}

/// Removes what earlier cut-off copies left. Fails only if the `.part` about to
/// be written, or its journal, will not go.
fn remove_old_parts(folder: &Path, version: i64) -> Result<(), String> {
    let entries = std::fs::read_dir(folder).map_err(|e| format!("cannot read it: {e}"))?;
    let target = format!("{}{PART}", file_name(version));
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let part = name.strip_suffix("-journal").unwrap_or(name);
        if part.strip_suffix(PART).and_then(parse_name).is_none() {
            continue;
        }
        if let Err(e) = retry_locked(|| std::fs::remove_file(entry.path())) {
            if part == target {
                return Err(format!("cannot remove {name}: {e}"));
            }
            warn!("db", "could not remove {}: {e}", entry.path().display());
        }
    }
    Ok(())
}

/// Whether another program holding the file open could explain the error.
fn is_locked(e: &io::Error) -> bool {
    // 32 and 33 are Windows' sharing and lock violations.
    e.kind() == io::ErrorKind::PermissionDenied
        || (cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)))
}

fn retry_locked(mut op: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for wait in RETRY_AFTER {
        match op() {
            Err(e) if is_locked(&e) => std::thread::sleep(wait),
            done => return done,
        }
    }
    op()
}

/// Deletes the copies [`to_delete`] names. Run after the migrations have
/// succeeded. Nothing here stops the daemon.
pub fn prune(db_path: &Path, just_made: i64) {
    let folder = folder(db_path);
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(e) => {
            warn!("db", "could not read {}: {e}", folder.display());
            return;
        }
    };
    let copies: Vec<(i64, SystemTime)> = entries
        .flatten()
        .filter_map(|entry| {
            let version = parse_name(entry.file_name().to_str()?)?;
            match entry.metadata().and_then(|m| m.modified()) {
                Ok(made) => Some((version, made)),
                Err(e) => {
                    warn!("db", "could not read {}: {e}", entry.path().display());
                    None
                }
            }
        })
        .collect();
    for version in to_delete(&copies, just_made) {
        let path = folder.join(file_name(version));
        match std::fs::remove_file(&path) {
            Ok(()) => info!("db", "removed the older copy {}", path.display()),
            Err(e) => warn!(
                "db",
                "could not remove the older copy {}: {e}",
                path.display()
            ),
        }
    }
}

#[cfg(test)]
mod tests;
