//! The retention policy and the one fact retention needs from the cloud
//! tables. The policy queries read and write the single-row `settings` table;
//! the key-value store is in `settings.rs`.

use super::{Db, DbError};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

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

    /// Ids of the recordings whose upload is `done`. A done row is the best
    /// local knowledge that a cloud copy exists: `cloud::sync` removes the row
    /// when the account it records no longer lists the copy, so it can be stale
    /// until the next sync. A row of another account, or one no sync has
    /// claimed, is never removed and still counts as uploaded.
    pub fn upload_done_ids(&self) -> Result<HashSet<i64>, DbError> {
        let conn = self.pool.read();
        let mut stmt =
            conn.prepare("SELECT recording_id FROM cloud_uploads WHERE state = 'done'")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(ids)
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
