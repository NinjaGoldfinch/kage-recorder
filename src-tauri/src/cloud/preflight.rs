//! The shape check the recorder runs before an upload starts, and the figures
//! the create request takes from the same reading.
//!
//! [`check`] is pure: it judges what `mp4::media::read` found, against the
//! seven checks of docs/cloud.md in the order that table gives them, and the
//! first that fails is named. Reading the file and writing the refusal are
//! the queue's. The checks are proposals for `kage-api`'s own shape check to
//! adopt, and `fixtures/preflight/` holds the files both are tested against.

use super::transfer::VideoInfo;
use crate::mp4::media::{Media, TrackFacts};
use std::fmt;

/// Brands that mark an MP4 file: the ISO base media brands and the ones
/// MP4 muxers write.
const MP4_BRANDS: [&str; 10] = [
    "isom", "iso2", "iso3", "iso4", "iso5", "iso6", "mp41", "mp42", "avc1", "M4V ",
];
const MAX_AUDIO_TRACKS: usize = 8;
/// How far the file's duration may be from the one the recording declares.
const DURATION_TOLERANCE_S: f64 = 2.0;
const MAX_DURATION_S: f64 = 3.0 * 3600.0;
const MAX_WIDTH: u32 = 3840;
const MAX_HEIGHT: u32 = 2160;
const MIN_BITS_PER_S: f64 = 500_000.0;
const MAX_BITS_PER_S: f64 = 40_000_000.0;
/// The limits the create request holds a figure to.
const MAX_DIMENSION: u32 = 16_384;

/// The part of a refusal a reader of it sees first.
pub const REFUSED_BEFORE_UPLOAD: &str = "refused before upload";

/// A check the file failed, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    /// The check's name: `container`, `indexPosition`, `video`, `audio`,
    /// `duration`, `frameSize`, `averageBitrate`.
    pub check: &'static str,
    pub detail: String,
}

impl Refused {
    fn new(check: &'static str, detail: impl Into<String>) -> Self {
        Self {
            check,
            detail: detail.into(),
        }
    }

    /// A file whose boxes contradict themselves: the first check it cannot
    /// pass is the container.
    pub fn unparseable(why: &str) -> Self {
        Self::new("container", format!("the boxes do not parse: {why}"))
    }

    /// The message the server's `422 NOT_A_RECORDING` carries: the check's
    /// name, then what was found.
    pub fn message(&self) -> String {
        format!("{}: {}", self.check, self.detail)
    }

    /// What the row's `last_error` holds. The words before the code say that
    /// the recorder refused the file, and the rest is the server's own form.
    pub fn stored(&self) -> String {
        format!(
            "{REFUSED_BEFORE_UPLOAD}: NOT_A_RECORDING: {}",
            self.message()
        )
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.stored())
    }
}

/// What the create request takes from the file.
#[derive(Clone, Debug)]
pub struct Figures {
    pub video: VideoInfo,
    /// The bitrate of each audio track, in file order, in kbit/s.
    pub audio_kbps: Vec<u64>,
}

fn seconds(duration: u64, timescale: u32) -> Option<f64> {
    if timescale == 0 {
        return None;
    }
    // The ratio of two integers, each below 2^64: exact enough for a limit
    // measured in seconds.
    let s = duration as f64 / f64::from(timescale);
    (s.is_finite() && s > 0.0).then_some(s)
}

fn movie_seconds(media: &Media) -> Option<f64> {
    seconds(media.movie_duration, media.movie_timescale)
}

/// A track's own duration, or the movie's when the track says none.
fn track_seconds(track: &TrackFacts, movie: f64) -> f64 {
    seconds(track.duration, track.timescale).unwrap_or(movie)
}

fn handled<'a>(media: &'a Media, handler: &str) -> Vec<&'a TrackFacts> {
    media
        .tracks
        .iter()
        .filter(|t| t.handler.as_deref() == Some(handler))
        .collect()
}

/// Runs the checks in order. `declared_duration_s` is the recording's own
/// duration.
pub fn check(media: &Media, declared_duration_s: f64) -> Result<Figures, Refused> {
    // Container.
    if media.first_box.as_deref() != Some("ftyp") {
        let first = media.first_box.as_deref().unwrap_or("nothing");
        return Err(Refused::new(
            "container",
            format!("the first box is {first}, not ftyp"),
        ));
    }
    if !media
        .brands
        .iter()
        .any(|b| MP4_BRANDS.contains(&b.as_str()))
    {
        return Err(Refused::new(
            "container",
            format!("no MP4 brand in [{}]", media.brands.join(", ")),
        ));
    }

    // Index position.
    let Some(moov) = media.moov_offset else {
        return Err(Refused::new("indexPosition", "there is no moov"));
    };
    if !media.moov_complete {
        return Err(Refused::new("indexPosition", "the moov is cut short"));
    }
    if media.mvex || media.first_moof_offset.is_some() {
        return Err(Refused::new("indexPosition", "the file is fragmented"));
    }
    let Some(mdat) = media.first_mdat_offset else {
        return Err(Refused::new("indexPosition", "there is no mdat"));
    };
    if moov > mdat {
        return Err(Refused::new(
            "indexPosition",
            "the moov comes after the mdat",
        ));
    }

    // Video.
    let videos = handled(media, "vide");
    let [video] = videos.as_slice() else {
        return Err(Refused::new(
            "video",
            format!("{} video tracks, not 1", videos.len()),
        ));
    };
    if video.sample_entry.as_deref() != Some("avc1") {
        let found = video.sample_entry.as_deref().unwrap_or("none");
        return Err(Refused::new(
            "video",
            format!("the codec is {found}, not avc1"),
        ));
    }

    // Audio.
    let audios = handled(media, "soun");
    if media.track_count as usize > media.tracks.len() {
        return Err(Refused::new(
            "audio",
            format!("{} tracks, more than are read", media.track_count),
        ));
    }
    if audios.is_empty() || audios.len() > MAX_AUDIO_TRACKS {
        return Err(Refused::new(
            "audio",
            format!("{} audio tracks, not 1 to {MAX_AUDIO_TRACKS}", audios.len()),
        ));
    }
    if let Some(bad) = audios
        .iter()
        .find(|t| t.sample_entry.as_deref() != Some("mp4a"))
    {
        let found = bad.sample_entry.as_deref().unwrap_or("none");
        return Err(Refused::new(
            "audio",
            format!("an audio track is {found}, not mp4a"),
        ));
    }

    // Duration.
    let Some(movie) = movie_seconds(media) else {
        return Err(Refused::new("duration", "the file gives no duration"));
    };
    if movie > MAX_DURATION_S {
        return Err(Refused::new(
            "duration",
            format!("{movie:.1} s is over 3 hours"),
        ));
    }
    if !declared_duration_s.is_finite()
        || (movie - declared_duration_s).abs() > DURATION_TOLERANCE_S
    {
        return Err(Refused::new(
            "duration",
            format!("{movie:.1} s in the file, {declared_duration_s:.1} s declared"),
        ));
    }

    // Frame size.
    let (Some(width), Some(height)) = (video.width, video.height) else {
        return Err(Refused::new("frameSize", "the video gives no frame size"));
    };
    if width > MAX_WIDTH || height > MAX_HEIGHT {
        return Err(Refused::new(
            "frameSize",
            format!("{width}x{height} is over {MAX_WIDTH}x{MAX_HEIGHT}"),
        ));
    }

    // Average bitrate.
    let bits_per_s = media.file_len as f64 * 8.0 / movie;
    if !(MIN_BITS_PER_S..=MAX_BITS_PER_S).contains(&bits_per_s) {
        return Err(Refused::new(
            "averageBitrate",
            format!("{:.2} Mbps is outside 0.5 to 40", bits_per_s / 1_000_000.0),
        ));
    }

    figures(video, &audios, movie, width, height)
}

/// The create request's figures. One that comes out as nothing, or outside
/// what the request accepts, is a refusal and never replaced by another.
fn figures(
    video: &TrackFacts,
    audios: &[&TrackFacts],
    movie: f64,
    width: u32,
    height: u32,
) -> Result<Figures, Refused> {
    let kbps = |track: &TrackFacts, what: &str| -> Result<u64, Refused> {
        let kbps = (track.sample_bytes as f64 * 8.0 / track_seconds(track, movie) / 1000.0).round();
        if kbps.is_finite() && kbps >= 1.0 && kbps < u64::MAX as f64 {
            Ok(kbps as u64)
        } else {
            Err(Refused::new(
                "averageBitrate",
                format!("the {what} gives no bitrate"),
            ))
        }
    };
    for (what, n) in [("width", width), ("height", height)] {
        if n == 0 || n > MAX_DIMENSION {
            return Err(Refused::new(
                "frameSize",
                format!("the {what} {n} is outside 1 to {MAX_DIMENSION}"),
            ));
        }
    }
    let fps = video.sample_count as f64 / track_seconds(video, movie);
    if !fps.is_finite() || fps <= 0.0 {
        return Err(Refused::new("video", "the video gives no frame rate"));
    }
    Ok(Figures {
        video: VideoInfo {
            codec: "h264".to_string(),
            width,
            height,
            fps,
            bitrate_kbps: kbps(video, "video")?,
        },
        audio_kbps: audios
            .iter()
            .map(|t| kbps(t, "audio track"))
            .collect::<Result<_, _>>()?,
    })
}

#[cfg(test)]
mod tests;
