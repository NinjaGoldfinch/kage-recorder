//! A file the recorder's own check refuses is `failed` before anything is
//! sent, and is not queued again until it changes.

use super::*;
use crate::cloud::queue::describe::fixed::Shaped;
use crate::lcu::GameflowPhase::Lobby;

const WHY: &str = "refused before upload: NOT_A_RECORDING: video: the codec is hvc1, not avc1";

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/preflight")
}

async fn refused_env() -> Env {
    let env = Env::with(
        3000,
        1000,
        Arc::new(Shaped(WHY.into())),
        Duration::from_millis(20),
    )
    .await;
    env.enqueue().await;
    env.phase(Lobby);
    env.until_state(env.id, UploadState::Failed).await;
    env
}

fn append(path: &Path) {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(b"more")
        .unwrap();
}

#[tokio::test]
async fn a_file_that_fails_the_check_is_failed_with_its_reason_and_nothing_is_sent() {
    within(async {
        let env = refused_env().await;
        let row = env.row(env.id);
        assert_eq!(row.last_error.as_deref(), Some(WHY));
        assert_eq!(env.requests_but_sync(), 0);
        let stamp = env.db.upload_refused_stamp(env.id).unwrap().unwrap();
        assert_eq!(stamp.bytes, 3000);
        assert_eq!(stamp.why, WHY);
    })
    .await;
}

#[tokio::test]
async fn the_refusal_is_published_like_every_row_write() {
    within(async {
        let env = refused_env().await;
        env.barrier().await;
        assert_eq!(env.states(env.id).last(), Some(&Some(UploadState::Failed)));
    })
    .await;
}

#[tokio::test]
async fn a_refused_file_is_not_retried_or_queued_until_it_changes() {
    within(async {
        let env = refused_env().await;
        let want = format!("the file has not changed since it was refused: {WHY}");
        assert_eq!(env.handle.retry(env.id).await.unwrap_err(), want);
        assert_eq!(env.handle.enqueue(env.id).await.unwrap_err(), want);
        assert_eq!(env.state(env.id), UploadState::Failed);

        append(&env.path(env.id));
        assert!(env.handle.retry(env.id).await.unwrap());
        until(|| {
            env.db
                .upload_refused_stamp(env.id)
                .unwrap()
                .is_some_and(|s| s.bytes == 3004)
        })
        .await;
        assert_eq!(env.requests_but_sync(), 0);

        append(&env.path(env.id));
        assert_eq!(
            env.handle.enqueue(env.id).await.unwrap(),
            Enqueued::Requeued
        );
    })
    .await;
}

#[tokio::test]
async fn a_file_that_could_not_be_read_is_not_held_back() {
    within(async {
        let env = Env::with(
            3000,
            1000,
            Arc::new(Fixed(Err("no reader here".into()))),
            Duration::from_millis(20),
        )
        .await;
        env.enqueue().await;
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Failed).await;
        assert!(env.db.upload_refused_stamp(env.id).unwrap().is_none());
        assert!(env.handle.retry(env.id).await.unwrap());
    })
    .await;
}

/// The recording `fixture` is, as a finished row declaring `duration_s`.
fn recording_of(env: &Env, fixture: &str, duration_s: f64) -> i64 {
    let n = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
    let path = env.dir.join(format!("fixture-{n}.mp4"));
    std::fs::copy(fixtures().join(fixture), &path).unwrap();
    env.db
        .insert_recording(&NewRecording {
            path: path.to_string_lossy().to_string(),
            started_at: 1_764_870_000_000,
            duration_s: Some(duration_s),
            finished_at: Some(1),
            ..Default::default()
        })
        .unwrap()
}

#[tokio::test]
async fn a_good_recording_is_created_with_the_figures_its_file_gives() {
    within(async {
        // The size of `good.mp4`, which the fake server holds the upload to.
        let env = Env::with(61_522, 1000, Arc::new(OwnReader), Duration::from_millis(20)).await;
        let id = recording_of(&env, "good.mp4", 0.5);
        env.handle.enqueue(id).await.unwrap();
        env.phase(Lobby);
        env.until_state(id, UploadState::Done).await;
        let created: serde_json::Value =
            serde_json::from_slice(&env.fake.calls("POST", "/v1/uploads").last().unwrap().body)
                .unwrap();
        let cases: serde_json::Value =
            serde_json::from_slice(&std::fs::read(fixtures().join("cases.json")).unwrap()).unwrap();
        let good = &cases[0];
        assert_eq!(good["file"], "good.mp4");
        for key in ["codec", "width", "height", "bitrateKbps"] {
            assert_eq!(created["video"][key], good["video"][key], "{key}");
        }
        assert_eq!(
            created["video"]["fps"].as_f64(),
            good["video"]["fps"].as_f64()
        );
        let names: Vec<_> = created["audio"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].clone())
            .collect();
        assert_eq!(names, ["Everything", "Track 2"]);
        for i in 0..2 {
            assert_eq!(created["audio"][i]["index"], i);
            assert_eq!(created["audio"][i]["codec"], good["audio"][i]["codec"]);
            assert_eq!(
                created["audio"][i]["bitrateKbps"],
                good["audio"][i]["bitrateKbps"]
            );
        }
    })
    .await;
}

#[tokio::test]
async fn a_fragmented_recording_is_refused_and_nothing_is_sent() {
    within(async {
        let env = Env::with(3000, 1000, Arc::new(OwnReader), Duration::from_millis(20)).await;
        let id = recording_of(&env, "fragmented.mp4", 0.5);
        env.handle.enqueue(id).await.unwrap();
        env.phase(Lobby);
        env.until_state(id, UploadState::Failed).await;
        assert_eq!(
            env.row(id).last_error.as_deref(),
            Some("refused before upload: NOT_A_RECORDING: indexPosition: the file is fragmented")
        );
        assert_eq!(env.requests_but_sync(), 0);
        assert!(env.db.upload_refused_stamp(id).unwrap().is_some());
    })
    .await;
}
