//! What the queue and transfer publish, and the order of a cancel, against the
//! loopback fake. The throttle itself is tested as data in `cloud/progress.rs`.

use super::*;
use crate::cloud::account::CloudStatus;
use crate::lcu::GameflowPhase::{InProgress, Lobby};

impl Env {
    fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    /// The states published for one recording, in order. `None` is a row that
    /// is gone.
    pub(super) fn states(&self, id: i64) -> Vec<Option<UploadState>> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                Event::UploadStateChanged {
                    recording_id,
                    state,
                    ..
                } if recording_id == id => Some(state),
                _ => None,
            })
            .collect()
    }

    fn progress(&self) -> Vec<(i64, Option<i64>)> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                Event::UploadProgress {
                    bytes_sent,
                    bytes_per_second,
                    ..
                } => Some((bytes_sent, bytes_per_second)),
                _ => None,
            })
            .collect()
    }

    pub(super) fn accounts(&self) -> Vec<CloudStatus> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                Event::CloudAccountChanged { status } => Some(status),
                _ => None,
            })
            .collect()
    }

    /// The DELETE of the first upload is out and unanswered.
    async fn until_delete_out(&self) {
        until(|| !self.fake.calls("DELETE", "/v1/uploads/UP1").is_empty()).await;
    }
}

fn plan_and_usage() -> (CloudPlan, CloudUsage) {
    (
        CloudPlan {
            id: "free".into(),
            status: "active".into(),
            quota_bytes: 1000,
            max_vod_bytes: 500,
            retention_days: None,
            max_devices: 2,
        },
        CloudUsage {
            used_bytes: 10,
            reserved_bytes: 5,
            vod_count: 3,
        },
    )
}

// ------------------------------------------------------------------- states

#[tokio::test]
async fn an_upload_to_done_publishes_every_state_it_passes_through() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.uploaded().await;
        env.barrier().await;
        let states = env.states(env.id);
        let order: Vec<Option<UploadState>> = vec![
            Some(UploadState::Queued),
            Some(UploadState::Preparing),
            Some(UploadState::Uploading),
            Some(UploadState::Completing),
            Some(UploadState::Done),
        ];
        let mut seen = states.iter();
        for want in &order {
            assert!(
                seen.any(|s| s == want),
                "{want:?} is missing from {states:?}"
            );
        }
        // The count in the last event is the whole file.
        let last = env.events().into_iter().rev().find_map(|e| match e {
            Event::UploadStateChanged {
                state: Some(UploadState::Done),
                bytes_sent,
                source_bytes,
                ..
            } => Some((bytes_sent, source_bytes)),
            _ => None,
        });
        assert_eq!(last, Some((2000, 2000)));
    })
    .await;
}

#[tokio::test]
async fn a_row_written_by_the_user_is_published_each_time() {
    within(async {
        // A long start grace: the worker must not start the row between the
        // assertions below, however slow the machine is.
        let env = Env::with(
            3000,
            1000,
            Arc::new(Fixed(Ok((video(), audio())))),
            Duration::from_secs(600),
        )
        .await;
        assert_eq!(env.enqueue().await, Enqueued::New);
        assert_eq!(env.states(env.id), vec![Some(UploadState::Queued)]);
        // Nothing changed: nothing is published.
        assert_eq!(env.enqueue().await, Enqueued::AlreadyQueued);
        assert!(!env.handle.retry(0).await.unwrap());
        assert_eq!(env.states(env.id).len(), 1);

        env.handle.cancel(env.id).await.unwrap();
        assert_eq!(
            env.states(env.id).last(),
            Some(&Some(UploadState::Cancelled))
        );
        assert_eq!(env.enqueue().await, Enqueued::Requeued);
        assert_eq!(env.states(env.id).last(), Some(&Some(UploadState::Queued)));
    })
    .await;
}

#[tokio::test]
async fn a_waiting_reason_that_changes_is_published_and_an_unchanged_one_is_not() {
    within(async {
        let env = Env::new(3000, 1000).await;
        // A game is on, so the row waits with no state change.
        env.phase(InProgress);
        env.enqueue().await;
        env.barrier().await;
        let before = env.states(env.id);
        assert_eq!(before.len(), 2, "queued, then the wait: {before:?}");
        assert_eq!(env.barrier().await[0].waiting, Some(UploadWait::Game));

        // The same wait, planned again.
        env.settled();
        env.barrier().await;
        assert_eq!(env.states(env.id), before);

        // The game ends: the wait clears, which is a change.
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        assert!(env.states(env.id).len() > before.len());
    })
    .await;
}

#[tokio::test]
async fn a_failed_attempt_publishes_once_its_backoff_is_set() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.create = Some((500, "{}".to_string())));
        env.enqueue().await;
        env.phase(Lobby);
        until(|| env.row(env.id).attempts == 1).await;
        loop {
            let waiting = env.barrier().await.first().and_then(|e| e.waiting.clone());
            if matches!(waiting, Some(UploadWait::Backoff { .. })) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let states = env.states(env.id);
        assert_eq!(
            states,
            vec![
                Some(UploadState::Queued),
                Some(UploadState::Preparing),
                Some(UploadState::Preparing)
            ],
            "the last is the backoff"
        );
        env.settled();
        env.barrier().await;
        assert_eq!(env.states(env.id).len(), 3);
    })
    .await;
}

#[tokio::test]
async fn a_row_the_plan_fails_is_published() {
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
        env.barrier().await;
        assert_eq!(env.states(env.id).last(), Some(&Some(UploadState::Failed)));
    })
    .await;
}

// ----------------------------------------------------------------- progress

#[tokio::test]
async fn progress_is_limited_by_the_clock_and_the_held_figure_goes_when_the_gap_is_over() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.stall = vec![3]);
        env.enqueue().await;
        env.phase(Lobby);
        until(|| env.db.upload_parts(env.id).unwrap().len() == 2).await;
        env.barrier().await;
        // The clock has not moved: the first part's figure went, the second's
        // is held.
        let first = env.progress();
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(first[0], (1000, None));

        env.clock.fetch_add(500, Ordering::SeqCst);
        until(|| env.progress().len() == 2).await;
        assert_eq!(env.progress()[1].0, 2000);
        // No rate yet: two parts were stored, but in no time at all.
        assert_eq!(env.progress()[1].1, None);
    })
    .await;
}

// ------------------------------------------------------------------ account

#[tokio::test]
async fn a_link_publishes_once_with_the_plan_and_keeps_it_as_the_cache() {
    within(async {
        let env = Env::new(3000, 1000).await;
        let read = plan_and_usage();
        env.handle.account_changed(Some(read.clone()));
        let cached = env.handle.cached_account().await.unwrap();
        assert_eq!(cached, Some(read.clone()));
        let accounts = env.accounts();
        assert_eq!(accounts.len(), 1);
        assert!(accounts[0].linked);
        assert_eq!(accounts[0].plan.as_ref(), Some(&read.0));
        assert_eq!(accounts[0].usage.as_ref(), Some(&read.1));
        // No second `GET /v1/me` for it.
        assert!(env.fake.calls("GET", "/v1/me").is_empty());
    })
    .await;
}

#[tokio::test]
async fn an_unlink_publishes_unlinked_and_a_read_after_it_is_not_kept() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.account.unlink_for_test();
        env.handle.account_changed(Some(plan_and_usage()));
        assert_eq!(env.handle.cached_account().await.unwrap(), None);
        let accounts = env.accounts();
        assert_eq!(accounts.len(), 1);
        assert!(!accounts[0].linked);
        assert!(accounts[0].plan.is_none() && accounts[0].usage.is_none());
    })
    .await;
}

#[tokio::test]
async fn a_pause_publishes_once_per_change_and_a_resume_publishes_false() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.handle.pause_all();
        env.barrier().await;
        let accounts = env.accounts();
        assert_eq!(accounts.len(), 1);
        assert!(accounts[0].uploads_paused);

        env.handle.pause_all();
        env.barrier().await;
        assert_eq!(env.accounts().len(), 1, "no change, no event");

        env.handle.resume_all();
        env.barrier().await;
        let accounts = env.accounts();
        assert_eq!(accounts.len(), 2);
        assert!(!accounts[1].uploads_paused);

        env.handle.resume_all();
        env.barrier().await;
        assert_eq!(env.accounts().len(), 2);
    })
    .await;
}

#[tokio::test]
async fn an_unlinked_queue_still_publishes_the_pause() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.account.unlink_for_test();
        env.handle.pause_all();
        env.barrier().await;
        let accounts = env.accounts();
        assert_eq!(accounts.len(), 1);
        assert!(!accounts[0].linked);
        assert!(accounts[0].uploads_paused);
    })
    .await;
}

#[tokio::test]
async fn a_sync_that_changes_the_plan_or_usage_publishes_and_one_that_does_not_is_silent() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| {
            k.me = Some(me(1000, 10, 0));
            k.listing = Some(Pages(vec![(Vec::new(), None)]));
        });
        env.phase(Lobby);
        until(|| env.accounts().len() == 1).await;
        assert_eq!(
            env.accounts()[0].usage.as_ref().map(|u| u.used_bytes),
            Some(10)
        );

        // The same plan and usage again.
        env.handle.sync_soon();
        until(|| env.fake.calls("GET", "/v1/me").len() == 2).await;
        env.barrier().await;
        assert_eq!(env.accounts().len(), 1);

        env.tweak(|k| k.me = Some(me(1000, 20, 0)));
        env.handle.sync_soon();
        until(|| env.accounts().len() == 2).await;
        assert_eq!(
            env.accounts()[1].usage.as_ref().map(|u| u.used_bytes),
            Some(20)
        );
    })
    .await;
}

// ------------------------------------------------------------------ cancels

#[tokio::test]
async fn a_cancel_is_written_before_its_delete_and_survives_a_stop_during_it() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        env.tweak(|k| k.abort_delay = Some(Duration::from_secs(20)));
        env.stalled(3).await;
        env.handle.cancel(env.id).await.unwrap();
        env.until_delete_out().await;
        assert_eq!(env.state(env.id), UploadState::Cancelled);

        // The daemon stops with the DELETE out, and starts again.
        env.restart().await;
        env.tweak(|k| k.stall_all = false);
        env.phase(Lobby);
        env.barrier().await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let row = env.row(env.id);
        assert_eq!(row.state, UploadState::Cancelled);
        assert_eq!(
            row.upload_id.as_deref(),
            Some("UP1"),
            "the id is kept for the abort"
        );
        assert_eq!(
            env.fake.calls("DELETE", "/v1/uploads/UP1").len(),
            1,
            "nothing sends it again"
        );
    })
    .await;
}

#[tokio::test]
async fn a_second_cancel_while_the_abort_is_out_sends_no_second_delete_and_a_requeue_is_refused() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.abort_delay = Some(Duration::from_secs(20)));
        env.stalled(3).await;
        env.handle.cancel(env.id).await.unwrap();
        env.until_delete_out().await;

        env.handle.cancel(env.id).await.unwrap();
        env.barrier().await;
        assert_eq!(env.fake.calls("DELETE", "/v1/uploads/UP1").len(), 1);

        let refused = env.handle.enqueue(env.id).await.unwrap_err();
        assert!(refused.contains("still being sent"), "{refused}");
        assert_eq!(env.state(env.id), UploadState::Cancelled);
        assert_eq!(env.row(env.id).upload_id.as_deref(), Some("UP1"));
    })
    .await;
}

#[tokio::test]
async fn a_cancel_the_server_says_is_finished_becomes_done() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| {
            k.abort_status = 403;
            k.me = Some(me(1000, 10, 0));
        });
        env.stalled(3).await;
        until(|| !env.fake.calls("GET", "/v1/me").is_empty()).await;
        let syncs = env.fake.calls("GET", "/v1/me").len();

        env.handle.cancel(env.id).await.unwrap();
        env.until_state(env.id, UploadState::Done).await;
        let row = env.row(env.id);
        assert_eq!(row.vod_id.as_deref(), Some("VOD1"), "the VOD id is kept");
        // The review data is due, and a sync is asked.
        until(|| !env.reviews().is_empty()).await;
        until(|| env.fake.calls("GET", "/v1/me").len() > syncs).await;
        assert_eq!(env.states(env.id).last(), Some(&Some(UploadState::Done)));
    })
    .await;
}

#[tokio::test]
async fn a_sync_that_removes_a_done_row_publishes_a_gone_row() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.uploaded().await;
        let client = env.row(env.id).client_vod_id;
        env.tweak(|k| {
            k.me = Some(me(1000, 10, 0));
            k.listing = Some(Pages(vec![(
                vec![vod("VOD1", &client, "deleting", true)],
                None,
            )]));
        });
        env.clock.fetch_add(10_000, Ordering::SeqCst);
        env.handle.sync_soon();
        until(|| env.db.upload_row(env.id).unwrap().is_none()).await;
        env.barrier().await;
        assert_eq!(env.states(env.id).last(), Some(&None));
    })
    .await;
}

#[tokio::test]
async fn another_rows_write_does_not_restart_the_meter_from_zero() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.stall = vec![3]);
        env.enqueue().await;
        env.phase(Lobby);
        until(|| env.db.upload_parts(env.id).unwrap().len() == 2).await;
        env.barrier().await;

        // The user queues another recording while this one uploads.
        let other = env.recording(1000);
        env.handle.enqueue(other).await.unwrap();
        env.barrier().await;

        // Two parts are stored, two seconds apart. The samples began at zero
        // four seconds before the second, whatever happened to another row.
        let clock = Arc::clone(&env.clock);
        let now = move || clock.load(Ordering::SeqCst);
        env.clock.fetch_add(2_000, Ordering::SeqCst);
        env.report.part_stored(&env.db, env.id, &now);
        env.clock.fetch_add(2_000, Ordering::SeqCst);
        env.report.part_stored(&env.db, env.id, &now);
        let last = env.progress().pop().unwrap();
        assert_eq!(
            last,
            (2000, Some(500)),
            "2000 bytes over four seconds, not a rate from a false zero"
        );
    })
    .await;
}

// ------------------------------------------------------------------ notices

#[tokio::test]
async fn a_quota_refusal_sends_storage_full_and_a_retry_that_finishes_sends_upload_finished() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.tweak(|k| k.create = Some((409, envelope("QUOTA_EXCEEDED"))));
        env.enqueue().await;
        env.phase(Lobby);
        env.until_state(env.id, UploadState::OverQuota).await;
        env.barrier().await;
        assert_eq!(env.notices(), vec![Notice::StorageFull]);

        env.tweak(|k| k.create = None);
        assert!(env.handle.retry(env.id).await.unwrap());
        env.until_state(env.id, UploadState::Done).await;
        env.barrier().await;
        assert_eq!(
            env.notices(),
            vec![Notice::StorageFull, Notice::UploadFinished]
        );
    })
    .await;
}

#[tokio::test]
async fn two_quota_refusals_in_a_row_both_send_storage_full() {
    within(async {
        let env = Env::new(2000, 1000).await;
        let second = env.recording(2000);
        env.tweak(|k| k.create = Some((409, envelope("QUOTA_EXCEEDED"))));
        env.enqueue().await;
        env.handle.enqueue(second).await.unwrap();
        env.phase(Lobby);
        env.until_state(env.id, UploadState::OverQuota).await;
        env.until_state(second, UploadState::OverQuota).await;
        env.barrier().await;
        assert_eq!(
            env.notices(),
            vec![Notice::StorageFull, Notice::StorageFull]
        );
    })
    .await;
}

#[tokio::test]
async fn a_413_refusal_sends_no_notice() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.tweak(|k| k.create = Some((413, envelope("VOD_TOO_LARGE"))));
        env.enqueue().await;
        env.phase(Lobby);
        env.until_state(env.id, UploadState::OverQuota).await;
        env.barrier().await;
        assert!(env.notices().is_empty());
    })
    .await;
}

#[tokio::test]
async fn a_visibility_change_on_a_done_row_publishes_done_but_sends_no_upload_finished() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.uploaded().await;
        let client = env.row(env.id).client_vod_id;
        let before_events = env.states(env.id).len();
        assert_eq!(env.notices(), vec![Notice::UploadFinished]);

        env.tweak(|k| {
            k.me = Some(me(1000, 10, 0));
            k.listing = Some(Pages(vec![(
                vec![crate::cloud::transfer::fake::vod_visible(
                    "VOD1", &client, "ready", true, "public",
                )],
                None,
            )]));
        });
        env.clock.fetch_add(10_000, Ordering::SeqCst);
        env.handle.sync_soon();
        until(|| {
            env.db
                .upload_row(env.id)
                .unwrap()
                .and_then(|r| r.visibility)
                == Some(crate::db::VodVisibility::Public)
        })
        .await;
        env.barrier().await;
        assert!(env.states(env.id).len() > before_events);
        assert_eq!(env.states(env.id).last(), Some(&Some(UploadState::Done)));
        assert_eq!(env.notices(), vec![Notice::UploadFinished]);
    })
    .await;
}
