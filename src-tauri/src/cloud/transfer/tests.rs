//! Transfer against a loopback fake of `kage-api` and the object store, over a
//! real file and a real (temporary) database. No network, no timing for the
//! overlap of parts: the fake holds each wave of `PUT`s until the whole wave
//! has arrived.
//!
//! Every async test goes through `within`, so a deadlock fails the test
//! instead of hanging the gate.

use super::fake::{Fake, Reply, Req, reply};
use super::*;
use crate::cloud::account::API_BASE_KEY;
use crate::db::NewRecording;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicUsize};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "kgd_transfer_test_token";
/// In every signed URL the fake gives, as a signature would be.
const MARKER: &str = "SIGNATUREMARKER9876";
const NOW: i64 = 1_700_000_000_000;
const HOUR_MS: i64 = 3_600_000;

async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(120), work)
        .await
        .expect("timed out: something is waiting for a request that never came")
}

// ------------------------------------------------------------------ the sim

/// What the fake answers, and what the test can change.
struct Knobs {
    size: usize,
    part: usize,
    create_status: u16,
    max_concurrent: i64,
    get_status: &'static str,
    url_ttl_ms: i64,
    create: Option<(u16, String)>,
    create_header: Option<(String, String)>,
    get: Option<(u16, String)>,
    parts: Option<(u16, String)>,
    /// From the second call on, answered late.
    parts_late: Option<(u16, String)>,
    parts_calls: usize,
    complete: Vec<(u16, String)>,
    abort: u16,
    /// Where the signed URLs point, when not at the fake itself.
    store_base: Option<String>,
    /// Parts the store holds, as `GET` lists them: number to (etag, size).
    stored: BTreeMap<u32, (String, usize)>,
    wrong_etag: Vec<u32>,
    stall: Vec<u32>,
    store_status: HashMap<u32, u16>,
    /// The clock moves this far when this part arrives.
    jump_at: Option<(u32, i64)>,
    bad_content_md5: usize,
}

impl Knobs {
    fn new(size: usize, part: usize) -> Self {
        Knobs {
            size,
            part,
            create_status: 201,
            max_concurrent: 4,
            get_status: "uploading",
            url_ttl_ms: HOUR_MS,
            create: None,
            create_header: None,
            get: None,
            parts: None,
            parts_late: None,
            parts_calls: 0,
            complete: Vec::new(),
            abort: 204,
            store_base: None,
            stored: BTreeMap::new(),
            wrong_etag: Vec::new(),
            stall: Vec::new(),
            store_status: HashMap::new(),
            jump_at: None,
            bad_content_md5: 0,
        }
    }

    fn count(&self) -> usize {
        self.size.div_ceil(self.part)
    }
}

fn md5_hex(bytes: &[u8]) -> String {
    hex(&Md5::digest(bytes))
}

fn quoted(bytes: &[u8]) -> String {
    format!("\"{}\"", md5_hex(bytes))
}

fn envelope(code: &str, message: &str) -> String {
    json!({ "error": { "code": code, "message": message, "requestId": "req-1" } }).to_string()
}

fn sim(base: &str, knobs: &Mutex<Knobs>, clock: &AtomicI64, req: &Req) -> Reply {
    let mut k = knobs.lock().unwrap();
    let path = req.path.split('?').next().unwrap_or("").to_string();
    let json = |status: u16, v: serde_json::Value| reply(status, &v.to_string());
    match (req.method.as_str(), path.as_str()) {
        ("POST", "/v1/uploads") => {
            if let Some((status, body)) = k.create.clone() {
                let answer = reply(status, &body);
                return match k.create_header.clone() {
                    Some((name, value)) => answer.header(&name, &value),
                    None => answer,
                };
            }
            json(
                k.create_status,
                json!({ "vodId": "VOD1", "uploadId": "UP1", "status": "uploading",
                        "partSize": k.part, "partCount": k.count(),
                        "maxConcurrentParts": k.max_concurrent,
                        "expiresAt": clock.load(Ordering::SeqCst) + HOUR_MS }),
            )
        }
        ("GET", "/v1/uploads/UP1") => {
            if let Some((status, body)) = k.get.clone() {
                return reply(status, &body);
            }
            let parts: Vec<_> = k
                .stored
                .iter()
                .map(
                    |(n, (etag, size))| json!({ "partNumber": n, "etag": etag, "sizeBytes": size }),
                )
                .collect();
            json(
                200,
                json!({ "uploadId": "UP1", "vodId": "VOD1", "status": k.get_status,
                        "partSize": k.part, "partCount": k.count(), "parts": parts }),
            )
        }
        ("POST", "/v1/uploads/UP1/parts") => {
            if let Some((status, body)) = k.parts.clone() {
                return reply(status, &body);
            }
            k.parts_calls += 1;
            if let (true, Some((status, body))) = (k.parts_calls > 1, k.parts_late.clone()) {
                return reply(status, &body).delayed(Duration::from_millis(400));
            }
            let store = k.store_base.clone().unwrap_or_else(|| base.to_string());
            let urls: Vec<_> = req.json()["partNumbers"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|n| json!({ "partNumber": n, "url": format!("{store}/store/{n}?sig={MARKER}") }))
                .collect();
            json(
                200,
                json!({ "urls": urls, "expiresAt": clock.load(Ordering::SeqCst) + k.url_ttl_ms }),
            )
        }
        ("POST", "/v1/uploads/UP1/complete") => {
            if !k.complete.is_empty() {
                let (status, body) = k.complete.remove(0);
                return reply(status, &body);
            }
            json(
                200,
                json!({ "vodId": "VOD1", "status": "ready", "verification": "pending" }),
            )
        }
        ("DELETE", "/v1/uploads/UP1") => reply(k.abort, ""),
        ("PUT", p) if p.starts_with("/store/") => {
            let n: u32 = p.trim_start_matches("/store/").parse().unwrap();
            let expected = base64::engine::general_purpose::STANDARD.encode(Md5::digest(&req.body));
            if req.header("content-md5") != Some(expected.as_str()) {
                k.bad_content_md5 += 1;
            }
            if let Some((at, by)) = k.jump_at {
                if at == n {
                    clock.fetch_add(by, Ordering::SeqCst);
                }
            }
            if let Some(status) = k.store_status.get(&n) {
                return reply(*status, "");
            }
            let etag = if k.wrong_etag.contains(&n) {
                format!("\"{}\"", "0".repeat(32))
            } else {
                quoted(&req.body)
            };
            k.stored.insert(n, (etag.clone(), req.body.len()));
            let answer = reply(200, "").header("ETag", &etag);
            if k.stall.contains(&n) {
                return answer.delayed(Duration::from_secs(5));
            }
            answer
        }
        _ => reply(404, &envelope("NOT_FOUND", "no such route")),
    }
}

// ---------------------------------------------------------------------- env

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct Env {
    db: Db,
    account: Account,
    fake: Fake,
    knobs: Arc<Mutex<Knobs>>,
    clock: Arc<AtomicI64>,
    now: Box<Clock>,
    timing: Timing,
    id: i64,
    dir: PathBuf,
    file: Vec<u8>,
    unlinked: Arc<AtomicUsize>,
    report: Report,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 7 + i / 251) % 251) as u8).collect()
}

impl Env {
    /// A file of `size` bytes cut in parts of `part`, a recording and its
    /// queued row, a linked account, and a fake to talk to.
    async fn new(size: usize, part: usize) -> Env {
        let dir = std::env::temp_dir().join(format!(
            "kage-transfer-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rec.mp4");
        let file = pattern(size);
        std::fs::write(&path, &file).unwrap();

        let db = Db::open_temporary().unwrap();
        let id = db
            .insert_recording(&NewRecording {
                path: path.to_string_lossy().to_string(),
                started_at: 1,
                finished_at: Some(1),
                ..Default::default()
            })
            .unwrap();
        db.put_upload_row(id, "client-1", &path.to_string_lossy(), size as i64);

        let knobs = Arc::new(Mutex::new(Knobs::new(size, part)));
        let clock = Arc::new(AtomicI64::new(NOW));
        let (k, c) = (Arc::clone(&knobs), Arc::clone(&clock));
        let fake = Fake::start(move |base| move |req: &Req| sim(&base, &k, &c, req)).await;
        db.set_ui_pref(API_BASE_KEY, &fake.base).unwrap();

        let unlinked = Arc::new(AtomicUsize::new(0));
        let mut account = Account::new();
        let seen = Arc::clone(&unlinked);
        account.set_on_unlinked(Box::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        }));
        account.link_for_test(&fake.base, TOKEN);

        let reads = Arc::clone(&clock);
        Env {
            db,
            account,
            fake,
            knobs,
            clock,
            now: Box::new(move || reads.load(Ordering::SeqCst)),
            timing: Timing {
                part_timeout: Duration::from_secs(10),
                url_margin_ms: 5 * 60 * 1000,
            },
            id,
            dir,
            file,
            unlinked,
            report: Report::silent(),
        }
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx {
            account: &self.account,
            db: &self.db,
            now: &*self.now,
            timing: self.timing,
            report: &self.report,
            pace: Default::default(),
        }
    }

    fn tweak(&self, f: impl FnOnce(&mut Knobs)) {
        f(&mut self.knobs.lock().unwrap());
    }

    fn row(&self) -> UploadRow {
        self.db.upload_row(self.id).unwrap().unwrap()
    }

    fn parts(&self) -> Vec<UploadPart> {
        self.db.upload_parts(self.id).unwrap()
    }

    fn slice(&self, number: usize, part: usize) -> &[u8] {
        let from = (number - 1) * part;
        &self.file[from..(from + part).min(self.file.len())]
    }

    /// An upload the server already knows, as after a restart.
    fn with_upload(&self, part: usize) {
        self.db
            .upload_created(self.id, "VOD1", "UP1", part as i64)
            .unwrap();
    }

    /// Every text this test could find the token or a signature in.
    fn everything(&self) -> String {
        format!(
            "{:?}{:?}{:?}",
            self.row(),
            self.parts(),
            self.db.get_ui_prefs().unwrap()
        )
    }

    async fn prepare(&self) -> Outcome {
        prepare(&self.ctx(), self.id, &create()).await
    }

    async fn resume(&self) -> Outcome {
        resume(&self.ctx(), self.id).await
    }

    fn put_numbers(&self) -> Vec<u32> {
        let mut numbers: Vec<u32> = self
            .fake
            .puts()
            .iter()
            .map(|r| {
                r.path
                    .split('?')
                    .next()
                    .unwrap()
                    .trim_start_matches("/store/")
                    .parse()
                    .unwrap()
            })
            .collect();
        numbers.sort_unstable();
        numbers
    }
}

fn create() -> CreateUpload {
    CreateUpload {
        duration_s: 12.5,
        recorded_at: 1_700_000_000_000,
        client_sha256: None,
        game: None,
        video: VideoInfo {
            codec: "h264".into(),
            width: 1920,
            height: 1080,
            fps: 60.0,
            bitrate_kbps: 8000,
        },
        audio: vec![AudioInfo {
            index: 0,
            name: "Everything".into(),
            codec: "aac".into(),
            bitrate_kbps: 160,
        }],
    }
}

// ------------------------------------------------------------------- sending

#[tokio::test]
async fn a_capped_upload_arrives_whole_with_a_fixed_length_and_no_faster_than_the_cap() {
    within(async {
        // 256 KiB in four 64 KiB parts, at 1 Mbit/s (125 000 bytes a second).
        let env = Env::new(256 * 1024, 64 * 1024).await;
        let ctx = env.ctx();
        ctx.pace.set_cap(Some(1000));
        let started = std::time::Instant::now();
        assert_eq!(prepare(&ctx, env.id, &create()).await, Outcome::Finished);
        let took = started.elapsed();

        // Every part is whole: the store's ETag matched each one's MD5.
        assert_eq!(env.put_numbers(), vec![1, 2, 3, 4]);
        for put in env.fake.puts() {
            let n: usize = put
                .path
                .split('?')
                .next()
                .unwrap()
                .trim_start_matches("/store/")
                .parse()
                .unwrap();
            assert_eq!(put.body, env.slice(n, 64 * 1024), "part {n}");
            assert_eq!(put.header("content-length"), Some("65536"));
            assert_eq!(put.header("transfer-encoding"), None);
        }
        assert_eq!(env.parts().len(), 4);
        // The first chunk goes at once; the rest wait for their share. A lower
        // bound only, so a slow machine cannot fail it.
        let least = Duration::from_micros((256 * 1024 - 64 * 1024) * 1_000_000 / 125_000);
        assert!(took >= least, "{took:?} < {least:?}");
    })
    .await;
}

#[tokio::test]
async fn parts_go_in_parallel_and_each_carries_its_own_md5() {
    within(async {
        let env = Env::new(7500, 1000).await;
        env.fake.hold_in_waves_of(4);

        assert_eq!(env.prepare().await, Outcome::Finished);

        assert_eq!(env.fake.peak(), 4);
        assert_eq!(env.put_numbers(), (1..=8).collect::<Vec<_>>());
        assert_eq!(env.knobs.lock().unwrap().bad_content_md5, 0);
        for put in env.fake.puts() {
            let n: usize = put
                .path
                .split('?')
                .next()
                .unwrap()
                .trim_start_matches("/store/")
                .parse()
                .unwrap();
            assert_eq!(put.body, env.slice(n, 1000), "part {n}");
            assert_eq!(
                put.header("content-length"),
                Some(put.body.len().to_string().as_str())
            );
        }
        let last = env
            .fake
            .puts()
            .into_iter()
            .find(|p| p.path.starts_with("/store/8"))
            .unwrap();
        assert_eq!(last.body.len(), 500);
        assert_eq!(env.row().bytes_sent, 7500);
        assert_eq!(env.row().attempts, 0);
    })
    .await;
}

#[tokio::test]
async fn the_servers_limit_is_the_limit_and_four_is_the_most() {
    within(async {
        for (said, waves, expected) in [(1, 0, 1), (2, 2, 2), (99, 4, 4)] {
            let env = Env::new(8000, 1000).await;
            env.tweak(|k| k.max_concurrent = said);
            env.fake.hold_in_waves_of(waves);
            assert_eq!(env.prepare().await, Outcome::Finished);
            assert_eq!(env.fake.peak(), expected, "the server said {said}");
        }
    })
    .await;
}

#[tokio::test]
async fn the_token_goes_to_the_api_and_never_to_the_store() {
    within(async {
        let env = Env::new(3000, 1000).await;
        assert_eq!(env.prepare().await, Outcome::Finished);

        let bearer = format!("Bearer {TOKEN}");
        for r in env.fake.requests() {
            if r.is_store() {
                assert_eq!(r.header("authorization"), None);
                assert_eq!(r.header("x-kage-client"), None);
            } else {
                assert_eq!(
                    r.header("authorization"),
                    Some(bearer.as_str()),
                    "{}",
                    r.path
                );
            }
        }
        assert!(!env.everything().contains(TOKEN));
    })
    .await;
}

#[tokio::test]
async fn etags_are_stored_and_sent_back_as_received() {
    within(async {
        let env = Env::new(2500, 1000).await;
        assert_eq!(env.prepare().await, Outcome::Finished);

        let parts = env.parts();
        assert_eq!(parts.len(), 3);
        for p in &parts {
            let bytes = env.slice(p.part_number as usize, 1000);
            assert_eq!(p.etag, quoted(bytes));
            assert_eq!(p.md5, md5_hex(bytes));
        }
        let complete = env.fake.calls("POST", "/complete").pop().unwrap().json();
        let sent: Vec<(u64, String)> = complete["parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["partNumber"].as_u64().unwrap(),
                    p["etag"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let expected: Vec<(u64, String)> = parts
            .iter()
            .map(|p| (u64::from(p.part_number), p.etag.clone()))
            .collect();
        assert_eq!(sent, expected);
        assert_eq!(env.row().state, UploadState::Completing);
    })
    .await;
}

#[tokio::test]
async fn the_create_body_takes_its_identity_from_the_row() {
    within(async {
        let env = Env::new(1500, 1000).await;
        assert_eq!(env.prepare().await, Outcome::Finished);
        let body = env.fake.calls("POST", "/v1/uploads").pop().unwrap().json();
        assert_eq!(body["clientVodId"], "client-1");
        assert_eq!(body["sizeBytes"], 1500);
        assert_eq!(body["video"]["bitrateKbps"], 8000);
        assert!(body.get("game").is_none());
    })
    .await;
}

#[tokio::test]
async fn urls_are_asked_for_in_batches_of_at_most_a_hundred() {
    within(async {
        let env = Env::new(2500, 10).await;
        assert_eq!(env.prepare().await, Outcome::Finished);

        let asked: Vec<usize> = env
            .fake
            .calls("POST", "/parts")
            .iter()
            .map(|r| r.json()["partNumbers"].as_array().unwrap().len())
            .collect();
        assert_eq!(asked, vec![100, 100, 50]);
        assert_eq!(env.put_numbers().len(), 250);
    })
    .await;
}

#[tokio::test]
async fn a_part_whose_url_is_about_to_stop_working_asks_for_a_new_one() {
    within(async {
        let env = Env::new(5000, 1000).await;
        env.tweak(|k| {
            k.max_concurrent = 1;
            // The first part takes two hours.
            k.jump_at = Some((1, 2 * HOUR_MS));
        });
        assert_eq!(env.prepare().await, Outcome::Finished);
        assert_eq!(env.fake.calls("POST", "/parts").len(), 2);
    })
    .await;
}

// -------------------------------------------------------------------- resume

fn listed(env: &Env, number: usize, etag: String, size: usize) {
    env.tweak(|k| {
        k.stored.insert(number as u32, (etag, size));
    });
}

#[tokio::test]
async fn resume_sends_only_what_the_server_lacks_or_holds_wrongly() {
    within(async {
        let env = Env::new(5000, 1000).await;
        env.with_upload(1000);
        // The local table claims parts the server may not have.
        for n in 1..=4u32 {
            env.db
                .upload_store_part(env.id, n, "\"stale\"", "stale")
                .unwrap();
        }
        env.db
            .upload_set_state(env.id, UploadState::Paused)
            .unwrap();
        listed(&env, 1, quoted(env.slice(1, 1000)), 1000);
        listed(&env, 2, quoted(b"some other bytes"), 1000);
        listed(&env, 3, quoted(env.slice(3, 1000)), 999);
        listed(&env, 5, quoted(env.slice(5, 1000)), 1000);

        assert_eq!(env.resume().await, Outcome::Finished);

        assert_eq!(env.put_numbers(), vec![2, 3, 4]);
        let parts = env.parts();
        assert_eq!(parts.len(), 5);
        for p in parts {
            assert_eq!(p.etag, quoted(env.slice(p.part_number as usize, 1000)));
        }
        assert_eq!(env.row().bytes_sent, 5000);
    })
    .await;
}

#[tokio::test]
async fn a_repeat_create_goes_on_as_a_resume_does() {
    within(async {
        let env = Env::new(4000, 1000).await;
        env.tweak(|k| k.create_status = 200);
        listed(&env, 1, quoted(env.slice(1, 1000)), 1000);
        listed(&env, 2, quoted(env.slice(2, 1000)), 1000);

        assert_eq!(env.prepare().await, Outcome::Finished);

        assert_eq!(env.put_numbers(), vec![3, 4]);
        assert_eq!(env.fake.calls("GET", "/v1/uploads/UP1").len(), 1);
    })
    .await;
}

#[tokio::test]
async fn a_new_upload_forgets_the_parts_of_an_older_one() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.with_upload(1000);
        env.db
            .upload_store_part(env.id, 1, "\"old\"", "old")
            .unwrap();
        env.db
            .upload_set_state(env.id, UploadState::Preparing)
            .unwrap();

        assert_eq!(env.prepare().await, Outcome::Finished);
        assert_eq!(env.put_numbers(), vec![1, 2]);
        assert_ne!(env.parts()[0].etag, "\"old\"");
    })
    .await;
}

#[tokio::test]
async fn resume_with_no_upload_makes_no_call_and_says_expired() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.db
            .upload_set_state(env.id, UploadState::Uploading)
            .unwrap();

        assert_eq!(env.resume().await, Outcome::Expired);
        assert!(env.fake.requests().is_empty());
        assert_eq!(env.row().attempts, 0);
    })
    .await;
}

#[tokio::test]
async fn a_file_that_changed_size_is_failed_and_reserves_nothing() {
    within(async {
        let env = Env::new(2000, 1000).await;
        let path = env.row().source_path;
        std::fs::write(&path, pattern(2001)).unwrap();
        assert!(matches!(env.prepare().await, Outcome::Failed(_)));
        assert!(env.fake.requests().is_empty());
        assert_eq!(env.row().state, UploadState::Failed);

        let env = Env::new(2000, 1000).await;
        env.with_upload(1000);
        std::fs::write(env.row().source_path, pattern(10)).unwrap();
        assert!(matches!(env.resume().await, Outcome::Failed(_)));
        assert!(env.fake.requests().is_empty());
    })
    .await;
}

#[tokio::test]
async fn a_file_that_cannot_be_read_is_a_retry() {
    within(async {
        let env = Env::new(2000, 1000).await;
        std::fs::remove_file(env.row().source_path).unwrap();
        assert_eq!(env.prepare().await, Outcome::Retry);
        assert!(env.fake.requests().is_empty());
        assert_eq!(env.row().attempts, 1);
    })
    .await;
}

// ------------------------------------------------------------ failing parts

#[tokio::test]
async fn a_failed_part_is_a_retry_on_the_plans_schedule_and_the_rest_is_kept() {
    within(async {
        for stalls in [false, true] {
            let mut env = Env::new(5000, 1000).await;
            env.timing.part_timeout = Duration::from_millis(300);
            env.tweak(|k| {
                k.max_concurrent = 1;
                if stalls {
                    k.stall = vec![3];
                } else {
                    k.wrong_etag = vec![3];
                }
            });

            assert_eq!(env.prepare().await, Outcome::Retry, "stalls: {stalls}");

            let row = env.row();
            assert_eq!(row.attempts, 1);
            assert_eq!(row.next_attempt_at, Some(plan::retry_at(NOW, 1, None)));
            assert_eq!(row.next_attempt_at, Some(NOW + 30_000));
            assert_eq!(
                env.parts()
                    .iter()
                    .map(|p| p.part_number)
                    .collect::<Vec<_>>(),
                vec![1, 2]
            );
            assert_eq!(row.bytes_sent, 2000);
            assert!(!env.everything().contains(MARKER));

            // The plan function reads it back as a backoff, and holds the
            // queue behind it.
            let mut rows = vec![plan_row(&row), plan_row(&row)];
            rows[1].recording_id = 2;
            rows[1].state = UploadState::Queued;
            rows[1].attempts = 0;
            rows[1].next_attempt_at = None;
            rows[1].has_server_upload = false;
            let actions = plan::next(&inputs(&rows, NOW + 1));
            assert!(actions.contains(&plan::Action::Wait {
                recording_id: env.id,
                why: plan::WaitReason::Backoff {
                    until: NOW + 30_000
                }
            }));
            assert!(actions.contains(&plan::Action::Wait {
                recording_id: 2,
                why: plan::WaitReason::Behind(env.id)
            }));
            assert!(actions.contains(&plan::Action::WakeAt(NOW + 30_000)));

            // Once the clock is past it, the plan says resume, and only the
            // failed part and what follows are sent.
            env.clock.store(NOW + 30_001, Ordering::SeqCst);
            env.tweak(|k| {
                k.stall.clear();
                k.wrong_etag.clear();
            });
            let actions = plan::next(&inputs(&rows[..1], NOW + 30_001));
            assert_eq!(actions, vec![plan::Action::Resume(env.id)]);
            let before = env.put_numbers().len();
            assert_eq!(env.resume().await, Outcome::Finished);
            let sent: Vec<u32> = env.put_numbers().split_off(before);
            assert!(sent.iter().all(|n| *n >= 3), "{sent:?}");
            assert_eq!(env.parts().len(), 5);
        }
    })
    .await;
}

fn plan_row(row: &UploadRow) -> plan::Row {
    plan::Row {
        recording_id: row.recording_id,
        state: row.state,
        reason: crate::db::UploadReason::Auto,
        queued_at: 1,
        attempts: row.attempts,
        next_attempt_at: row.next_attempt_at,
        has_server_upload: row.upload_id.is_some(),
        settle: crate::settle::States::SETTLED,
        finished: true,
        file_present: true,
        copy_bytes: None,
        answer: None,
    }
}

fn inputs(rows: &[plan::Row], now_ms: i64) -> plan::Inputs<'_> {
    plan::Inputs {
        rows,
        phase: None,
        settings: plan::Settings {
            paused: false,
            on_metered: crate::cloud::auto::MeteredChoice::Pause,
        },
        metered: false,
        account: plan::AccountState::Linked,
        client_too_old: false,
        free_disk_bytes: u64::MAX,
        in_flight: None,
        now_ms,
        reviews_due: &[],
        review_in_flight: None,
        review_not_before_ms: None,
        skins_due: &[],
        skin_in_flight: None,
        skin_not_before_ms: None,
    }
}

#[tokio::test]
async fn a_stored_part_ends_a_run_of_failures() {
    within(async {
        let env = Env::new(3000, 1000).await;
        env.with_upload(1000);
        env.db.upload_record_failure(env.id, 7, NOW, "old").unwrap();
        env.db.upload_store_part(env.id, 1, "\"a\"", "a").unwrap();
        let row = env.row();
        assert_eq!(
            (row.attempts, row.next_attempt_at, row.bytes_sent),
            (0, None, 1000)
        );
        // The last part is shorter, and the figure is the rows' sum.
        env.db.upload_store_part(env.id, 3, "\"c\"", "c").unwrap();
        assert_eq!(env.row().bytes_sent, 2000);
    })
    .await;
}

#[tokio::test]
async fn a_status_the_table_has_no_row_for_is_a_retry() {
    within(async {
        let cases: Vec<(u16, String, Option<(&str, &str)>, i64)> = vec![
            (503, json!({ "error": { "code": "STORE_UNAVAILABLE", "message": "m", "retryAfter": 7 } }).to_string(), None, 7_000),
            (429, envelope("RATE_LIMITED", "slow"), Some(("Retry-After", "9")), 9_000),
            (500, envelope("INTERNAL", "x"), None, 30_000),
            (502, "<html>bad gateway</html>".into(), None, 30_000),
            (302, String::new(), Some(("Location", "https://elsewhere.example/")), 30_000),
        ];
        for (status, body, header, wait) in cases {
            let env = Env::new(2000, 1000).await;
            env.tweak(|k| {
                k.create = Some((status, body));
                k.create_header = header.map(|(n, v)| (n.to_string(), v.to_string()));
            });
            assert_eq!(env.prepare().await, Outcome::Retry, "{status}");
            let row = env.row();
            assert_eq!(row.attempts, 1, "{status}");
            assert_eq!(row.next_attempt_at, Some(NOW + wait), "{status}");
            assert_eq!(row.state, UploadState::Queued);
        }
    })
    .await;
}

#[tokio::test]
async fn retry_after_is_taken_as_given_and_never_overflows() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.tweak(|k| {
            k.complete = vec![(
                503,
                json!({ "error": { "code": "X", "retryAfter": 18446744073709551615u64 } })
                    .to_string(),
            )];
        });
        assert_eq!(env.prepare().await, Outcome::Retry);
        assert_eq!(env.row().next_attempt_at, Some(i64::MAX));
    })
    .await;
}

// ---------------------------------------------------------- the server says

fn run_of_one(status: u16, body: &str) -> (u16, String) {
    (status, body.to_string())
}

#[tokio::test]
async fn expired_uploads_are_reported_and_a_start_over_creates_a_new_one() {
    within(async {
        // A 410 from GET, from parts and a mismatch from complete.
        let env = Env::new(2000, 1000).await;
        env.with_upload(1000);
        env.tweak(|k| k.get = Some(run_of_one(410, &envelope("UPLOAD_EXPIRED", "gone"))));
        assert_eq!(env.resume().await, Outcome::Expired);

        let env = Env::new(2000, 1000).await;
        env.tweak(|k| k.parts = Some(run_of_one(410, &envelope("UPLOAD_EXPIRED", "gone"))));
        assert_eq!(env.prepare().await, Outcome::Expired);

        let env = Env::new(2000, 1000).await;
        env.tweak(|k| k.complete = vec![run_of_one(422, &envelope("UPLOAD_MISMATCH", "size"))]);
        assert_eq!(env.prepare().await, Outcome::Expired);
        assert_eq!(env.row().attempts, 0);

        // Starting over clears the upload, and the create that follows fails:
        // the row is one the plan prepares, not one it resumes.
        env.db.upload_store_part(env.id, 1, "\"a\"", "a").unwrap();
        env.tweak(|k| k.create = Some(run_of_one(503, &envelope("STORE_UNAVAILABLE", "down"))));
        assert_eq!(
            start_over(&env.ctx(), env.id, &create()).await,
            Outcome::Retry
        );
        let row = env.row();
        assert_eq!(
            (
                row.state,
                row.upload_id.clone(),
                row.vod_id.clone(),
                row.part_size,
                row.bytes_sent
            ),
            (UploadState::Preparing, None, None, None, 0)
        );
        assert!(env.parts().is_empty());
        let actions = plan::next(&inputs(&[plan_row(&row)], NOW + 60_000));
        assert_eq!(actions, vec![plan::Action::Prepare(env.id)]);

        // And when it works, it is the same clientVodId.
        env.clock.store(NOW + 60_000, Ordering::SeqCst);
        env.tweak(|k| k.create = None);
        assert_eq!(
            start_over(&env.ctx(), env.id, &create()).await,
            Outcome::Finished
        );
        let creates = env.fake.calls("POST", "/v1/uploads");
        assert_eq!(creates.len(), 3);
        assert!(
            creates
                .iter()
                .all(|r| r.json()["clientVodId"] == "client-1")
        );
        assert_eq!(env.row().upload_id.as_deref(), Some("UP1"));
    })
    .await;
}

#[tokio::test]
async fn a_404_is_a_gone_upload_in_a_resume_and_a_failure_in_a_prepare() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.with_upload(1000);
        env.tweak(|k| k.get = Some(run_of_one(404, &envelope("NOT_FOUND", "no"))));
        assert_eq!(env.resume().await, Outcome::Expired);

        let env = Env::new(2000, 1000).await;
        env.tweak(|k| k.parts = Some(run_of_one(404, &envelope("NOT_FOUND", "no"))));
        assert!(matches!(env.prepare().await, Outcome::Failed(_)));
        assert_eq!(env.row().state, UploadState::Failed);
    })
    .await;
}

#[tokio::test]
async fn an_upload_that_already_finished_is_finished() {
    within(async {
        // `ready` from GET.
        let env = Env::new(2000, 1000).await;
        env.with_upload(1000);
        env.tweak(|k| k.get_status = "ready");
        assert_eq!(env.resume().await, Outcome::Finished);
        assert!(env.fake.puts().is_empty());

        // `ready` from a repeat create.
        let env = Env::new(2000, 1000).await;
        env.tweak(|k| {
            k.create = Some(run_of_one(
                200,
                &json!({ "vodId": "V", "uploadId": "UP1", "status": "ready" }).to_string(),
            ))
        });
        assert_eq!(env.prepare().await, Outcome::Finished);

        // A 403 on parts, confirmed by a GET that says ready.
        let env = Env::new(2000, 1000).await;
        env.tweak(|k| k.parts = Some(run_of_one(403, &envelope("FORBIDDEN", "done"))));
        env.with_upload(1000);
        env.tweak(|k| k.get_status = "ready");
        assert_eq!(env.resume().await, Outcome::Finished);

        // A 403 on parts that the GET does not confirm is only a retry.
        let env = Env::new(2000, 1000).await;
        env.tweak(|k| k.parts = Some(run_of_one(403, &envelope("FORBIDDEN", "done"))));
        env.with_upload(1000);
        assert_eq!(env.resume().await, Outcome::Retry);
        assert_eq!(env.row().attempts, 1);
    })
    .await;
}

#[tokio::test]
async fn create_refusals_each_have_their_consequence() {
    within(async {
        let cases: Vec<(u16, &str, &str)> = vec![
            (409, "QUOTA_EXCEEDED", "over_full"),
            (409, "OTHER_CONFLICT", "over_other"),
            (413, "VOD_TOO_LARGE", "over_other"),
            (403, "ACCOUNT_READ_ONLY", "read_only"),
            (426, "CLIENT_TOO_OLD", "old"),
            (403, "FORBIDDEN", "retry"),
            (400, "VALIDATION", "failed"),
            (404, "NOT_FOUND", "failed"),
            (500, "INTERNAL", "retry"),
        ];
        for (status, code, what) in cases {
            let env = Env::new(2000, 1000).await;
            env.tweak(|k| k.create = Some(run_of_one(status, &envelope(code, "m"))));
            let outcome = env.prepare().await;
            let row = env.row();
            match what {
                "over_full" => {
                    assert_eq!(
                        outcome,
                        Outcome::OverQuota { storage_full: true },
                        "{status} {code}"
                    );
                    assert_eq!(row.state, UploadState::OverQuota);
                }
                "over_other" => {
                    assert_eq!(
                        outcome,
                        Outcome::OverQuota {
                            storage_full: false
                        },
                        "{status} {code}"
                    );
                    assert_eq!(row.state, UploadState::OverQuota);
                }
                "read_only" | "old" => {
                    let expected = if what == "old" {
                        Outcome::ClientTooOld
                    } else {
                        Outcome::ReadOnly
                    };
                    assert_eq!(outcome, expected, "{status}");
                    assert_eq!(
                        (row.state, row.attempts, row.next_attempt_at, row.last_error),
                        (UploadState::Queued, 0, None, None)
                    );
                }
                "retry" => {
                    assert_eq!(outcome, Outcome::Retry, "{status} {code}");
                    assert_eq!(row.attempts, 1);
                }
                _ => {
                    assert!(matches!(outcome, Outcome::Failed(_)), "{status} {code}");
                    assert_eq!(row.state, UploadState::Failed);
                    assert!(row.last_error.is_some());
                }
            }
        }
    })
    .await;
}

#[tokio::test]
async fn complete_refusals_each_have_their_consequence() {
    within(async {
        // The store refused the part list: back to uploading, tried again.
        let env = Env::new(2000, 1000).await;
        env.tweak(|k| {
            k.complete = vec![run_of_one(
                400,
                &envelope("VALIDATION", "parts: part 2 etag"),
            )]
        });
        assert_eq!(env.prepare().await, Outcome::Retry);
        assert_eq!(env.row().state, UploadState::Uploading);
        assert_eq!(env.row().attempts, 1);

        for (status, code, message) in [
            (400, "VALIDATION", "something else"),
            (422, "NOT_A_RECORDING", "no video"),
        ] {
            let env = Env::new(2000, 1000).await;
            env.tweak(|k| k.complete = vec![run_of_one(status, &envelope(code, message))]);
            assert!(
                matches!(env.prepare().await, Outcome::Failed(_)),
                "{status}"
            );
            assert_eq!(env.row().state, UploadState::Failed);
        }

        let env = Env::new(2000, 1000).await;
        env.tweak(|k| k.complete = vec![run_of_one(403, &envelope("FORBIDDEN", "x"))]);
        assert_eq!(env.prepare().await, Outcome::Retry);
    })
    .await;
}

#[tokio::test]
async fn an_answer_nobody_planned_for_is_a_retry_or_a_failure_and_never_a_panic() {
    within(async {
        // The create check, before anything divides.
        for (size, count) in [(0, 2), (-5, 2), (1000, 0), (1000, 10_001), (1000, 3), (i64::MAX, 1)] {
            let env = Env::new(2000, 1000).await;
            let body = json!({ "vodId": "V", "uploadId": "UP1", "status": "uploading",
                               "partSize": size, "partCount": count }).to_string();
            env.tweak(|k| k.create = Some(run_of_one(201, &body)));
            assert!(matches!(env.prepare().await, Outcome::Failed(_)), "{size} {count}");
            assert!(env.fake.puts().is_empty());
        }
        // Bodies that do not parse, and ids that would change a path.
        let bad = [
            "not json".to_string(),
            json!({ "vodId": "V", "uploadId": "../x", "status": "uploading", "partSize": 1000, "partCount": 2 }).to_string(),
            json!({ "vodId": "V", "uploadId": "UP1", "status": "weird", "partSize": 1000, "partCount": 2 }).to_string(),
        ];
        for body in bad {
            let env = Env::new(2000, 1000).await;
            env.tweak(|k| k.create = Some(run_of_one(201, &body)));
            assert_eq!(env.prepare().await, Outcome::Retry, "{body}");
        }
        // A parts answer that does not parse, and one missing a number.
        for body in ["{}".to_string(), json!({ "urls": [{ "partNumber": 1, "url": "http://127.0.0.1:9/x" }], "expiresAt": 5 }).to_string()] {
            let env = Env::new(2000, 1000).await;
            env.tweak(|k| k.parts = Some(run_of_one(200, &body)));
            assert_eq!(env.prepare().await, Outcome::Retry, "{body}");
            assert!(env.fake.puts().is_empty());
        }
    })
    .await;
}

#[tokio::test]
async fn a_signed_url_that_is_not_https_or_this_machine_is_refused_and_nothing_is_sent() {
    within(async {
        let env = Env::new(2000, 1000).await;
        let body = json!({ "urls": [
            { "partNumber": 1, "url": format!("http://192.0.2.1/store/1?sig={MARKER}") },
            { "partNumber": 2, "url": format!("http://192.0.2.1/store/2?sig={MARKER}") } ],
            "expiresAt": NOW + HOUR_MS })
        .to_string();
        env.tweak(|k| k.parts = Some(run_of_one(200, &body)));

        let outcome = env.prepare().await;

        assert!(matches!(outcome, Outcome::Failed(_)));
        assert!(!format!("{outcome:?}{}", env.everything()).contains(MARKER));
        assert!(env.fake.puts().is_empty());
        assert_eq!(env.row().state, UploadState::Failed);
    })
    .await;
}

// -------------------------------------------------------------- the account

#[tokio::test]
async fn a_401_is_unlinked_once_and_the_row_is_left_alone() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.tweak(|k| k.create = Some(run_of_one(401, &envelope("UNAUTHORIZED", "no"))));

        assert_eq!(env.prepare().await, Outcome::Unlinked);
        assert_eq!(env.unlinked.load(Ordering::SeqCst), 1);
        let (calls, row) = (env.fake.requests().len(), env.row());
        assert_eq!(
            (row.state, row.attempts, row.next_attempt_at),
            (UploadState::Queued, 0, None)
        );

        // Linked no more: nothing is sent.
        assert_eq!(env.prepare().await, Outcome::Unlinked);
        env.with_upload(1000);
        assert_eq!(env.resume().await, Outcome::Unlinked);
        assert_eq!(env.fake.requests().len(), calls);
        assert_eq!(env.unlinked.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn a_changed_address_is_reported_and_nothing_is_sent() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.db
            .set_ui_pref(API_BASE_KEY, "http://127.0.0.1:9")
            .unwrap();
        assert_eq!(env.prepare().await, Outcome::AddressChanged);
        assert!(env.fake.requests().is_empty());
        assert_eq!(env.row().attempts, 0);
    })
    .await;
}

// -------------------------------------------------------------------- abort

#[tokio::test]
async fn abort_has_its_own_four_results_and_writes_nothing() {
    within(async {
        let env = Env::new(2000, 1000).await;
        env.with_upload(1000);
        let before = env.row();
        for (status, expected) in [
            (204, AbortResult::Aborted),
            (403, AbortResult::AlreadyFinished),
            (503, AbortResult::TryAgain),
        ] {
            env.tweak(|k| k.abort = status);
            assert_eq!(abort(&env.ctx(), env.id).await, expected, "{status}");
        }
        assert_eq!(env.row(), before);

        let account = Account::new();
        let ctx = Ctx {
            account: &account,
            db: &env.db,
            now: &*env.now,
            timing: env.timing,
            report: &env.report,
            pace: Default::default(),
        };
        let calls = env.fake.requests().len();
        assert_eq!(abort(&ctx, env.id).await, AbortResult::NotLinked);
        assert_eq!(env.fake.requests().len(), calls);
    })
    .await;
}

// ---------------------------------------------------------------- the rest

#[tokio::test]
async fn nothing_is_sent_with_no_link() {
    within(async {
        let env = Env::new(2000, 1000).await;
        let account = Account::new();
        let ctx = Ctx {
            account: &account,
            db: &env.db,
            now: &*env.now,
            timing: env.timing,
            report: &env.report,
            pace: Default::default(),
        };
        assert_eq!(prepare(&ctx, env.id, &create()).await, Outcome::Unlinked);
        assert_eq!(start_over(&ctx, env.id, &create()).await, Outcome::Unlinked);
        assert!(env.fake.requests().is_empty());
    })
    .await;
}

fn assert_send<T: Send>(_: T) {}

#[tokio::test]
async fn every_entry_points_future_is_send() {
    let env = Env::new(1000, 1000).await;
    let ctx = env.ctx();
    let make = create();
    assert_send(prepare(&ctx, env.id, &make));
    assert_send(resume(&ctx, env.id));
    assert_send(start_over(&ctx, env.id, &make));
    assert_send(abort(&ctx, env.id));
}

#[tokio::test]
async fn no_signature_and_no_token_reaches_a_row_or_an_outcome() {
    within(async {
        let mut seen = String::new();
        // A part the store refuses, one with a wrong ETag, and a store that
        // cannot be reached at all.
        for how in 0..3 {
            let env = Env::new(3000, 1000).await;
            env.tweak(|k| {
                k.max_concurrent = 1;
                match how {
                    0 => {
                        k.store_status.insert(2, 500);
                    }
                    1 => k.wrong_etag = vec![2],
                    _ => k.store_base = Some("http://127.0.0.1:1".into()),
                }
            });
            let outcome = env.prepare().await;
            assert_eq!(outcome, Outcome::Retry);
            seen.push_str(&format!("{outcome:?}{}", env.everything()));
        }
        assert!(!seen.contains(MARKER), "{seen}");
        assert!(!seen.contains(TOKEN), "{seen}");
    })
    .await;
}

#[tokio::test]
async fn a_stopping_answer_outranks_a_failed_part_in_the_same_run() {
    within(async {
        for (status, code, expected) in [
            (401, "UNAUTHORIZED", Outcome::Unlinked),
            (426, "CLIENT_TOO_OLD", Outcome::ClientTooOld),
            (410, "UPLOAD_EXPIRED", Outcome::Expired),
        ] {
            let env = Env::new(4000, 1000).await;
            env.with_upload(1000);
            env.tweak(|k| {
                k.max_concurrent = 2;
                // Every URL is stale at once, so each part asks again.
                k.url_ttl_ms = 0;
                // Part 1 fails at once; part 2's call for a URL answers late.
                k.store_status.insert(1, 500);
                k.parts_late = Some((status, envelope(code, "no")));
            });

            assert_eq!(env.resume().await, expected, "{status}");

            let row = env.row();
            assert_eq!((row.attempts, row.next_attempt_at), (0, None), "{status}");
            if status == 401 {
                assert_eq!(env.unlinked.load(Ordering::SeqCst), 1);
            }
        }
    })
    .await;
}
