//! The `settings_kv` store: UI preferences and the audio preset.

use super::{Db, DbError};
use crate::capture_check::{CAPTURE_CHECK_KEY, CaptureCheckReport};
use crate::cloud::auto::{
    AudioChoice, CloudPolicy, MAX_UPLOAD_KBPS, MIN_UPLOAD_KBPS, MeteredChoice, UploadTrigger,
};
use crate::recorder::audio::AudioPreset;
use crate::recorder::video::{VIDEO_QUALITY_KEY, VideoQuality};
use crate::warn;
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;

/// `settings_kv` key holding the JSON `AudioPreset`. Lives in the same
/// unseeded store as `theme` — a missing key means "use the default", which
/// is what keeps adding a preference a zero-migration change.
pub(super) const AUDIO_PRESET_KEY: &str = "audio_preset";

/// `settings_kv` key holding "Pause all": `true` or `false`. Written by the
/// daemon only (`cloud::queue`), never by the window.
pub const UPLOADS_PAUSED_KEY: &str = "cloud.paused";

/// What a stored `cloud.paused` value says: `Some(true)` for `true`,
/// `Some(false)` for a missing, empty or `false` value, `None` for anything
/// else (which the caller reports, then reads as not paused).
pub(crate) fn uploads_paused_from(raw: Option<&str>) -> Option<bool> {
    match raw {
        None | Some("") | Some("false") => Some(false),
        Some("true") => Some(true),
        Some(_) => None,
    }
}

/// `settings_kv` keys of the automatic upload policy. Written by the daemon
/// only, through `cloud_set_policy`.
pub const CLOUD_POLICY_KEY: &str = "cloud.policy";
pub const CLOUD_MIN_DURATION_KEY: &str = "cloud.min_duration_s";
pub const CLOUD_INCLUDE_CUSTOM_KEY: &str = "cloud.include_custom";

pub const CLOUD_MAX_UPLOAD_KBPS_KEY: &str = "cloud.max_upload_kbps";
pub const CLOUD_METERED_KEY: &str = "cloud.metered";
pub const CLOUD_AUDIO_KEY: &str = "cloud.audio";

/// What the stored values say. A missing or empty value is its default; an
/// unrecognised one (or a cap outside its bounds) is its default too, and is
/// named in the warnings.
pub(crate) fn cloud_policy_from(
    trigger: Option<&str>,
    min_duration: Option<&str>,
    include_custom: Option<&str>,
    max_upload_kbps: Option<&str>,
    metered: Option<&str>,
    audio: Option<&str>,
) -> (CloudPolicy, Vec<String>) {
    let mut warnings = Vec::new();
    let mut policy = CloudPolicy::default();
    if let Some(v) = trigger.filter(|v| !v.is_empty()) {
        match UploadTrigger::parse(v) {
            Some(t) => policy.trigger = t,
            None => warnings.push(format!("unrecognised {CLOUD_POLICY_KEY} value: {v}")),
        }
    }
    if let Some(v) = min_duration.filter(|v| !v.is_empty()) {
        match v.parse::<u32>() {
            Ok(n) => policy.min_duration_s = n,
            Err(_) => warnings.push(format!("unrecognised {CLOUD_MIN_DURATION_KEY} value: {v}")),
        }
    }
    if let Some(v) = include_custom.filter(|v| !v.is_empty()) {
        match v {
            "true" => policy.include_custom = true,
            "false" => policy.include_custom = false,
            _ => warnings.push(format!(
                "unrecognised {CLOUD_INCLUDE_CUSTOM_KEY} value: {v}"
            )),
        }
    }
    if let Some(v) = max_upload_kbps.filter(|v| !v.is_empty()) {
        match v.parse::<u32>() {
            Ok(n) if (MIN_UPLOAD_KBPS..=MAX_UPLOAD_KBPS).contains(&n) => {
                policy.max_upload_kbps = Some(n)
            }
            _ => warnings.push(format!(
                "unrecognised {CLOUD_MAX_UPLOAD_KBPS_KEY} value: {v}"
            )),
        }
    }
    if let Some(v) = metered.filter(|v| !v.is_empty()) {
        match MeteredChoice::parse(v) {
            Some(m) => policy.metered = m,
            None => warnings.push(format!("unrecognised {CLOUD_METERED_KEY} value: {v}")),
        }
    }
    if let Some(v) = audio.filter(|v| !v.is_empty()) {
        match AudioChoice::parse(v) {
            Some(a) => policy.audio = a,
            None => warnings.push(format!("unrecognised {CLOUD_AUDIO_KEY} value: {v}")),
        }
    }
    (policy, warnings)
}

/// The preferences in the library at `path`, for a daemon that could not open
/// it. `None` when they cannot be read.
///
/// Its own connection, which can neither create the file nor write to it, and
/// waits only briefly for a lock.
pub fn read_ui_prefs(path: &std::path::Path) -> Option<HashMap<String, String>> {
    let read = || -> rusqlite::Result<HashMap<String, String>> {
        let conn = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_millis(500))?;
        let mut stmt = conn.prepare("SELECT key, value FROM settings_kv")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    };
    read().ok()
}

impl Db {
    /// Every UI preference in one round trip — the frontend reads the whole
    /// set once at boot, so N separate `get_ui_pref` calls would just be
    /// N times the IPC for the same data.
    pub fn get_ui_prefs(&self) -> Result<HashMap<String, String>, DbError> {
        let conn = self.pool.read();
        let mut stmt = conn.prepare("SELECT key, value FROM settings_kv")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(DbError::from)
    }

    pub fn set_ui_pref(&self, key: &str, value: &str) -> Result<(), DbError> {
        let conn = self.pool.write();
        conn.execute(
            "INSERT INTO settings_kv (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Removes a preference, so that a later read finds it absent. Setting an
    /// empty value is not the same: a key that exists is a key.
    pub fn delete_ui_pref(&self, key: &str) -> Result<(), DbError> {
        let conn = self.pool.write();
        conn.execute("DELETE FROM settings_kv WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// The audio capture preset, read through `serde` rather than as a raw
    /// `settings_kv` string.
    ///
    /// Unlike `theme`, a value we can't parse here doesn't just look wrong —
    /// it decides what gets recorded, including whether a microphone is
    /// live. So the fallback is explicit and loud rather than silent: an
    /// unreadable row records game audio only, which is the safe answer, and
    /// says so on stderr.
    pub fn get_audio_preset(&self) -> Result<AudioPreset, DbError> {
        let conn = self.pool.read();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM settings_kv WHERE key = ?1",
                [AUDIO_PRESET_KEY],
                |row| row.get(0),
            )
            .optional()?;

        Ok(match raw {
            None => AudioPreset::default(),
            Some(json) => serde_json::from_str(&json).unwrap_or_else(|e| {
                warn!(
                    "db",
                    "unreadable {AUDIO_PRESET_KEY} preference ({e}), recording game audio only: {json}"
                );
                AudioPreset::default()
            }),
        })
    }

    /// The video quality, read when a recording starts. Standard when the key
    /// is absent or empty (unset); Standard with a warning when a value is
    /// there and is not one of the three words.
    pub fn get_video_quality(&self) -> Result<VideoQuality, DbError> {
        let conn = self.pool.read();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM settings_kv WHERE key = ?1",
                [VIDEO_QUALITY_KEY],
                |row| row.get(0),
            )
            .optional()?;
        let Some(value) = raw.filter(|v| !v.is_empty()) else {
            return Ok(VideoQuality::default());
        };
        Ok(VideoQuality::parse(&value).unwrap_or_else(|| {
            warn!(
                "db",
                "unrecognised {VIDEO_QUALITY_KEY} preference, recording at the standard quality: {value}"
            );
            VideoQuality::default()
        }))
    }

    /// The last capture check's report, or `None` when none has run or the
    /// stored value cannot be read (with a warning: a newer build's report is
    /// not worth failing the card for).
    pub fn get_capture_check(&self) -> Result<Option<CaptureCheckReport>, DbError> {
        let conn = self.pool.read();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM settings_kv WHERE key = ?1",
                [CAPTURE_CHECK_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(raw.filter(|v| !v.is_empty()).and_then(|json| {
            serde_json::from_str(&json)
                .map_err(|e| {
                    warn!(
                        "db",
                        "unreadable {CAPTURE_CHECK_KEY} value ({e}), ignoring it"
                    )
                })
                .ok()
        }))
    }

    /// Keeps `report` as the last capture check. The daemon only.
    pub fn set_capture_check(&self, report: &CaptureCheckReport) -> Result<(), DbError> {
        let json = serde_json::to_string(report).map_err(|e| DbError::Encode(e.to_string()))?;
        self.set_ui_pref(CAPTURE_CHECK_KEY, &json)
    }

    /// Whether the user paused uploads (Pause all). Not paused when the key
    /// is absent, and, with a warning, when its value is not recognised.
    pub fn get_uploads_paused(&self) -> Result<bool, DbError> {
        let conn = self.pool.read();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM settings_kv WHERE key = ?1",
                [UPLOADS_PAUSED_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(uploads_paused_from(raw.as_deref()).unwrap_or_else(|| {
            warn!(
                "db",
                "unrecognised {UPLOADS_PAUSED_KEY} value, reading it as not paused: {raw:?}"
            );
            false
        }))
    }

    /// Keeps Pause all as `paused`. The daemon only.
    pub fn set_uploads_paused(&self, paused: bool) -> Result<(), DbError> {
        self.set_ui_pref(UPLOADS_PAUSED_KEY, if paused { "true" } else { "false" })
    }

    /// The automatic upload policy: off, a five-minute minimum and no custom
    /// games when nothing is stored, and each unrecognised value read as its
    /// default, with a warning.
    pub fn get_cloud_policy(&self) -> Result<CloudPolicy, DbError> {
        let conn = self.pool.read();
        let read = |key: &str| -> Result<Option<String>, DbError> {
            Ok(conn
                .query_row("SELECT value FROM settings_kv WHERE key = ?1", [key], |r| {
                    r.get(0)
                })
                .optional()?)
        };
        let (trigger, min, custom, cap, metered, audio) = (
            read(CLOUD_POLICY_KEY)?,
            read(CLOUD_MIN_DURATION_KEY)?,
            read(CLOUD_INCLUDE_CUSTOM_KEY)?,
            read(CLOUD_MAX_UPLOAD_KBPS_KEY)?,
            read(CLOUD_METERED_KEY)?,
            read(CLOUD_AUDIO_KEY)?,
        );
        let (policy, warnings) = cloud_policy_from(
            trigger.as_deref(),
            min.as_deref(),
            custom.as_deref(),
            cap.as_deref(),
            metered.as_deref(),
            audio.as_deref(),
        );
        for w in warnings {
            warn!("db", "{w}, reading it as its default");
        }
        Ok(policy)
    }

    /// Keeps the policy, every key in one transaction. The daemon only.
    pub fn set_cloud_policy(&self, policy: &CloudPolicy) -> Result<(), DbError> {
        let mut conn = self.pool.write();
        let tx = conn.transaction()?;
        for (key, value) in [
            (CLOUD_POLICY_KEY, policy.trigger.as_str().to_string()),
            (CLOUD_MIN_DURATION_KEY, policy.min_duration_s.to_string()),
            (
                CLOUD_INCLUDE_CUSTOM_KEY,
                if policy.include_custom {
                    "true"
                } else {
                    "false"
                }
                .to_string(),
            ),
            (CLOUD_METERED_KEY, policy.metered.as_str().to_string()),
            (CLOUD_AUDIO_KEY, policy.audio.as_str().to_string()),
        ] {
            tx.execute(
                "INSERT INTO settings_kv (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
        }
        // No cap is an absent key, so a later read finds the default.
        match policy.max_upload_kbps {
            Some(kbps) => {
                tx.execute(
                    "INSERT INTO settings_kv (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![CLOUD_MAX_UPLOAD_KBPS_KEY, kbps.to_string()],
                )?;
            }
            None => {
                tx.execute(
                    "DELETE FROM settings_kv WHERE key = ?1",
                    params![CLOUD_MAX_UPLOAD_KBPS_KEY],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_audio_preset(&self, preset: &AudioPreset) -> Result<(), DbError> {
        let json = serde_json::to_string(preset).map_err(|e| DbError::Encode(e.to_string()))?;
        self.set_ui_pref(AUDIO_PRESET_KEY, &json)
    }
}
