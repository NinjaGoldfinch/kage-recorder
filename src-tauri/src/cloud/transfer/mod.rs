//! Sending one recording's bytes to the object store, and finishing the upload
//! on `kage-api`: docs/cloud.md ("Creating an upload", "Routes").
//!
//! One entry point per action `plan::next` can give: [`prepare`],
//! [`resume`], [`start_over`] and [`abort`]. Each makes the calls its action
//! needs and answers with an [`Outcome`] the queue turns into the next plan
//! input. Nothing here decides when to try again: a failure that can be tried
//! again is written to the row with `plan::retry_at` and returned as
//! [`Outcome::Retry`], and `plan::next` reads it back as a backoff.
//!
//! ## Who is spoken to, and with what
//!
//! `kage-api` is called through `Account::send`, so the `401` rule applies.
//! The object store is called through `Account::put_part`, which sends no
//! token. This module holds no client. A signed URL carries the store's
//! credentials: it is never logged, never in an error and never stored.
//!
//! ## What is written
//!
//! The row's parts and counters are written here, one part at a time as it is
//! stored, so dropping a run loses only the parts in flight. `failed` and
//! `over_quota` are written here too: `plan::next` has no input for a refusal
//! that is never retried. Read-only, address changed, unlinked and client too
//! old leave the row alone and record no attempt.

use super::account::{Account, ApiError, check_store_url};
use super::pace::{self, Pace};
use super::plan;
use super::report::Report;
use crate::db::{Db, DbError, UploadPart, UploadRow, UploadState};
use crate::{info, warn};
use base64::Engine as _;
use futures_util::stream::{self, StreamExt};
use md5::{Digest, Md5};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;

/// The server's limit on parts in flight, and what a resume uses: `GET` does
/// not return `maxConcurrentParts`.
const MAX_CONCURRENT_PARTS: usize = 4;
/// The server's limit on parts in one upload.
const MAX_PART_COUNT: i64 = 10_000;
/// Part numbers asked for in one call.
const URL_BATCH: usize = 100;
/// The largest part this module will hold in memory. The server chooses 16
/// MiB; a figure far above that is not an answer to act on.
const MAX_PART_SIZE: i64 = 1 << 30;

/// Where the time comes from. `Send + Sync`, so the entry points' futures are
/// `Send` and the queue can spawn them.
pub type Clock = dyn Fn() -> i64 + Send + Sync;

/// Two chosen values, not measurements.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// How long one part's `PUT` may take. A backstop for a store that takes
    /// the body and never answers; a dead connection is the operating
    /// system's to report. Four parts share the uplink, so 30 minutes for a 16
    /// MiB part is about 0.3 Mbit/s in all (4 × 16 MiB × 8 / 1800 s); a
    /// shorter figure fails every part of a slower link on every attempt.
    pub part_timeout: Duration,
    /// A signed URL is treated as stale this long before its `expiresAt`.
    pub url_margin_ms: i64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            part_timeout: Duration::from_secs(30 * 60),
            url_margin_ms: 5 * 60 * 1000,
        }
    }
}

pub struct Ctx<'a> {
    pub account: &'a Account,
    pub db: &'a Db,
    /// Unix milliseconds.
    pub now: &'a Clock,
    pub timing: Timing,
    /// Told after every row write that changes what a client shows.
    pub report: &'a Report,
    /// The upload speed limit, shared by every part sent at once. Part bodies
    /// only: API calls are not paced.
    pub pace: Arc<Pace>,
}

/// What `POST /v1/uploads` takes beyond `clientVodId` and `sizeBytes`, which
/// come from the row. Filled by pre-flight.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateUpload {
    pub duration_s: f64,
    pub recorded_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_sha256: Option<String>,
    /// Every field of it, or left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game: Option<serde_json::Value>,
    pub video: VideoInfo,
    pub audio: Vec<AudioInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bitrate_kbps: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioInfo {
    pub index: u32,
    pub name: String,
    pub codec: String,
    pub bitrate_kbps: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateBody<'a> {
    client_vod_id: &'a str,
    size_bytes: i64,
    #[serde(flatten)]
    rest: &'a CreateUpload,
}

/// How a run ended. The queue turns these into `plan::Answer`s and state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The upload is finished on the server: `ready`, a `403` on parts that a
    /// `GET` confirmed, or a `200` from `complete`. The row is done.
    Finished,
    /// The upload is gone or failed on the server: `plan::Answer::Expired`.
    Expired,
    /// Not finished; the attempt and the time to try again are on the row.
    Retry,
    /// Written as `failed`. Not retried.
    Failed(String),
    /// Written as `over_quota`. `storage_full` is set only when creating an
    /// upload is refused with `QUOTA_EXCEEDED`, not for `413 VOD_TOO_LARGE`.
    OverQuota { storage_full: bool },
    /// `403 ACCOUNT_READ_ONLY` on create. The row is untouched.
    ReadOnly,
    /// No link, or the server's `401` unlinked it. The row is untouched.
    Unlinked,
    /// `cloud.api_base` is not where the token was issued. The row is untouched.
    AddressChanged,
    /// `426`. The row is untouched.
    ClientTooOld,
    /// The upload copy needs this many bytes free (the recording's size and
    /// the recording floor) and they are not. The row is untouched.
    NoRoomForCopy(u64),
}

/// How [`abort`] ended. Nothing is written to the row for any of them: the
/// row is being cancelled and the queue decides what happens to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbortResult {
    /// The server upload is gone, or there was none.
    Aborted,
    /// `403`: the upload had finished. The VOD is `ready`.
    AlreadyFinished,
    /// The server could not be asked or could not do it.
    TryAgain,
    /// There is no link, or the server's `401` unlinked it.
    NotLinked,
}

// ------------------------------------------------------------------ failures

/// Why a run stopped before an outcome of its own.
enum Fail {
    /// An outcome that writes nothing.
    Stop(Outcome),
    /// Try again later: recorded as an attempt.
    Retry {
        why: String,
        retry_after_s: Option<u64>,
    },
    /// Never retried: `failed` or `over_quota` is written.
    Refuse {
        state: UploadState,
        why: String,
        storage_full: bool,
    },
    /// `complete` said the store refused the part list. The row goes back to
    /// `uploading` and is retried, so the next run asks the server what it holds.
    PartsRefused(String),
}

fn retry(why: impl Into<String>) -> Fail {
    Fail::Retry {
        why: why.into(),
        retry_after_s: None,
    }
}

fn refuse_failed(why: impl Into<String>) -> Fail {
    Fail::Refuse {
        state: UploadState::Failed,
        why: why.into(),
        storage_full: false,
    }
}

fn db_fail(e: DbError) -> Fail {
    retry(format!("could not use the upload queue: {e}"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    Create,
    Get,
    Parts,
    Complete,
}

/// Whether the run began with a create or with a `GET`. A `404` means the
/// upload is gone in the second and a recorder bug in the first.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Run {
    Prepare,
    Resume,
}

/// docs/cloud.md's "Errors the recorder handles", for a call to `kage-api`.
/// The one place a status becomes a consequence. A status the table has no
/// row for, a redirect included, is a retry.
fn classify(error: ApiError, call: Call, run: Run) -> Fail {
    let why = error.to_string();
    match error {
        ApiError::Unauthorized { .. } => Fail::Stop(Outcome::Unlinked),
        ApiError::AddressChanged => Fail::Stop(Outcome::AddressChanged),
        ApiError::Network(_) | ApiError::Local(_) => retry(why),
        ApiError::Forbidden { code, .. } => {
            if call == Call::Create && code == "ACCOUNT_READ_ONLY" {
                Fail::Stop(Outcome::ReadOnly)
            } else {
                retry(why)
            }
        }
        ApiError::Status {
            status,
            code,
            message,
            retry_after_s,
            ..
        } => match status {
            426 => Fail::Stop(Outcome::ClientTooOld),
            410 if call != Call::Create => Fail::Stop(Outcome::Expired),
            404 if call != Call::Create && run == Run::Resume => Fail::Stop(Outcome::Expired),
            404 => refuse_failed(why),
            409 | 413 if call == Call::Create => Fail::Refuse {
                state: UploadState::OverQuota,
                why,
                storage_full: code == "QUOTA_EXCEEDED",
            },
            400 if call == Call::Complete && message.starts_with("parts:") => {
                Fail::PartsRefused(why)
            }
            400 => refuse_failed(why),
            422 if call == Call::Complete => match code.as_str() {
                "NOT_A_RECORDING" => refuse_failed(why),
                "UPLOAD_MISMATCH" => Fail::Stop(Outcome::Expired),
                _ => retry(why),
            },
            _ => Fail::Retry { why, retry_after_s },
        },
    }
}

/// Turns a run's end into an outcome, writing what the outcome needs to the
/// row. The only place this module records an attempt or a refusal.
fn settle(ctx: &Ctx<'_>, id: i64, result: Result<Outcome, Fail>) -> Outcome {
    let outcome = match result {
        Ok(outcome) | Err(Fail::Stop(outcome)) => outcome,
        Err(Fail::Refuse {
            state,
            why,
            storage_full,
        }) => {
            if let Err(e) = ctx.db.upload_refused(id, state, &why) {
                warn!(
                    "cloud",
                    "upload {id}: could not write {}: {e}",
                    state.as_str()
                );
            }
            ctx.report.state(ctx.db, id, ctx.now);
            match state {
                UploadState::OverQuota => Outcome::OverQuota { storage_full },
                _ => Outcome::Failed(why),
            }
        }
        Err(Fail::PartsRefused(why)) => {
            if let Err(e) = ctx.db.upload_set_state(id, UploadState::Uploading) {
                warn!("cloud", "upload {id}: could not write uploading: {e}");
            }
            ctx.report.state(ctx.db, id, ctx.now);
            record_retry(ctx, id, &why, None)
        }
        Err(Fail::Retry { why, retry_after_s }) => record_retry(ctx, id, &why, retry_after_s),
    };
    match &outcome {
        Outcome::Retry => {}
        other => info!("cloud", "upload {id}: {other:?}"),
    }
    outcome
}

pub(crate) fn record_retry(
    ctx: &Ctx<'_>,
    id: i64,
    why: &str,
    retry_after_s: Option<u64>,
) -> Outcome {
    let attempts = match ctx.db.upload_row(id) {
        Ok(Some(row)) => row.attempts.saturating_add(1),
        _ => 1,
    };
    let retry_after_ms =
        retry_after_s.map(|s| i64::try_from(s).unwrap_or(i64::MAX).saturating_mul(1000));
    let at = plan::retry_at((ctx.now)(), attempts, retry_after_ms);
    warn!(
        "cloud",
        "upload {id}: attempt {attempts} failed, will retry: {why}"
    );
    if let Err(e) = ctx.db.upload_record_failure(id, attempts, at, why) {
        warn!("cloud", "upload {id}: could not record the failure: {e}");
    }
    Outcome::Retry
}

// -------------------------------------------------------------- entry points

/// Creates the upload, sends every part and completes it.
pub async fn prepare(ctx: &Ctx<'_>, id: i64, create: &CreateUpload) -> Outcome {
    let result = run_prepare(ctx, id, create).await;
    settle(ctx, id, result)
}

/// The upload expired: clears it and creates a new one under the same
/// `client_vod_id`.
pub async fn start_over(ctx: &Ctx<'_>, id: i64, create: &CreateUpload) -> Outcome {
    if let Err(e) = ctx.db.upload_clear_for_start_over(id) {
        return settle(ctx, id, Err(db_fail(e)));
    }
    ctx.report.state(ctx.db, id, ctx.now);
    prepare(ctx, id, create).await
}

/// Asks the server what it holds, sends what is missing and completes.
///
/// A row with no `upload_id` has nothing to resume: no call is made and the
/// answer is [`Outcome::Expired`], which the plan turns into a start over.
pub async fn resume(ctx: &Ctx<'_>, id: i64) -> Outcome {
    let result = run_resume(ctx, id).await;
    settle(ctx, id, result)
}

/// `DELETE /v1/uploads/{id}`. Writes nothing.
pub async fn abort(ctx: &Ctx<'_>, id: i64) -> AbortResult {
    let row = match ctx.db.upload_row(id) {
        Ok(Some(row)) => row,
        Ok(None) => return AbortResult::Aborted,
        Err(e) => {
            warn!(
                "cloud",
                "upload {id}: could not read the row to abort it: {e}"
            );
            return AbortResult::TryAgain;
        }
    };
    let Some(upload_id) = row.upload_id.as_deref() else {
        return AbortResult::Aborted;
    };
    let Ok(path) = upload_path(upload_id, "") else {
        return AbortResult::TryAgain;
    };
    let link = match ctx.account.link() {
        Ok(Some(link)) => link,
        Ok(None) => return AbortResult::NotLinked,
        Err(e) => {
            warn!("cloud", "upload {id}: {e}");
            return AbortResult::TryAgain;
        }
    };
    let result = match ctx
        .account
        .send(ctx.db, Method::DELETE, &path, &link, None)
        .await
    {
        Ok(_) => AbortResult::Aborted,
        Err(ApiError::Unauthorized { .. }) => AbortResult::NotLinked,
        Err(ApiError::Forbidden { .. }) => AbortResult::AlreadyFinished,
        Err(ApiError::Status { status: 404, .. }) => AbortResult::Aborted,
        Err(_) => AbortResult::TryAgain,
    };
    info!("cloud", "upload {id}: abort: {result:?}");
    result
}

// ------------------------------------------------------------------- the runs

async fn run_prepare(ctx: &Ctx<'_>, id: i64, create: &CreateUpload) -> Result<Outcome, Fail> {
    let row = load_row(ctx, id)?;
    let link = need_link(ctx)?;
    check_file(&row).await?;

    let body = serde_json::to_vec(&CreateBody {
        client_vod_id: &row.client_vod_id,
        size_bytes: row.source_bytes,
        rest: create,
    })
    .map_err(|_| retry("could not encode the create request"))?;
    let reply = ctx
        .account
        .send(ctx.db, Method::POST, "/v1/uploads", &link, Some(&body))
        .await
        .map_err(|e| classify(e, Call::Create, Run::Prepare))?;
    let answer: CreateAnswer = parse(&reply.body)?;

    if answer.status == "ready" {
        // The server already holds this file: the VOD it names is the row's.
        if super::account::usable_vod_id(&answer.vod_id) {
            ctx.db
                .upload_set_vod_id(id, &answer.vod_id)
                .map_err(db_fail)?;
        } else {
            warn!(
                "cloud",
                "upload {id}: the create answered ready with a VOD id that cannot be used"
            );
        }
        return Ok(Outcome::Finished);
    }
    if answer.status != "uploading" {
        return Err(retry(
            "the server gave an upload status this build does not know",
        ));
    }
    let geometry = Geometry::new(answer.part_size, answer.part_count, row.source_bytes)
        .map_err(refuse_failed)?;
    // Checked before the id goes into a path or the row.
    upload_path(&answer.upload_id, "")?;
    let repeat = reply.status == 200 || row.upload_id.as_deref() == Some(answer.upload_id.as_str());

    ctx.db
        .upload_created(id, &answer.vod_id, &answer.upload_id, answer.part_size)
        .map_err(db_fail)?;
    ctx.report.state(ctx.db, id, ctx.now);
    let concurrency = answer
        .max_concurrent_parts
        .unwrap_or(MAX_CONCURRENT_PARTS as i64)
        .clamp(1, MAX_CONCURRENT_PARTS as i64) as usize;

    if repeat {
        // The server may already hold parts of this upload.
        let held = get_upload(ctx, &link, &answer.upload_id, Run::Prepare).await?;
        if held.status == "ready" {
            return Ok(Outcome::Finished);
        }
        reconcile_parts(ctx, id, geometry, &row.source_path, &held.parts).await?;
    }
    let work = Work {
        ctx,
        id,
        link: &link,
        upload_id: &answer.upload_id,
        geometry,
        path: &row.source_path,
    };
    work.send_and_complete(concurrency, Run::Prepare).await
}

async fn run_resume(ctx: &Ctx<'_>, id: i64) -> Result<Outcome, Fail> {
    let row = load_row(ctx, id)?;
    let Some(upload_id) = row.upload_id.clone() else {
        return Ok(Outcome::Expired);
    };
    upload_path(&upload_id, "")?;
    let link = need_link(ctx)?;
    check_file(&row).await?;
    ctx.db
        .upload_set_state(id, UploadState::Uploading)
        .map_err(db_fail)?;
    ctx.report.state(ctx.db, id, ctx.now);

    let held = get_upload(ctx, &link, &upload_id, Run::Resume).await?;
    if held.status == "ready" {
        return Ok(Outcome::Finished);
    }
    if held.status != "uploading" {
        return Err(retry(
            "the server gave an upload status this build does not know",
        ));
    }
    let geometry =
        Geometry::new(held.part_size, held.part_count, row.source_bytes).map_err(refuse_failed)?;
    if row.part_size != Some(held.part_size) {
        // Another upload than the one the row was made for.
        return Ok(Outcome::Expired);
    }
    reconcile_parts(ctx, id, geometry, &row.source_path, &held.parts).await?;
    let work = Work {
        ctx,
        id,
        link: &link,
        upload_id: &upload_id,
        geometry,
        path: &row.source_path,
    };
    work.send_and_complete(MAX_CONCURRENT_PARTS, Run::Resume)
        .await
}

fn load_row(ctx: &Ctx<'_>, id: i64) -> Result<UploadRow, Fail> {
    match ctx.db.upload_row(id) {
        Ok(Some(row)) => Ok(row),
        Ok(None) => Err(refuse_failed("there is no upload row for this recording")),
        Err(e) => Err(db_fail(e)),
    }
}

fn need_link(ctx: &Ctx<'_>) -> Result<super::account::store::StoredLink, Fail> {
    match ctx.account.link() {
        Ok(Some(link)) => Ok(link),
        Ok(None) => Err(Fail::Stop(Outcome::Unlinked)),
        Err(why) => Err(retry(why)),
    }
}

/// The file is where the row says and still has the size it was queued at.
/// Before the create, so a wrong file reserves nothing.
async fn check_file(row: &UploadRow) -> Result<(), Fail> {
    let path = row.source_path.clone();
    let length = tokio::task::spawn_blocking(move || std::fs::metadata(path).map(|m| m.len()))
        .await
        .map_err(|_| retry("reading the file was interrupted"))?
        .map_err(|e| retry(format!("could not read the recording: {}", e.kind())))?;
    if i64::try_from(length).ok() != Some(row.source_bytes) {
        return Err(refuse_failed(
            "the recording is no longer the size it was queued at",
        ));
    }
    Ok(())
}

fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Fail> {
    serde_json::from_slice(body).map_err(|_| retry("the server's answer was not understood"))
}

/// `/v1/uploads/{id}{suffix}`. An id with anything but the characters of an
/// identifier would change the path it is put in.
fn upload_path(upload_id: &str, suffix: &str) -> Result<String, Fail> {
    let usable = !upload_id.is_empty()
        && upload_id.len() <= 128
        && upload_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !usable {
        return Err(retry("the server gave an upload id this build cannot use"));
    }
    Ok(format!("/v1/uploads/{upload_id}{suffix}"))
}

// ----------------------------------------------------------------- the wire

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateAnswer {
    vod_id: String,
    upload_id: String,
    status: String,
    #[serde(default)]
    part_size: i64,
    #[serde(default)]
    part_count: i64,
    #[serde(default)]
    max_concurrent_parts: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetAnswer {
    status: String,
    #[serde(default)]
    part_size: i64,
    #[serde(default)]
    part_count: i64,
    #[serde(default)]
    parts: Vec<ListedPart>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedPart {
    part_number: i64,
    etag: String,
    size_bytes: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PartsAnswer {
    urls: Vec<UrlEntry>,
    expires_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UrlEntry {
    part_number: i64,
    url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PartsRequest<'a> {
    part_numbers: &'a [u32],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CompleteRequest<'a> {
    parts: Vec<CompletePart<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CompletePart<'a> {
    part_number: u32,
    etag: &'a str,
}

async fn get_upload(
    ctx: &Ctx<'_>,
    link: &super::account::store::StoredLink,
    upload_id: &str,
    run: Run,
) -> Result<GetAnswer, Fail> {
    let path = upload_path(upload_id, "")?;
    let reply = ctx
        .account
        .send(ctx.db, Method::GET, &path, link, None)
        .await
        .map_err(|e| classify(e, Call::Get, run))?;
    parse(&reply.body)
}

// ----------------------------------------------------------------- geometry

/// How the file is cut: every part is `part_size` bytes but the last.
#[derive(Clone, Copy)]
struct Geometry {
    part_size: u64,
    part_count: u32,
    total: u64,
}

impl Geometry {
    /// Refuses what the server could not mean, before anything divides by it.
    fn new(part_size: i64, part_count: i64, total: i64) -> Result<Self, String> {
        if !(1..=MAX_PART_SIZE).contains(&part_size) {
            return Err("the server's part size is not one this build can use".into());
        }
        if !(1..=MAX_PART_COUNT).contains(&part_count) {
            return Err("the server's part count is not one this build can use".into());
        }
        if total < 1 {
            return Err("the recording is empty".into());
        }
        let (size, total) = (part_size as u64, total as u64);
        if total.div_ceil(size) != part_count as u64 {
            return Err("the server's part count does not fit the recording's size".into());
        }
        Ok(Self {
            part_size: size,
            part_count: part_count as u32,
            total,
        })
    }

    fn offset(&self, part: u32) -> u64 {
        (u64::from(part) - 1) * self.part_size
    }

    fn len(&self, part: u32) -> u64 {
        (self.total - self.offset(part)).min(self.part_size)
    }
}

// -------------------------------------------------------------------- parts

struct PartData {
    bytes: Vec<u8>,
    md5_hex: String,
    md5_b64: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads one part and hashes it. In `spawn_blocking`: the read and the hash
/// are the slow part and must not hold a runtime thread.
async fn load_part(path: &str, offset: u64, len: u64) -> Result<PartData, Fail> {
    let path = path.to_string();
    let read = tokio::task::spawn_blocking(move || -> std::io::Result<PartData> {
        let mut file = std::fs::File::open(path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0u8; len as usize];
        file.read_exact(&mut bytes)?;
        let digest = Md5::digest(&bytes);
        Ok(PartData {
            md5_hex: hex(&digest),
            md5_b64: base64::engine::general_purpose::STANDARD.encode(digest),
            bytes,
        })
    })
    .await
    .map_err(|_| retry("reading the file was interrupted"))?;
    read.map_err(|e| retry(format!("could not read the recording: {}", e.kind())))
}

/// `"` + 32 lower-case hexadecimal digits + `"`, which is how the store
/// quotes an MD5. Returns the digits.
fn md5_of_etag(etag: &str) -> Option<&str> {
    let digits = etag.strip_prefix('"')?.strip_suffix('"')?;
    let shaped = digits.len() == 32
        && digits
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    shaped.then_some(digits)
}

/// Makes the server's list the local one: a part is kept only if it has the
/// size it should and the ETag of the bytes the file has now. Reads one part
/// at a time.
async fn reconcile_parts(
    ctx: &Ctx<'_>,
    id: i64,
    geometry: Geometry,
    path: &str,
    listed: &[ListedPart],
) -> Result<(), Fail> {
    let mut ordered: Vec<&ListedPart> = listed.iter().collect();
    ordered.sort_by_key(|p| p.part_number);
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for part in ordered {
        let Ok(number) = u32::try_from(part.part_number) else {
            continue;
        };
        if number == 0 || number > geometry.part_count || !seen.insert(number) {
            continue;
        }
        if i64::try_from(geometry.len(number)).ok() != Some(part.size_bytes) {
            continue;
        }
        let Some(claimed) = md5_of_etag(&part.etag) else {
            continue;
        };
        let actual = load_part(path, geometry.offset(number), geometry.len(number)).await?;
        if actual.md5_hex == claimed {
            kept.push(UploadPart {
                part_number: number,
                etag: part.etag.clone(),
                md5: actual.md5_hex,
            });
        }
    }
    ctx.db.upload_replace_parts(id, &kept).map_err(db_fail)?;
    ctx.report.parts_replaced(ctx.db, id, ctx.now);
    Ok(())
}

/// What one upload's sending needs, so a function does not take eight arguments.
struct Work<'a, 'c> {
    ctx: &'a Ctx<'c>,
    id: i64,
    link: &'a super::account::store::StoredLink,
    upload_id: &'a str,
    geometry: Geometry,
    path: &'a str,
}

/// Signed URLs by part number, with when each stops working.
#[derive(Default)]
struct Urls {
    by_part: HashMap<u32, (String, i64)>,
}

impl<'a, 'c> Work<'a, 'c> {
    async fn send_and_complete(&self, concurrency: usize, run: Run) -> Result<Outcome, Fail> {
        let held = self.ctx.db.upload_parts(self.id).map_err(db_fail)?;
        let have: HashSet<u32> = held.iter().map(|p| p.part_number).collect();
        let missing: Vec<u32> = (1..=self.geometry.part_count)
            .filter(|n| !have.contains(n))
            .collect();
        if !missing.is_empty() {
            self.send_parts(&missing, concurrency, run).await?;
        }
        self.complete(run).await
    }

    /// Sends the parts, at most `concurrency` at once. After the first
    /// failure no new part starts; the ones in flight finish and are stored.
    async fn send_parts(&self, missing: &[u32], concurrency: usize, run: Run) -> Result<(), Fail> {
        let urls = tokio::sync::Mutex::new(Urls::default());
        let stop = AtomicBool::new(false);
        let (urls, stop) = (&urls, &stop);
        let mut results = stream::iter(missing.iter().copied())
            .map(|number| async move {
                if stop.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let result = self
                    .send_part(number, missing, urls, run, concurrency)
                    .await;
                if result.is_err() {
                    stop.store(true, Ordering::SeqCst);
                }
                result
            })
            .buffer_unordered(concurrency.max(1));
        let mut first = None;
        while let Some(result) = results.next().await {
            if let Err(fail) = result {
                // A stopping answer outranks a failed part: it is what the
                // queue has to know, and it records no attempt.
                let outranks = |new: &Fail, old: &Fail| {
                    matches!(old, Fail::Retry { .. }) && !matches!(new, Fail::Retry { .. })
                };
                match &first {
                    Some(old) if !outranks(&fail, old) => {}
                    _ => first = Some(fail),
                }
            }
        }
        match first {
            Some(fail) => Err(fail),
            None => Ok(()),
        }
    }

    async fn send_part(
        &self,
        number: u32,
        missing: &[u32],
        urls: &tokio::sync::Mutex<Urls>,
        run: Run,
        concurrency: usize,
    ) -> Result<(), Fail> {
        let url = self.url_for(number, missing, urls, run).await?;
        let data = load_part(
            self.path,
            self.geometry.offset(number),
            self.geometry.len(number),
        )
        .await?;
        let expected = format!("\"{}\"", data.md5_hex);
        // A limit set while a part is sending applies from the next part.
        let cap = self.ctx.pace.cap();
        let answer = self
            .ctx
            .account
            .put_part(
                &url,
                data.bytes,
                &data.md5_b64,
                pace::part_timeout(
                    self.ctx.timing.part_timeout,
                    cap,
                    concurrency,
                    self.geometry.len(number),
                ),
                cap.map(|kbps| (self.ctx.pace.clone(), kbps)),
            )
            .await
            .map_err(|e| retry(format!("part {number}: {e}")))?;
        if !(200..300).contains(&answer.status) {
            return Err(retry(format!(
                "part {number}: the store answered {}",
                answer.status
            )));
        }
        match answer.etag {
            Some(etag) if etag == expected => {
                self.ctx
                    .db
                    .upload_store_part(self.id, number, &etag, &data.md5_hex)
                    .map_err(db_fail)?;
                self.ctx
                    .report
                    .part_stored(self.ctx.db, self.id, self.ctx.now);
                Ok(())
            }
            _ => Err(retry(format!(
                "part {number}: the store's ETag is not the part's MD5"
            ))),
        }
    }

    /// The signed URL for a part: the one held if it is not stale, otherwise a
    /// new batch from the server, starting at this part. The lock is held
    /// across the call, so parts that need one share it.
    async fn url_for(
        &self,
        number: u32,
        missing: &[u32],
        urls: &tokio::sync::Mutex<Urls>,
        run: Run,
    ) -> Result<String, Fail> {
        let mut held = urls.lock().await;
        let now = (self.ctx.now)();
        let margin = self.ctx.timing.url_margin_ms;
        let fresh = |held: &Urls, n: u32| {
            held.by_part
                .get(&n)
                .filter(|(_, expires)| now < expires.saturating_sub(margin))
                .map(|(url, _)| url.clone())
        };
        if let Some(url) = fresh(&held, number) {
            return Ok(url);
        }
        let batch: Vec<u32> = missing
            .iter()
            .copied()
            .filter(|n| *n >= number && fresh(&held, *n).is_none())
            .take(URL_BATCH)
            .collect();
        let path = upload_path(self.upload_id, "/parts")?;
        let body = serde_json::to_vec(&PartsRequest {
            part_numbers: &batch,
        })
        .map_err(|_| retry("could not encode the parts request"))?;
        let reply = match self
            .ctx
            .account
            .send(self.ctx.db, Method::POST, &path, self.link, Some(&body))
            .await
        {
            Ok(reply) => reply,
            // The upload has already finished, perhaps on an earlier attempt.
            Err(ApiError::Forbidden { .. }) => return Err(self.finished_or_retry().await),
            Err(e) => return Err(classify(e, Call::Parts, run)),
        };
        let answer: PartsAnswer = parse(&reply.body)?;
        let mut given: HashMap<u32, String> = HashMap::new();
        for entry in answer.urls {
            if let Ok(n) = u32::try_from(entry.part_number) {
                given.insert(n, entry.url);
            }
        }
        for n in &batch {
            let Some(url) = given.get(n) else {
                return Err(retry(format!("the server gave no address for part {n}")));
            };
            // Never put in an error: it holds the store's credentials.
            if check_store_url(url).is_err() {
                return Err(refuse_failed(
                    "the server gave a part address this build will not use",
                ));
            }
        }
        for n in batch {
            if let Some(url) = given.remove(&n) {
                held.by_part.insert(n, (url, answer.expires_at));
            }
        }
        held.by_part
            .get(&number)
            .map(|(url, _)| url.clone())
            .ok_or_else(|| retry(format!("the server gave no address for part {number}")))
    }

    /// A `403` on parts: `GET` the upload. `ready` is a finished upload.
    async fn finished_or_retry(&self) -> Fail {
        match get_upload(self.ctx, self.link, self.upload_id, Run::Resume).await {
            Ok(held) if held.status == "ready" => Fail::Stop(Outcome::Finished),
            Ok(_) => retry("the server refused part addresses for an upload that is not finished"),
            Err(fail) => fail,
        }
    }

    async fn complete(&self, run: Run) -> Result<Outcome, Fail> {
        self.ctx
            .db
            .upload_set_state(self.id, UploadState::Completing)
            .map_err(db_fail)?;
        self.ctx.report.state(self.ctx.db, self.id, self.ctx.now);
        let held = self.ctx.db.upload_parts(self.id).map_err(db_fail)?;
        let in_order = held.len() == self.geometry.part_count as usize
            && held.iter().zip(1u32..).all(|(p, n)| p.part_number == n);
        if !in_order {
            return Err(Fail::PartsRefused(
                "a part is missing from the local list".into(),
            ));
        }
        let body = serde_json::to_vec(&CompleteRequest {
            parts: held
                .iter()
                .map(|p| CompletePart {
                    part_number: p.part_number,
                    etag: &p.etag,
                })
                .collect(),
        })
        .map_err(|_| retry("could not encode the complete request"))?;
        let path = upload_path(self.upload_id, "/complete")?;
        self.ctx
            .account
            .send(self.ctx.db, Method::POST, &path, self.link, Some(&body))
            .await
            .map_err(|e| classify(e, Call::Complete, run))?;
        Ok(Outcome::Finished)
    }
}
