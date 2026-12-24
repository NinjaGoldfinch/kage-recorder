//! The device account's and the upload queue's commands. Thin: the logic is
//! `cloud::account` and `cloud::queue`.
//!
//! None of these returns the token or the device code, and none logs its
//! arguments.

use super::Ctx;
use crate::cloud::account::code::{self, LinkState};
use crate::cloud::account::{self, CloudStatus, Owner};
use crate::cloud::queue::{Handle, UploadEntry};
use crate::db::{Enqueued, UploadState};

use crate::cloud::auto::CloudPolicy;

const NO_QUEUE: &str = "the upload queue is not running";

fn queue(ctx: &Ctx) -> Result<&Handle, String> {
    ctx.uploads.get().ok_or_else(|| NO_QUEUE.to_string())
}

/// The plan and usage come from what the queue last read, and the server is
/// asked only when it holds none. What this costs: a revoked token or new
/// usage shows when the queue next asks, not on this call.
pub async fn cloud_status(ctx: &Ctx) -> Result<CloudStatus, String> {
    if let Some(uploads) = ctx.uploads.get()
        && let Ok(Some(cached)) = uploads.cached_account().await
    {
        return ctx.cloud.status_without_asking(&ctx.db, Some(cached));
    }
    ctx.cloud.status(&ctx.db).await
}

/// The automatic upload policy, as stored.
pub fn cloud_get_policy(ctx: &Ctx) -> Result<CloudPolicy, String> {
    ctx.db.get_cloud_policy().map_err(|e| e.to_string())
}

/// Stores the policy and answers what is stored. The automatic upload part
/// applies to recordings that settle, or are pinned, from now on: choosing it
/// queues nothing already recorded. The upload limit and the metered choice
/// apply to every upload at once, from its next part.
pub fn cloud_set_policy(ctx: &Ctx, policy: CloudPolicy) -> Result<CloudPolicy, String> {
    policy.validate()?;
    ctx.db
        .set_cloud_policy(&policy)
        .map_err(|e| e.to_string())?;
    // The speed limit and the metered choice apply to uploads already queued.
    if let Some(uploads) = ctx.uploads.get() {
        uploads.policy_changed();
    }
    ctx.db.get_cloud_policy().map_err(|e| e.to_string())
}

/// Refused in a release build before the argument is read. The command stays
/// in the table so the generated contract is the same in both builds.
pub async fn cloud_link_with_token(ctx: &Ctx, token: String) -> Result<CloudStatus, String> {
    if !cfg!(feature = "devtools") {
        return Err("this build links with a code: use \"Link this PC\"".to_string());
    }
    link_pasted(ctx, token).await
}

async fn link_pasted(ctx: &Ctx, token: String) -> Result<CloudStatus, String> {
    let status = ctx.cloud.link_with_token(&ctx.db, &token).await;
    // A refused link changed nothing, so the queue is told nothing: it would
    // clear what it holds and publish an account with no plan.
    if let (Ok(status), Some(uploads)) = (&status, ctx.uploads.get()) {
        uploads.account_changed(status.plan.clone().zip(status.usage.clone()));
    }
    status
}

pub async fn cloud_link_start(ctx: &Ctx) -> Result<LinkState, String> {
    // The queue first: a link it would not hear of is not started.
    let uploads = queue(ctx)?.clone();
    let name = std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok());
    ctx.cloud
        .link_start(
            std::sync::Arc::clone(&ctx.db),
            code::device_name(name.as_deref()),
            Box::new(move |status: CloudStatus| {
                uploads.account_changed(status.plan.zip(status.usage));
            }),
        )
        .await
}

pub fn cloud_link_cancel(ctx: &Ctx) -> Result<LinkState, String> {
    Ok(ctx.cloud.link_cancel())
}

pub fn cloud_link_status(ctx: &Ctx) -> Result<LinkState, String> {
    Ok(ctx.cloud.link_status())
}

pub async fn cloud_unlink(ctx: &Ctx) -> Result<CloudStatus, String> {
    let status = ctx.cloud.unlink(&ctx.db).await;
    if let (Ok(_), Some(uploads)) = (&status, ctx.uploads.get()) {
        uploads.account_changed(None);
    }
    status
}

pub async fn upload_enqueue(ctx: &Ctx, recording_id: i64) -> Result<Enqueued, String> {
    queue(ctx)?.enqueue(recording_id).await
}

pub async fn upload_cancel(ctx: &Ctx, recording_id: i64) -> Result<(), String> {
    queue(ctx)?.cancel(recording_id).await
}

pub async fn upload_retry(ctx: &Ctx, recording_id: i64) -> Result<bool, String> {
    queue(ctx)?.retry(recording_id).await
}

pub async fn upload_pause_all(ctx: &Ctx) -> Result<(), String> {
    queue(ctx)?.pause_all();
    Ok(())
}

pub async fn upload_resume_all(ctx: &Ctx) -> Result<(), String> {
    queue(ctx)?.resume_all();
    Ok(())
}

pub async fn upload_list(ctx: &Ctx) -> Result<Vec<UploadEntry>, String> {
    queue(ctx)?.list().await
}

/// Deletes the cloud copy of a recording whose upload is `done` for the linked
/// account. A read, one request and a request for a sync: no row is written
/// and no file touched, and the next sync drops the `done` row once the cloud
/// lists the VOD as `deleting`. A row of another account, or one not yet
/// matched to the linked one, is refused with no request: its VOD id belongs
/// to a server this link may not be. Not held back by a game: it is one small
/// request the user made.
pub async fn cloud_delete_vod(ctx: &Ctx, recording_id: i64) -> Result<(), String> {
    let uploads = queue(ctx)?;
    let row = ctx
        .db
        .upload_row(recording_id)
        .map_err(|e| e.to_string())?
        .ok_or("there is no upload for this recording")?;
    if row.state != UploadState::Done {
        return Err("the upload has not finished; cancel it instead".to_string());
    }
    let (base, key) = ctx.cloud.linked_pair();
    match account::owner(row.account.as_ref(), base.as_deref(), key.as_ref()) {
        Owner::Mine => {}
        Owner::Other => return Err("this copy was uploaded to another account".to_string()),
        Owner::Unclaimed | Owner::Unknown => {
            uploads.sync_soon();
            return Err(
                "this copy is not yet matched to the linked account; try again after the next sync"
                    .to_string(),
            );
        }
    }
    let vod_id = row
        .vod_id
        .ok_or("the upload holds no VOD id, so the cloud copy cannot be named")?;
    ctx.cloud.delete_vod(&ctx.db, &vod_id).await?;
    uploads.sync_soon();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::account::{API_BASE_KEY, AccountKey};
    use crate::cloud::queue::{self, Fixed, Timing};
    use crate::cloud::report::Report;
    use crate::cloud::transfer::fake::{Fake, Pages, Reply, Req, me, reply, vod};
    use crate::contract::events::Event;
    use crate::db::{Db, NewRecording, UploadReason};
    use crate::recorder::{Recorder, stub::StubRecorder};
    use crate::state_machine;
    use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const TOKEN: &str = "kgd_test_secret_token_value";
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// What the fake answers, changed by the tests.
    struct Knobs {
        delete_status: AtomicU16,
        /// Whether the listing says the VOD is `deleting`.
        deleting: std::sync::atomic::AtomicBool,
    }

    struct Setup {
        ctx: Arc<Ctx>,
        fake: Fake,
        knobs: Arc<Knobs>,
        events: Arc<Mutex<Vec<Event>>>,
        dir: std::path::PathBuf,
        id: i64,
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn handler(knobs: Arc<Knobs>) -> impl Fn(&Req) -> Reply + Send + Sync + 'static {
        move |req: &Req| {
            let path = req.path.split('?').next().unwrap_or("").to_string();
            match (req.method.as_str(), path.as_str()) {
                ("GET", "/v1/me") => reply(200, &me(1000, 10, 0).to_string()),
                ("GET", "/v1/vods") => {
                    let status = if knobs.deleting.load(Ordering::SeqCst) {
                        "deleting"
                    } else {
                        "ready"
                    };
                    Pages(vec![(vec![vod("VOD1", "c1", status, true)], None)]).answer(req)
                }
                ("DELETE", "/v1/vods/VOD1") => {
                    reply(knobs.delete_status.load(Ordering::SeqCst), "")
                }
                _ => reply(404, "{}"),
            }
        }
    }

    /// A linked account, a queue that sleeps until a start grace of an hour is
    /// over (so no sync runs unless a test asks) or runs at once, and a `done`
    /// upload of a recording whose file is on disk.
    async fn setup(start_grace: Duration) -> Setup {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("kage-core-cloud-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let knobs = Arc::new(Knobs {
            delete_status: AtomicU16::new(204),
            deleting: std::sync::atomic::AtomicBool::new(false),
        });
        let served = Arc::clone(&knobs);
        let fake = Fake::start(move |_base| handler(served)).await;

        let recorder: Arc<Mutex<Box<dyn Recorder>>> =
            Arc::new(Mutex::new(Box::new(StubRecorder::new())));
        let db = Arc::new(Db::open_temporary().unwrap());
        let supervisor =
            state_machine::Supervisor::new(Arc::clone(&recorder), dir.clone(), Arc::clone(&db));
        let ctx = Arc::new(Ctx::new(
            recorder,
            supervisor,
            Arc::clone(&db),
            dir.clone(),
            dir.join("art"),
            None,
        ));
        db.set_ui_pref(API_BASE_KEY, &fake.base).unwrap();
        ctx.cloud.link_for_test(&fake.base, TOKEN);

        let file = dir.join("rec.mp4");
        std::fs::write(&file, vec![7u8; 1000]).unwrap();
        let id = db
            .insert_recording(&NewRecording {
                path: file.to_string_lossy().to_string(),
                started_at: 1_764_870_000_000,
                finished_at: Some(1),
                ..Default::default()
            })
            .unwrap();
        db.upload_enqueue(
            id,
            "c1",
            &file.to_string_lossy(),
            1000,
            UploadReason::Manual,
            1,
        )
        .unwrap();
        db.upload_created(id, "VOD1", "UP1", 1000).unwrap();
        // The row belongs to the linked account, as a run that finished while
        // the user was read would have left it.
        let key = AccountKey {
            api_base: fake.base.clone(),
            user_id: "u".to_string(),
        };
        db.upload_mark_done(id, 2, Some(&key)).unwrap();

        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let sink = Arc::clone(&events);
        let report = Arc::new(Report::new(Arc::new(move |e| sink.lock().unwrap().push(e))));
        let timing = Timing {
            start_grace,
            ..Timing::default()
        };
        let (handle, task) = queue::spawn(
            Arc::clone(&db),
            Arc::clone(&ctx.cloud),
            Arc::new(Fixed(Err("no reader here".into()))),
            dir.clone(),
            Arc::new(|| 1_700_000_000_000),
            timing,
            report,
            Arc::new(|| false),
            Arc::new(crate::cloud::audio::fake::FakeCopy::one_track()),
        );
        std::mem::forget(task);
        assert!(ctx.uploads.set(handle).is_ok());
        Setup {
            ctx,
            fake,
            knobs,
            events,
            dir,
            id,
        }
    }

    /// A release build refuses even a well-formed token, with no request and
    /// nothing stored.
    #[cfg(not(feature = "devtools"))]
    #[tokio::test]
    async fn a_release_build_refuses_a_pasted_token() {
        within(async {
            let s = setup(Duration::from_secs(3600)).await;
            s.ctx.cloud.unlink_for_test();
            let sent = s.fake.requests().len();
            let refused = cloud_link_with_token(&s.ctx, TOKEN.to_string()).await;
            assert!(refused.unwrap_err().contains("links with a code"));
            assert_eq!(s.fake.requests().len(), sent);
            assert!(s.ctx.cloud.linked_api_base().is_none());
        })
        .await;
    }

    #[cfg(feature = "devtools")]
    #[tokio::test]
    async fn a_devtools_build_still_links_a_pasted_token() {
        within(async {
            let s = setup(Duration::from_secs(3600)).await;
            s.ctx.cloud.unlink_for_test();
            let linked = cloud_link_with_token(&s.ctx, TOKEN.to_string()).await;
            assert!(linked.unwrap().linked);
        })
        .await;
    }

    #[tokio::test]
    async fn the_policy_commands_store_and_refuse_and_a_pin_reaches_the_queue() {
        use crate::cloud::auto::{CloudPolicy, UploadTrigger};
        within(async {
            let s = setup(Duration::from_secs(3600)).await;
            assert_eq!(cloud_get_policy(&s.ctx).unwrap(), CloudPolicy::default());
            let bad = CloudPolicy {
                min_duration_s: 3601,
                ..CloudPolicy::default()
            };
            assert!(cloud_set_policy(&s.ctx, bad).is_err());
            assert_eq!(cloud_get_policy(&s.ctx).unwrap(), CloudPolicy::default());
            let pinned = CloudPolicy {
                trigger: UploadTrigger::Pinned,
                min_duration_s: 0,
                include_custom: false,
                ..CloudPolicy::default()
            };
            assert_eq!(cloud_set_policy(&s.ctx, pinned).unwrap(), pinned);

            let file = s.dir.join("second.mp4");
            std::fs::write(&file, vec![1u8; 100]).unwrap();
            let id = s
                .ctx
                .db
                .insert_recording(&NewRecording {
                    path: file.to_string_lossy().to_string(),
                    started_at: 1,
                    finished_at: Some(1),
                    duration_s: Some(1800.0),
                    ..Default::default()
                })
                .unwrap();
            // Unpinning queues nothing; a pin does.
            crate::core::set_pinned(&s.ctx, id, false).unwrap();
            assert!(s.ctx.db.upload_row(id).unwrap().is_none());
            crate::core::set_pinned(&s.ctx, id, true).unwrap();
            for _ in 0..200 {
                if s.ctx.db.upload_row(id).unwrap().is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let rows = s.ctx.db.upload_queue_rows().unwrap();
            let row = rows.iter().find(|r| r.upload.recording_id == id).unwrap();
            assert_eq!(row.reason, UploadReason::Auto);
        })
        .await;
    }

    async fn within<T>(work: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(30), work)
            .await
            .expect("timed out")
    }

    fn calls(s: &Setup, method: &str, path: &str) -> usize {
        s.fake.calls(method, path).len()
    }

    async fn until(mut condition: impl FnMut() -> bool) {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_204_asks_for_a_sync_and_writes_nothing_until_the_sync_lists_it_deleting() {
        within(async {
            let s = setup(Duration::from_millis(20)).await;
            // The start-up sync, which writes the visibility it was listed with.
            let row = || s.ctx.db.upload_row(s.id).unwrap();
            until(|| row().unwrap().visibility.is_some()).await;
            let before = row().unwrap();

            cloud_delete_vod(&s.ctx, s.id).await.unwrap();
            assert_eq!(calls(&s, "DELETE", "/v1/vods/VOD1"), 1);
            // Its listing is answered before the cloud's word changes below.
            until(|| s.fake.calls("GET", "/v1/vods").len() == 2).await;
            s.ctx.uploads.get().unwrap().list().await.unwrap();
            // The cloud still lists it ready: the row is unchanged.
            assert_eq!(row().unwrap(), before);

            // Listed `deleting`, the next sync drops the row and only the row.
            s.knobs.deleting.store(true, Ordering::SeqCst);
            cloud_delete_vod(&s.ctx, s.id).await.unwrap();
            until(|| s.ctx.db.upload_row(s.id).unwrap().is_none()).await;
            assert!(s.ctx.db.get_recording(s.id).unwrap().is_some());
            assert!(s.dir.join("rec.mp4").is_file());
        })
        .await;
    }

    #[tokio::test]
    async fn a_404_a_403_or_a_failure_asks_for_no_sync_and_leaves_the_row() {
        within(async {
            let s = setup(Duration::from_secs(3600)).await;
            let before = s.ctx.db.upload_row(s.id).unwrap().unwrap();
            for (status, text) in [(404, "no such copy"), (403, "has not finished"), (500, "")] {
                s.knobs.delete_status.store(status, Ordering::SeqCst);
                let err = cloud_delete_vod(&s.ctx, s.id).await.unwrap_err();
                assert!(err.contains(text), "{status}: {err}");
                assert!(!err.contains(TOKEN));
            }
            s.ctx.uploads.get().unwrap().list().await.unwrap();
            assert_eq!(calls(&s, "DELETE", "/v1/vods/VOD1"), 3);
            assert_eq!(calls(&s, "GET", "/v1/me"), 0, "no sync was asked");
            assert_eq!(s.ctx.db.upload_row(s.id).unwrap().unwrap(), before);
        })
        .await;
    }

    #[tokio::test]
    async fn a_row_of_another_account_or_with_none_is_refused_with_no_request() {
        within(async {
            let s = setup(Duration::from_secs(3600)).await;
            let other = AccountKey {
                api_base: s.fake.base.clone(),
                user_id: "someone-else".to_string(),
            };
            s.ctx.db.upload_mark_done(s.id, 3, Some(&other)).unwrap();
            let err = cloud_delete_vod(&s.ctx, s.id).await.unwrap_err();
            assert!(err.contains("another account"), "{err}");

            s.ctx.db.upload_mark_done(s.id, 3, None).unwrap();
            let err = cloud_delete_vod(&s.ctx, s.id).await.unwrap_err();
            assert!(err.contains("not yet matched"), "{err}");
            assert_eq!(calls(&s, "DELETE", "/v1/vods/VOD1"), 0);
        })
        .await;
    }

    #[tokio::test]
    async fn after_a_daemon_start_the_delete_waits_for_a_sync_to_name_the_user() {
        within(async {
            let s = setup(Duration::from_millis(20)).await;
            until(|| calls(&s, "GET", "/v1/me") == 1).await;
            s.ctx.uploads.get().unwrap().list().await.unwrap();
            // The key is not held, as at a start.
            s.ctx.cloud.forget_key_for_test();
            let err = cloud_delete_vod(&s.ctx, s.id).await.unwrap_err();
            assert!(err.contains("not yet matched"), "{err}");
            assert_eq!(calls(&s, "DELETE", "/v1/vods/VOD1"), 0);
            // The refusal asked for a sync, which reads `/v1/me`.
            until(|| calls(&s, "GET", "/v1/me") >= 2).await;
            until(|| s.ctx.cloud.linked_key().is_some()).await;
            cloud_delete_vod(&s.ctx, s.id).await.unwrap();
            assert_eq!(calls(&s, "DELETE", "/v1/vods/VOD1"), 1);
        })
        .await;
    }

    #[tokio::test]
    async fn a_row_that_is_not_done_or_has_no_vod_id_is_refused_with_no_request() {
        within(async {
            let s = setup(Duration::from_secs(3600)).await;
            let file = s.dir.join("other.mp4");
            std::fs::write(&file, vec![1u8; 10]).unwrap();
            let other = s
                .ctx
                .db
                .insert_recording(&NewRecording {
                    path: file.to_string_lossy().to_string(),
                    started_at: 1,
                    finished_at: Some(1),
                    ..Default::default()
                })
                .unwrap();
            s.ctx
                .db
                .upload_enqueue(
                    other,
                    "c2",
                    &file.to_string_lossy(),
                    10,
                    UploadReason::Manual,
                    1,
                )
                .unwrap();
            assert!(
                cloud_delete_vod(&s.ctx, other)
                    .await
                    .unwrap_err()
                    .contains("not finished")
            );
            // Done, as a ready create leaves it, with no VOD id.
            let key = AccountKey {
                api_base: s.fake.base.clone(),
                user_id: "u".to_string(),
            };
            s.ctx.db.upload_mark_done(other, 2, Some(&key)).unwrap();
            assert!(
                cloud_delete_vod(&s.ctx, other)
                    .await
                    .unwrap_err()
                    .contains("no VOD id")
            );
            assert!(
                cloud_delete_vod(&s.ctx, 9999)
                    .await
                    .unwrap_err()
                    .contains("no upload")
            );
            assert_eq!(s.fake.requests().len(), 0);
        })
        .await;
    }

    #[tokio::test]
    async fn the_commands_refuse_when_no_queue_is_running() {
        let (recorder, db): (Arc<Mutex<Box<dyn Recorder>>>, _) = (
            Arc::new(Mutex::new(Box::new(StubRecorder::new()))),
            Arc::new(Db::open_temporary().unwrap()),
        );
        let dir = std::env::temp_dir();
        let supervisor =
            state_machine::Supervisor::new(Arc::clone(&recorder), dir.clone(), Arc::clone(&db));
        let ctx = Ctx::new(recorder, supervisor, db, dir.clone(), dir, None);
        for result in [
            upload_enqueue(&ctx, 1).await.map(|_| ()),
            upload_cancel(&ctx, 1).await,
            upload_retry(&ctx, 1).await.map(|_| ()),
            upload_pause_all(&ctx).await,
            upload_resume_all(&ctx).await,
            upload_list(&ctx).await.map(|_| ()),
            cloud_delete_vod(&ctx, 1).await,
            cloud_link_start(&ctx).await.map(|_| ()),
        ] {
            assert_eq!(result.unwrap_err(), NO_QUEUE);
        }
        assert_eq!(ctx.cloud.link_status(), LinkState::Idle);
    }

    #[tokio::test]
    async fn status_reads_the_cache_and_asks_only_when_there_is_none() {
        within(async {
            let s = setup(Duration::from_secs(3600)).await;
            let first = cloud_status(&s.ctx).await.unwrap();
            assert!(first.linked && first.plan.is_some());
            assert_eq!(
                calls(&s, "GET", "/v1/me"),
                1,
                "nothing cached: the server was asked"
            );

            s.ctx
                .uploads
                .get()
                .unwrap()
                .account_changed(first.plan.clone().zip(first.usage.clone()));
            let second = cloud_status(&s.ctx).await.unwrap();
            assert_eq!(second.plan, first.plan);
            assert_eq!(second.display_name, first.display_name);
            assert_eq!(calls(&s, "GET", "/v1/me"), 1, "the cache answered");
        })
        .await;
    }

    #[tokio::test]
    async fn status_reports_the_pause_straight_after_pause_all_and_resume_all() {
        within(async {
            let s = setup(Duration::from_secs(3600)).await;
            assert!(!cloud_status(&s.ctx).await.unwrap().uploads_paused);
            upload_pause_all(&s.ctx).await.unwrap();
            assert!(cloud_status(&s.ctx).await.unwrap().uploads_paused);
            upload_resume_all(&s.ctx).await.unwrap();
            assert!(!cloud_status(&s.ctx).await.unwrap().uploads_paused);
        })
        .await;
    }

    #[tokio::test]
    async fn a_link_publishes_one_event_with_the_plan_and_a_refused_link_publishes_nothing() {
        within(async {
            let s = setup(Duration::from_secs(3600)).await;
            let accounts = |s: &Setup| -> Vec<crate::cloud::account::CloudStatus> {
                s.events
                    .lock()
                    .unwrap()
                    .iter()
                    .filter_map(|e| match e {
                        Event::CloudAccountChanged { status } => Some(status.clone()),
                        _ => None,
                    })
                    .collect()
            };

            let unlinked = cloud_unlink(&s.ctx).await.unwrap();
            assert!(!unlinked.linked);
            s.ctx.uploads.get().unwrap().list().await.unwrap();
            assert_eq!(accounts(&s).len(), 1);
            assert!(!accounts(&s)[0].linked);

            let linked = link_pasted(&s.ctx, TOKEN.to_string()).await.unwrap();
            s.ctx.uploads.get().unwrap().list().await.unwrap();
            assert_eq!(accounts(&s).len(), 2);
            assert_eq!(accounts(&s)[1].plan, linked.plan);
            assert!(accounts(&s)[1].plan.is_some() && accounts(&s)[1].usage.is_some());
            // The status after a link needs no second `GET /v1/me`.
            let me_calls = calls(&s, "GET", "/v1/me");
            let status = cloud_status(&s.ctx).await.unwrap();
            assert_eq!(status.plan, linked.plan);
            assert_eq!(calls(&s, "GET", "/v1/me"), me_calls);

            // Already linked: refused, nothing published, the cache stays.
            assert!(link_pasted(&s.ctx, TOKEN.to_string()).await.is_err());
            assert!(
                link_pasted(&s.ctx, "not-a-token".to_string())
                    .await
                    .is_err()
            );
            s.ctx.uploads.get().unwrap().list().await.unwrap();
            assert_eq!(accounts(&s).len(), 2);
            assert!(
                s.ctx
                    .uploads
                    .get()
                    .unwrap()
                    .cached_account()
                    .await
                    .unwrap()
                    .is_some()
            );
        })
        .await;
    }
}
