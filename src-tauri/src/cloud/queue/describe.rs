//! What `POST /v1/uploads` needs to know about a recording beyond its size.
//!
//! The recording row answers [`create_upload`]: duration, when it was recorded
//! and the `game` object. What only the file can say, `video` and `audio`,
//! comes through [`Describe`]. [`OwnReader`] reads the file with `mp4::media`
//! and runs the shape check (`cloud::preflight`) on the same reading, so a
//! file the server would refuse never reaches a create.

use super::super::preflight::{self, Refused};
use super::super::transfer::{AudioInfo, CreateUpload, VideoInfo};
use crate::db::RecordingRow;
use crate::db::reconcile::recovered_layout;
use crate::mp4::media;
use crate::recorder::audio::AudioLayout;
use serde_json::{Map, Value, json};
use std::io::{self, BufReader};
use std::path::Path;

/// Why a file cannot be described.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The file failed the shape check, or its boxes contradict themselves.
    /// The text is the row's `last_error`. Asking again with the same file
    /// gives the same answer.
    Shape(String),
    /// The file could not be read, or the row lacks what the check needs.
    Unreadable(String),
}

/// What only the file can say.
pub trait Describe: Send + Sync {
    /// The video stream and the audio tracks of the file at `path`, which is
    /// `recording`'s. A figure the reader cannot read is a refusal, never a
    /// guess.
    fn media(
        &self,
        path: &Path,
        recording: &RecordingRow,
    ) -> Result<(VideoInfo, Vec<AudioInfo>), Refusal>;
}

/// The recorder's own reader.
pub struct OwnReader;

impl Describe for OwnReader {
    fn media(
        &self,
        path: &Path,
        recording: &RecordingRow,
    ) -> Result<(VideoInfo, Vec<AudioInfo>), Refusal> {
        let declared = match recording.duration_s {
            Some(d) if d.is_finite() && d > 0.0 => d,
            _ => {
                return Err(Refusal::Unreadable(
                    "the recording has no duration".to_string(),
                ));
            }
        };
        let file = std::fs::File::open(path).map_err(|e| {
            Refusal::Unreadable(format!("could not read the recording: {}", e.kind()))
        })?;
        let media = media::read(&mut BufReader::new(file)).map_err(|e| match e.kind() {
            io::ErrorKind::InvalidData => {
                Refusal::Shape(Refused::unparseable(&e.to_string()).stored())
            }
            kind => Refusal::Unreadable(format!("could not read the recording: {kind}")),
        })?;
        let figures = preflight::check(&media, declared).map_err(|r| Refusal::Shape(r.stored()))?;
        let names = audio_names(recording, figures.audio_kbps.len());
        let audio = figures
            .audio_kbps
            .iter()
            .zip(names)
            .enumerate()
            .map(|(index, (kbps, name))| AudioInfo {
                index: u32::try_from(index).unwrap_or(u32::MAX),
                name,
                codec: "aac".to_string(),
                bitrate_kbps: *kbps,
            })
            .collect();
        Ok((figures.video, audio))
    }
}

/// A name for each of the file's audio tracks. The row's layout supplies them
/// when it has as many tracks as the file; otherwise the library's own
/// fallback does, as it does for a recovered file.
fn audio_names(recording: &RecordingRow, tracks: usize) -> Vec<String> {
    let stored: AudioLayout = recording
        .audio_tracks_json
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or(AudioLayout {
            sources: Vec::new(),
            tracks: Vec::new(),
        });
    recovered_layout(&stored, tracks)
        .map(|layout| layout.tracks.into_iter().map(|t| t.label).collect())
        .unwrap_or_default()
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

    /// A describer that gives one answer, for the queue's tests. An error is
    /// a file that could not be read.
    pub struct Fixed(pub Result<(VideoInfo, Vec<AudioInfo>), String>);

    impl Describe for Fixed {
        fn media(
            &self,
            _path: &Path,
            _recording: &RecordingRow,
        ) -> Result<(VideoInfo, Vec<AudioInfo>), Refusal> {
            self.0.clone().map_err(Refusal::Unreadable)
        }
    }

    /// A describer whose file fails the shape check with this text.
    pub struct Shaped(pub String);

    impl Describe for Shaped {
        fn media(
            &self,
            _path: &Path,
            _recording: &RecordingRow,
        ) -> Result<(VideoInfo, Vec<AudioInfo>), Refusal> {
            Err(Refusal::Shape(self.0.clone()))
        }
    }

    pub fn video() -> VideoInfo {
        VideoInfo {
            codec: "h264".into(),
            width: 1920,
            height: 1080,
            fps: 60.0,
            bitrate_kbps: 8000,
        }
    }

    pub fn audio() -> Vec<AudioInfo> {
        vec![AudioInfo {
            index: 0,
            name: "Everything".into(),
            codec: "aac".into(),
            bitrate_kbps: 160,
        }]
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
            file_pending: false,
        }
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../fixtures/preflight")
            .join(name)
    }

    fn layout(labels: &[&str]) -> String {
        let tracks: Vec<Value> = labels
            .iter()
            .map(|l| json!({"label": l, "sources": []}))
            .collect();
        json!({"sources": [], "tracks": tracks}).to_string()
    }

    #[test]
    fn the_own_reader_names_tracks_from_the_row_only_when_the_counts_agree() {
        let mut r = row();
        r.duration_s = Some(0.5);
        r.audio_tracks_json = Some(layout(&["System audio", "Game"]));
        let (video, audio) = OwnReader.media(&fixture("good.mp4"), &r).unwrap();
        assert_eq!(
            (video.width, video.height, video.bitrate_kbps),
            (1920, 1080, 720)
        );
        let names: Vec<_> = audio.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["System audio", "Game"]);
        r.audio_tracks_json = Some(layout(&["Only"]));
        let (_, audio) = OwnReader.media(&fixture("good.mp4"), &r).unwrap();
        let names: Vec<_> = audio.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Everything", "Track 2"]);
        r.audio_tracks_json = Some("not json".into());
        assert_eq!(
            OwnReader.media(&fixture("good.mp4"), &r).unwrap().1.len(),
            2
        );
    }

    #[test]
    fn the_own_reader_separates_a_refused_file_from_one_it_could_not_read() {
        let mut r = row();
        r.duration_s = Some(0.5);
        match OwnReader.media(&fixture("video-hvc1.mp4"), &r) {
            Err(Refusal::Shape(why)) => assert_eq!(
                why,
                "refused before upload: NOT_A_RECORDING: video: the codec is hvc1, not avc1"
            ),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            OwnReader.media(&fixture("absent.mp4"), &r),
            Err(Refusal::Unreadable(_))
        ));
        r.duration_s = None;
        assert!(matches!(
            OwnReader.media(&fixture("good.mp4"), &r),
            Err(Refusal::Unreadable(_))
        ));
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
}
