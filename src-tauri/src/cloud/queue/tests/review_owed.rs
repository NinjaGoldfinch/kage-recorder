//! A re-send of the review data that the library says is owed, as the queue
//! pays it: when it is sent, what clears it, and what keeps it.

use super::*;
use crate::cloud::transfer::fake::{me_for, vod_visible};

impl Env {
    /// The `vodId` this recording owes a re-send for.
    fn owed(&self, id: i64) -> Option<String> {
        self.db
            .upload_queue_rows()
            .unwrap()
            .into_iter()
            .find(|r| r.upload.recording_id == id)
            .and_then(|r| r.review_owed_for)
    }

    /// The first recording uploaded, and the send that follows it over.
    async fn delivered(&self) {
        self.uploaded().await;
        until(|| self.reviews().len() == 1).await;
        self.answered().await;
    }

    /// Lets an answer the fake has sent be handled.
    async fn answered(&self) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.barrier().await;
    }

    /// The debt written and the queue told, as the daemon's start does.
    fn owe(&self, id: i64) {
        self.db.owe_review_for_test(id);
        self.handle.review_owed();
    }

    async fn plan_owed(&self) {
        self.handle.review_owed();
        self.answered().await;
    }
}

#[tokio::test]
async fn an_owed_review_is_sent_once_and_not_again_after_a_restart() {
    within(async {
        let mut env = Env::new(1000, 1000).await;
        env.delivered().await;

        env.owe(env.id);
        until(|| env.owed(env.id).is_none()).await;
        assert_eq!(env.reviews().len(), 2);

        env.restart().await;
        env.phase(GameflowPhase::Lobby);
        env.plan_owed().await;
        assert_eq!(env.reviews().len(), 2);
    })
    .await;
}

#[tokio::test]
async fn an_owed_review_survives_a_restart_before_the_send() {
    within(async {
        let mut env = Env::new(1000, 1000).await;
        env.delivered().await;
        env.phase(GameflowPhase::InProgress);
        env.owe(env.id);
        env.barrier().await;

        env.restart().await;
        env.phase(GameflowPhase::Lobby);
        until(|| env.owed(env.id).is_none()).await;
        assert_eq!(env.reviews().len(), 2);
    })
    .await;
}

#[tokio::test]
async fn a_failed_owed_send_is_kept_and_tried_again_after_the_backoff() {
    for (status, code) in [(500, "INTERNAL"), (429, "RATE_LIMITED")] {
        within(async {
            let env = Env::new(1000, 1000).await;
            env.delivered().await;
            env.tweak(|k| k.review = vec![(status, envelope(code))]);

            env.owe(env.id);
            until(|| env.reviews().len() == 2).await;
            env.answered().await;
            env.plan_owed().await;
            assert_eq!(env.reviews().len(), 2, "inside the backoff");
            assert_eq!(env.owed(env.id).as_deref(), Some("VOD1"));

            env.clock.fetch_add(31_000, Ordering::SeqCst);
            env.handle.review_owed();
            until(|| env.owed(env.id).is_none()).await;
            assert_eq!(env.reviews().len(), 3);
        })
        .await;
    }
}

#[tokio::test]
async fn a_429_with_a_wait_keeps_the_debt_until_the_wait_is_over() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.delivered().await;
        let limited = json!({ "error": { "code": "RATE_LIMITED", "message": "slow",
                                         "requestId": "r", "retryAfter": 5 } });
        env.tweak(|k| k.review = vec![(429, limited.to_string())]);

        env.owe(env.id);
        until(|| env.reviews().len() == 2).await;
        env.answered().await;
        env.plan_owed().await;
        assert_eq!(env.reviews().len(), 2, "inside the wait");
        assert_eq!(env.owed(env.id).as_deref(), Some("VOD1"));

        env.clock.fetch_add(6_000, Ordering::SeqCst);
        env.handle.review_owed();
        until(|| env.owed(env.id).is_none()).await;
        assert_eq!(env.reviews().len(), 3);
    })
    .await;
}

#[tokio::test]
async fn a_401_keeps_the_debt_until_the_account_is_linked_again() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.delivered().await;
        env.tweak(|k| k.review = vec![(401, envelope("UNAUTHORIZED"))]);

        env.owe(env.id);
        until(|| env.reviews().len() == 2).await;
        env.answered().await;
        assert_eq!(env.owed(env.id).as_deref(), Some("VOD1"));

        env.account.link_for_test(&env.fake.base, TOKEN);
        env.handle.account_changed(None);
        until(|| env.owed(env.id).is_none()).await;
        assert_eq!(env.reviews().len(), 3);
    })
    .await;
}

#[tokio::test]
async fn a_404_and_a_400_clear_the_debt() {
    for (status, code) in [(404, "NOT_FOUND"), (400, "VALIDATION")] {
        within(async {
            let env = Env::new(1000, 1000).await;
            env.delivered().await;
            env.tweak(|k| k.review = vec![(status, envelope(code))]);

            env.owe(env.id);
            until(|| env.owed(env.id).is_none()).await;
            env.clock.fetch_add(7 * HOUR_MS, Ordering::SeqCst);
            env.plan_owed().await;
            assert_eq!(env.reviews().len(), 2);
            assert_eq!(env.state(env.id), UploadState::Done);
        })
        .await;
    }
}

#[tokio::test]
async fn an_owed_document_over_two_mib_clears_the_debt_with_no_call() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.delivered().await;
        let board = json!({ "players": "x".repeat(2_200_000) }).to_string();
        let path = format!("{}.big", env.path(env.id).to_string_lossy());
        std::fs::write(&path, pattern(1000)).unwrap();
        let big = env
            .db
            .insert_recording(&NewRecording {
                path,
                started_at: 1,
                duration_s: Some(60.0),
                finished_at: Some(1),
                scoreboard_json: Some(board),
                ..Default::default()
            })
            .unwrap();
        env.handle.enqueue(big).await.unwrap();
        env.until_state(big, UploadState::Done).await;
        env.answered().await;

        env.owe(big);
        until(|| env.owed(big).is_none()).await;
        assert_eq!(env.reviews().len(), 1);
    })
    .await;
}

#[tokio::test]
async fn an_owed_review_waits_for_the_game_and_the_pause_and_is_sent_once() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.delivered().await;

        env.phase(GameflowPhase::InProgress);
        env.owe(env.id);
        env.answered().await;
        assert_eq!(env.reviews().len(), 1, "a game");

        env.handle.pause_all();
        env.phase(GameflowPhase::EndOfGame);
        env.answered().await;
        assert_eq!(env.reviews().len(), 1, "paused");

        env.handle.resume_all();
        until(|| env.owed(env.id).is_none()).await;
        env.plan_owed().await;
        assert_eq!(env.reviews().len(), 2);
    })
    .await;
}

#[tokio::test]
async fn a_debt_for_an_earlier_vod_is_not_sent_for_the_new_one() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.delivered().await;

        env.db.owe_review_for_test(env.id);
        env.db.upload_set_vod_id(env.id, "VOD2").unwrap();
        env.plan_owed().await;
        assert_eq!(env.reviews().len(), 1);
        assert_eq!(env.owed(env.id).as_deref(), Some("VOD1"));
    })
    .await;
}

#[tokio::test]
async fn another_accounts_row_sends_nothing_and_stays_owed() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.delivered().await;
        env.account
            .link_for_test_as(&env.fake.base, TOKEN, "someone-else");

        env.owe(env.id);
        env.answered().await;
        assert_eq!(env.reviews().len(), 1);
        assert_eq!(env.owed(env.id).as_deref(), Some("VOD1"));
    })
    .await;
}

#[tokio::test]
async fn a_row_with_no_account_is_sent_once_a_sync_has_claimed_it() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.delivered().await;
        env.db.upload_mark_done(env.id, 1, None).unwrap();

        env.owe(env.id);
        env.answered().await;
        assert_eq!(env.reviews().len(), 1, "unclaimed");
        assert_eq!(env.owed(env.id).as_deref(), Some("VOD1"));

        let client = env.row(env.id).client_vod_id;
        env.tweak(|k| {
            k.me = Some(me_for("u", 1000, 0, 0));
            k.listing = Some(Pages(vec![(
                vec![vod_visible("VOD1", &client, "ready", true, "private")],
                None,
            )]));
        });
        env.handle.sync_soon();
        until(|| env.owed(env.id).is_none()).await;
        env.plan_owed().await;
        assert_eq!(env.reviews().len(), 2);
    })
    .await;
}

#[tokio::test]
async fn a_send_already_out_when_the_debt_is_written_does_not_clear_it() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.tweak(|k| k.review_delay = Some(Duration::from_millis(600)));
        env.uploaded().await;
        until(|| env.reviews().len() == 1).await;

        env.owe(env.id);
        env.barrier().await;
        assert_eq!(env.owed(env.id).as_deref(), Some("VOD1"));
        until(|| env.reviews().len() == 2).await;
        until(|| env.owed(env.id).is_none()).await;
    })
    .await;
}

#[tokio::test]
async fn one_send_settles_a_recording_that_is_due_twice() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.delivered().await;

        env.phase(GameflowPhase::InProgress);
        env.db.owe_review_for_test(env.id);
        env.handle.review_changed(vec![env.id]);
        env.barrier().await;
        env.phase(GameflowPhase::EndOfGame);
        until(|| env.owed(env.id).is_none()).await;
        env.plan_owed().await;
        assert_eq!(env.reviews().len(), 2);
    })
    .await;
}

#[tokio::test]
async fn a_failed_send_of_a_recording_due_twice_keeps_the_debt_and_backs_off() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.delivered().await;
        env.tweak(|k| k.review = vec![(500, envelope("INTERNAL"))]);

        env.db.owe_review_for_test(env.id);
        env.handle.review_changed(vec![env.id]);
        until(|| env.reviews().len() == 2).await;
        env.answered().await;
        env.plan_owed().await;
        assert_eq!(env.reviews().len(), 2, "inside the backoff");

        env.clock.fetch_add(31_000, Ordering::SeqCst);
        env.handle.review_owed();
        until(|| env.owed(env.id).is_none()).await;
        assert_eq!(env.reviews().len(), 3);
    })
    .await;
}

#[tokio::test]
async fn a_library_that_was_never_linked_makes_no_call() {
    within(async {
        let env = Env::new(1000, 1000).await;
        env.account.unlink_for_test();
        env.db
            .upload_enqueue(env.id, "client", "a.mp4", 1000, UploadReason::Auto, 1)
            .unwrap();
        env.db.upload_set_state(env.id, UploadState::Done).unwrap();
        env.db.upload_set_vod_id(env.id, "VOD1").unwrap();

        env.phase(GameflowPhase::Lobby);
        env.owe(env.id);
        env.answered().await;
        assert_eq!(env.requests(), 0);
        assert_eq!(env.owed(env.id).as_deref(), Some("VOD1"));
    })
    .await;
}
