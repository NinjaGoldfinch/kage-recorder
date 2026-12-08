//! What `POST /v1/uploads` needs to know about a recording beyond its size.
//!
//! The recording row answers [`create_upload`]: duration, when it was recorded
//! and the `game` object. What only the file can say, `video` and `audio`,
//! comes through [`Describe`], which docs/cloud.md gives to the recorder's own
//! reader. Nothing in this build reads a recording's streams yet, so the
//! daemon passes [`Unreadable`], and a row that reaches a create is `failed`
//! with that reason before a byte is sent.

use super::super::transfer::{AudioInfo, CreateUpload, VideoInfo};
use crate::db::RecordingRow;
use serde_json::{json, Map, Value};
use std::path::Path;

/// What only the file can say.
pub trait Describe: Send + Sync {
    /// The video stream and the audio tracks of the file at `path`. A figure
    /// the reader cannot read is an error, never a guess.
    fn media(&self, path: &Path) -> Result<(VideoInfo, Vec<AudioInfo>), String>;
}

/// The describer this build has: it cannot read a recording.
pub struct Unreadable;

impl Describe for Unreadable {
    fn media(&self, _path: &Path) -> Result<(VideoInfo, Vec<AudioInfo>), String> {
        Err("this build cannot read a recording's video and audio yet".to_string())
    }
}

/// The create request's body from the recording row and what the file said.
/// A missing or unusable duration is an error: the server refuses a create
/// without one, and a guess would be checked against the file later.
pub fn create_upload(
    row: &RecordingRow,
    video: VideoInfo,
    audio: Vec<AudioInfo>,
) -> Result<CreateUpload, String> {
    let duration_s = match row.duration_s {
        Some(d) if d.is_finite() && d > 0.0 => d,
        _ => return Err("the recording has no duration".to_string()),
    };
    Ok(CreateUpload {
        duration_s,
        recorded_at: row.started_at,
        client_sha256: None,
        game: game(row),
        video,
        audio,
    })
}

/// docs/cloud.md's table for `game`. A field the row does not have is left
/// out, and `isCustom` is never sent: nothing stores it. `None` when no field
/// is known, because the object is all of its fields or nothing.
fn game(row: &RecordingRow) -> Option<Value> {
    let mut game = Map::new();
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(v) = value {
            game.insert(key.to_string(), v);
        }
    };
    let id = |n: Option<i64>| n.filter(|n| *n >= 0).map(|n| json!(n));
    let text = |s: &Option<String>| s.as_ref().map(|s| json!(s));
    put("platformId", text(&row.platform));
    put("gameId", id(row.game_id));
    put("queueId", id(row.queue));
    put("gameMode", text(&row.game_mode));
    put("champion", text(&row.champion));
    put("role", text(&row.role));
    put("win", row.win.map(|w| json!(w)));
    put("kills", id(row.kda_k));
    put("deaths", id(row.kda_d));
    put("assists", id(row.kda_a));
    put("patch", text(&row.patch));
    (!game.is_empty()).then_some(Value::Object(game))
}

#[cfg(test)]
pub(crate) mod fixed {
    use super::*;

    /// A describer that gives one answer, for the queue's tests.
    pub struct Fixed(pub Result<(VideoInfo, Vec<AudioInfo>), String>);

    impl Describe for Fixed {
        fn media(&self, _path: &Path) -> Result<(VideoInfo, Vec<AudioInfo>), String> {
            self.0.clone()
        }
    }

    pub fn video() -> VideoInfo {
        VideoInfo { codec: "h264".into(), width: 1920, height: 1080, fps: 60.0, bitrate_kbps: 8000 }
    }

    pub fn audio() -> Vec<AudioInfo> {
        vec![AudioInfo { index: 0, name: "Everything".into(), codec: "aac".into(), bitrate_kbps: 160 }]
    }
}

#[cfg(test)]
mod tests {
    use super::fixed::{audio, video};
    use super::*;

    fn row() -> RecordingRow {
        RecordingRow {
            id: 1,
            path: "a.mp4".into(),
            started_at: 1_764_870_000_000,
            duration_s: Some(1806.4),
            game_id: Some(712_345_678),
            queue: Some(420),
            champion: Some("Lee Sin".into()),
            role: Some("JUNGLE".into()),
            win: Some(true),
            kda_k: Some(7),
            kda_d: Some(3),
            kda_a: Some(11),
            patch: Some("16.23".into()),
            pinned: false,
            size_bytes: 0,
            audio_tracks_json: None,
            game_mode: Some("CLASSIC".into()),
            diagnostics_json: None,
            scoreboard_json: None,
            cs: None,
            tier: None,
            division: None,
            lp_after: None,
            lp_before: None,
            lp_delta: None,
            platform: Some("OC1".into()),
        }
    }

    fn body(row: &RecordingRow) -> Value {
        serde_json::to_value(create_upload(row, video(), audio()).unwrap()).unwrap()
    }

    #[test]
    fn the_row_fills_duration_time_and_every_game_field_it_has() {
        let v = body(&row());
        assert_eq!(v["durationS"], json!(1806.4));
        assert_eq!(v["recordedAt"], json!(1_764_870_000_000_i64));
        assert_eq!(
            v["game"],
            json!({
                "platformId": "OC1", "gameId": 712_345_678, "queueId": 420,
                "gameMode": "CLASSIC", "champion": "Lee Sin", "role": "JUNGLE",
                "win": true, "kills": 7, "deaths": 3, "assists": 11, "patch": "16.23"
            })
        );
        assert!(v["game"].get("isCustom").is_none());
        assert!(v.get("clientSha256").is_none());
        assert_eq!(v["video"]["codec"], json!("h264"));
        assert_eq!(v["audio"][0]["name"], json!("Everything"));
    }

    #[test]
    fn a_field_the_row_does_not_have_is_left_out() {
        let mut r = row();
        r.platform = None;
        r.game_mode = None;
        r.win = None;
        r.kda_k = None;
        let game = body(&r)["game"].clone();
        for key in ["platformId", "gameMode", "win", "kills"] {
            assert!(game.get(key).is_none(), "{key} should be left out");
        }
        assert_eq!(game["deaths"], json!(3));
    }

    #[test]
    fn a_row_with_no_game_fields_sends_no_game() {
        let mut r = row();
        r.platform = None;
        r.game_id = None;
        r.queue = None;
        r.game_mode = None;
        r.champion = None;
        r.role = None;
        r.win = None;
        r.kda_k = None;
        r.kda_d = None;
        r.kda_a = None;
        r.patch = None;
        assert!(body(&r).get("game").is_none());
    }

    #[test]
    fn a_missing_duration_is_an_error_not_a_guess() {
        for duration in [None, Some(0.0), Some(-1.0), Some(f64::NAN)] {
            let mut r = row();
            r.duration_s = duration;
            assert!(create_upload(&r, video(), audio()).is_err(), "{duration:?}");
        }
    }

    #[test]
    fn this_build_cannot_read_a_recording_yet() {
        let why = Unreadable.media(Path::new("a.mp4")).unwrap_err();
        assert!(why.contains("cannot read"));
    }
}
