use super::*;
use crate::db::Db;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

/// The version the test libraries start at.
const OLD: i64 = 23;
const ROWS: i64 = 200;

/// A folder of its own, with an apostrophe and a space in its name, as a
/// Windows user name can have.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "kage-backup-o'brien test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn db(&self) -> PathBuf {
        self.0.join("library.sqlite3")
    }

    fn copy(&self, version: i64) -> PathBuf {
        folder(&self.db()).join(file_name(version))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A WAL library at `version` with no rows of its own, and its writer.
fn empty_library(path: &Path, version: i64) -> Connection {
    let mut conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    MIGRATIONS
        .0
        .to_version(&mut conn, version as usize)
        .unwrap();
    conn
}

fn add_rows(conn: &Connection) {
    for i in 0..ROWS {
        conn.execute(
            "INSERT INTO settings_kv (key, value) VALUES (?1, 'x')",
            [format!("test.{i}")],
        )
        .unwrap();
    }
}

fn old_library(path: &Path) {
    add_rows(&empty_library(path, OLD));
}

/// The schema version and the test rows at `path`.
fn holds(path: &Path) -> (i64, i64) {
    let conn = Connection::open(path).unwrap();
    let version = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    let rows = conn
        .query_row(
            "SELECT count(*) FROM settings_kv WHERE key LIKE 'test.%'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    (version, rows)
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// A file that looks like a copy, made `at` seconds from now.
fn dated(path: &Path, at: u64) {
    let file = std::fs::File::create(path).unwrap();
    file.set_modified(SystemTime::now() + Duration::from_secs(at))
        .unwrap();
}

#[test]
fn only_a_library_with_migrations_to_run_needs_a_copy() {
    for (found, needs) in [(0, false), (1, true), (26, true), (27, false), (28, false)] {
        assert_eq!(needs_copy(found, 27), needs, "{found}");
    }
}

#[test]
fn only_the_exact_name_is_a_copy() {
    assert_eq!(parse_name(&file_name(26)), Some(26));
    for name in [
        "library-v26.sqlite3.part",
        "library-v26.sqlite3-journal",
        "library-v026.sqlite3",
        "library-v+26.sqlite3",
        "library-v-1.sqlite3",
        "library-v.sqlite3",
        "library-v26 - Copy.sqlite3",
        "library.sqlite3",
    ] {
        assert_eq!(parse_name(name), None, "{name}");
    }
}

#[test]
fn the_one_just_made_and_the_newest_other_are_kept() {
    let at = |s| UNIX_EPOCH + Duration::from_secs(s);
    assert!(to_delete(&[], 5).is_empty());
    assert!(to_delete(&[(5, at(1)), (4, at(2))], 5).is_empty());
    // By when they were made, not by version.
    assert_eq!(to_delete(&[(3, at(9)), (4, at(2)), (5, at(1))], 5), vec![4]);
    // A tie goes to the higher version.
    assert_eq!(to_delete(&[(2, at(1)), (3, at(1)), (5, at(0))], 5), vec![2]);
}

/// The window holds the library open and the rows are still in the `-wal`.
#[test]
fn the_copy_holds_what_is_still_in_the_wal() {
    let scratch = Scratch::new();
    let db = scratch.db();
    let writer = empty_library(&db, OLD);
    writer
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    add_rows(&writer);
    // Opened before the writer closes: the last connection empties the `-wal`.
    let window = Db::open_read_only(&db).unwrap();
    window.get_ui_prefs().unwrap();
    drop(writer);
    assert!(std::fs::metadata(sibling(&db, "-wal")).unwrap().len() > 0);
    let plain = scratch.0.join("plain.sqlite3");
    std::fs::copy(&db, &plain).unwrap();
    assert!(holds(&plain).1 < ROWS, "a file copy would have been enough");

    let daemon = Connection::open(&db).unwrap();
    let made = before_migrating(&daemon, &db).unwrap().expect("a copy");

    assert_eq!(made, OLD);
    assert_eq!(holds(&scratch.copy(OLD)), (OLD, ROWS));
    assert_eq!(names(&folder(&db)), [file_name(OLD)]);
    drop(window);
}

#[test]
fn one_upgrade_makes_one_copy_and_nothing_else_makes_any() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    assert!(MIGRATIONS.1 > OLD + 1, "several migrations are pending");

    drop(Db::open(&db).unwrap());
    assert_eq!(names(&folder(&db)), [file_name(OLD)]);
    assert_eq!(holds(&db), (MIGRATIONS.1, ROWS));
    drop(Db::open(&db).unwrap());
    assert_eq!(names(&folder(&db)), [file_name(OLD)]);

    let new = Scratch::new();
    drop(Db::open(&new.db()).unwrap());
    assert!(!folder(&new.db()).exists());

    let newer = Scratch::new();
    Connection::open(newer.db())
        .unwrap()
        .pragma_update(None, "user_version", MIGRATIONS.1 + 1)
        .unwrap();
    assert!(matches!(
        Db::open(&newer.db()),
        Err(DbError::SchemaTooNew { .. })
    ));
    assert!(!folder(&newer.db()).exists());
}

#[test]
fn a_copy_that_fails_migrates_nothing_and_the_next_start_tries_again() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    // A file where the folder should be.
    std::fs::write(folder(&db), "in the way").unwrap();

    let error = Db::open(&db).err().expect("no copy, no start");
    assert!(
        matches!(&error, DbError::Copy { folder: f, .. } if *f == folder(&db)),
        "{error}"
    );
    assert_eq!(holds(&db), (OLD, ROWS));

    std::fs::remove_file(folder(&db)).unwrap();
    drop(Db::open(&db).unwrap());
    assert_eq!(holds(&scratch.copy(OLD)), (OLD, ROWS));
}

/// Overwrites the first page of `table` in the closed library at `path`.
fn damage(path: &Path, table: &str) {
    let (page, size): (i64, i64) = {
        let conn = Connection::open(path).unwrap();
        let page = conn
            .query_row(
                "SELECT rootpage FROM sqlite_master WHERE name = ?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        let size = conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .unwrap();
        (page, size)
    };
    let mut bytes = std::fs::read(path).unwrap();
    let (page, size) = (page as usize, size as usize);
    bytes[(page - 1) * size..page * size].fill(0xAB);
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_copy_that_differs_from_the_library_is_refused() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    let library = Connection::open(&db).unwrap();
    let copy = scratch.0.join("copy.sqlite3");
    let text = copy.to_str().unwrap();
    let fresh = || {
        let _ = std::fs::remove_file(&copy);
        library.execute("VACUUM INTO ?1", [text]).unwrap();
    };
    let refusal = || check(&library, text, OLD).unwrap_err();
    let change = |sql: &str| Connection::open(&copy).unwrap().execute_batch(sql).unwrap();

    fresh();
    check(&library, text, OLD).unwrap();

    change("DELETE FROM settings_kv WHERE key = 'test.0'");
    assert!(refusal().contains("same rows"), "{}", refusal());

    fresh();
    change("PRAGMA user_version = 22");
    assert!(refusal().contains("schema v22"), "{}", refusal());

    fresh();
    damage(&copy, "settings_kv");
    refusal();
}

#[test]
fn a_copy_the_check_refuses_never_takes_the_final_name() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    std::fs::create_dir_all(folder(&db)).unwrap();
    std::fs::write(scratch.copy(OLD), "an earlier copy").unwrap();
    let daemon = Connection::open(&db).unwrap();
    // A temporary table hides the real one from this connection's row count,
    // and `VACUUM INTO` does not copy it: the two counts differ.
    daemon
        .execute_batch("CREATE TEMP TABLE settings_kv (key TEXT, value TEXT)")
        .unwrap();

    let error = before_migrating(&daemon, &db).unwrap_err();

    assert!(
        matches!(&error, DbError::Copy { folder: f, reason }
            if *f == folder(&db) && reason.contains("same rows")),
        "{error}"
    );
    assert_eq!(names(&folder(&db)), [file_name(OLD)]);
    assert_eq!(
        std::fs::read_to_string(scratch.copy(OLD)).unwrap(),
        "an earlier copy"
    );
}

/// Freeing space would not help, so it is not reported as a failed copy.
#[test]
fn a_damaged_library_is_not_reported_as_a_failed_copy() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    damage(&db, "settings_kv");

    let daemon = Connection::open(&db).unwrap();
    let error = before_migrating(&daemon, &db).unwrap_err();

    assert!(matches!(error, DbError::Sqlite(_)), "{error}");
    assert!(names(&folder(&db)).is_empty());
}

#[test]
fn a_part_that_will_not_go_fails_the_copy() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    // A directory cannot be removed as a file.
    let part = folder(&db).join(format!("{}{PART}", file_name(OLD)));
    std::fs::create_dir_all(&part).unwrap();

    let daemon = Connection::open(&db).unwrap();
    let error = before_migrating(&daemon, &db).unwrap_err();

    assert!(
        matches!(&error, DbError::Copy { reason, .. } if reason.starts_with("cannot remove")),
        "{error}"
    );
}

#[test]
fn a_cut_off_copy_is_replaced_and_so_is_an_earlier_one_of_its_version() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    let dir = folder(&db);
    std::fs::create_dir_all(&dir).unwrap();
    for left in [
        "library-v23.sqlite3.part",
        "library-v23.sqlite3.part-journal",
        "library-v9.sqlite3.part",
        "notes.part",
    ] {
        std::fs::write(dir.join(left), "garbage").unwrap();
    }
    std::fs::write(scratch.copy(OLD), "an earlier copy").unwrap();

    let conn = Connection::open(&db).unwrap();
    before_migrating(&conn, &db).unwrap().expect("a copy");

    assert_eq!(holds(&scratch.copy(OLD)), (OLD, ROWS));
    assert_eq!(names(&dir), [file_name(OLD), "notes.part".to_string()]);
}

#[test]
fn a_failed_migration_keeps_the_new_copy_and_deletes_none() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    // Migration 27 adds this column, so it fails.
    Connection::open(&db)
        .unwrap()
        .execute_batch("ALTER TABLE recordings ADD COLUMN start_checked INTEGER")
        .unwrap();
    std::fs::create_dir_all(folder(&db)).unwrap();
    dated(&scratch.copy(1), 0);
    dated(&scratch.copy(2), 0);

    assert!(matches!(Db::open(&db), Err(DbError::Migration(_))));

    assert_eq!(holds(&db), (OLD, ROWS));
    assert_eq!(holds(&scratch.copy(OLD)), (OLD, ROWS));
    assert!(scratch.copy(1).exists() && scratch.copy(2).exists());
}

#[test]
fn two_copies_are_left_and_one_that_cannot_be_deleted_stops_nothing() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    std::fs::create_dir_all(folder(&db)).unwrap();
    // A directory cannot be removed as a file. It is older than the files.
    std::fs::create_dir(scratch.copy(1)).unwrap();
    dated(&scratch.copy(2), 100);
    dated(&scratch.copy(3), 200);

    drop(Db::open(&db).unwrap());

    assert_eq!(
        names(&folder(&db)),
        [file_name(1), file_name(OLD), file_name(3)]
    );
}

#[test]
fn a_restored_copy_opens_as_it_was_and_upgrades_again() {
    let scratch = Scratch::new();
    let db = scratch.db();
    old_library(&db);
    drop(Db::open(&db).unwrap());

    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(sibling(&db, suffix));
    }
    std::fs::copy(scratch.copy(OLD), &db).unwrap();
    assert_eq!(holds(&db), (OLD, ROWS));

    drop(Db::open(&db).unwrap());
    assert_eq!(holds(&db), (MIGRATIONS.1, ROWS));
    assert!(scratch.copy(OLD).exists());
}

#[test]
fn only_a_held_file_is_tried_again() {
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    let mut tries = 0;
    retry_locked(|| {
        tries += 1;
        if tries < 3 { Err(denied()) } else { Ok(()) }
    })
    .unwrap();
    assert_eq!(tries, 3);

    let mut tries = 0;
    let gone = retry_locked(|| {
        tries += 1;
        Err(io::Error::from(io::ErrorKind::NotFound))
    });
    assert!(gone.is_err());
    assert_eq!(tries, 1);
}
