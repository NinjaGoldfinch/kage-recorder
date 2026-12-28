//! Why a daemon could not open the library, as far as a person is concerned.
//!
//! The daemon exits with a code for each reason, which the window that started
//! it reads (`spawn`). The words are here once, for the daemon's notification
//! and the window's strip.

use std::io;
use std::path::Path;

use crate::core::{NotificationPrefs, NotifyKind};
use crate::db::DbError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LibraryProblem {
    #[error("the library could not be copied before updating it")]
    CopyFailed,
    #[error("the library could not be updated")]
    MigrationFailed,
    #[error("the library is from a newer version")]
    Newer,
    #[error("the library could not be opened")]
    Unreadable,
}

/// What a person reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub title: &'static str,
    pub body: String,
}

impl LibraryProblem {
    pub const ALL: [Self; 4] = [
        Self::CopyFailed,
        Self::MigrationFailed,
        Self::Newer,
        Self::Unreadable,
    ];

    pub fn of(error: &DbError) -> Self {
        match error {
            DbError::Copy { .. } => Self::CopyFailed,
            DbError::Migration(_) => Self::MigrationFailed,
            DbError::SchemaTooNew { .. } => Self::Newer,
            _ => Self::Unreadable,
        }
    }

    /// 0 to 3 are taken: a clean end, the window's own two failures and every
    /// other daemon failure.
    pub fn exit_code(self) -> i32 {
        match self {
            Self::CopyFailed => 4,
            Self::MigrationFailed => 5,
            Self::Newer => 6,
            Self::Unreadable => 7,
        }
    }

    pub fn from_exit_code(code: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.exit_code() == code)
    }

    /// The problem an error from `spawn::connect_or_start` carries, if it does.
    pub fn carried(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref::<Self>().copied()
    }

    /// What to do comes before the path: a notification may cut long text.
    pub fn message(self, copies: &Path, daemon_log: &Path) -> Message {
        let copies = copies.display();
        let log = daemon_log.display();
        let body = match self {
            Self::CopyFailed => format!(
                "Kage could not copy your library before updating it, so it did not start. \
                 Your library is unchanged. Free some space, or check that this folder can \
                 be written to, then open Kage again: {copies}"
            ),
            Self::MigrationFailed => format!(
                "Kage could not update your library, so it did not start. Your library is \
                 unchanged. Free some space and open Kage again. If that does not help, \
                 install the version you had before, or a newer one. The reason is in {log}"
            ),
            Self::Newer => format!(
                "Your library was made by a newer version of Kage. Install the newer \
                 version, or restore a copy of the library, if there is one, from {copies}"
            ),
            Self::Unreadable => format!(
                "Kage could not open your library. Restart this PC and open Kage again. If \
                 that does not help, restore a copy of the library, if there is one, from \
                 {copies}. The reason is in {log}"
            ),
        };
        Message {
            title: "Kage is not recording",
            body,
        }
    }

    /// Whether the daemon notifies, given what the window that started it has
    /// already told the person.
    pub fn should_notify(self, told: Option<Self>, prefs: NotificationPrefs) -> bool {
        told != Some(self) && prefs.allows(NotifyKind::LibraryClosed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_error_has_its_own_exit_code() {
        let sqlite = || rusqlite::Error::InvalidQuery;
        for (error, problem, code) in [
            (
                DbError::Copy {
                    folder: "backups".into(),
                    reason: "full".into(),
                },
                LibraryProblem::CopyFailed,
                4,
            ),
            (
                DbError::Migration(rusqlite_migration::Error::from(sqlite())),
                LibraryProblem::MigrationFailed,
                5,
            ),
            (
                DbError::SchemaTooNew {
                    found: 28,
                    expected: 27,
                },
                LibraryProblem::Newer,
                6,
            ),
            (DbError::Sqlite(sqlite()), LibraryProblem::Unreadable, 7),
        ] {
            assert_eq!(LibraryProblem::of(&error), problem);
            assert_eq!(problem.exit_code(), code);
            assert_eq!(LibraryProblem::from_exit_code(code), Some(problem));
            let daemon = crate::daemon::DaemonError::Db {
                path: "library.sqlite3".into(),
                source: error,
            };
            assert_eq!(daemon.exit_code(), code);
        }
        for code in [0, 1, 2, 3, 8] {
            assert_eq!(LibraryProblem::from_exit_code(code), None);
        }
        assert_eq!(crate::daemon::DaemonError::NoDataDir.exit_code(), 2);
    }

    #[test]
    fn the_messages_name_where_to_look() {
        let say = |problem: LibraryProblem| {
            problem
                .message(Path::new("the-copies"), Path::new("the-log"))
                .body
        };
        assert!(say(LibraryProblem::CopyFailed).ends_with("open Kage again: the-copies"));
        assert!(say(LibraryProblem::MigrationFailed).ends_with("The reason is in the-log"));
        assert!(say(LibraryProblem::Newer).ends_with("if there is one, from the-copies"));
        let unreadable = say(LibraryProblem::Unreadable);
        assert!(unreadable.contains("the-copies") && unreadable.ends_with("the-log"));
    }

    #[test]
    fn a_person_is_notified_once_and_never_with_notifications_off() {
        use LibraryProblem::{CopyFailed, Newer};
        let on = NotificationPrefs::default();
        let off = NotificationPrefs::from_prefs(&std::collections::HashMap::from([(
            crate::core::NOTIFY_MASTER_KEY.to_string(),
            "off".to_string(),
        )]));
        assert!(CopyFailed.should_notify(None, on));
        assert!(!CopyFailed.should_notify(Some(CopyFailed), on));
        assert!(CopyFailed.should_notify(Some(Newer), on));
        assert!(!CopyFailed.should_notify(None, off));
    }

    #[test]
    fn a_problem_travels_inside_an_io_error() {
        let error = io::Error::other(LibraryProblem::Newer);
        assert_eq!(LibraryProblem::carried(&error), Some(LibraryProblem::Newer));
        assert_eq!(LibraryProblem::carried(&io::Error::other("x")), None);
    }

    /// The daemon reads the preferences of a library it could not open.
    #[test]
    fn the_preferences_are_read_without_creating_a_library() {
        let dir = std::env::temp_dir().join(format!("kage-prefs-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.sqlite3");
        assert_eq!(crate::db::read_ui_prefs(&path), None);
        assert!(!path.exists());

        let db = crate::db::Db::open(&path).unwrap();
        db.set_ui_pref("theme", "dark").unwrap();
        let prefs = crate::db::read_ui_prefs(&path).unwrap();
        assert_eq!(prefs.get("theme").map(String::as_str), Some("dark"));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
