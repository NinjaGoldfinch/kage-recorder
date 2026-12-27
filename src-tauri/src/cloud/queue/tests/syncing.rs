//! The sync as the queue runs it: when it starts, and each change it makes,
//! against the loopback fake. The reconciling itself is tested as data in
//! `cloud/sync/tests.rs`.

use super::*;
use crate::cloud::account::AccountKey;
use crate::cloud::transfer::fake::{me_for, vod_visible};
use crate::db::VodVisibility;
use crate::lcu::GameflowPhase::{EndOfGame, InProgress, Lobby};

const MINUTE_MS: i64 = 60_000;

impl Env {
    /// A queue that is not ready until a phase is heard, so a test can set
    /// what the server lists first.
    async fn syncing(size: usize, part: usize) -> Env {
        Env::with(
            size,
            part,
            Arc::new(Fixed(Ok((video(), audio())))),
            Duration::from_secs(3600),
        )
        .await
    }

    /// What `GET /v1/me` and the one page of `GET /v1/vods` answer.
    fn serve(&self, quota: i64, used: i64, reserved: i64, vods: Vec<serde_json::Value>) {
        self.tweak(|k| {
            k.me = Some(me(quota, used, reserved));
            k.listing = Some(Pages(vec![(vods, None)]));
        });
    }

    fn client(&self, id: i64) -> String {
        self.row(id).client_vod_id
    }

    fn syncs(&self) -> usize {
        self.fake.calls("GET", "/v1/me").len()
    }

    /// Moves the clock and tells the queue, which plans again.
    fn after(&self, minutes: i64) {
        self.clock.fetch_add(minutes * MINUTE_MS, Ordering::SeqCst);
        self.settled();
    }

    /// Waits until no sync has started for a while and none is running.
    async fn quiet(&self) {
        let mut last = usize::MAX;
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(60)).await;
            self.barrier().await;
            let now = self.syncs() + self.listings();
            if now == last {
                return;
            }
            last = now;
        }
        panic!("the syncs never stopped");
    }

    /// A row a run has left in `state` with a wait ahead of it, and a server
    /// upload, as a crash or a failed `complete` leaves one. For a queue that
    /// is not ready yet: nothing plans it until a phase is heard.
    async fn stuck(&self, id: i64, state: UploadState) {
        self.handle.enqueue(id).await.unwrap();
        self.db.upload_created(id, "VOD1", "UP1", 1000).unwrap();
        self.db.upload_set_state(id, state).unwrap();
        self.db
            .upload_record_failure(id, 1, NOW + 100 * HOUR_MS, "later")
            .unwrap();
    }
}

fn listing_of(env: &Env, status: &str, review_set: bool) -> Vec<serde_json::Value> {
    vec![vod("VOD1", &env.client(env.id), status, review_set)]
}

// --------------------------------------------------------------- the timing

#[tokio::test]
async fn a_sync_runs_at_the_start_and_again_every_thirty_minutes() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        // Not ready: nothing is asked.
        env.barrier().await;
        assert_eq!(env.syncs(), 0);
        env.phase(Lobby);
        until(|| env.listings() == 1).await;
        env.quiet().await;
        assert_eq!((env.syncs(), env.listings()), (1, 1));

        env.after(29);
        env.quiet().await;
        assert_eq!(env.listings(), 1, "not due yet");
        env.after(2);
        until(|| env.listings() == 2).await;
        env.quiet().await;
        assert_eq!(env.listings(), 2);
        // The queue's own timer, not only a nudge: it wakes by itself.
        let cache = env.handle.cached_account().await.unwrap();
        assert_eq!(
            cache.map(|(plan, usage)| (plan.quota_bytes, usage.used_bytes)),
            Some((1000, 0))
        );
    })
    .await;
}

#[tokio::test]
async fn a_completed_upload_asks_for_a_sync() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.enqueue().await;
        env.serve(1000, 0, 0, listing_of(&env, "ready", true));
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        until(|| env.listings() >= 2).await;
        env.quiet().await;
        assert_eq!(
            env.listings(),
            2,
            "the start-up one and the one after the upload, no clock moved"
        );
    })
    .await;
}

#[tokio::test]
async fn a_sync_after_an_upload_does_not_send_its_review_a_second_time() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.enqueue().await;
        // The listing says `review` is null, as it does until the first send lands.
        env.serve(1000, 0, 0, listing_of(&env, "ready", false));
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        until(|| env.reviews().len() == 1).await;
        until(|| env.listings() >= 2).await;
        env.quiet().await;
        assert_eq!(env.reviews().len(), 1);
    })
    .await;
}

#[tokio::test]
async fn nothing_is_asked_during_a_game_and_the_sync_that_came_due_runs_after_it() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        env.phase(InProgress);
        env.after(31);
        env.quiet().await;
        assert_eq!(env.requests(), 0);
        env.phase(EndOfGame);
        until(|| env.listings() == 1).await;
    })
    .await;
}

#[tokio::test]
async fn a_sync_in_flight_when_a_game_starts_is_dropped_and_runs_after_it() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        env.tweak(|k| k.listing_delay = Some(Duration::from_secs(20)));
        env.phase(Lobby);
        until(|| env.listings() == 1).await;
        env.phase(InProgress);
        env.barrier().await;
        env.tweak(|k| k.listing_delay = None);
        env.phase(EndOfGame);
        until(|| env.listings() == 2).await;
        env.quiet().await;
        assert!(env.handle.cached_account().await.unwrap().is_some());
    })
    .await;
}

fn limited(seconds: u64) -> (u16, String) {
    (429, json!({ "error": { "code": "RATE_LIMITED", "message": "slow", "requestId": "r", "retryAfter": seconds } }).to_string())
}

#[tokio::test]
async fn a_429_on_the_listing_holds_the_next_sync_until_the_later_of_the_wait_and_the_timer() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        env.tweak(|k| k.listing_error = Some(limited(3600)));
        env.phase(Lobby);
        until(|| env.listings() == 1).await;
        env.quiet().await;
        assert!(
            env.handle.cached_account().await.unwrap().is_none(),
            "an incomplete listing caches nothing"
        );

        env.tweak(|k| k.listing_error = None);
        env.after(31);
        env.quiet().await;
        assert_eq!(
            env.listings(),
            1,
            "the timer is up but the server asked for an hour"
        );
        env.after(29);
        until(|| env.listings() == 2).await;
    })
    .await;
}

#[tokio::test]
async fn a_429_wait_of_years_holds_a_sync_for_six_hours_at_most() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        env.tweak(|k| k.listing_error = Some(limited(u64::MAX)));
        env.phase(Lobby);
        until(|| env.listings() == 1).await;
        env.quiet().await;
        env.tweak(|k| k.listing_error = None);
        env.clock.fetch_add(6 * HOUR_MS - 1_000, Ordering::SeqCst);
        env.settled();
        env.quiet().await;
        assert_eq!(env.listings(), 1);
        env.clock.fetch_add(2_000, Ordering::SeqCst);
        env.settled();
        until(|| env.listings() == 2).await;
    })
    .await;
}

#[tokio::test]
async fn a_426_on_the_listing_stops_every_other_call() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        env.tweak(|k| k.listing_error = Some((426, envelope("CLIENT_TOO_OLD"))));
        env.handle.pause_all();
        env.enqueue().await;
        env.phase(Lobby);
        until(|| env.listings() == 1).await;
        env.quiet().await;
        env.handle.resume_all();
        env.until_waiting(UploadWait::ClientTooOld).await;
        env.after(31);
        env.quiet().await;
        assert_eq!((env.creates(), env.listings()), (0, 1));
    })
    .await;
}

#[tokio::test]
async fn linking_does_not_start_a_sync_and_the_first_one_is_a_period_later() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        env.account.unlink_for_test();
        env.phase(Lobby);
        env.after(300);
        env.quiet().await;
        assert_eq!(
            env.requests(),
            0,
            "unlinked: no sync, and the start-up one is not kept"
        );

        env.account.link_for_test(&env.fake.base, TOKEN);
        env.handle.account_changed(None);
        env.quiet().await;
        assert_eq!(env.syncs(), 0, "a link is not a trigger");
        env.after(29);
        env.quiet().await;
        assert_eq!(env.syncs(), 0);
        env.after(2);
        until(|| env.listings() == 1).await;
    })
    .await;
}

#[tokio::test]
async fn a_401_on_the_sync_unlinks_and_the_cache_goes_with_the_link() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        assert!(env.handle.cached_account().await.unwrap().is_none());
        env.phase(Lobby);
        until(|| env.listings() == 1).await;
        env.quiet().await;
        assert!(env.handle.cached_account().await.unwrap().is_some());

        env.tweak(|k| k.me_error = Some((401, envelope("UNAUTHORIZED"))));
        env.after(31);
        until(|| matches!(env.account.link(), Ok(None))).await;
        assert!(env.handle.cached_account().await.unwrap().is_none());
    })
    .await;
}

// ---------------------------------------------------------------- the changes

async fn a_row_the_cloud_lists_ready_is_done_and_its_review_sent(state: UploadState) {
    let env = Env::syncing(1000, 1000).await;
    env.stuck(env.id, state).await;
    env.serve(1000, 0, 0, listing_of(&env, "ready", false));
    env.phase(Lobby);
    env.until_state(env.id, UploadState::Done).await;
    until(|| env.reviews().len() == 1).await;
    assert_eq!(env.creates(), 0);
    assert!(
        env.fake
            .calls("POST", "/v1/uploads/UP1/complete")
            .is_empty()
    );
}

#[tokio::test]
async fn an_uploading_row_the_cloud_lists_ready_is_done_and_its_review_sent() {
    within(a_row_the_cloud_lists_ready_is_done_and_its_review_sent(
        UploadState::Uploading,
    ))
    .await;
}

#[tokio::test]
async fn a_completing_row_the_cloud_lists_ready_is_done_and_its_review_sent() {
    within(a_row_the_cloud_lists_ready_is_done_and_its_review_sent(
        UploadState::Completing,
    ))
    .await;
}

#[tokio::test]
async fn a_row_the_cloud_lists_as_another_vod_is_left_alone() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.stuck(env.id, UploadState::Completing).await;
        env.serve(
            1000,
            0,
            0,
            vec![vod("VOD7", &env.client(env.id), "ready", false)],
        );
        env.phase(Lobby);
        until(|| env.listings() == 1).await;
        env.quiet().await;
        assert_eq!(env.state(env.id), UploadState::Completing);
    })
    .await;
}

#[tokio::test]
async fn a_done_row_whose_review_is_null_is_sent_it() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.enqueue().await;
        env.serve(1000, 0, 0, listing_of(&env, "ready", true));
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        until(|| env.reviews().len() == 1).await;
        env.quiet().await;
        assert_eq!(
            env.reviews().len(),
            1,
            "the review is set in the cloud: nothing to send"
        );

        env.serve(1000, 0, 0, listing_of(&env, "ready", false));
        env.after(31);
        until(|| env.reviews().len() == 2).await;
    })
    .await;
}

#[tokio::test]
async fn a_done_row_the_cloud_no_longer_lists_is_removed_with_its_parts_and_not_its_recording() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        env.uploaded().await;
        until(|| env.listings() >= 2).await;
        env.quiet().await;
        assert_eq!(
            env.state(env.id),
            UploadState::Done,
            "done at the moment the listing began: kept"
        );

        env.after(31);
        until(|| env.db.upload_row(env.id).unwrap().is_none()).await;
        assert!(env.db.upload_parts(env.id).unwrap().is_empty());
        assert!(env.path(env.id).is_file());
        assert!(env.db.get_recording(env.id).unwrap().is_some());
    })
    .await;
}

#[tokio::test]
async fn a_vod_that_is_deleting_or_failed_counts_as_gone() {
    for status in ["deleting", "failed"] {
        within(async {
            let env = Env::syncing(3000, 1000).await;
            env.serve(1000, 0, 0, vec![]);
            env.uploaded().await;
            until(|| env.listings() >= 2).await;
            env.quiet().await;
            env.serve(1000, 0, 0, listing_of(&env, status, true));
            env.after(31);
            until(|| env.db.upload_row(env.id).unwrap().is_none()).await;
        })
        .await;
    }
}

#[tokio::test]
async fn nothing_changes_on_a_listing_that_is_not_complete() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve(1000, 0, 0, vec![]);
        env.uploaded().await;
        until(|| env.listings() >= 2).await;
        env.quiet().await;
        let before = env.listings();
        // Every way a listing can end without being whole.
        let breaks: Vec<Box<dyn Fn(&mut Knobs)>> = vec![
            Box::new(|k| k.listing = None),
            Box::new(|k| k.listing_error = Some((500, envelope("INTERNAL")))),
            Box::new(|k| k.listing_error = Some((200, r#"{"vods":[]}"#.to_string()))),
            Box::new(|k| k.listing_error = Some(limited(1))),
        ];
        for (n, apply) in breaks.into_iter().enumerate() {
            env.tweak(|k| {
                k.listing = Some(Pages(vec![(vec![], None)]));
                k.listing_error = None;
                apply(k);
            });
            // Past the longest wait, so a 429 does not hold the next one.
            env.after(31 + 400 * (n as i64 + 1));
            until(|| env.listings() == before + n + 1).await;
            env.quiet().await;
            assert_eq!(env.state(env.id), UploadState::Done, "break {n}");
        }
    })
    .await;
}

#[tokio::test]
async fn an_over_quota_row_is_queued_again_when_there_is_room() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.enqueue().await;
        env.db
            .upload_refused(env.id, UploadState::OverQuota, "no room")
            .unwrap();
        env.serve(10_000, 6_000, 1_000, vec![]); // 3000 of room
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn an_over_quota_row_with_no_room_or_over_the_vod_limit_stays() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.enqueue().await;
        env.db
            .upload_refused(env.id, UploadState::OverQuota, "no room")
            .unwrap();
        env.serve(10_000, 8_000, 0, vec![]);
        env.phase(Lobby);
        until(|| env.listings() == 1).await;
        env.quiet().await;
        assert_eq!(env.state(env.id), UploadState::OverQuota);

        // Room in plenty, but the file is larger than a VOD may be.
        let big = Env::syncing(600_000, 100_000).await;
        big.enqueue().await;
        big.db
            .upload_refused(big.id, UploadState::OverQuota, "too large")
            .unwrap();
        big.serve(100_000_000, 0, 0, vec![]);
        big.phase(Lobby);
        until(|| big.listings() == 1).await;
        big.quiet().await;
        assert_eq!(big.state(big.id), UploadState::OverQuota);
    })
    .await;
}

// -------------------------------------------------- local files and the cloud

fn snapshot(env: &Env, ids: &[i64]) -> Vec<(PathBuf, Option<Vec<u8>>, String)> {
    ids.iter()
        .map(|&id| {
            let row = env.db.get_recording(id).unwrap().unwrap();
            let path = PathBuf::from(&row.path);
            (path.clone(), std::fs::read(&path).ok(), format!("{row:?}"))
        })
        .collect()
}

#[tokio::test]
async fn sync_never_deletes_or_moves_a_local_file() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        let (gone, listed, over, stuck) = (
            env.id,
            env.recording(3000),
            env.recording(3000),
            env.recording(3000),
        );
        env.serve(100_000, 0, 0, vec![]);
        env.phase(Lobby);
        for id in [gone, listed] {
            env.handle.enqueue(id).await.unwrap();
            env.until_state(id, UploadState::Done).await;
        }
        // An over-quota row, and one a crash left `completing`: queued
        // straight into the database, which no pass reads before the next.
        for id in [over, stuck] {
            let path = env.path(id);
            env.db
                .upload_enqueue(
                    id,
                    &format!("client-{id}"),
                    &path.to_string_lossy(),
                    3000,
                    UploadReason::Manual,
                    NOW,
                )
                .unwrap();
        }
        env.db
            .upload_refused(over, UploadState::OverQuota, "no room")
            .unwrap();
        env.db.upload_created(stuck, "VOD1", "UP1", 1000).unwrap();
        env.db
            .upload_set_state(stuck, UploadState::Completing)
            .unwrap();
        env.db
            .upload_record_failure(stuck, 1, NOW + 100 * HOUR_MS, "later")
            .unwrap();

        env.quiet().await;
        let ids = [gone, listed, over, stuck];
        let before = snapshot(&env, &ids);
        let reviews = env.reviews().len();
        env.serve(
            100_000,
            0,
            0,
            vec![
                vod("VOD1", &env.client(listed), "ready", false),
                vod("VOD1", &env.client(stuck), "ready", false),
            ],
        );
        env.after(31);
        // The row that is gone is removed, the stuck one is done, the
        // over-quota one is sent again, and the reviews go out.
        until(|| env.db.upload_row(gone).unwrap().is_none()).await;
        env.until_state(stuck, UploadState::Done).await;
        env.until_state(over, UploadState::Done).await;
        until(|| env.reviews().len() >= reviews + 2).await;
        env.quiet().await;

        assert_eq!(snapshot(&env, &ids), before);
        assert!(ids.iter().all(|&id| env.path(id).is_file()));
    })
    .await;
}

#[tokio::test]
async fn deleting_a_recording_makes_no_call() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.enqueue().await;
        env.serve(1000, 0, 0, listing_of(&env, "ready", true));
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        until(|| env.reviews().len() == 1).await;
        until(|| env.listings() >= 2).await;
        env.quiet().await;

        let row = env.db.get_recording(env.id).unwrap().unwrap();
        retention::delete_recording_and_file(&env.db, &row).unwrap();
        assert!(env.db.upload_row(env.id).unwrap().is_none());
        let (calls, listings) = (env.requests(), env.listings());
        env.handle.review_changed(vec![env.id]);
        env.barrier().await;
        env.after(31);
        until(|| env.listings() == listings + 1).await;
        env.quiet().await;

        let all = env.fake.requests();
        assert!(
            all.iter().all(|r| r.method != "DELETE"),
            "a DELETE was sent"
        );
        for call in &all[calls..] {
            let path = call.path.split('?').next().unwrap();
            assert!(
                call.method == "GET" && matches!(path, "/v1/me" | "/v1/vods"),
                "{} {}",
                call.method,
                call.path
            );
        }
        assert_eq!(env.requests_but_sync(), calls - env.syncs_before(calls));
    })
    .await;
}

impl Env {
    /// How many of the first `n` calls were a sync's two reads.
    fn syncs_before(&self, n: usize) -> usize {
        self.fake
            .requests()
            .iter()
            .take(n)
            .filter(|r| {
                r.method == "GET" && matches!(r.path.split('?').next(), Some("/v1/me" | "/v1/vods"))
            })
            .count()
    }
}

// -------------------------------------------------------------- visibility

fn listed_as(env: &Env, status: &str, visibility: &str) -> Vec<serde_json::Value> {
    vec![vod_visible(
        "VOD1",
        &env.client(env.id),
        status,
        true,
        visibility,
    )]
}

/// The list, read again until `done` says it is the one wanted.
async fn entries_until(env: &Env, done: impl Fn(&[UploadEntry]) -> bool) -> Vec<UploadEntry> {
    loop {
        let entries = env.barrier().await;
        if done(&entries) {
            return entries;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn visibility_of(entries: &[UploadEntry], id: i64) -> Option<VodVisibility> {
    entries
        .iter()
        .find(|e| e.recording_id == id)
        .and_then(|e| e.visibility)
}

#[tokio::test]
async fn a_row_marked_done_by_a_sync_takes_the_listed_visibility() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.stuck(env.id, UploadState::Uploading).await;
        env.serve(1000, 0, 0, listed_as(&env, "ready", "unlisted"));
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        let entries = entries_until(&env, |e| visibility_of(e, env.id).is_some()).await;
        assert_eq!(
            visibility_of(&entries, env.id),
            Some(VodVisibility::Unlisted)
        );
    })
    .await;
}

#[tokio::test]
async fn a_changed_visibility_is_written_and_published_and_an_unchanged_one_is_not() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.stuck(env.id, UploadState::Completing).await;
        env.serve(1000, 0, 0, listed_as(&env, "ready", "unlisted"));
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        entries_until(&env, |e| visibility_of(e, env.id).is_some()).await;
        env.quiet().await;

        let before = state_changes(&env, env.id);
        let syncs = env.syncs();
        env.after(31);
        until(|| env.syncs() > syncs).await;
        env.quiet().await;
        assert_eq!(state_changes(&env, env.id), before, "nothing changed");

        env.serve(1000, 0, 0, listed_as(&env, "ready", "public"));
        env.after(31);
        entries_until(&env, |e| {
            visibility_of(e, env.id) == Some(VodVisibility::Public)
        })
        .await;
        assert!(state_changes(&env, env.id) > before);
    })
    .await;
}

#[tokio::test]
async fn a_done_row_has_an_address_only_for_a_link_that_has_one() {
    within(async {
        let env = Env::syncing(1000, 1000).await;
        env.stuck(env.id, UploadState::Uploading).await;
        env.serve(1000, 0, 0, listed_as(&env, "ready", "private"));
        env.phase(Lobby);
        env.until_state(env.id, UploadState::Done).await;
        env.quiet().await;
        // The loopback fake is not a server with a site.
        assert_eq!(env.barrier().await[0].vod_url, None);

        // A row of the account linked on an address with a site has one.
        let key = AccountKey {
            api_base: "https://api.kagerec.gg".to_string(),
            user_id: "u".to_string(),
        };
        env.db.upload_mark_done(env.id, 1, Some(&key)).unwrap();
        env.account.link_for_test("https://api.kagerec.gg", TOKEN);
        assert_eq!(
            env.barrier().await[0].vod_url.as_deref(),
            Some("https://kagerec.gg/vod/VOD1")
        );

        // A row that names no account has none: its VOD id belongs to a
        // server the row does not name.
        env.db.upload_mark_done(env.id, 1, None).unwrap();
        assert_eq!(env.barrier().await[0].vod_url, None);

        env.db.upload_mark_done(env.id, 1, Some(&key)).unwrap();
        env.account.unlink_for_test();
        assert_eq!(env.barrier().await[0].vod_url, None);
    })
    .await;
}

impl Env {
    /// What the server lists as the user `user`.
    fn serve_as(&self, user: &str, vods: Vec<serde_json::Value>) {
        self.tweak(|k| {
            k.me = Some(me_for(user, 1000, 0, 0));
            k.listing = Some(Pages(vec![(vods, None)]));
        });
    }

    /// One more sync, ended and quiet.
    async fn sync_again(&self) {
        let before = self.syncs();
        self.handle.sync_soon();
        until(|| self.syncs() > before).await;
        self.quiet().await;
    }

    fn row_account(&self) -> Option<AccountKey> {
        self.row(self.id).account
    }
}

fn account_of(env: &Env, user: &str) -> AccountKey {
    AccountKey {
        api_base: env.fake.base.clone(),
        user_id: user.to_string(),
    }
}

#[tokio::test]
async fn a_change_of_account_and_back_loses_no_row_and_sends_no_create() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("a", vec![]);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.uploaded().await;
        env.quiet().await;
        assert_eq!(env.row_account(), Some(account_of(&env, "a")));
        assert_eq!(env.fake.calls("POST", "/v1/uploads").len(), 1);
        let client = env.client(env.id);
        let vod_id = env.row(env.id).vod_id.unwrap();

        // Linked to another account that lists nothing, then well after the
        // upload: the row stays, and is not shown as uploaded.
        env.account.link_for_test_as(&env.fake.base, TOKEN, "b");
        env.serve_as("b", vec![]);
        env.after(31);
        env.sync_again().await;
        env.after(31);
        env.sync_again().await;
        assert_eq!(env.state(env.id), UploadState::Done);
        assert_eq!(env.row_account(), Some(account_of(&env, "a")));
        assert!(env.barrier().await.is_empty());
        assert!(env.reviews().iter().all(|r| !r.path.contains("b-")));

        // Back to the first, which lists it.
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.serve_as(
            "a",
            vec![vod_visible(&vod_id, &client, "ready", true, "private")],
        );
        env.sync_again().await;
        assert_eq!(env.state(env.id), UploadState::Done);
        let list = env.barrier().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].state, UploadState::Done);
        assert_eq!(env.fake.calls("POST", "/v1/uploads").len(), 1, "no create");
    })
    .await;
}

#[tokio::test]
async fn a_row_with_no_account_is_kept_through_another_accounts_sync_and_claimed_by_its_own() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("a", vec![]);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.uploaded().await;
        env.quiet().await;
        let client = env.client(env.id);
        env.db.upload_mark_done(env.id, 1, None).unwrap();
        assert_eq!(env.row_account(), None);

        env.after(31);
        env.sync_again().await;
        assert_eq!(env.state(env.id), UploadState::Done, "never removed");
        assert_eq!(env.row_account(), None);

        let notices_before = env.notices().len();
        env.serve_as(
            "a",
            vec![vod_visible("VOD1", &client, "ready", true, "private")],
        );
        env.sync_again().await;
        assert_eq!(env.row_account(), Some(account_of(&env, "a")));
        assert_eq!(env.notices().len(), notices_before);
    })
    .await;
}

#[tokio::test]
async fn queuing_a_row_of_another_account_starts_it_again_under_the_same_client_id() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("a", vec![]);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.uploaded().await;
        env.quiet().await;
        let client = env.client(env.id);

        env.account.link_for_test_as(&env.fake.base, TOKEN, "b");
        env.serve_as("b", vec![]);
        env.tweak(|k| k.create = None);
        assert_eq!(env.enqueue().await, Enqueued::Requeued);
        env.until_state(env.id, UploadState::Done).await;
        assert_eq!(env.client(env.id), client);
        assert_eq!(env.row_account(), Some(account_of(&env, "b")));
        let creates = env.fake.calls("POST", "/v1/uploads");
        assert_eq!(creates.len(), 2);
        assert!(String::from_utf8_lossy(&creates[1].body).contains(&client));
    })
    .await;
}

#[tokio::test]
async fn a_key_learned_from_a_sync_moves_a_row_out_of_the_list_and_is_published() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("a", vec![]);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.uploaded().await;
        env.quiet().await;
        let before = env.accounts().len();

        // The same address under another user, as after a daemon start: the
        // user is not read yet, so the row is listed as before.
        env.account.link_for_test(&env.fake.base, "kgd_other_token");
        env.account.forget_key_for_test();
        assert_eq!(env.barrier().await.len(), 1);
        env.serve_as("z", vec![]);
        env.sync_again().await;
        assert!(env.barrier().await.is_empty());
        assert!(env.accounts().len() > before);
        assert_eq!(env.state(env.id), UploadState::Done);
    })
    .await;
}

#[tokio::test]
async fn a_ready_vod_of_a_recording_with_no_row_is_adopted_by_its_id() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("u", vec![]);
        env.uploaded().await;
        env.quiet().await;
        let client = env.client(env.id);
        env.db
            .pool_for_test()
            .execute("DELETE FROM cloud_uploads", [])
            .unwrap();
        assert!(env.db.upload_row(env.id).unwrap().is_none());

        let notices_before = env.notices().len();
        env.serve_as(
            "u",
            vec![vod_visible("VODX", &client, "ready", false, "public")],
        );
        env.sync_again().await;
        let row = env.row(env.id);
        assert_eq!(row.state, UploadState::Done);
        assert_eq!(row.vod_id.as_deref(), Some("VODX"));
        assert_eq!(row.client_vod_id, client);
        assert_eq!(row.account, Some(account_of(&env, "u")));
        assert_eq!(env.fake.calls("POST", "/v1/uploads").len(), 1, "no create");
        assert_eq!(env.notices().len(), notices_before);
    })
    .await;
}

#[tokio::test]
async fn a_ready_vod_nobody_holds_is_adopted_by_recording_time_and_its_id_becomes_the_recordings() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("u", vec![]);
        env.uploaded().await;
        env.quiet().await;
        let started = env.db.get_recording(env.id).unwrap().unwrap().started_at;
        env.db
            .pool_for_test()
            .execute("DELETE FROM cloud_uploads", [])
            .unwrap();
        env.db
            .pool_for_test()
            .execute("UPDATE recordings SET client_vod_id = NULL", [])
            .unwrap();

        let mut lost = vod_visible("VODL", "lost-id", "ready", true, "private");
        lost["recordedAt"] = json!(started);
        env.serve_as("u", vec![lost]);
        env.sync_again().await;
        let row = env.row(env.id);
        assert_eq!(row.state, UploadState::Done);
        assert_eq!(row.vod_id.as_deref(), Some("VODL"));
        assert_eq!(row.client_vod_id, "lost-id");
        assert_eq!(
            env.db.recording_client_vod_id(env.id).unwrap().as_deref(),
            Some("lost-id")
        );
    })
    .await;
}

#[tokio::test]
async fn a_row_failed_by_a_refused_create_becomes_done_when_the_account_lists_its_copy() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("u", vec![]);
        env.uploaded().await;
        env.quiet().await;
        let client = env.client(env.id);
        env.db
            .pool_for_test()
            .execute(
                "UPDATE cloud_uploads SET state = 'failed', vod_id = NULL, upload_id = NULL,
                        last_error = 'clientVodId: already used for a file of a different size.',
                        account_api_base = NULL, account_user_id = NULL",
                [],
            )
            .unwrap();
        env.serve_as(
            "u",
            vec![vod_visible("VODY", &client, "ready", true, "private")],
        );
        env.sync_again().await;
        let row = env.row(env.id);
        assert_eq!(row.state, UploadState::Done);
        assert_eq!(row.vod_id.as_deref(), Some("VODY"));
        assert_eq!(row.last_error, None);
    })
    .await;
}

#[tokio::test]
async fn a_review_that_is_due_while_the_user_is_unknown_is_held_and_sent_after_the_sync() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("u", vec![]);
        env.uploaded().await;
        env.quiet().await;
        let client = env.client(env.id);
        let vod_id = env.row(env.id).vod_id.unwrap();
        let sent = env.reviews().len();

        env.account.forget_key_for_test();
        env.handle.review_changed(vec![env.id]);
        env.barrier().await;
        assert_eq!(env.reviews().len(), sent, "held while the owner is unknown");

        env.serve_as(
            "u",
            vec![vod_visible(&vod_id, &client, "ready", true, "private")],
        );
        env.sync_again().await;
        until(|| env.reviews().len() == sent + 1).await;
    })
    .await;
}

#[tokio::test]
async fn a_row_follows_the_account_that_lists_its_copy() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("a", vec![]);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.uploaded().await;
        env.quiet().await;
        let client = env.client(env.id);

        env.account.link_for_test_as(&env.fake.base, TOKEN, "b");
        env.serve_as("b", vec![]);
        assert_eq!(env.enqueue().await, Enqueued::Requeued);
        env.until_state(env.id, UploadState::Done).await;
        env.quiet().await;
        assert_eq!(env.row_account(), Some(account_of(&env, "b")));
        assert_eq!(env.fake.calls("POST", "/v1/uploads").len(), 2);

        // Back to the first account, which lists its copy: the row is its own.
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.serve_as(
            "a",
            vec![vod_visible("VODA", &client, "ready", true, "private")],
        );
        env.sync_again().await;
        let row = env.row(env.id);
        assert_eq!(row.state, UploadState::Done);
        assert_eq!(row.vod_id.as_deref(), Some("VODA"));
        assert_eq!(row.account, Some(account_of(&env, "a")));
        assert_eq!(env.fake.calls("POST", "/v1/uploads").len(), 2, "no create");

        // And back again.
        env.account.link_for_test_as(&env.fake.base, TOKEN, "b");
        env.serve_as(
            "b",
            vec![vod_visible("VODB", &client, "ready", true, "private")],
        );
        env.sync_again().await;
        let row = env.row(env.id);
        assert_eq!(row.vod_id.as_deref(), Some("VODB"));
        assert_eq!(row.account, Some(account_of(&env, "b")));
        assert_eq!(env.fake.calls("POST", "/v1/uploads").len(), 2, "no create");
    })
    .await;
}

#[tokio::test]
async fn a_row_of_another_account_the_listing_lacks_is_unchanged_by_adoption() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("a", vec![]);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.uploaded().await;
        env.quiet().await;
        let before = env.row(env.id);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "b");
        env.serve_as("b", vec![]);
        env.after(31);
        env.sync_again().await;
        assert_eq!(env.row(env.id), before);
    })
    .await;
}

#[tokio::test]
async fn a_listing_read_for_one_account_writes_nothing_once_the_link_is_another() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("a", vec![]);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.uploaded().await;
        env.quiet().await;
        env.after(31);
        let before = env.row(env.id);
        let pages = env.listings();

        // The listing for "a" is held back while the link becomes "b" (the
        // same token, so the fetch itself notices nothing).
        env.tweak(|k| k.listing_delay = Some(Duration::from_secs(2)));
        env.handle.sync_soon();
        until(|| env.listings() > pages).await;
        env.account.link_for_test_as(&env.fake.base, TOKEN, "b");
        tokio::time::sleep(Duration::from_millis(3000)).await;
        env.barrier().await;
        // An empty listing for "a" would have removed the row.
        assert_eq!(env.row(env.id), before);
    })
    .await;
}

#[tokio::test]
async fn a_run_that_ends_after_the_link_changed_leaves_the_account_to_a_sync() {
    within(async {
        let env = Env::syncing(3000, 1000).await;
        env.serve_as("a", vec![]);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "a");
        env.tweak(|k| {
            k.create = Some((
                200,
                json!({ "vodId": "V", "uploadId": "U", "status": "ready" }).to_string(),
            ));
            k.create_delay = Some(Duration::from_secs(2));
        });
        env.enqueue().await;
        let listed = env.listings();
        env.phase(Lobby);
        until(|| env.fake.calls("POST", "/v1/uploads").len() == 1).await;
        // The sync that Lobby starts has read the user "a" before the link
        // changes: the link keeps its token, so a `/v1/me` answered for "a"
        // after the change would be remembered under it.
        until(|| env.listings() > listed).await;
        env.serve_as("b", vec![]);
        env.account.link_for_test_as(&env.fake.base, TOKEN, "b");
        env.until_state(env.id, UploadState::Done).await;
        assert_eq!(env.row_account(), None);
    })
    .await;
}
