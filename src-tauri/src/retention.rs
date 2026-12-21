//! Disk retention: max total size AND max age, whichever bites first;
//! `pinned` recordings are exempt from deletion (but still count toward
//! usage — they still occupy disk). DEVELOPMENT.md §6 — a launch feature,
//! not optional, since 1080p60 capture (~3.5 GB/hour) fills an SSD in
//! weeks unattended. Enforced on app start and after every finalize
//! (`lib.rs`'s `setup`, `state_machine::supervisor::stop_recording`).
//!
//! Also home to the record-start free-space preflight check, since it's
//! the same "don't let capture run the disk dry" concern.

use crate::db::{Db, DbError, RecordingRow, RetentionPolicy};
use crate::recorder::video::{self, VideoQuality};
use crate::{error, warn};
use serde::Serialize;
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Serialize, ts_rs::TS)]
pub struct EnforcementReport {
    pub deleted: Vec<i64>,
    pub freed_bytes: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum DeleteError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("failed to remove {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

/// Pure decision: which recording ids to delete, given the current
/// library and policy. No I/O — testable without a filesystem or DB, same
/// shape as `state_machine::machine`'s pure transition function.
///
/// Age is checked first (anything over the limit goes regardless of total
/// size and of whether it is uploaded), then size. Under the size cap,
/// non-pinned recordings whose id is in `uploaded` go first, oldest first,
/// then the rest, oldest first, until the total is under the cap. `total`
/// starts from *every* recording's size, pinned included, since pinned files
/// still occupy disk — only the deletion candidates themselves exclude pinned
/// rows. An id in `uploaded` that is not in `rows` is ignored.
pub fn select_for_deletion(
    rows: &[RecordingRow],
    uploaded: &HashSet<i64>,
    policy: &RetentionPolicy,
    now_millis: i64,
) -> Vec<i64> {
    let mut candidates: Vec<&RecordingRow> = rows.iter().filter(|r| !r.pinned).collect();
    candidates.sort_by_key(|r| r.started_at); // oldest first

    let mut to_delete: Vec<i64> = Vec::new();
    let mut total: i64 = rows.iter().map(|r| r.size_bytes).sum();

    if let Some(max_age_days) = policy.max_age_days {
        let max_age_millis = max_age_days.saturating_mul(24 * 60 * 60 * 1000);
        for row in &candidates {
            if now_millis.saturating_sub(row.started_at) > max_age_millis {
                to_delete.push(row.id);
                total -= row.size_bytes;
            }
        }
    }

    if let Some(max_total_bytes) = policy.max_total_bytes {
        // The sort is stable and `candidates` is already oldest first, so
        // each group keeps that order.
        candidates.sort_by_key(|r| !uploaded.contains(&r.id));
        for row in &candidates {
            if total <= max_total_bytes {
                break;
            }
            if to_delete.contains(&row.id) {
                continue;
            }
            to_delete.push(row.id);
            total -= row.size_bytes;
        }
    }

    to_delete
}

/// Removes a recording's file and then its DB row. Markers cascade
/// (`db`'s `ON DELETE CASCADE` plus `PRAGMA foreign_keys = ON`).
///
/// A file that's already gone is not an error — the row still has to go,
/// which is exactly the orphaned-row case `reconcile` cleans up. Any other
/// io error aborts *before* the row is touched, so a user-initiated delete
/// can report "couldn't remove the file" with the library left intact
/// rather than silently dropping the entry and leaking the MP4. Retention
/// wants the opposite trade-off and opts out explicitly — see `enforce`.
pub fn delete_recording_and_file(db: &Db, row: &RecordingRow) -> Result<(), DeleteError> {
    match std::fs::remove_file(&row.path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(DeleteError::Io {
                path: row.path.clone(),
                source: e,
            });
        }
    }
    // Any audio stems extracted from this recording for the review player
    // (`audio_tracks`) are invisible to everything else — reconcile doesn't
    // scan the cache directory and they aren't in `size_bytes` — so nothing
    // else would ever reclaim them. The recordings folder is the mp4's own
    // parent, so it doesn't need threading through every caller.
    if let Some(dir) = std::path::Path::new(&row.path).parent() {
        crate::audio_tracks::remove_for(dir, std::path::Path::new(&row.path));
        crate::cloud::audio::remove_copy(std::path::Path::new(&row.path));
    }
    db.delete_recording(row.id).map_err(DeleteError::from)
}

/// Dry run: what `enforce` *would* do under `policy`, without touching
/// anything. Lets the settings UI warn before a tightened limit silently
/// removes VODs — the policy form is the one place in the app where a
/// careless edit destroys footage.
pub fn preview(db: &Db, policy: &RetentionPolicy) -> Result<EnforcementReport, DbError> {
    let rows = db.list_recordings()?;
    let uploaded = db.upload_done_ids()?;
    let deleted = select_for_deletion(&rows, &uploaded, policy, now_millis());
    let freed_bytes = deleted
        .iter()
        .filter_map(|id| rows.iter().find(|r| r.id == *id))
        .map(|r| r.size_bytes)
        .sum();
    Ok(EnforcementReport {
        deleted,
        freed_bytes,
    })
}

/// Applies `select_for_deletion` against the real DB + filesystem: removes
/// each selected recording's file (best-effort — a file already gone
/// doesn't stop its DB row from being removed too) and its DB row.
pub fn enforce(
    db: &Db,
    policy: &RetentionPolicy,
    now_millis: i64,
) -> Result<EnforcementReport, DbError> {
    let rows = db.list_recordings()?;
    let uploaded = db.upload_done_ids()?;
    let ids = select_for_deletion(&rows, &uploaded, policy, now_millis);

    let mut report = EnforcementReport::default();
    for id in ids {
        let Some(row) = rows.iter().find(|r| r.id == id) else {
            continue;
        };
        // Retention runs unattended, so a file it can't remove must not
        // stall the sweep: log it and drop the row anyway. `reconcile`
        // re-imports the leftover file later if it's still there.
        match delete_recording_and_file(db, row) {
            Ok(()) => {}
            Err(DeleteError::Io { path, source }) => {
                error!("retention", "failed to remove {path}: {source}");
                db.delete_recording(id)?;
            }
            Err(DeleteError::Db(e)) => return Err(e),
        }
        report.deleted.push(id);
        report.freed_bytes += row.size_bytes;
    }

    Ok(report)
}

/// `enforce` against the real clock — the impure entry point every real
/// call site uses; `enforce` itself stays testable with an injected time.
pub fn enforce_now(db: &Db, policy: &RetentionPolicy) -> Result<EnforcementReport, DbError> {
    enforce(db, policy, now_millis())
}

fn now_millis() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Free space on the volume containing `dir`. `dir` itself doesn't need to
/// exist yet (the recordings folder is only created on first recording) —
/// falls back to its parent, which is created earlier at app startup.
pub fn free_space_bytes(dir: &Path) -> std::io::Result<u64> {
    let probe = if dir.exists() {
        dir
    } else {
        dir.parent().unwrap_or(dir)
    };
    fs2::available_space(probe)
}

/// One audio track's bitrate, in bits per second. One AAC track, which is
/// what `own/win/encode.rs` writes per source.
pub const AUDIO_BITS_PER_SECOND: u64 = 160_000;

/// Minimum free space required to start a recording at `quality`: one hour
/// of it, counting the video at the level's bitrate and one audio track. The
/// refusal is the last resort so capture does not run the disk dry mid-game;
/// retention's job is to keep well above it. The caller reads the level once
/// per recording and uses the same value for the encoder's bitrate, so the
/// floor and the bitrate agree.
pub fn min_free_bytes_to_record(quality: VideoQuality) -> u64 {
    // `bitrate_bps` is a `u32`; the product with 3600 does not fit one.
    (u64::from(video::params(quality).bitrate_bps) + AUDIO_BITS_PER_SECOND) * 3600 / 8
}

/// Fails open (returns `true`) on a stat error rather than block
/// recording over a free-space check we couldn't even perform.
pub fn has_room_to_record(dir: &Path, quality: VideoQuality) -> bool {
    match free_space_bytes(dir) {
        Ok(free) => free >= min_free_bytes_to_record(quality),
        Err(e) => {
            warn!(
                "retention",
                "failed to check free space for {}: {e}",
                dir.display()
            );
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_floor_is_an_hour_at_each_level() {
        assert_eq!(
            min_free_bytes_to_record(VideoQuality::Smaller),
            2_322_000_000
        );
        assert_eq!(
            min_free_bytes_to_record(VideoQuality::Standard),
            3_672_000_000
        );
        assert_eq!(
            min_free_bytes_to_record(VideoQuality::Sharper),
            5_472_000_000
        );
    }

    #[test]
    fn a_missing_or_unrecognised_level_has_the_standard_floor() {
        for value in ["", "high", "Standard"] {
            let level = VideoQuality::parse(value).unwrap_or_default();
            assert_eq!(min_free_bytes_to_record(level), 3_672_000_000, "{value:?}");
        }
    }

    #[test]
    fn every_floor_is_above_the_old_gibibyte() {
        for level in [
            VideoQuality::Smaller,
            VideoQuality::Standard,
            VideoQuality::Sharper,
        ] {
            assert!(min_free_bytes_to_record(level) > 1024 * 1024 * 1024);
        }
    }

    fn row(id: i64, started_at: i64, size_bytes: i64, pinned: bool) -> RecordingRow {
        RecordingRow {
            id,
            path: format!("/rec-{id}.mp4"),
            started_at,
            duration_s: None,
            game_id: None,
            queue: None,
            champion: None,
            role: None,
            win: None,
            kda_k: None,
            kda_d: None,
            kda_a: None,
            patch: None,
            pinned,
            size_bytes,
            audio_tracks_json: None,
            game_mode: None,
            diagnostics_json: None,
            scoreboard_json: None,
            cs: None,
            tier: None,
            division: None,
            lp_after: None,
            lp_before: None,
            lp_delta: None,
            platform: None,
            file_pending: false,
        }
    }

    const DAY_MS: i64 = 24 * 60 * 60 * 1000;

    #[test]
    fn no_policy_deletes_nothing() {
        let rows = vec![row(1, 0, 1_000_000_000, false)];
        let policy = RetentionPolicy {
            max_total_bytes: None,
            max_age_days: None,
        };
        assert!(select_for_deletion(&rows, &HashSet::new(), &policy, 100 * DAY_MS).is_empty());
    }

    #[test]
    fn age_limit_deletes_only_older_non_pinned_rows() {
        let rows = vec![
            row(1, 0, 100, false),           // 100 days old — over the limit
            row(2, 90 * DAY_MS, 100, false), // 10 days old — under
            row(3, 0, 100, true),            // pinned, exempt despite age
        ];
        let policy = RetentionPolicy {
            max_total_bytes: None,
            max_age_days: Some(30),
        };
        let deleted = select_for_deletion(&rows, &HashSet::new(), &policy, 100 * DAY_MS);
        assert_eq!(deleted, vec![1]);
    }

    #[test]
    fn size_limit_deletes_oldest_non_pinned_first() {
        let rows = vec![
            row(1, 0, 500, false), // oldest
            row(2, 10, 500, false),
            row(3, 20, 500, false), // newest
        ];
        let policy = RetentionPolicy {
            max_total_bytes: Some(700), // must drop below 700 total (1500 now)
            max_age_days: None,
        };
        let deleted = select_for_deletion(&rows, &HashSet::new(), &policy, 0);
        // Dropping id 1 alone leaves 1000 (> 700); also drop id 2 -> 500 (<= 700).
        assert_eq!(deleted, vec![1, 2]);
    }

    #[test]
    fn size_limit_skips_pinned_even_if_it_is_oldest() {
        let rows = vec![
            row(1, 0, 500, true), // oldest, but pinned
            row(2, 10, 500, false),
        ];
        let policy = RetentionPolicy {
            max_total_bytes: Some(700),
            max_age_days: None,
        };
        // Total is 1000, over budget, but only id 2 can be deleted — even
        // deleting it only gets to 500, still under 700, so it's enough.
        let deleted = select_for_deletion(&rows, &HashSet::new(), &policy, 0);
        assert_eq!(deleted, vec![2]);
    }

    #[test]
    fn size_limit_cannot_go_below_pinned_total() {
        let rows = vec![row(1, 0, 5_000, true)];
        let policy = RetentionPolicy {
            max_total_bytes: Some(100),
            max_age_days: None,
        };
        // Nothing non-pinned exists to delete, so the policy simply can't
        // be satisfied — not an error, just no candidates.
        assert!(select_for_deletion(&rows, &HashSet::new(), &policy, 0).is_empty());
    }

    #[test]
    fn age_and_size_combine_without_double_deleting() {
        let rows = vec![
            row(1, 0, 500, false),  // over age limit
            row(2, 10, 500, false), // under age, but still needed for size
        ];
        let policy = RetentionPolicy {
            max_total_bytes: Some(100),
            max_age_days: Some(30),
        };
        let deleted = select_for_deletion(&rows, &HashSet::new(), &policy, 100 * DAY_MS);
        assert_eq!(deleted, vec![1, 2]);
    }

    #[test]
    fn enforce_removes_files_and_rows_and_reports_freed_bytes() {
        let db = Db::open_temporary().unwrap();
        let dir = std::env::temp_dir().join(format!(
            "kage-retention-test-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.mp4");
        std::fs::write(&path, b"data").unwrap();

        db.insert_recording(&crate::db::NewRecording {
            path: path.display().to_string(),
            started_at: 0,
            size_bytes: 4,
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap();

        let policy = RetentionPolicy {
            max_total_bytes: None,
            max_age_days: Some(1),
        };
        let report = enforce(&db, &policy, 30 * DAY_MS).unwrap();

        assert_eq!(report.deleted.len(), 1);
        assert_eq!(report.freed_bytes, 4);
        assert!(!path.exists());
        assert!(db.list_recordings().unwrap().is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    fn ids(v: &[i64]) -> HashSet<i64> {
        v.iter().copied().collect()
    }

    fn size_policy(max: i64) -> RetentionPolicy {
        RetentionPolicy {
            max_total_bytes: Some(max),
            max_age_days: None,
        }
    }

    #[test]
    fn size_limit_sheds_an_uploaded_newer_row_before_an_older_one() {
        let rows = vec![
            row(1, 0, 500, false), // oldest, not uploaded
            row(2, 10, 500, false),
            row(3, 20, 500, false), // newest, uploaded
        ];
        let deleted = select_for_deletion(&rows, &ids(&[3]), &size_policy(1000), 0);
        assert_eq!(deleted, vec![3]);
    }

    #[test]
    fn size_limit_goes_oldest_first_within_uploaded_then_the_rest() {
        let rows = vec![
            row(1, 0, 500, false),
            row(2, 10, 500, false),
            row(3, 20, 500, false), // uploaded
            row(4, 30, 500, false), // uploaded
            row(5, 40, 500, false),
        ];
        let uploaded = ids(&[3, 4]);
        let deleted = select_for_deletion(&rows, &uploaded, &size_policy(1000), 0);
        assert_eq!(deleted, vec![3, 4, 1]);
    }

    #[test]
    fn size_limit_never_deletes_a_pinned_row_even_if_uploaded_and_oldest() {
        let rows = vec![
            row(1, 0, 500, true), // oldest, uploaded, pinned
            row(2, 10, 500, false),
            row(3, 20, 500, false),
        ];
        let deleted = select_for_deletion(&rows, &ids(&[1]), &size_policy(1000), 0);
        // The pinned 500 still counts: 1500 -> 1000 needs only one deletion.
        assert_eq!(deleted, vec![2]);
        let deleted = select_for_deletion(&rows, &ids(&[1]), &size_policy(400), 0);
        assert_eq!(deleted, vec![2, 3]);
    }

    #[test]
    fn age_limit_ignores_upload_state() {
        let rows = vec![
            row(1, 0, 100, false),           // old, not uploaded
            row(2, 90 * DAY_MS, 100, false), // young, uploaded
        ];
        let policy = RetentionPolicy {
            max_total_bytes: None,
            max_age_days: Some(30),
        };
        let deleted = select_for_deletion(&rows, &ids(&[2]), &policy, 100 * DAY_MS);
        assert_eq!(deleted, vec![1]);
    }

    #[test]
    fn both_limits_select_old_rows_then_uploaded_ones_without_repeats() {
        let rows = vec![
            row(1, 0, 500, false),           // over age, not uploaded
            row(2, 1, 500, false),           // over age, uploaded
            row(3, 90 * DAY_MS, 500, false), // young
            row(4, 91 * DAY_MS, 500, false), // young, uploaded
            row(5, 92 * DAY_MS, 500, false), // young
        ];
        let policy = RetentionPolicy {
            max_total_bytes: Some(1000),
            max_age_days: Some(30),
        };
        let deleted = select_for_deletion(&rows, &ids(&[2, 4]), &policy, 100 * DAY_MS);
        // Age takes 1 and 2 (2500 -> 1500); size then takes uploaded 4.
        assert_eq!(deleted, vec![1, 2, 4]);
    }

    #[test]
    fn an_uploaded_id_that_is_not_in_the_rows_is_ignored() {
        let rows = vec![row(1, 0, 500, false), row(2, 10, 500, false)];
        let deleted = select_for_deletion(&rows, &ids(&[99]), &size_policy(500), 0);
        assert_eq!(deleted, vec![1]);
    }

    fn insert(db: &Db, dir: &Path, name: &str, started_at: i64) -> (i64, std::path::PathBuf) {
        let path = dir.join(name);
        std::fs::write(&path, b"data").unwrap();
        let id = db
            .insert_recording(&crate::db::NewRecording {
                path: path.display().to_string(),
                started_at,
                size_bytes: 4,
                finished_at: Some(started_at + 1),
                ..Default::default()
            })
            .unwrap();
        (id, path)
    }

    fn enqueue(db: &Db, id: i64) {
        db.upload_enqueue(
            id,
            &format!("vod-{id}"),
            "a.mp4",
            4,
            crate::db::UploadReason::Manual,
            1,
        )
        .unwrap();
    }

    #[test]
    fn upload_done_ids_counts_only_done_rows() {
        use crate::db::UploadState;
        let db = Db::open_temporary().unwrap();
        let dir = std::env::temp_dir().join(format!(
            "kage-retention-test-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(db.upload_done_ids().unwrap().is_empty());

        let (queued, _) = insert(&db, &dir, "a.mp4", 1);
        let (failed, _) = insert(&db, &dir, "b.mp4", 2);
        let (cancelled, _) = insert(&db, &dir, "c.mp4", 3);
        let (done, _) = insert(&db, &dir, "d.mp4", 4);
        for id in [queued, failed, cancelled, done] {
            enqueue(&db, id);
        }
        db.upload_set_state(failed, UploadState::Failed).unwrap();
        db.upload_mark_cancelled(cancelled).unwrap();
        assert!(db.upload_done_ids().unwrap().is_empty());

        db.upload_mark_done(done, 10, None).unwrap();
        assert_eq!(db.upload_done_ids().unwrap(), ids(&[done]));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn preview_agrees_with_enforce_and_sheds_the_uploaded_recording_first() {
        let db = Db::open_temporary().unwrap();
        let dir = std::env::temp_dir().join(format!(
            "kage-retention-test-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let (older, older_path) = insert(&db, &dir, "older.mp4", 1);
        let (uploaded, uploaded_path) = insert(&db, &dir, "uploaded.mp4", 2);
        enqueue(&db, uploaded);
        db.upload_mark_done(uploaded, 10, None).unwrap();

        let policy = size_policy(5); // two 4-byte files: one must go
        let previewed = preview(&db, &policy).unwrap();
        assert_eq!(previewed.deleted, vec![uploaded]);

        let report = enforce(&db, &policy, 100).unwrap();
        assert_eq!(report.deleted, previewed.deleted);
        assert_eq!(report.freed_bytes, previewed.freed_bytes);
        assert!(!uploaded_path.exists());
        assert!(older_path.exists());
        let left: Vec<i64> = db.list_recordings().unwrap().iter().map(|r| r.id).collect();
        assert_eq!(left, vec![older]);

        std::fs::remove_dir_all(&dir).ok();
    }
}
