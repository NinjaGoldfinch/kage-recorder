//! Dev/macOS `Recorder` backend. Does no real capture — it simulates
//! encoder start/stop latency and produces an output file, so the rest of
//! the app (state machine, VOD library, review UI) is fully developable
//! without a capture backend or Windows. See DEVELOPMENT.md §2.2 and §9.

use super::audio::AudioPreset;
use super::{RecordConfig, Recorder, RecorderError, RecordingOutput};
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

pub struct StubRecorder {
    active: Option<RecordConfig>,
}

impl StubRecorder {
    pub fn new() -> Self {
        Self { active: None }
    }
}

impl Default for StubRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder for StubRecorder {
    fn start(&mut self, config: RecordConfig) -> Result<(), RecorderError> {
        if self.active.is_some() {
            return Err(RecorderError::AlreadyRecording);
        }
        fs::create_dir_all(&config.output_dir)?;
        thread::sleep(Duration::from_millis(150)); // simulated encoder spin-up
        self.active = Some(config);
        Ok(())
    }

    fn stop(&mut self) -> Result<RecordingOutput, RecorderError> {
        let config = self.active.take().ok_or(RecorderError::NotRecording)?;
        thread::sleep(Duration::from_millis(150)); // simulated finalize/mux

        let dest = config.expected_output_path();
        match fixture_path() {
            Some(fixture) => {
                fs::copy(fixture, &dest)?;
            }
            None => {
                // No sample fixture checked in — write a placeholder so
                // downstream code (library scan, DB row, review UI) has a
                // real file to point at.
                fs::write(&dest, b"KAGE_STUB_PLACEHOLDER")?;
            }
        }

        // The fixture has no audio at all (see docs/dev-portal.md's known
        // limits), so reporting the preset's real layout would be a lie the
        // review player then renders a stem picker for. One nominal track is
        // the honest answer and keeps the persisted shape exercised.
        Ok(RecordingOutput {
            path: dest,
            audio: AudioPreset::Game.layout(),
            problems: Vec::new(),
            duration_s: None,
            remux: crate::settle::StepState::NotNeeded,
            video_bitrate_bps: None,
        })
    }

    fn is_recording(&self) -> bool {
        self.active.is_some()
    }

    fn backend_name(&self) -> String {
        "stub".to_string()
    }

    fn current_file(&self) -> Option<PathBuf> {
        self.active.as_ref().map(RecordConfig::expected_output_path)
    }

    /// What `stop` will report, for the same reason.
    fn current_audio(&self) -> Option<super::audio::AudioLayout> {
        self.active.as_ref().map(|_| AudioPreset::Game.layout())
    }
}

fn fixture_path() -> Option<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("fixtures")
        .join("sample.mp4");
    path.exists().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_then_stop_produces_a_file() {
        let dir = std::env::temp_dir().join(format!("kage-test-{}", std::process::id()));
        let mut rec = StubRecorder::new();

        rec.start(RecordConfig {
            output_dir: dir.clone(),
            file_stem: "test".into(),
            ..Default::default()
        })
        .unwrap();
        assert!(rec.is_recording());
        assert_eq!(rec.current_file(), Some(dir.join("test.mp4")));

        let output = rec.stop().unwrap();
        assert!(!rec.is_recording());
        assert_eq!(rec.current_file(), None);
        assert!(output.path.exists());
        assert_eq!(output.audio.tracks.len(), 1);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stop_without_start_errors() {
        let mut rec = StubRecorder::new();
        assert!(matches!(rec.stop(), Err(RecorderError::NotRecording)));
    }

    #[test]
    fn double_start_errors() {
        let dir = std::env::temp_dir().join(format!("kage-test2-{}", std::process::id()));
        let mut rec = StubRecorder::new();
        rec.start(RecordConfig {
            output_dir: dir.clone(),
            file_stem: "test".into(),
            ..Default::default()
        })
        .unwrap();

        let second = rec.start(RecordConfig {
            output_dir: dir.clone(),
            file_stem: "test2".into(),
            ..Default::default()
        });
        assert!(matches!(second, Err(RecorderError::AlreadyRecording)));

        rec.stop().unwrap();
        fs::remove_dir_all(&dir).ok();
    }
}
