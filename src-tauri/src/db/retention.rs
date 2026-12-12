//! The retention policy. These queries read and write the single-row
//! `settings` table; the key-value store is in `settings.rs`.

use super::{Db, DbError};
use rusqlite::params;
use serde::{Deserialize, Serialize};

/// Disk retention policy (DEVELOPMENT.md §6): `None` means that
/// dimension is unbounded. Mirrors the single-row `settings` table.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ts_rs::TS)]
pub struct RetentionPolicy {
    pub max_total_bytes: Option<i64>,
    pub max_age_days: Option<i64>,
}

impl Db {
    /// Sum of `size_bytes` across every recording, pinned or not — this is
    /// disk *usage*, which pinned files still count toward even though
    /// they're exempt from retention deletion.
    pub fn total_size_bytes(&self) -> Result<i64, DbError> {
        let conn = self.pool.read();
        conn.query_row(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM recordings",
            [],
            |r| r.get(0),
        )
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
}
