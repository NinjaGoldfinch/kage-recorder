//! The skin call as the queue runs it, against the loopback fake: when it is
//! sent, what is remembered, and what is tried again. The route, the body and
//! the meaning of each status are tested as data in `cloud/skin.rs`.

use super::*;
use crate::db::MatchMetadata;

const MINUTE_MS: i64 = 60_000;

impl Env {
    /// The skin of the first recording, as a poll or the archive left it.
    fn has_skin(&self, skin: i64) {
        self.db.fill_skin(self.id, skin).unwrap();
    }

    fn skin_sent_for(&self) -> Option<String> {
        self.db
            .upload_queue_rows()
            .unwrap()
            .into_iter()
            .find(|r| r.upload.recording_id == self.id)
            .and_then(|r| r.skin_sent_for)
    }

    /// Makes the queue plan, which is how time passing is noticed.
    async fn plan_again(&self) {
        self.handle.network_changed();
        self.barrier().await;
    }
}

#[tokio::test]
async fn the_skin_is_sent_once_per_vod_id_with_the_stored_value() {
    within(async {
        let mut env = Env::new(2000, 1000).await;
        env.has_skin(6);
        env.uploaded().await;
        until(|| env.skins().len() == 1).await;

        let call = &env.skins()[0];
        assert_eq!(call.header("content-type"), Some("application/json"));
        assert_eq!(call.body, br#"{"skinId":6}"#);
        until(|| env.skin_sent_for().is_some()).await;
        assert_eq!(env.skin_sent_for().as_deref(), Some("VOD1"));
        assert_eq!(env.state(env.id), UploadState::Done);

        env.plan_again().await;
        env.settled();
        env.restart().await;
        env.phase(GameflowPhase::Lobby);
        env.plan_again().await;
        assert_eq!(env.skins().len(), 1, "a restart does not send it again");
    })
    .await;
}

#[tokio::test]
async fn a_chroma_is_sent_as_the_game_reported_it() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.has_skin(23);
        env.uploaded().await;
        until(|| env.skins().len() == 1).await;
        assert_eq!(env.skins()[0].json(), json!({ "skinId": 23 }));
        assert_eq!(env.skins()[0].body, br#"{"skinId":23}"#);
    })
    .await;
}

#[tokio::test]
async fn no_skin_means_no_call() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.uploaded().await;
        env.plan_again().await;
        env.settled();
        env.barrier().await;
        assert!(env.skins().is_empty());
        assert_eq!(env.skin_sent_for(), None);
    })
    .await;
}

#[tokio::test]
async fn a_5xx_is_tried_again_on_the_backoff_and_the_upload_stays_done() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.tweak(|k| k.skin = vec![(500, envelope("INTERNAL"))]);
        env.has_skin(6);
        env.uploaded().await;
        until(|| env.skins().len() == 1).await;
        env.plan_again().await;
        assert_eq!(env.skin_sent_for(), None);
        assert_eq!(env.skins().len(), 1, "inside the backoff");

        env.clock.fetch_add(31_000, Ordering::SeqCst);
        env.plan_again().await;
        until(|| env.skins().len() == 2).await;
        until(|| env.skin_sent_for().is_some()).await;
        assert_eq!(env.state(env.id), UploadState::Done);
    })
    .await;
}

#[tokio::test]
async fn a_404_is_given_up_for_that_vod_id_and_the_upload_stays_done() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.tweak(|k| k.skin = vec![(404, envelope("NOT_FOUND"))]);
        env.has_skin(6);
        env.uploaded().await;
        until(|| env.skin_sent_for().is_some()).await;
        assert_eq!(env.skins().len(), 1);

        env.clock.fetch_add(7 * 60 * MINUTE_MS, Ordering::SeqCst);
        env.plan_again().await;
        assert_eq!(env.skins().len(), 1, "never again for this VOD");
        assert_eq!(env.state(env.id), UploadState::Done);
    })
    .await;
}

#[tokio::test]
async fn a_400_is_not_sent_again() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.tweak(|k| k.skin = vec![(400, envelope("VALIDATION"))]);
        env.has_skin(6);
        env.uploaded().await;
        until(|| env.skin_sent_for().is_some()).await;

        env.clock.fetch_add(7 * 60 * MINUTE_MS, Ordering::SeqCst);
        env.plan_again().await;
        assert_eq!(env.skins().len(), 1);
        assert_eq!(env.state(env.id), UploadState::Done);
    })
    .await;
}

#[tokio::test]
async fn a_429_with_a_wait_holds_the_skin_until_the_wait_is_over() {
    within(async {
        let env = Env::new(1000, 1000).await;
        let limited = json!({ "error": { "code": "RATE_LIMITED", "message": "slow",
                                         "requestId": "r", "retryAfter": 5 } });
        env.tweak(|k| k.skin = vec![(429, limited.to_string())]);
        env.has_skin(6);
        env.uploaded().await;
        until(|| env.skins().len() == 1).await;
        env.plan_again().await;
        assert_eq!(env.skins().len(), 1, "inside the wait");

        env.clock.fetch_add(6_000, Ordering::SeqCst);
        env.plan_again().await;
        until(|| env.skins().len() == 2).await;
    })
    .await;
}

#[tokio::test]
async fn an_old_done_row_with_a_skin_is_sent_once_and_one_already_sent_is_not() {
    within(async {
        let mut env = Env::new(1000, 1000).await;
        // Uploaded before the skin was kept: a `vodId` and nothing else.
        env.uploaded().await;
        env.plan_again().await;
        assert!(env.skins().is_empty());

        env.has_skin(4);
        env.restart().await;
        env.phase(GameflowPhase::Lobby);
        until(|| env.skins().len() == 1).await;
        until(|| env.skin_sent_for().is_some()).await;

        env.restart().await;
        env.phase(GameflowPhase::Lobby);
        env.plan_again().await;
        assert_eq!(env.skins().len(), 1);
    })
    .await;
}

#[tokio::test]
async fn a_skin_remembered_for_the_vod_id_is_not_sent_after_a_restart() {
    within(async {
        let mut env = Env::new(1000, 1000).await;
        env.uploaded().await;
        assert!(env.db.upload_set_skin_sent(env.id, "VOD1").unwrap());
        env.has_skin(4);
        env.restart().await;
        env.phase(GameflowPhase::Lobby);
        env.plan_again().await;
        assert!(env.skins().is_empty());
    })
    .await;
}

#[tokio::test]
async fn a_custom_game_sends_no_skin_and_remembers_nothing() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.has_skin(6);
        env.db
            .update_match_metadata(
                env.id,
                &MatchMetadata {
                    queue: Some(0),
                    ..Default::default()
                },
            )
            .unwrap();
        env.uploaded().await;
        env.plan_again().await;
        env.settled();
        env.barrier().await;
        assert!(env.skins().is_empty());
        assert_eq!(env.skin_sent_for(), None);
    })
    .await;
}

#[tokio::test]
async fn a_game_the_diagnostics_call_custom_sends_no_skin_and_remembers_nothing() {
    within(async {
        let env = Env::new(1000, 1000).await;
        let path = env.dir.join("custom.mp4");
        std::fs::write(&path, pattern(1000)).unwrap();
        let custom = env
            .db
            .insert_recording(&NewRecording {
                path: path.to_string_lossy().to_string(),
                started_at: 1_764_870_000_001,
                duration_s: Some(1800.0),
                finished_at: Some(1),
                diagnostics_json: Some(r#"{"is_custom":true}"#.into()),
                ..Default::default()
            })
            .unwrap();
        env.db.fill_skin(custom, 6).unwrap();
        env.handle.enqueue(custom).await.unwrap();
        env.phase(GameflowPhase::Lobby);
        env.until_state(custom, UploadState::Done).await;
        env.plan_again().await;
        env.settled();
        env.barrier().await;
        assert!(env.skins().is_empty());
        let row = env
            .db
            .upload_queue_rows()
            .unwrap()
            .into_iter()
            .find(|r| r.upload.recording_id == custom)
            .unwrap();
        assert!(row.custom);
        assert_eq!(row.skin_sent_for, None);
    })
    .await;
}
