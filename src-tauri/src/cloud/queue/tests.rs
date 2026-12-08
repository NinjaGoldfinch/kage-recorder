//! The queue against a loopback fake of `kage-api` and the object store, over
//! a real file and a real (temporary) database, with a clock the test moves.
//!
//! This proves the queue's logic and nothing about a real game, a real League
//! client, Credential Manager or a real object store.
//!
//! Every async test goes through `within`, so a deadlock fails the test
//! instead of hanging the gate, and every wait is on a condition (what the
//! fake was asked, what a row says), never a fixed sleep.

use super::describe::fixed::{audio, video, Fixed};
use super::*;
use crate::cloud::account::API_BASE_KEY;
use crate::cloud::transfer::fake::{reply, Fake, Reply, Req};
use crate::db::NewRecording;
use crate::settle::{Step, StepState};
use base64::Engine as _;
use md5::{Digest, Md5};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::Mutex;

const TOKEN: &str = "kgd_queue_test_token";
const NOW: i64 = 1_700_000_000_000;
const HOUR_MS: i64 = 3_600_000;

async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), work)
        .await
        .expect("timed out: something is waiting for a condition that never came")
}

async fn until(mut condition: impl FnMut() -> bool) {
    while !condition() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ------------------------------------------------------------------ the sim

struct Knobs {
    size: usize,
    part: usize,
    max_concurrent: i64,
    create: Option<(u16, String)>,
    create_delay: Option<Duration>,
    /// The states the row was in when each create arrived.
    create_states: Vec<UploadState>,
    complete: Vec<(u16, String)>,
    abort_status: u16,
    abort_delay: Option<Duration>,
    /// Parts held for twenty seconds and never stored.
    stall: Vec<u32>,
    stall_all: bool,
    /// Parts answered after this long, and stored.
    slow: Option<Duration>,
    stored: BTreeMap<u32, (String, usize)>,
}

fn envelope(code: &str) -> String {
    json!({ "error": { "code": code, "message": "no", "requestId": "req-1" } }).to_string()
}

fn sim(base: &str, db: &Db, knobs: &Mutex<Knobs>, clock: &AtomicI64, req: &Req) -> Reply {
    let mut k = knobs.lock().unwrap();
    let path = req.path.split('?').next().unwrap_or("").to_string();
    let json = |status: u16, v: serde_json::Value| reply(status, &v.to_string());
    let count = k.size.div_ceil(k.part);
    match (req.method.as_str(), path.as_str()) {
        ("POST", "/v1/uploads") => {
            let wanted = req.json()["clientVodId"].as_str().unwrap_or("").to_string();
            if let Some(row) =
                db.upload_queue_rows().unwrap().into_iter().find(|r| r.upload.client_vod_id == wanted)
            {
                k.create_states.push(row.upload.state);
            }
            if let Some((status, body)) = k.create.clone() {
                return reply(status, &body);
            }
            let late = k.create_delay;
            let answer = json(
                201,
                json!({ "vodId": "VOD1", "uploadId": "UP1", "status": "uploading",
                        "partSize": k.part, "partCount": count,
                        "maxConcurrentParts": k.max_concurrent,
                        "expiresAt": clock.load(Ordering::SeqCst) + HOUR_MS }),
            );
            match late {
                Some(delay) => answer.delayed(delay),
                None => answer,
            }
        }
        ("GET", "/v1/uploads/UP1") => {
            let parts: Vec<_> = k
                .stored
                .iter()
                .map(|(n, (etag, size))| json!({ "partNumber": n, "etag": etag, "sizeBytes": size }))
                .collect();
            json(
                200,
                json!({ "uploadId": "UP1", "vodId": "VOD1", "status": "uploading",
                        "partSize": k.part, "partCount": count, "parts": parts }),
            )
        }
        ("POST", "/v1/uploads/UP1/parts") => {
            let urls: Vec<_> = req.json()["partNumbers"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|n| json!({ "partNumber": n, "url": format!("{base}/store/{n}?sig=SIG") }))
                .collect();
            json(200, json!({ "urls": urls, "expiresAt": clock.load(Ordering::SeqCst) + HOUR_MS }))
        }
        ("POST", "/v1/uploads/UP1/complete") => {
            if !k.complete.is_empty() {
                let (status, body) = k.complete.remove(0);
                return reply(status, &body);
            }
            json(200, json!({ "vodId": "VOD1", "status": "ready", "verification": "pending" }))
        }
        ("DELETE", p) if p.starts_with("/v1/uploads/") => {
            let answer = reply(k.abort_status, "");
            match k.abort_delay {
                Some(delay) => answer.delayed(delay),
                None => answer,
            }
        }
        ("PUT", p) if p.starts_with("/store/") => {
            let n: u32 = p.trim_start_matches("/store/").parse().unwrap();
            if k.stall_all || k.stall.contains(&n) {
                return reply(200, "").delayed(Duration::from_secs(20));
            }
            let etag = format!("\"{}\"", hex(&Md5::digest(&req.body)));
            k.stored.insert(n, (etag.clone(), req.body.len()));
            let answer = reply(200, "").header("ETag", &etag);
            match k.slow {
                Some(delay) => answer.delayed(delay),
                None => answer,
            }
        }
        _ => reply(404, &envelope("NOT_FOUND")),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------- env

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct Env {
    db: Arc<Db>,
    account: Arc<Account>,
    fake: Fake,
    knobs: Arc<Mutex<Knobs>>,
    clock: Arc<AtomicI64>,
    dir: PathBuf,
    /// The first recording, queued by `enqueue`.
    id: i64,
    handle: Handle,
    task: tokio::task::JoinHandle<()>,
    timing: Timing,
    describe: Arc<dyn Describe>,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn timing(start_grace: Duration) -> Timing {
    Timing {
        stop_grace: Duration::from_millis(400),
        start_grace,
        transfer: TransferTiming { part_timeout: Duration::from_secs(10), url_margin_ms: 5 * 60 * 1000 },
    }
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 7 + i / 251) % 251) as u8).collect()
}

impl Env {
    async fn new(size: usize, part: usize) -> Env {
        Env::with(size, part, Arc::new(Fixed(Ok((video(), audio())))), Duration::from_millis(20)).await
    }

    async fn with(size: usize, part: usize, describe: Arc<dyn Describe>, start_grace: Duration) -> Env {
        let dir = std::env::temp_dir().join(format!(
            "kage-queue-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Db::open_temporary().unwrap());
        let knobs = Arc::new(Mutex::new(Knobs {
            size,
            part,
            max_concurrent: 4,
            create: None,
            create_delay: None,
            create_states: Vec::new(),
            complete: Vec::new(),
            abort_status: 204,
            abort_delay: None,
            stall: Vec::new(),
            stall_all: false,
            slow: None,
            stored: BTreeMap::new(),
        }));
        let clock = Arc::new(AtomicI64::new(NOW));
        let (d, k, c) = (Arc::clone(&db), Arc::clone(&knobs), Arc::clone(&clock));
        let fake = Fake::start(move |base| move |req: &Req| sim(&base, &d, &k, &c, req)).await;
        db.set_ui_pref(API_BASE_KEY, &fake.base).unwrap();
        let account = Account::new();
        account.link_for_test(&fake.base, TOKEN);
        let account = Arc::new(account);

        let mut env = Env {
            db,
            account,
            fake,
            knobs,
            clock,
            dir,
            id: 0,
            handle: Handle { tx: mpsc::unbounded_channel().0 },
            task: tokio::spawn(async {}),
            timing: timing(start_grace),
            describe,
        };
        env.id = env.recording(size);
        env.start();
        env
    }

    /// A finished recording with a file of `size` bytes.
    fn recording(&self, size: usize) -> i64 {
        let n = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
        let path = self.dir.join(format!("rec-{n}.mp4"));
        std::fs::write(&path, pattern(size)).unwrap();
        self.db
            .insert_recording(&NewRecording {
                path: path.to_string_lossy().to_string(),
                started_at: 1_764_870_000_000,
                duration_s: Some(1806.4),
                finished_at: Some(1),
                ..Default::default()
            })
            .unwrap()
    }

    fn path(&self, id: i64) -> PathBuf {
        PathBuf::from(self.db.upload_source(id).unwrap().unwrap().0)
    }

    fn start(&mut self) {
        let clock = Arc::clone(&self.clock);
        let (handle, task) = spawn(
            Arc::clone(&self.db),
            Arc::clone(&self.account),
            Arc::clone(&self.describe),
            self.dir.clone(),
            Arc::new(move || clock.load(Ordering::SeqCst)),
            self.timing,
        );
        self.handle = handle;
        self.task = task;
    }

    /// The daemon dying: the task and its run are dropped, and a new queue
    /// starts over the same database.
    async fn restart(&mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
        self.start();
    }

    fn tweak(&self, f: impl FnOnce(&mut Knobs)) {
        f(&mut self.knobs.lock().unwrap());
    }

    fn row(&self, id: i64) -> crate::db::UploadRow {
        self.db.upload_row(id).unwrap().unwrap()
    }

    fn state(&self, id: i64) -> UploadState {
        self.row(id).state
    }

    async fn enqueue(&self) -> Enqueued {
        self.handle.enqueue(self.id).await.unwrap()
    }

    fn phase(&self, phase: GameflowPhase) {
        self.handle.on_event(&Event::LcuPhase { phase: Some(phase), client_present: true });
    }

    fn idle(&self) {
        self.handle.on_event(&Event::StateChanged { state: GameState::Idle, since_ms: 0 });
    }

    fn settled(&self) {
        self.handle.on_event(&Event::RecordingSettled { recording_id: self.id });
    }

    /// Everything sent before this has been handled when it returns.
    async fn barrier(&self) -> Vec<Entry> {
        self.handle.list().await.unwrap()
    }

    fn creates(&self) -> usize {
        self.fake.calls("POST", "/v1/uploads").len()
    }

    fn requests(&self) -> usize {
        self.fake.requests().len()
    }

    async fn until_state(&self, id: i64, state: UploadState) {
        until(|| self.state(id) == state).await;
    }

    /// A running upload whose parts the store holds back: the row is
    /// `uploading` and has a server upload, with `puts` of them arrived.
    async fn stalled(&self, puts: usize) {
        self.tweak(|k| k.stall_all = true);
        self.enqueue().await;
        self.phase(GameflowPhase::Lobby);
        until(|| self.fake.puts().len() >= puts).await;
    }
}

// -------------------------------------------------------------------- tests

#[tokio::test]
async fn an_enqueued_recording_is_prepared_before_the_create_and_ends_done() {
    within(async {
        let env = Env::new(3000, 1000).await;
        assert_eq!(env.enqueue().await, Enqueued::New);
        env.phase(GameflowPhase::Lobby);
        env.until_state(env.id, UploadState::Done).await;

        assert_eq!(env.knobs.lock().unwrap().create_states, vec![UploadState::Preparing]);
        assert_eq!(env.fake.puts().len(), 3);
        let row = env.row(env.id);
        assert_eq!((row.vod_id.as_deref(), row.upload_id.as_deref()), (Some("VOD1"), Some("UP1")));
        let body = env.fake.calls("POST", "/v1/uploads")[0].json();
        assert_eq!(body["sizeBytes"], json!(3000));
        assert_eq!(body["durationS"], json!(1806.4));
        assert_eq!(body["video"]["codec"], json!("h264"));
        assert_eq!(body["clientVodId"].as_str().unwrap().len(), 36);
    })
    .await;
}

#[tokio::test]
async fn enqueue_refuses_a_missing_or_unfinished_recording() {
    within(async {
        let env = Env::new(1000, 1000).await;
        assert!(env.handle.enqueue(env.id + 99).await.is_err());
        // A recording still being recorded has no `finished_at`.
        let open = env
            .db
            .insert_recording(&NewRecording { path: "open.mp4".into(), started_at: 1, ..Default::default() })
            .unwrap();
        let why = env.handle.enqueue(open).await.unwrap_err();
        assert!(why.contains("still being recorded"), "{why}");
        assert_eq!(env.enqueue().await, Enqueued::New);
        assert_eq!(env.enqueue().await, Enqueued::AlreadyQueued);
    })
    .await;
}

#[tokio::test]
async fn a_create_that_keeps_failing_is_failed_after_ten_attempts() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.create = Some((500, envelope("INTERNAL"))));
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        for failures in 1..10u32 {
            until(|| env.row(env.id).attempts == failures).await;
            env.clock.fetch_add(7 * HOUR_MS, Ordering::SeqCst);
            env.settled();
        }
        env.until_state(env.id, UploadState::Failed).await;
        assert_eq!(env.creates(), 10);
        let row = env.row(env.id);
        assert!(row.last_error.unwrap().contains("gave up after 10 failed attempts"));
        assert!(env.knobs.lock().unwrap().create_states.iter().all(|s| *s == UploadState::Preparing));
    })
    .await;
}

#[tokio::test]
async fn a_game_stops_the_run_after_the_grace_and_the_end_of_it_resumes() {
    within(async {
        let env = Env::new(6000, 1000).await;
        env.tweak(|k| k.max_concurrent = 2);
        env.stalled(2).await;
        assert_eq!(env.state(env.id), UploadState::Uploading);

        env.phase(GameflowPhase::InProgress);
        env.barrier().await;
        // The run is still there, so the row is not written yet.
        assert_eq!(env.state(env.id), UploadState::Uploading);
        env.until_state(env.id, UploadState::Paused).await;
        let sent = env.fake.puts().len();
        assert_eq!(sent, 2, "no part is started once the game is on");

        // Held for the whole game: nothing more is asked of the server.
        let before = env.requests();
        env.settled();
        env.barrier().await;
        assert_eq!(env.requests(), before);

        env.tweak(|k| k.stall_all = false);
        env.phase(GameflowPhase::EndOfGame);
        env.until_state(env.id, UploadState::Done).await;
        assert_eq!(env.fake.calls("GET", "/v1/uploads/UP1").len(), 1);
    })
    .await;
}

#[tokio::test]
async fn a_run_that_ends_inside_the_grace_has_its_outcome_applied() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.slow = Some(Duration::from_millis(100)));
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        until(|| !env.fake.puts().is_empty()).await;
        env.phase(GameflowPhase::InProgress);
        // Every part answers within the grace, so the upload finishes while
        // the game is on and is not paused.
        env.until_state(env.id, UploadState::Done).await;
        assert_eq!(env.fake.calls("POST", "/complete").len(), 1);
    })
    .await;
}

#[tokio::test]
async fn a_second_pause_does_not_move_the_deadline() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.stalled(3).await;
        env.phase(GameflowPhase::InProgress);
        // Asking again, over and over, must not keep the run alive: if each
        // pass re-armed the deadline this would never see `paused`.
        while env.state(env.id) != UploadState::Paused {
            env.settled();
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_stopped_watch_is_not_the_end_of_a_game() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.stalled(3).await;
        env.phase(GameflowPhase::InProgress);
        env.until_state(env.id, UploadState::Paused).await;
        env.tweak(|k| k.stall_all = false);

        // What a finalize publishes while the game may still be on.
        let before = env.requests();
        env.handle.on_event(&Event::LcuPhase { phase: None, client_present: false });
        env.barrier().await;
        assert_eq!(env.state(env.id), UploadState::Paused);
        // The watch starting again, in a game phase.
        env.phase(GameflowPhase::InProgress);
        env.barrier().await;
        assert_eq!(env.state(env.id), UploadState::Paused);
        assert_eq!(env.requests(), before);

        // Only the client going away lets it go.
        env.idle();
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn read_only_is_held_until_resume_all() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.create = Some((403, envelope("ACCOUNT_READ_ONLY"))));
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        until(|| env.creates() == 1).await;
        env.until_state(env.id, UploadState::Preparing).await;

        env.settled();
        let list = env.barrier().await;
        assert_eq!(list[0].waiting, Some(Waiting::ReadOnly));
        assert_eq!(env.creates(), 1, "the row is not prepared again at once");
        assert_eq!(list[0].attempts, 0);

        env.tweak(|k| k.create = None);
        env.handle.resume_all();
        env.until_state(env.id, UploadState::Done).await;
        assert_eq!(env.creates(), 2);
    })
    .await;
}

#[tokio::test]
async fn a_changed_address_is_held_until_the_account_changes() {
    within(async {
        let env = Env::new(3000, 1000).await;
        let right = env.fake.base.clone();
        env.db.set_ui_pref(API_BASE_KEY, "http://127.0.0.1:9").unwrap();
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        env.until_waiting(Waiting::AddressChanged).await;
        env.settled();
        env.barrier().await;
        assert_eq!(env.requests(), 0);

        env.db.set_ui_pref(API_BASE_KEY, &right).unwrap();
        env.handle.account_changed();
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

impl Env {
    /// Polls the list until the first row says this.
    async fn until_waiting(&self, waiting: Waiting) {
        loop {
            if self.barrier().await.first().and_then(|e| e.waiting) == Some(waiting) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test]
async fn client_too_old_stops_every_call() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.create = Some((426, envelope("CLIENT_TOO_OLD"))));
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        until(|| env.creates() == 1).await;
        env.tweak(|k| k.create = None);
        env.settled();
        let list = env.barrier().await;
        assert_eq!(list[0].waiting, Some(Waiting::Plan(WaitReason::ClientTooOld)));
        env.handle.resume_all();
        env.handle.retry(env.id).await.unwrap();
        env.barrier().await;
        assert_eq!(env.requests(), 1);
    })
    .await;
}

#[tokio::test]
async fn an_expired_upload_is_started_over_once() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.complete = vec![(410, envelope("UPLOAD_EXPIRED"))]);
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        env.until_state(env.id, UploadState::Done).await;
        assert_eq!(env.creates(), 2);
        // The same `clientVodId` both times.
        let ids: Vec<_> =
            env.fake.calls("POST", "/v1/uploads").iter().map(|r| r.json()["clientVodId"].clone()).collect();
        assert_eq!(ids[0], ids[1]);
    })
    .await;
}

#[tokio::test]
async fn an_upload_that_expires_again_is_failed() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| {
            k.complete = vec![(410, envelope("UPLOAD_EXPIRED")), (410, envelope("UPLOAD_EXPIRED"))]
        });
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        env.until_state(env.id, UploadState::Failed).await;
        assert_eq!(env.creates(), 2);
        assert!(env.row(env.id).last_error.unwrap().contains("expired again"));
    })
    .await;
}

#[tokio::test]
async fn a_deleted_file_cancels_the_row_and_aborts_the_server_upload() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.stalled(3).await;
        std::fs::remove_file(env.path(env.id)).unwrap();
        env.settled();
        env.until_state(env.id, UploadState::Cancelled).await;
        assert_eq!(env.fake.calls("DELETE", "/v1/uploads/UP1").len(), 1);
    })
    .await;
}

#[tokio::test]
async fn a_user_cancel_in_flight_drops_the_run_and_aborts() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.stalled(3).await;
        env.handle.cancel(env.id).await.unwrap();
        env.until_state(env.id, UploadState::Cancelled).await;
        assert_eq!(env.fake.calls("DELETE", "/v1/uploads/UP1").len(), 1);
        let puts = env.fake.puts().len();
        env.barrier().await;
        assert_eq!(env.fake.puts().len(), puts);
    })
    .await;
}

#[tokio::test]
async fn a_cancel_the_server_cannot_take_is_cancelled_here() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.abort_status = 503);
        env.stalled(3).await;
        env.handle.cancel(env.id).await.unwrap();
        env.until_state(env.id, UploadState::Cancelled).await;
        assert_eq!(env.fake.calls("DELETE", "/v1/uploads/UP1").len(), 1);
    })
    .await;
}

#[tokio::test]
async fn a_user_cancel_during_a_game_sends_its_one_delete() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.stalled(3).await;
        env.phase(GameflowPhase::InProgress);
        env.until_state(env.id, UploadState::Paused).await;
        env.handle.cancel(env.id).await.unwrap();
        env.until_state(env.id, UploadState::Cancelled).await;
        assert_eq!(env.fake.calls("DELETE", "/v1/uploads/UP1").len(), 1);
        // Asking again does nothing.
        env.handle.cancel(env.id).await.unwrap();
        env.barrier().await;
        assert_eq!(env.fake.calls("DELETE", "/v1/uploads/UP1").len(), 1);
    })
    .await;
}

#[tokio::test]
async fn a_game_stops_the_row_in_flight_while_a_delete_is_stalled() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.abort_delay = Some(Duration::from_secs(20)));
        // A second recording whose upload is paused, and which the user cancels.
        let other = env.recording(1000);
        env.db.upload_enqueue(other, "other-client", &env.path(other).to_string_lossy(), 1000, UploadReason::Manual, NOW + 1).unwrap();
        env.db.upload_created(other, "VOD2", "UP2", 1000).unwrap();
        env.db.upload_mark_paused(other).unwrap();

        env.handle.cancel(other).await.unwrap();
        until(|| !env.fake.calls("DELETE", "/v1/uploads/UP2").is_empty()).await;
        env.stalled(3).await;

        env.phase(GameflowPhase::InProgress);
        env.until_state(env.id, UploadState::Paused).await;
        assert_eq!(env.state(other), UploadState::Paused, "the delete is still out");
    })
    .await;
}

#[tokio::test]
async fn a_restart_over_the_same_database_sends_only_the_missing_parts() {
    within(async {
        let mut env = Env::new(3000, 1000).await;
        env.tweak(|k| k.stall = vec![3]);
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        until(|| env.db.upload_parts(env.id).unwrap().len() == 2).await;
        until(|| env.fake.puts().len() == 3).await;

        env.restart().await;
        env.tweak(|k| k.stall = Vec::new());
        env.phase(GameflowPhase::Lobby);
        env.until_state(env.id, UploadState::Done).await;
        let puts = env.fake.puts();
        assert_eq!(puts.len(), 4, "only part 3 is sent again");
        assert_eq!(puts.iter().filter(|r| r.path.starts_with("/store/1")).count(), 1);
        assert_eq!(env.creates(), 1);
    })
    .await;
}

#[tokio::test]
async fn an_unsettled_recording_waits_until_it_settles() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.db.record_settle_step(env.id, Step::Trim, StepState::Pending).unwrap();
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        let list = env.barrier().await;
        assert_eq!(list[0].waiting, Some(Waiting::Plan(WaitReason::NotSettled)));
        assert_eq!(env.requests(), 0);

        env.db.record_settle_step(env.id, Step::Trim, StepState::Done).unwrap();
        env.settled();
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn a_ready_create_on_a_row_with_no_ids_is_done_without_a_vod_id() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| {
            k.create = Some((200, json!({ "vodId": "V", "uploadId": "U", "status": "ready" }).to_string()));
        });
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        env.until_state(env.id, UploadState::Done).await;
        let row = env.row(env.id);
        assert_eq!((row.vod_id, row.upload_id), (None, None));
        assert!(env.fake.puts().is_empty());
    })
    .await;
}

#[tokio::test]
async fn nothing_is_sent_before_a_phase_is_heard_or_the_start_grace_ends() {
    within(async {
        let env = Env::with(
            3000,
            1000,
            Arc::new(Fixed(Ok((video(), audio())))),
            Duration::from_secs(3600),
        )
        .await;
        env.enqueue().await;
        env.settled();
        env.handle.on_event(&Event::LcuPhase { phase: None, client_present: false });
        env.barrier().await;
        assert_eq!(env.requests(), 0);
        assert_eq!(env.state(env.id), UploadState::Queued);

        // A phase that says no game ends the wait.
        env.phase(GameflowPhase::Lobby);
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn the_start_grace_ends_the_wait_when_no_phase_comes() {
    within(async {
        let env = Env::with(
            3000,
            1000,
            Arc::new(Fixed(Ok((video(), audio())))),
            Duration::from_millis(150),
        )
        .await;
        env.enqueue().await;
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn a_recording_that_cannot_be_described_is_failed_and_nothing_is_sent() {
    within(async {
        let env = Env::with(
            3000,
            1000,
            Arc::new(Fixed(Err("no reader here".into()))),
            Duration::from_millis(20),
        )
        .await;
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        env.until_state(env.id, UploadState::Failed).await;
        assert_eq!(env.row(env.id).last_error.as_deref(), Some("no reader here"));
        assert_eq!(env.requests(), 0);
    })
    .await;
}

#[tokio::test]
async fn retry_queues_an_over_quota_row_again() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.create = Some((409, envelope("QUOTA_EXCEEDED"))));
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        env.until_state(env.id, UploadState::OverQuota).await;

        env.tweak(|k| k.create = None);
        assert!(env.handle.retry(env.id).await.unwrap());
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn pause_all_holds_every_row_and_resume_all_lets_them_go() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.handle.pause_all();
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        let list = env.barrier().await;
        assert_eq!(list[0].waiting, Some(Waiting::Plan(WaitReason::PausedByUser)));
        assert_eq!(env.requests(), 0);

        env.handle.resume_all();
        env.until_state(env.id, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn a_row_deleted_in_flight_frees_the_slot() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.stalled(3).await;
        env.db.delete_recording(env.id).unwrap();
        env.tweak(|k| k.stall_all = false);

        let next = env.recording(3000);
        env.handle.enqueue(next).await.unwrap();
        env.until_state(next, UploadState::Done).await;
        assert!(env.barrier().await.iter().all(|e| e.recording_id == next));
    })
    .await;
}

#[tokio::test]
async fn a_cancelled_row_queued_again_after_its_file_changed_uploads() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.stalled(3).await;
        env.handle.cancel(env.id).await.unwrap();
        env.until_state(env.id, UploadState::Cancelled).await;
        let first_id = env.row(env.id).client_vod_id;

        // A trim replaced the file after the cancel.
        std::fs::write(env.path(env.id), pattern(4000)).unwrap();
        env.tweak(|k| {
            k.stall_all = false;
            k.size = 4000;
        });
        assert_eq!(env.enqueue().await, Enqueued::Requeued);
        env.until_state(env.id, UploadState::Done).await;
        let row = env.row(env.id);
        assert_eq!(row.client_vod_id, first_id);
        assert_eq!(row.source_bytes, 4000);
        let creates = env.fake.calls("POST", "/v1/uploads");
        assert_eq!(creates.last().unwrap().json()["sizeBytes"], json!(4000));
    })
    .await;
}

#[tokio::test]
async fn a_row_cancelled_by_the_plan_frees_the_slot_for_the_next() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.tweak(|k| k.create_delay = Some(Duration::from_secs(20)));
        env.enqueue().await;
        env.phase(GameflowPhase::Lobby);
        until(|| env.creates() == 1).await;
        let next = env.recording(3000);
        env.handle.enqueue(next).await.unwrap();

        // The file goes while the create is out: no server upload to abort,
        // so no abort comes back to plan again.
        std::fs::remove_file(env.path(env.id)).unwrap();
        env.tweak(|k| k.create_delay = None);
        env.settled();
        env.until_state(env.id, UploadState::Cancelled).await;
        env.until_state(next, UploadState::Done).await;
    })
    .await;
}

#[tokio::test]
async fn the_list_says_where_each_row_is() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.phase(GameflowPhase::InProgress);
        env.enqueue().await;
        let list = env.barrier().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].state, UploadState::Queued);
        assert_eq!(list[0].reason, UploadReason::Manual);
        assert_eq!(list[0].source_bytes, 3000);
        assert_eq!(list[0].waiting, Some(Waiting::Plan(WaitReason::Game)));
    })
    .await;
}

#[test]
fn only_the_three_events_the_queue_acts_on_are_passed_on() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = Handle { tx };
    handle.on_event(&Event::Lagged { dropped: 1 });
    handle.on_event(&Event::LcuPhase { phase: None, client_present: false });
    handle.on_event(&Event::StateChanged { state: GameState::ClientRunning, since_ms: 0 });
    assert!(rx.try_recv().is_err());
    handle.on_event(&Event::LcuPhase { phase: Some(GameflowPhase::Lobby), client_present: true });
    handle.on_event(&Event::StateChanged { state: GameState::Idle, since_ms: 0 });
    handle.on_event(&Event::RecordingSettled { recording_id: 1 });
    assert!(matches!(rx.try_recv(), Ok(Msg::Phase(GameflowPhase::Lobby))));
    assert!(matches!(rx.try_recv(), Ok(Msg::Idle)));
    assert!(matches!(rx.try_recv(), Ok(Msg::Settled)));
    assert!(rx.try_recv().is_err());
}
