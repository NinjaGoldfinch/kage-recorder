//! The video quality setting, and what it means to the encoder.
//!
//! The stored value is one of three words (`videoQuality` in `settings_kv`).
//! [`params`] turns the chosen level into the encoder's parameters, and only
//! the bitrate differs between levels: the GOP, the rate control and the rest
//! stay as `own/win/h264.rs` sets them. The daemon reads the setting at every
//! recording's start and sends the parameters to the capture worker in
//! `Request::Start`, so a recording keeps the level it began with.
//!
//! The figures also exist in `src/lib/settings/video.ts`, which the window
//! shows; each side's tests pin 5, 8 and 12 Mbps.

use serde::{Deserialize, Serialize};

/// The `settings_kv` key.
pub const VIDEO_QUALITY_KEY: &str = "videoQuality";

/// Two seconds at 60 fps. The mux closes a fragment before each keyframe, so
/// this bounds how much a kill can cost.
pub const GOP_FRAMES: u32 = 120;

/// How sharp the recorded video is, which is how much disk it takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoQuality {
    Smaller,
    #[default]
    Standard,
    Sharper,
}

impl VideoQuality {
    /// The stored word. Exactly `smaller`, `standard` or `sharper`.
    pub fn parse(value: &str) -> Option<VideoQuality> {
        match value {
            "smaller" => Some(VideoQuality::Smaller),
            "standard" => Some(VideoQuality::Standard),
            "sharper" => Some(VideoQuality::Sharper),
            _ => None,
        }
    }

    /// Standard for a missing or unrecognised value.
    pub fn from_pref(value: Option<&str>) -> VideoQuality {
        value.and_then(VideoQuality::parse).unwrap_or_default()
    }
}

/// What the video encoder is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoParams {
    /// Constant bitrate, in bits per second.
    pub bitrate_bps: u32,
    /// Frames between keyframes.
    pub gop_frames: u32,
}

impl Default for VideoParams {
    fn default() -> Self {
        params(VideoQuality::default())
    }
}

/// The encoder's parameters for `quality`.
pub fn params(quality: VideoQuality) -> VideoParams {
    let bitrate_bps = match quality {
        VideoQuality::Smaller => 5_000_000,
        VideoQuality::Standard => 8_000_000,
        VideoQuality::Sharper => 12_000_000,
    };
    VideoParams { bitrate_bps, gop_frames: GOP_FRAMES }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_unrecognised_value_is_standard() {
        for value in [None, Some(""), Some("Standard"), Some("high"), Some("8")] {
            assert_eq!(VideoQuality::from_pref(value), VideoQuality::Standard, "{value:?}");
            assert_eq!(params(VideoQuality::from_pref(value)).bitrate_bps, 8_000_000);
        }
        assert_eq!(VideoQuality::from_pref(Some("standard")), VideoQuality::Standard);
    }

    #[test]
    fn parse_tells_unrecognised_from_recognised() {
        assert_eq!(VideoQuality::parse("smaller"), Some(VideoQuality::Smaller));
        assert_eq!(VideoQuality::parse("sharper"), Some(VideoQuality::Sharper));
        assert_eq!(VideoQuality::parse("high"), None);
        assert_eq!(VideoQuality::parse(""), None);
    }

    #[test]
    fn each_level_has_its_bitrate() {
        assert_eq!(params(VideoQuality::Smaller).bitrate_bps, 5_000_000);
        assert_eq!(params(VideoQuality::Standard).bitrate_bps, 8_000_000);
        assert_eq!(params(VideoQuality::Sharper).bitrate_bps, 12_000_000);
    }

    #[test]
    fn only_the_bitrate_changes_between_levels() {
        for q in [VideoQuality::Smaller, VideoQuality::Standard, VideoQuality::Sharper] {
            assert_eq!(params(q).gop_frames, 120);
        }
    }

    #[test]
    fn every_level_is_well_inside_the_preflight_bounds() {
        // `cloud/preflight.rs` refuses an average outside 0.5 to 40 Mbps.
        for q in [VideoQuality::Smaller, VideoQuality::Standard, VideoQuality::Sharper] {
            let bps = params(q).bitrate_bps;
            assert!((1_000_000..=20_000_000).contains(&bps), "{q:?}: {bps}");
        }
    }

    #[test]
    fn the_default_is_standard() {
        assert_eq!(VideoQuality::default(), VideoQuality::Standard);
        assert_eq!(VideoParams::default(), params(VideoQuality::Standard));
    }
}
