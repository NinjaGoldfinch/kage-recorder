//! The `settings_kv` store: UI preferences and the audio preset.

use super::{Db, DbError};
use crate::capture_check::{CAPTURE_CHECK_KEY, CaptureCheckReport};
use crate::recorder::audio::AudioPreset;
use crate::recorder::video::{VIDEO_QUALITY_KEY, VideoQuality};
use crate::warn;
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;

/// `settings_kv` key holding the JSON `AudioPreset`. Lives in the same
/// unseeded store as `theme` — a missing key means "use the default", which
/// is what keeps adding a preference a zero-migration change.
pub(super) const AUDIO_PRESET_KEY: &str = "audio_preset";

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

    pub fn set_audio_preset(&self, preset: &AudioPreset) -> Result<(), DbError> {
        let json = serde_json::to_string(preset).map_err(|e| DbError::Encode(e.to_string()))?;
        self.set_ui_pref(AUDIO_PRESET_KEY, &json)
    }
}
