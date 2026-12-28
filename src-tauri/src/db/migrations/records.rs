//! What the migrations are: the checksum of each, and every column with its
//! type.
//!
//! The migration guard (`.factory/stages/migration_guard/guard.mjs`) runs the
//! base commit's copy of this file against the change's `migrations.rs`. So:
//!
//! - it uses only `super::list()`, `super::MIGRATIONS`, `md5` and `rusqlite`,
//!   or the base's copy stops compiling when something else changes;
//! - no other file calls into it, or the change stops compiling while the
//!   base's copy is in place.

use super::{MIGRATIONS, list};
use md5::{Digest, Md5};
use rusqlite::Connection;

// --- checksums ---------------------------------------------------------------

const SAVED: &str = include_str!("checksums.txt");
const FILE: &str = "src-tauri/src/db/migrations/checksums.txt";

/// The saved checksums, in the order of the migrations they belong to.
fn saved_checksums() -> Vec<&'static str> {
    SAVED
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .enumerate()
        .map(|(i, line)| {
            let (number, checksum) = line
                .split_once(' ')
                .unwrap_or_else(|| panic!("{FILE}: not `<number> <checksum>`: {line:?}"));
            assert_eq!(
                number,
                (i + 1).to_string(),
                "{FILE}: the numbers run 1, 2, 3 with no gap or repeat"
            );
            checksum
        })
        .collect()
}

fn current_checksums() -> Vec<String> {
    list()
        .iter()
        .map(|migration| {
            Md5::digest(migration.to_string().as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        })
        .collect()
}

/// The lines of the checksum file for the migrations from position `from`.
fn lines_from(current: &[String], from: usize) -> String {
    current
        .iter()
        .enumerate()
        .skip(from)
        .map(|(i, checksum)| format!("{} {checksum}\n", i + 1))
        .collect()
}

/// What is wrong with `current` against `saved`, or `None` when they agree.
fn problems(saved: &[&str], current: &[String]) -> Option<String> {
    if !saved.is_empty() && !current.iter().any(|c| saved.contains(&c.as_str())) {
        return Some(format!(
            "Every checksum differs, so the likely cause is a `rusqlite_migration` bump that \
             changed how it prints a migration. If `migrations.rs` has no changed SQL, replace \
             the lines of {FILE} in the bump's own change with these, and add the line \
             `owner migrations <reason>` to exceptions.txt beside it. Otherwise restore the \
             migrations.\n{}",
            lines_from(current, 0)
        ));
    }

    let mut missing = Vec::new();
    let mut moved = Vec::new();
    for (i, checksum) in saved.iter().enumerate() {
        if current.get(i).is_some_and(|c| c == checksum) {
            continue;
        }
        match current.iter().position(|c| c == checksum) {
            Some(at) => moved.push(format!("{} is now at position {}", i + 1, at + 1)),
            None => missing.push(i + 1),
        }
    }

    let mut report: Vec<String> = missing
        .iter()
        .map(|n| {
            format!(
                "Migration {n} was changed or removed. Restore it exactly as it was, and append \
                 another migration for the change. (Only a migration not yet on `main` may be \
                 edited, replacing its own line in {FILE}.)"
            )
        })
        .collect();

    if !moved.is_empty() {
        let moved = moved.join(", ");
        if missing.is_empty() {
            let unsaved: Vec<String> = current
                .iter()
                .enumerate()
                .filter(|(_, c)| !saved.contains(&c.as_str()))
                .map(|(i, _)| (i + 1).to_string())
                .collect();
            report.push(format!(
                "Migrations are out of order: {moved}. Restore the order, and put a new \
                 migration last."
            ));
            if !unsaved.is_empty() {
                report.push(format!(
                    "No saved checksum for the migration at position {}.",
                    unsaved.join(", ")
                ));
            }
        } else {
            report.push(format!("Also at another position: {moved}."));
        }
    }

    if report.is_empty() && current.len() > saved.len() {
        report.push(format!(
            "A migration has no saved checksum. Add to {FILE}:\n{}",
            lines_from(current, saved.len())
        ));
    }

    (!report.is_empty()).then(|| report.join("\n"))
}

#[test]
fn every_migration_matches_its_saved_checksum() {
    if let Some(report) = problems(&saved_checksums(), &current_checksums()) {
        panic!("\n{report}");
    }
}

// --- columns -----------------------------------------------------------------

const SCHEMA: &str = include_str!("schema.txt");
const SCHEMA_FILE: &str = "src-tauri/src/db/migrations/schema.txt";

/// Every column after every migration as `table.column TYPE`, tables by name
/// and columns in table order.
fn current_columns() -> Vec<String> {
    let mut conn = Connection::open_in_memory().unwrap();
    MIGRATIONS.0.to_latest(&mut conn).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT m.name || '.' || c.name || ' ' ||
                    CASE c.type WHEN '' THEN 'NONE' ELSE upper(c.type) END
             FROM sqlite_master m, pragma_table_xinfo(m.name) c
             WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
             ORDER BY m.name, c.cid",
        )
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The lines to change so that `saved` says what `current` does, or `None`
/// when it already does.
fn schema_problems(saved: &str, current: &[String]) -> Option<String> {
    let saved: Vec<&str> = saved
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    if saved.iter().copied().eq(current.iter().map(String::as_str)) {
        return None;
    }
    let add: String = current
        .iter()
        .filter(|c| !saved.contains(&c.as_str()))
        .map(|c| format!("add: {c}\n"))
        .collect();
    let remove: String = saved
        .iter()
        .enumerate()
        .filter(|(i, line)| !current.iter().any(|c| c == *line) || saved[..*i].contains(line))
        .map(|(_, line)| format!("remove: {line}\n"))
        .collect();
    if add.is_empty() && remove.is_empty() {
        return Some(format!(
            "{SCHEMA_FILE} is out of order. Its lines should be:\n{}",
            current.join("\n")
        ));
    }
    Some(format!(
        "{SCHEMA_FILE} differs from the migrations. Tables are in name order, columns in \
         table order.\n{add}{remove}"
    ))
}

#[test]
fn schema_txt_lists_every_column() {
    if let Some(report) = schema_problems(SCHEMA, &current_columns()) {
        panic!("\n{report}");
    }
}

#[test]
fn a_difference_in_schema_txt_names_the_lines_to_change() {
    let current = ["a.id INTEGER".to_string(), "a.name BLOB".to_string()];
    assert_eq!(
        schema_problems("# x\na.id INTEGER\na.name BLOB\n", &current),
        None
    );

    let report = schema_problems("a.id INTEGER\na.name TEXT\n", &current).unwrap();
    assert!(report.contains("add: a.name BLOB\n"), "{report}");
    assert!(report.contains("remove: a.name TEXT\n"), "{report}");
    assert!(!report.contains("a.id"), "{report}");

    let report = schema_problems("a.id INTEGER\na.id INTEGER\na.name BLOB\n", &current).unwrap();
    assert!(report.contains("remove: a.id INTEGER\n"), "{report}");

    let report = schema_problems("a.name BLOB\na.id INTEGER\n", &current).unwrap();
    assert!(report.contains("out of order"), "{report}");
}

// --- the guard ---------------------------------------------------------------

/// Prints both lists for the migration guard, which reads them from the test's
/// output. It runs with every other test, so it cannot stop working unseen.
#[test]
fn list_for_the_guard() {
    let checksums = current_checksums();
    let columns = current_columns();
    println!("\nkage-migrations 1");
    for (i, checksum) in checksums.iter().enumerate() {
        println!("checksum {} {checksum}", i + 1);
    }
    for column in &columns {
        println!("column {column}");
    }
    println!("end {} {}", checksums.len(), columns.len());
}
