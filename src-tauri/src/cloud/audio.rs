//! Which audio an upload carries, and the copy that carries it: see
//! docs/cloud.md, "Which audio is uploaded".
//!
//! [`select`], [`copy_path`] and [`copy_args`] are pure. [`UploadCopy`] is the
//! seam to the file system and ffmpeg, so the queue's tests use a fake and
//! only [`FfmpegCopy`] starts a process. The recording itself is never opened
//! for writing: a changed file is a copy beside it, and the copy is what is
//! uploaded.

use super::auto::AudioChoice;
use crate::db::reconcile::recovered_layout;
use crate::mp4::media;
use crate::recorder::audio::{AudioLayout, AudioSourceKind, AudioTrackSpec};
use crate::{retention, warn};
use std::ffi::OsString;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// What an upload does with a recording's audio tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Upload the file as it is.
    Keep,
    /// Upload a copy with these audio tracks of the file, in this order. The
    /// layout describes the copy's tracks.
    Copy {
        tracks: Vec<usize>,
        layout: AudioLayout,
    },
    /// The choice is `game` and the recording has no track that carries only
    /// the game. Nothing is copied or sent.
    NoGameStem,
}

/// The stored layout, when it parses and has as many tracks as the file.
fn matching_layout(audio_tracks_json: Option<&str>, file_tracks: usize) -> Option<AudioLayout> {
    audio_tracks_json
        .and_then(|json| serde_json::from_str::<AudioLayout>(json).ok())
        .filter(|layout| layout.tracks.len() == file_tracks)
}

/// The track that carries the game alone: the first whose sources are exactly
/// one index and that index names the game in the layout's sources. A layout
/// recovered from a file has no sources, so it has no such track.
fn game_stem(layout: &AudioLayout) -> Option<usize> {
    layout.tracks.iter().position(|track| {
        matches!(track.sources.as_slice(), [only]
            if layout.sources.get(*only) == Some(&AudioSourceKind::Game))
    })
}

/// Decides which tracks `choice` uploads from a file with `file_tracks` audio
/// tracks and the recording's stored layout.
pub fn select(
    choice: AudioChoice,
    audio_tracks_json: Option<&str>,
    file_tracks: usize,
) -> Selection {
    let layout = matching_layout(audio_tracks_json, file_tracks);
    match choice {
        AudioChoice::All => Selection::Keep,
        AudioChoice::Mix => {
            if file_tracks <= 1 {
                return Selection::Keep;
            }
            let (sources, spec) = match layout {
                Some(layout) => (layout.sources, layout.tracks[0].clone()),
                None => (
                    Vec::new(),
                    recovered_layout(
                        &AudioLayout {
                            sources: Vec::new(),
                            tracks: Vec::new(),
                        },
                        file_tracks,
                    )
                    .map_or_else(
                        || AudioTrackSpec {
                            label: "Everything".to_string(),
                            sources: Vec::new(),
                        },
                        |l| l.tracks[0].clone(),
                    ),
                ),
            };
            Selection::Copy {
                tracks: vec![0],
                layout: AudioLayout {
                    sources,
                    tracks: vec![spec],
                },
            }
        }
        AudioChoice::Game => {
            let Some(layout) = layout else {
                return Selection::NoGameStem;
            };
            let Some(stem) = game_stem(&layout) else {
                return Selection::NoGameStem;
            };
            if file_tracks == 1 {
                return Selection::Keep;
            }
            let spec = layout.tracks[stem].clone();
            Selection::Copy {
                tracks: vec![stem],
                layout: AudioLayout {
                    sources: layout.sources,
                    tracks: vec![spec],
                },
            }
        }
    }
}

/// Where the upload copy of a recording is written: beside it, as
/// `<stem>.upload.tmp`. Not a video extension, so the library never imports it.
pub fn copy_path(recording: &Path) -> PathBuf {
    recording.with_extension("upload.tmp")
}

/// Whether `path` is the upload copy of `recording`.
pub fn is_copy_of(path: &Path, recording: &Path) -> bool {
    path == copy_path(recording)
}

/// ffmpeg's arguments for copying the video and the audio `tracks` (indices
/// among the file's audio streams) of `src` into `dst`. Streams are copied,
/// never re-encoded.
pub fn copy_args(src: &Path, dst: &Path, tracks: &[usize]) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"]
        .into_iter()
        .map(OsString::from)
        .collect();
    args.push(src.into());
    args.push("-map".into());
    args.push("0:v:0".into());
    for track in tracks {
        args.push("-map".into());
        args.push(format!("0:a:{track}").into());
    }
    for arg in [
        "-c",
        "copy",
        "-movflags",
        "+faststart",
        "-disposition:a:0",
        "default",
        "-f",
        "mp4",
    ] {
        args.push(arg.into());
    }
    args.push(dst.into());
    args
}

/// Deletes the upload copy of `recording`, when there is one. Best effort: a
/// copy that cannot be removed now (a part read has it open) is swept later.
pub fn remove_copy(recording: &Path) {
    let copy = copy_path(recording);
    if let Err(e) = std::fs::remove_file(&copy)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        warn!("cloud", "could not delete {}: {e}", copy.display());
    }
}

/// The file system and ffmpeg, for the queue.
pub trait UploadCopy: Send + Sync {
    /// How many audio tracks the file at `path` has.
    fn audio_tracks(&self, path: &Path) -> Result<usize, String>;
    /// Free bytes on the volume holding `dir`.
    fn free_bytes(&self, dir: &Path) -> u64;
    /// Writes `dst` from `src` with only the audio `tracks`. `cancel` is set
    /// when the run is dropped: the copy then stops, and `dst` is removed.
    /// On any failure `dst` is removed too.
    fn make(
        &self,
        src: &Path,
        dst: &Path,
        tracks: &[usize],
        cancel: &AtomicBool,
    ) -> Result<(), String>;
}

/// The real copier: stream copy through the bundled ffmpeg.
pub struct FfmpegCopy {
    pub ffmpeg: Option<PathBuf>,
}

/// How much of ffmpeg's stderr is kept for a failure message.
const STDERR_KEEP: usize = 4096;

impl UploadCopy for FfmpegCopy {
    fn audio_tracks(&self, path: &Path) -> Result<usize, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let media = media::read(&mut BufReader::new(file)).map_err(|e| e.to_string())?;
        Ok(media
            .tracks
            .iter()
            .filter(|t| t.handler.as_deref() == Some("soun"))
            .count())
    }

    fn free_bytes(&self, dir: &Path) -> u64 {
        retention::free_space_bytes(dir).unwrap_or(u64::MAX)
    }

    fn make(
        &self,
        src: &Path,
        dst: &Path,
        tracks: &[usize],
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let ffmpeg = self
            .ffmpeg
            .as_ref()
            .ok_or("no ffmpeg to make the upload copy")?;
        let result = run_ffmpeg(ffmpeg, src, dst, tracks, cancel);
        if result.is_err() {
            let _ = std::fs::remove_file(dst);
        }
        result
    }
}

fn run_ffmpeg(
    ffmpeg: &Path,
    src: &Path,
    dst: &Path,
    tracks: &[usize],
    cancel: &AtomicBool,
) -> Result<(), String> {
    use std::process::Stdio;
    let mut child = crate::ffmpeg_command(ffmpeg)
        .args(copy_args(src, dst, tracks))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start ffmpeg: {e}"))?;
    // Read while ffmpeg runs: a pipe read only after exit can fill and stall it.
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut kept: Vec<u8> = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let mut buf = [0u8; 1024];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                kept.extend_from_slice(&buf[..n]);
                if kept.len() > STDERR_KEEP {
                    let cut = kept.len() - STDERR_KEEP;
                    kept.drain(..cut);
                }
            }
        }
        String::from_utf8_lossy(&kept).trim().to_string()
    });
    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            let _ = std::fs::remove_file(dst);
            return Err("the copy was stopped".to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!("could not wait for ffmpeg: {e}"));
            }
        }
    };
    let stderr = reader.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        warn!("cloud", "ffmpeg could not make the upload copy: {stderr}");
        Err(format!("ffmpeg could not make the upload copy ({status})"))
    }
}

/// Sets the flag when dropped: the run that held it was dropped, so a copy in
/// flight stops.
pub struct StopOnDrop(pub std::sync::Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Mutex;

    /// A copier with settable answers. `make` copies the whole file, so the
    /// copy is the recording's size.
    pub struct FakeCopy {
        pub tracks: Mutex<usize>,
        pub free: Mutex<u64>,
        pub fail: Mutex<Option<String>>,
        pub made: Mutex<Vec<Vec<usize>>>,
        /// When set, counting the file's tracks fails with this.
        pub tracks_error: Mutex<Option<String>>,
    }

    impl FakeCopy {
        /// One audio track and plenty of room: every selection is `Keep`.
        pub fn one_track() -> Self {
            Self::with_tracks(1)
        }

        pub fn with_tracks(tracks: usize) -> Self {
            Self {
                tracks: Mutex::new(tracks),
                free: Mutex::new(u64::MAX),
                fail: Mutex::new(None),
                made: Mutex::new(Vec::new()),
                tracks_error: Mutex::new(None),
            }
        }
    }

    impl UploadCopy for FakeCopy {
        fn audio_tracks(&self, _path: &Path) -> Result<usize, String> {
            if let Some(why) = self.tracks_error.lock().unwrap().clone() {
                return Err(why);
            }
            Ok(*self.tracks.lock().unwrap())
        }

        fn free_bytes(&self, _dir: &Path) -> u64 {
            *self.free.lock().unwrap()
        }

        fn make(
            &self,
            src: &Path,
            dst: &Path,
            tracks: &[usize],
            _cancel: &AtomicBool,
        ) -> Result<(), String> {
            if let Some(why) = self.fail.lock().unwrap().clone() {
                return Err(why);
            }
            self.made.lock().unwrap().push(tracks.to_vec());
            std::fs::copy(src, dst)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::audio::AudioPreset;

    fn json(preset: &AudioPreset) -> String {
        serde_json::to_string(&preset.layout()).unwrap()
    }

    fn mic() -> AudioPreset {
        AudioPreset::GameMic {
            mic_device_id: None,
            mic_name: None,
            mic_container_id: None,
        }
    }

    fn discord() -> AudioPreset {
        AudioPreset::GameMicDiscord {
            mic_device_id: None,
            mic_name: None,
            mic_container_id: None,
        }
    }

    fn labels(selection: &Selection) -> Vec<&str> {
        match selection {
            Selection::Copy { layout, .. } => {
                layout.tracks.iter().map(|t| t.label.as_str()).collect()
            }
            _ => Vec::new(),
        }
    }

    #[test]
    fn all_keeps_the_file_for_every_layout() {
        for (preset, n) in [
            (AudioPreset::Game, 1),
            (mic(), 3),
            (discord(), 4),
            (AudioPreset::Desktop, 2),
        ] {
            assert_eq!(
                select(AudioChoice::All, Some(&json(&preset)), n),
                Selection::Keep
            );
        }
        assert_eq!(select(AudioChoice::All, None, 3), Selection::Keep);
    }

    #[test]
    fn mix_keeps_a_one_track_file_and_copies_track_zero_otherwise() {
        let game = json(&AudioPreset::Game);
        assert_eq!(select(AudioChoice::Mix, Some(&game), 1), Selection::Keep);
        assert_eq!(select(AudioChoice::Mix, None, 1), Selection::Keep);
        for (preset, n, label) in [
            (mic(), 3, "Everything"),
            (discord(), 4, "Everything"),
            (AudioPreset::Desktop, 2, "System audio"),
        ] {
            let s = select(AudioChoice::Mix, Some(&json(&preset)), n);
            assert!(matches!(&s, Selection::Copy { tracks, .. } if tracks == &[0]));
            assert_eq!(labels(&s), vec![label]);
        }
    }

    #[test]
    fn mix_without_a_usable_layout_is_named_everything() {
        for stored in [None, Some("not json"), Some(json(&mic()).as_str())] {
            let s = select(AudioChoice::Mix, stored, 4);
            assert!(matches!(&s, Selection::Copy { tracks, .. } if tracks == &[0]));
            assert_eq!(labels(&s), vec!["Everything"]);
        }
    }

    #[test]
    fn game_takes_the_stem_of_each_preset() {
        let one = select(AudioChoice::Game, Some(&json(&AudioPreset::Game)), 1);
        assert_eq!(one, Selection::Keep);
        for (preset, n, stem) in [
            (mic(), 3, 1),
            (discord(), 4, 1),
            (AudioPreset::Desktop, 2, 1),
        ] {
            let s = select(AudioChoice::Game, Some(&json(&preset)), n);
            assert!(matches!(&s, Selection::Copy { tracks, .. } if tracks == &[stem]));
            assert_eq!(labels(&s), vec!["Game"]);
        }
    }

    #[test]
    fn game_fails_closed_without_a_game_only_track() {
        let custom = AudioPreset::Custom {
            sources: vec![AudioSourceKind::Game, AudioSourceKind::Desktop],
            tracks: vec![
                AudioTrackSpec {
                    label: "Mix".into(),
                    sources: vec![0, 1],
                },
                AudioTrackSpec {
                    label: "Desktop".into(),
                    sources: vec![1],
                },
            ],
        };
        assert_eq!(
            select(AudioChoice::Game, Some(&json(&custom)), 2),
            Selection::NoGameStem
        );
        // No layout, an unparseable one, a count that disagrees, and a layout
        // `reconcile` recovered (it has no sources).
        assert_eq!(select(AudioChoice::Game, None, 3), Selection::NoGameStem);
        assert_eq!(
            select(AudioChoice::Game, Some("{"), 3),
            Selection::NoGameStem
        );
        assert_eq!(
            select(AudioChoice::Game, Some(&json(&mic())), 2),
            Selection::NoGameStem
        );
        let recovered = recovered_layout(&mic().layout(), 3).unwrap();
        assert!(recovered.sources.is_empty());
        let stored = serde_json::to_string(&recovered).unwrap();
        assert_eq!(
            select(AudioChoice::Game, Some(&stored), 3),
            Selection::NoGameStem
        );
    }

    #[test]
    fn the_copy_sits_beside_the_recording_and_is_not_a_video() {
        let copy = copy_path(Path::new("/r/game one.mp4"));
        assert_eq!(copy, PathBuf::from("/r/game one.upload.tmp"));
        assert!(is_copy_of(&copy, Path::new("/r/game one.mp4")));
        assert!(!is_copy_of(
            Path::new("/r/game one.mp4"),
            Path::new("/r/game one.mp4")
        ));
    }

    #[test]
    fn copy_args_copy_streams_and_map_the_kept_tracks_in_order() {
        let args: Vec<String> = copy_args(Path::new("a.mp4"), Path::new("a.upload.tmp"), &[2, 0])
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let line = args.join(" ");
        assert!(line.starts_with(
            "-nostdin -hide_banner -loglevel error -y -i a.mp4 -map 0:v:0 -map 0:a:2 -map 0:a:0 "
        ));
        assert!(line.contains("-c copy"));
        assert!(line.ends_with("-f mp4 a.upload.tmp"));
        assert!(!line.contains("libx264") && !line.contains("-c:a"));
    }

    #[test]
    fn a_real_copy_keeps_the_chosen_tracks_and_leaves_the_recording_alone() {
        use crate::recorder::remux::fixtures;
        let Some(ffmpeg) = fixtures::ffmpeg() else {
            return;
        };
        let dir = fixtures::dir("upload-copy");
        let src = dir.join("rec.mp4");
        if fixtures::fragmented(&ffmpeg, &src, 3).is_none() {
            return;
        }
        let before = std::fs::metadata(&src).unwrap();
        let copier = FfmpegCopy {
            ffmpeg: Some(ffmpeg),
        };
        assert_eq!(copier.audio_tracks(&src), Ok(3));
        let dst = copy_path(&src);
        let stop = AtomicBool::new(false);
        copier.make(&src, &dst, &[1], &stop).unwrap();
        assert_eq!(copier.audio_tracks(&dst), Ok(1));
        let after = std::fs::metadata(&src).unwrap();
        assert_eq!(before.len(), after.len());
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
        remove_copy(&src);
        assert!(!dst.exists());
        // A stopped copy leaves nothing behind.
        stop.store(true, Ordering::SeqCst);
        assert!(copier.make(&src, &dst, &[0], &stop).is_err());
        assert!(!dst.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_no_ffmpeg_the_copy_says_so() {
        let copier = FfmpegCopy { ffmpeg: None };
        let stop = AtomicBool::new(false);
        let err = copier
            .make(Path::new("a.mp4"), Path::new("a.upload.tmp"), &[0], &stop)
            .unwrap_err();
        assert_eq!(err, "no ffmpeg to make the upload copy");
    }
}
