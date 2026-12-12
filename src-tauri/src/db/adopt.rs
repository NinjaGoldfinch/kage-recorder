//! Adopting a ninja-recorder library on this build's first start.
//!
//! The recordings are not touched: the copied rows keep their absolute paths
//! into the old folder. See `docs/data-model.md`, "Adopting a ninja-recorder
//! library".
//!
//! The decision is pure ([`decide`]); everything that reads a file is in
//! [`adopt_on_first_start`] and the functions it calls.

use super::{Db, DbError};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What Kage's own library file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KageLibrary {
    /// No file.
    Absent,
    /// A zero-byte file, or a SQLite file with no schema: what the window's
    /// read-only open leaves behind when it gets there before the daemon.
    Empty,
    /// Anything else, including a file that cannot be read.
    Present,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Adopt,
    Nothing,
}

/// Adopt only when there is something to adopt and nothing to lose.
pub fn decide(old_library_exists: bool, kage: KageLibrary) -> Decision {
    match (old_library_exists, kage) {
        (true, KageLibrary::Absent | KageLibrary::Empty) => Decision::Adopt,
        _ => Decision::Nothing,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    Adopted { recordings: i64 },
    Failed(String),
}

/// How the old database is read, chosen from the files beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceRead {
    /// No `-wal`: the main file holds everything, and SQLite takes no lock
    /// and creates no file.
    Immutable,
    /// A `-wal` and a `-shm`: read the WAL through the `-shm` without writing it.
    ReadOnlyShm,
    /// A `-wal` and no `-shm`: SQLite must create the `-shm` to read the WAL.
    ReadOnly,
}

impl SourceRead {
    fn of(old_db: &Path) -> Self {
        let wal = sibling(old_db, "-wal").exists();
        let shm = sibling(old_db, "-shm").exists();
        match (wal, shm) {
            (false, _) => Self::Immutable,
            (true, true) => Self::ReadOnlyShm,
            (true, false) => Self::ReadOnly,
        }
    }

    fn query(self) -> &'static str {
        match self {
            Self::Immutable => "?immutable=1",
            Self::ReadOnlyShm => "?mode=ro&readonly_shm=1",
            Self::ReadOnly => "?mode=ro",
        }
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// A SQLite URI for `path`: slashes forward, a drive letter behind three
/// slashes, every byte but ASCII letters, digits and `-._~/:` percent-encoded.
fn source_uri(path: &str, read: SourceRead) -> String {
    let path = path.replace('\\', "/");
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let prefix = if drive {
        "file:///"
    } else if path.starts_with('/') {
        "file://"
    } else {
        "file:"
    };
    let mut uri = String::from(prefix);
    for &b in bytes {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri.push_str(read.query());
    uri
}

fn old_library_exists(old_db: &Path) -> bool {
    std::fs::metadata(old_db).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// What Kage's library file is. Opened read-write without `CREATE`, so that a
/// destination left by a cut-off write (pages plus a hot `-journal`) is rolled
/// back to what it was; a read-only open would refuse it and call it a library.
fn inspect_kage(path: &Path) -> KageLibrary {
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return KageLibrary::Absent,
        Err(_) => return KageLibrary::Present,
    };
    if len == 0 {
        return KageLibrary::Empty;
    }
    let schema = || -> rusqlite::Result<(i64, i64)> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_millis(500))?;
        let version = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let objects = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
        Ok((version, objects))
    };
    match schema() {
        Ok((0, 0)) => KageLibrary::Empty,
        _ => KageLibrary::Present,
    }
}

/// Copy the old database into `temp` with `VACUUM INTO`, without writing to
/// the old folder.
fn copy_old(old_db: &Path, temp: &Path) -> Result<(), String> {
    let uri = source_uri(&old_db.to_string_lossy(), SourceRead::of(old_db));
    let conn = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("cannot open the old library: {e}"))?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    conn.execute("VACUUM INTO ?1", [temp.to_string_lossy().as_ref()])
        .map_err(|e| format!("cannot copy the old library: {e}"))?;
    Ok(())
}

/// Check and migrate the copy. Returns the number of finished recordings.
fn migrate(temp: &Path) -> Result<i64, String> {
    let mut conn = Connection::open(temp).map_err(|e| e.to_string())?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(|e| format!("the copy failed its integrity check: {e}"))?;
    if check != "ok" {
        return Err(format!("the copy failed its integrity check: {check}"));
    }
    Db::init(&mut conn).map_err(|e: DbError| e.to_string())?;
    conn.query_row(
        "SELECT count(*) FROM recordings WHERE finished_at IS NOT NULL",
        [],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

/// Write the migrated copy into Kage's file in one transaction.
fn place(temp: &Path, kage_db: &Path, old_db: &Path, busy: Duration) -> Result<(), String> {
    // The second look is the same rule on fresh facts.
    if decide(old_library_exists(old_db), inspect_kage(kage_db)) != Decision::Adopt {
        return Err("Kage's library changed while the old one was being copied".into());
    }
    let mut dest = Connection::open(kage_db).map_err(|e| e.to_string())?;
    dest.busy_timeout(busy).map_err(|e| e.to_string())?;
    let src = Connection::open_with_flags(temp, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let backup = Backup::new(&src, &mut dest).map_err(|e| e.to_string())?;
    match backup.step(-1) {
        Ok(StepResult::Done) => Ok(()),
        Ok(other) => Err(format!("could not write Kage's library: {other:?}")),
        Err(e) => Err(format!("could not write Kage's library: {e}")),
    }
}

/// Adopt `old_db` into `kage_db` when Kage has no library yet.
pub fn adopt_on_first_start(kage_db: &Path, old_db: Option<&Path>) -> Outcome {
    adopt_with(kage_db, old_db, Duration::from_secs(5))
}

fn adopt_with(kage_db: &Path, old_db: Option<&Path>, busy: Duration) -> Outcome {
    let Some(old_db) = old_db else {
        return Outcome::Nothing;
    };
    if decide(old_library_exists(old_db), inspect_kage(kage_db)) != Decision::Adopt {
        return Outcome::Nothing;
    }
    let temp = sibling(kage_db, ".adopting");
    let journal = sibling(&temp, "-journal");
    let remove_temp = || {
        let _ = std::fs::remove_file(&temp);
        let _ = std::fs::remove_file(&journal);
    };
    remove_temp();
    let result = copy_old(old_db, &temp)
        .and_then(|()| migrate(&temp))
        .and_then(|recordings| place(&temp, kage_db, old_db, busy).map(|()| recordings));
    remove_temp();
    match result {
        Ok(recordings) => Outcome::Adopted { recordings },
        Err(reason) => Outcome::Failed(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{MIGRATIONS, NewMarker, NewRecording, RetentionPolicy};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn scratch_dir(prefix: &str) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "kage-{prefix}-{}-{nanos:x}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Every file in `dir` with its bytes: the file list and the contents.
    fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect()
    }

    fn latest() -> i64 {
        MIGRATIONS.1
    }

    fn user_version(path: &Path) -> i64 {
        Connection::open(path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    fn fill(db: &Db, path: &str) {
        let id = db
            .insert_recording(&NewRecording {
                path: path.into(),
                started_at: 1_000,
                size_bytes: 5,
                finished_at: Some(2_000),
                ..Default::default()
            })
            .unwrap();
        db.insert_markers(
            id,
            &[NewMarker {
                game_time_s: 10.0,
                video_time_s: 15.0,
                kind: "kill".into(),
                payload_json: "{}".into(),
            }],
        )
        .unwrap();
    }

    /// An old library with a recording, a marker, a policy and two settings.
    fn old_library(dir: &Path) -> Db {
        let db = Db::open(&dir.join("library.sqlite3")).unwrap();
        fill(&db, "C:/old/recordings/a.mp4");
        db.set_retention_policy(&RetentionPolicy {
            max_total_bytes: Some(123),
            max_age_days: Some(9),
        })
        .unwrap();
        db.set_ui_pref("theme", "dark").unwrap();
        db.set_ui_pref("capture_backend", "libobs").unwrap();
        db
    }

    fn assert_adopted(kage_db: &Path) {
        let db = Db::open(kage_db).unwrap();
        let rows = db.list_recordings().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, "C:/old/recordings/a.mp4");
        assert_eq!(db.get_markers(rows[0].id).unwrap().len(), 1);
        assert_eq!(
            db.get_retention_policy().unwrap(),
            RetentionPolicy {
                max_total_bytes: Some(123),
                max_age_days: Some(9)
            }
        );
        let prefs = db.get_ui_prefs().unwrap();
        assert_eq!(prefs.get("theme").map(String::as_str), Some("dark"));
        assert_eq!(
            prefs.get("capture_backend").map(String::as_str),
            Some("libobs")
        );
        drop(db);
        assert_eq!(user_version(kage_db), latest());
    }

    #[test]
    fn decide_adopts_only_an_old_library_and_no_kage_library() {
        use KageLibrary::*;
        let table = [
            (true, Absent, Decision::Adopt),
            (true, Empty, Decision::Adopt),
            (true, Present, Decision::Nothing),
            (false, Absent, Decision::Nothing),
            (false, Empty, Decision::Nothing),
            (false, Present, Decision::Nothing),
        ];
        for (old, kage, want) in table {
            assert_eq!(decide(old, kage), want, "old={old} kage={kage:?}");
        }
    }

    #[test]
    fn the_source_uri_is_escaped_and_picks_the_read_mode() {
        assert_eq!(
            source_uri(
                r"C:\Users\Jo Bloggs\AppData\Roaming\com.x\library.sqlite3",
                SourceRead::Immutable
            ),
            "file:///C:/Users/Jo%20Bloggs/AppData/Roaming/com.x/library.sqlite3?immutable=1"
        );
        assert_eq!(
            source_uri(r"C:\a?b#c%d\é.db", SourceRead::ReadOnly),
            "file:///C:/a%3Fb%23c%25d/%C3%A9.db?mode=ro"
        );
        assert_eq!(
            source_uri(
                "/home/jo/.local/share/x y/library.sqlite3",
                SourceRead::ReadOnlyShm
            ),
            "file:///home/jo/.local/share/x%20y/library.sqlite3?mode=ro&readonly_shm=1"
        );
        assert_eq!(
            source_uri("/home/jo/lib.db", SourceRead::Immutable),
            "file:///home/jo/lib.db?immutable=1"
        );
    }

    #[test]
    fn a_closed_old_library_is_adopted_and_its_folder_is_unchanged() {
        let old = scratch_dir("adopt-old");
        let kage = scratch_dir("adopt-kage");
        drop(old_library(&old));
        let before = snapshot(&old);

        let kage_db = kage.join("library.sqlite3");
        let outcome = adopt_on_first_start(&kage_db, Some(&old.join("library.sqlite3")));
        assert_eq!(outcome, Outcome::Adopted { recordings: 1 });

        assert_eq!(snapshot(&old), before, "no file changed, none was created");
        assert!(
            !before
                .keys()
                .any(|n| n.ends_with("-wal") || n.ends_with("-shm"))
        );
        assert!(!kage.join("library.sqlite3.adopting").exists());
        assert_adopted(&kage_db);
    }

    #[test]
    fn a_second_run_does_nothing() {
        let old = scratch_dir("adopt-old");
        let kage = scratch_dir("adopt-kage");
        drop(old_library(&old));
        let old_db = old.join("library.sqlite3");
        let kage_db = kage.join("library.sqlite3");
        assert!(matches!(
            adopt_on_first_start(&kage_db, Some(&old_db)),
            Outcome::Adopted { .. }
        ));
        drop(Db::open(&kage_db).unwrap());
        let before = snapshot(&kage);

        assert_eq!(
            adopt_on_first_start(&kage_db, Some(&old_db)),
            Outcome::Nothing
        );
        assert_eq!(snapshot(&kage), before);
    }

    #[test]
    fn an_old_library_in_use_is_read_with_its_wal_and_left_unchanged() {
        let old = scratch_dir("adopt-old");
        let kage = scratch_dir("adopt-kage");
        let open = old_library(&old);
        fill(&open, "C:/old/recordings/b.mp4");
        assert!(old.join("library.sqlite3-wal").exists());
        let main = std::fs::read(old.join("library.sqlite3")).unwrap();
        let wal = std::fs::read(old.join("library.sqlite3-wal")).unwrap();

        let kage_db = kage.join("library.sqlite3");
        let outcome = adopt_on_first_start(&kage_db, Some(&old.join("library.sqlite3")));
        assert_eq!(outcome, Outcome::Adopted { recordings: 2 });

        assert_eq!(std::fs::read(old.join("library.sqlite3")).unwrap(), main);
        assert_eq!(std::fs::read(old.join("library.sqlite3-wal")).unwrap(), wal);
        drop(open);
    }

    /// The state a killed ninja-recorder leaves: main file, `-wal` and `-shm`,
    /// with a row only in the WAL.
    #[test]
    fn a_killed_old_apps_files_are_read_without_writing_to_the_folder() {
        let live = scratch_dir("adopt-live");
        let old = scratch_dir("adopt-killed");
        let kage = scratch_dir("adopt-kage");
        let open = old_library(&live);
        fill(&open, "C:/old/recordings/b.mp4");
        for name in [
            "library.sqlite3",
            "library.sqlite3-wal",
            "library.sqlite3-shm",
        ] {
            std::fs::copy(live.join(name), old.join(name)).unwrap();
        }
        let before = snapshot(&old);
        assert_eq!(before.len(), 3);

        let kage_db = kage.join("library.sqlite3");
        let outcome = adopt_on_first_start(&kage_db, Some(&old.join("library.sqlite3")));
        assert_eq!(outcome, Outcome::Adopted { recordings: 2 });
        assert_eq!(snapshot(&old), before);
        drop(open);
    }

    #[test]
    fn a_newer_old_schema_fails_and_leaves_an_empty_library() {
        let old = scratch_dir("adopt-old");
        let kage = scratch_dir("adopt-kage");
        drop(old_library(&old));
        let old_db = old.join("library.sqlite3");
        Connection::open(&old_db)
            .unwrap()
            .pragma_update(None, "user_version", latest() + 1)
            .unwrap();

        let kage_db = kage.join("library.sqlite3");
        assert!(matches!(
            adopt_on_first_start(&kage_db, Some(&old_db)),
            Outcome::Failed(_)
        ));
        assert!(matches!(
            inspect_kage(&kage_db),
            KageLibrary::Absent | KageLibrary::Empty
        ));
        assert!(!kage.join("library.sqlite3.adopting").exists());
        assert!(
            Db::open(&kage_db)
                .unwrap()
                .list_recordings()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn an_old_file_of_garbage_fails_and_leaves_an_empty_library() {
        let old = scratch_dir("adopt-old");
        let kage = scratch_dir("adopt-kage");
        let old_db = old.join("library.sqlite3");
        std::fs::write(&old_db, vec![0x5Au8; 4096]).unwrap();

        let kage_db = kage.join("library.sqlite3");
        assert!(matches!(
            adopt_on_first_start(&kage_db, Some(&old_db)),
            Outcome::Failed(_)
        ));
        assert!(matches!(
            inspect_kage(&kage_db),
            KageLibrary::Absent | KageLibrary::Empty
        ));
        assert!(!kage.join("library.sqlite3.adopting").exists());
        assert!(
            Db::open(&kage_db)
                .unwrap()
                .list_recordings()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn an_existing_kage_library_is_never_overwritten() {
        let old = scratch_dir("adopt-old");
        let kage = scratch_dir("adopt-kage");
        drop(old_library(&old));
        let kage_db = kage.join("library.sqlite3");
        drop(Db::open(&kage_db).unwrap());
        let before = snapshot(&kage);

        let outcome = adopt_on_first_start(&kage_db, Some(&old.join("library.sqlite3")));
        assert_eq!(outcome, Outcome::Nothing);
        assert_eq!(snapshot(&kage), before);
    }

    #[test]
    fn without_an_old_library_nothing_happens() {
        let kage = scratch_dir("adopt-kage");
        let missing = kage.join("nowhere").join("library.sqlite3");
        let kage_db = kage.join("library.sqlite3");
        assert_eq!(adopt_on_first_start(&kage_db, None), Outcome::Nothing);
        assert_eq!(
            adopt_on_first_start(&kage_db, Some(&missing)),
            Outcome::Nothing
        );
        assert!(!kage_db.exists());
    }

    #[test]
    fn adoption_lands_while_the_window_holds_the_empty_file() {
        let old = scratch_dir("adopt-old");
        let kage = scratch_dir("adopt-kage");
        drop(old_library(&old));
        let kage_db = kage.join("library.sqlite3");
        let window = Db::open_read_only(&kage_db).unwrap();
        assert_eq!(inspect_kage(&kage_db), KageLibrary::Empty);

        let outcome = adopt_on_first_start(&kage_db, Some(&old.join("library.sqlite3")));
        assert_eq!(outcome, Outcome::Adopted { recordings: 1 });
        let rows = window.list_recordings().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, "C:/old/recordings/a.mp4");
    }

    #[test]
    fn a_busy_destination_fails_and_stays_empty() {
        let old = scratch_dir("adopt-old");
        let kage = scratch_dir("adopt-kage");
        drop(old_library(&old));
        let kage_db = kage.join("library.sqlite3");
        drop(Db::open_read_only(&kage_db).unwrap());

        let reader = Connection::open(&kage_db).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let _: i64 = reader
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
            .unwrap();

        let outcome = adopt_with(
            &kage_db,
            Some(&old.join("library.sqlite3")),
            Duration::from_millis(50),
        );
        assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
        drop(reader);
        assert_eq!(inspect_kage(&kage_db), KageLibrary::Empty);
        assert_eq!(std::fs::metadata(&kage_db).unwrap().len(), 0);
        assert!(!kage.join("library.sqlite3.adopting").exists());
    }

    /// A destination left by a write that was cut off: pages in the main file
    /// and a hot `-journal`. Opened read-write it rolls back to empty.
    #[test]
    fn a_cut_off_write_to_kages_file_is_rolled_back_and_adopted() {
        let old = scratch_dir("adopt-old");
        let work = scratch_dir("adopt-work");
        let kage = scratch_dir("adopt-kage");
        drop(old_library(&old));

        let work_db = work.join("library.sqlite3");
        let conn = Connection::open(&work_db).unwrap();
        conn.execute_batch("PRAGMA cache_size = 1; BEGIN; CREATE TABLE t (x BLOB);")
            .unwrap();
        for _ in 0..64 {
            conn.execute("INSERT INTO t VALUES (zeroblob(8192))", [])
                .unwrap();
        }
        let kage_db = kage.join("library.sqlite3");
        std::fs::copy(&work_db, &kage_db).unwrap();
        std::fs::copy(
            work.join("library.sqlite3-journal"),
            kage.join("library.sqlite3-journal"),
        )
        .unwrap();
        drop(conn);
        assert!(std::fs::metadata(&kage_db).unwrap().len() > 0);

        assert_eq!(inspect_kage(&kage_db), KageLibrary::Empty);
        let outcome = adopt_on_first_start(&kage_db, Some(&old.join("library.sqlite3")));
        assert_eq!(outcome, Outcome::Adopted { recordings: 1 });
        assert_adopted(&kage_db);
    }
}
