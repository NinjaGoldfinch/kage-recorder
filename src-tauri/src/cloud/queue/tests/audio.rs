//! Which audio a row uploads: the copy is made, described, sent and deleted,
//! and a row never sends the wrong audio. The copier is a fake.

use super::*;
use crate::cloud::audio::fake::FakeCopy;
use crate::cloud::auto::{AudioChoice, CloudPolicy};
use crate::cloud::queue::describe::fixed::Shaped;
use crate::lcu::GameflowPhase::Lobby;
use crate::recorder::audio::AudioPreset;

fn mic_layout() -> String {
    let preset = AudioPreset::GameMic {
        mic_device_id: None,
        mic_name: None,
        mic_container_id: None,
    };
    serde_json::to_string(&preset.layout()).unwrap()
}

fn choose(env: &Env, choice: AudioChoice) {
    let policy = CloudPolicy {
        audio: choice,
        ..env.db.get_cloud_policy().unwrap()
    };
    env.db.set_cloud_policy(&policy).unwrap();
    env.handle.policy_changed();
}

/// A finished three-track recording of `size` bytes with the mic layout.
fn three_tracks(env: &mut Env, size: usize, json: Option<String>) {
    let n = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
    let path = env.dir.join(format!("audio-{n}.mp4"));
    std::fs::write(&path, pattern(size)).unwrap();
    env.id = env
        .db
        .insert_recording(&NewRecording {
            path: path.to_string_lossy().to_string(),
            started_at: 1_764_870_000_000,
            duration_s: Some(1806.4),
            finished_at: Some(1),
            audio_tracks_json: json,
            ..Default::default()
        })
        .unwrap();
    *env.copier.tracks.lock().unwrap() = 3;
}

fn copy_of(env: &Env) -> PathBuf {
    crate::cloud::audio::copy_path(&PathBuf::from(
        env.db.upload_source(env.id).unwrap().unwrap().0,
    ))
}

#[tokio::test]
async fn a_file_that_needs_no_change_is_sent_as_it_is() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.enqueue().await;
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        assert!(env.copier.made.lock().unwrap().is_empty());
        assert!(!copy_of(&env).exists());
    })
    .await;
}

#[tokio::test]
async fn the_mix_is_a_copy_that_the_create_describes_and_done_deletes() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        three_tracks(&mut env, 3000, Some(mic_layout()));
        env.enqueue().await;
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        assert_eq!(*env.copier.made.lock().unwrap(), vec![vec![0]]);
        let row = env.row(env.id);
        assert!(row.source_path.ends_with(".upload.tmp"));
        assert_eq!(row.source_bytes, 3000);
        assert!(!copy_of(&env).exists());
    })
    .await;
}

/// Describes whichever file it is given from the recording's layout, and
/// remembers the paths, so a test sees which file the create was built from.
struct Echo(Mutex<Vec<PathBuf>>);

impl Describe for Echo {
    fn media(
        &self,
        path: &Path,
        recording: &crate::db::RecordingRow,
    ) -> Result<
        (
            crate::cloud::transfer::VideoInfo,
            Vec<crate::cloud::transfer::AudioInfo>,
        ),
        Refusal,
    > {
        self.0.lock().unwrap().push(path.to_path_buf());
        let layout: crate::recorder::audio::AudioLayout =
            serde_json::from_str(recording.audio_tracks_json.as_deref().unwrap_or("{}"))
                .map_err(|e| Refusal::Unreadable(e.to_string()))?;
        let audio = layout
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| crate::cloud::transfer::AudioInfo {
                index: i as u32,
                name: t.label.clone(),
                codec: "aac".into(),
                bitrate_kbps: 128,
            })
            .collect();
        Ok((video(), audio))
    }
}

#[tokio::test]
async fn the_create_describes_the_copy_and_names_its_tracks_from_the_kept_layout() {
    for (choice, name) in [
        (AudioChoice::Mix, "Everything"),
        (AudioChoice::Game, "Game"),
    ] {
        within(async {
            let echo = Arc::new(Echo(Mutex::default()));
            let mut env = Env::with(
                3000,
                1000,
                Arc::clone(&echo) as Arc<dyn Describe>,
                Duration::from_millis(20),
            )
            .await;
            three_tracks(&mut env, 3000, Some(mic_layout()));
            choose(&env, choice);
            env.enqueue().await;
            env.phase(Lobby);
            env.until_state(env.id, UploadState::Done).await;
            let seen = echo.0.lock().unwrap().clone();
            assert_eq!(seen.len(), 1);
            assert!(seen[0].to_string_lossy().ends_with(".upload.tmp"));
            let body = env.fake.calls("POST", "/v1/uploads")[0].json();
            let audio = body["audio"].as_array().unwrap();
            assert_eq!(audio.len(), 1);
            assert_eq!(audio[0]["name"], json!(name));
        })
        .await;
    }
}

#[tokio::test]
async fn an_unreadable_recording_is_never_sent_whole_under_mix_or_game() {
    for choice in [AudioChoice::Mix, AudioChoice::Game] {
        within(async {
            let mut env = Env::new(3000, 1000).await;
            three_tracks(&mut env, 3000, Some(mic_layout()));
            *env.copier.tracks_error.lock().unwrap() = Some("busy".into());
            choose(&env, choice);
            env.enqueue().await;
            env.phase(Lobby);
            until(|| env.row(env.id).attempts == 1).await;
            assert_ne!(env.state(env.id), UploadState::Done);
            assert_eq!(env.requests_but_sync(), 0);
        })
        .await;
    }
}

#[tokio::test]
async fn a_copy_that_is_not_made_is_a_failed_attempt_with_a_backoff() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        three_tracks(&mut env, 3000, Some(mic_layout()));
        *env.copier.fail.lock().unwrap() = Some("no ffmpeg to make the upload copy".into());
        env.enqueue().await;
        env.phase(Lobby);
        until(|| env.row(env.id).attempts == 1).await;
        let row = env.row(env.id);
        assert_eq!(
            row.last_error.as_deref(),
            Some("no ffmpeg to make the upload copy")
        );
        assert!(row.next_attempt_at.is_some());
        assert_ne!(row.state, UploadState::Failed);
        assert_eq!(env.requests_but_sync(), 0);
    })
    .await;
}

#[tokio::test]
async fn no_room_keeps_the_row_queued_and_a_policy_change_clears_the_wait() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        three_tracks(&mut env, 3000, Some(mic_layout()));
        *env.copier.free.lock().unwrap() = 0;
        env.enqueue().await;
        env.phase(Lobby);
        env.until_waiting(UploadWait::NoDiskSpace).await;
        assert_eq!(env.state(env.id), UploadState::Queued);
        assert_eq!(env.requests_but_sync(), 0);
        assert!(env.copier.made.lock().unwrap().is_empty());

        // `all` needs no copy, so the wait for room must not outlive the choice.
        choose(&env, AudioChoice::All);
        env.until_state(env.id, UploadState::Done).await;
        assert!(env.copier.made.lock().unwrap().is_empty());
    })
    .await;
}

#[tokio::test]
async fn room_is_asked_for_with_the_recording_floor() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        three_tracks(&mut env, 3000, Some(mic_layout()));
        // Room for the copy alone, but not for the floor on top of it.
        *env.copier.free.lock().unwrap() = 3000;
        env.enqueue().await;
        env.phase(Lobby);
        env.until_waiting(UploadWait::NoDiskSpace).await;
        *env.copier.free.lock().unwrap() = u64::MAX;
        env.handle.network_changed();
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn game_only_with_no_game_track_fails_closed_and_retry_works_after_a_change() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        three_tracks(&mut env, 3000, None);
        choose(&env, AudioChoice::Game);
        env.enqueue().await;
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Failed).await;
        let row = env.row(env.id);
        assert!(row.last_error.unwrap().contains("Settings → Cloud"));
        assert!(env.db.upload_refused_stamp(env.id).unwrap().is_none());
        assert!(env.copier.made.lock().unwrap().is_empty());
        assert_eq!(env.requests_but_sync(), 0);

        choose(&env, AudioChoice::All);
        assert!(env.handle.retry(env.id).await.unwrap());
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn game_only_copies_the_game_stem() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        three_tracks(&mut env, 3000, Some(mic_layout()));
        choose(&env, AudioChoice::Game);
        env.enqueue().await;
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        assert_eq!(*env.copier.made.lock().unwrap(), vec![vec![1]]);
    })
    .await;
}

#[tokio::test]
async fn a_cancel_deletes_the_copy() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        three_tracks(&mut env, 3000, Some(mic_layout()));
        env.stalled(1).await;
        assert!(copy_of(&env).exists());
        env.handle.cancel(env.id).await.unwrap();
        until(|| !copy_of(&env).exists()).await;
    })
    .await;
}

#[tokio::test]
async fn a_missing_copy_with_no_server_upload_is_made_again() {
    within(async {
        let mut env = Env::with(
            3000,
            1000,
            Arc::new(Fixed(Ok((video(), audio())))),
            Duration::from_secs(5),
        )
        .await;
        three_tracks(&mut env, 3000, Some(mic_layout()));
        env.enqueue().await;
        let copy = copy_of(&env);
        env.db
            .upload_set_source(env.id, &copy.to_string_lossy(), 4)
            .unwrap();
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        assert_eq!(env.copier.made.lock().unwrap().len(), 1);
    })
    .await;
}

#[tokio::test]
async fn a_copy_that_fails_the_shape_check_is_deleted_and_the_recording_is_stamped() {
    within(async {
        let mut env = Env::with(
            3000,
            1000,
            Arc::new(Shaped("refused before upload: NOT_A_RECORDING: x".into())),
            Duration::from_millis(20),
        )
        .await;
        three_tracks(&mut env, 3000, Some(mic_layout()));
        env.enqueue().await;
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Failed).await;
        let recording = env.db.upload_source(env.id).unwrap().unwrap().0;
        assert_eq!(env.row(env.id).source_path, recording);
        assert!(!copy_of(&env).exists());
        let stamp = env.db.upload_refused_stamp(env.id).unwrap().unwrap();
        assert_eq!(stamp.bytes, 3000);
        assert!(
            env.handle
                .retry(env.id)
                .await
                .unwrap_err()
                .contains("has not changed")
        );
    })
    .await;
}

#[tokio::test]
async fn the_sweep_keeps_a_copy_only_for_a_row_that_still_names_it() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        three_tracks(&mut env, 3000, Some(mic_layout()));
        let copy = copy_of(&env);
        std::fs::write(&copy, b"x").unwrap();
        // No row: swept.
        sweep_copies(&env.db);
        assert!(!copy.exists());
        // A failed row that names it: kept. Queued but not naming it: swept.
        env.enqueue().await;
        std::fs::write(&copy, b"x").unwrap();
        sweep_copies(&env.db);
        assert!(!copy.exists());
        std::fs::write(&copy, b"x").unwrap();
        env.db
            .upload_set_source(env.id, &copy.to_string_lossy(), 1)
            .unwrap();
        env.db
            .upload_refused(env.id, UploadState::Failed, "x")
            .unwrap();
        sweep_copies(&env.db);
        assert!(copy.exists());
        env.db.upload_mark_cancelled(env.id).unwrap();
        sweep_copies(&env.db);
        assert!(!copy.exists());
    })
    .await;
}

#[test]
fn the_fake_copier_is_the_one_the_env_holds() {
    let copier = FakeCopy::with_tracks(2);
    assert_eq!(*copier.tracks.lock().unwrap(), 2);
}
