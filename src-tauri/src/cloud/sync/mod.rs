//! Keeping the two libraries in step: docs/cloud.md ("Keeping the two
//! libraries in step").
//!
//! Three parts, and none of them writes the database:
//!
//! - [`reconcile`] is pure. It takes the full listing, the local upload rows
//!   and which of them are busy, and returns the [`Change`]s the table asks
//!   for. It reads no clock: the time is [`Listing::started_at`].
//! - [`when`] is pure too. It decides from the queue's facts whether a sync
//!   starts, stops, waits for a time or does nothing.
//! - [`fetch`] makes the calls: `GET /v1/me` and every page of `GET /v1/vods`.
//!   It only reads.
//!
//! The queue task runs [`fetch`] as a polled future and carries out each
//! change itself, through the paths it already has, after the listing has
//! ended: it is the only writer of a row while a run is possible.
//!
//! Nothing here names a file. No result of a sync deletes or moves a
//! recording, and nothing about a local delete reaches the server.

#[cfg(test)]
mod tests;

use super::account::store::StoredLink;
use super::account::{self, ApiError};
use super::account::{CloudPlan, CloudUsage};
use super::plan;
use super::transfer::Ctx;
use crate::db::{UploadState, VodVisibility};
use crate::lcu::GameflowPhase;
use reqwest::Method;
use serde_json::Value;
use std::collections::HashSet;

/// How many VODs one page is asked for.
pub const PAGE_LIMIT: u32 = 200;

/// More pages than any real library has (200,000 VODs). A server that keeps
/// answering with a new cursor would otherwise keep a sync running for good.
pub const MAX_PAGES: usize = 1_000;

/// What the server said about the text of a status this build does not know.
const NOT_UNDERSTOOD: &str = "the server's answer was not understood";

// ------------------------------------------------------------------- types

/// A VOD's status. A spelling this build does not know is kept apart, so it
/// can never cause a removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VodStatus {
    Uploading,
    Ready,
    Failed,
    Deleting,
    Unknown,
}

/// One VOD of the listing, the parts sync reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vod {
    pub id: String,
    pub client_vod_id: String,
    pub status: VodStatus,
    /// The `review` key is present and `null`. A missing key is not this.
    pub review_is_null: bool,
    /// Who can open it. `None` when the listing did not say: a missing key,
    /// `null` or something that is not text. A spelling this build does not
    /// know is `Some(Unknown)`.
    pub visibility: Option<VodVisibility>,
}

/// The whole listing and what was read with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub vods: Vec<Vod>,
    pub plan: CloudPlan,
    pub usage: CloudUsage,
    /// Unix milliseconds, read before the first call: the listing is no
    /// newer than this.
    pub started_at: i64,
}

/// A local upload row, the parts sync reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    pub recording_id: i64,
    pub client_vod_id: String,
    pub vod_id: Option<String>,
    pub state: UploadState,
    pub done_at: Option<i64>,
    pub source_bytes: i64,
    pub visibility: Option<VodVisibility>,
}

/// What a sync asks the queue to do to one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The cloud has the VOD `ready`: the row is done.
    MarkDone(i64),
    /// The VOD's `review` is null: the review data is due.
    SendReview(i64),
    /// The VOD's visibility is not the one the row holds. Comes after the
    /// row's `MarkDone` when both are made in one pass.
    SetVisibility {
        recording_id: i64,
        visibility: VodVisibility,
    },
    /// The cloud no longer has the VOD. The row goes; the recording and its
    /// file stay.
    Remove(i64),
    /// An `over_quota` row, and there is room now.
    Requeue(i64),
    /// The row's own VOD id is not the listed one. Nothing is done; the queue
    /// logs both.
    Mismatch { recording_id: i64, listed: String },
}

// --------------------------------------------------------------- reconcile

/// The table, one row at a time. A row in `busy` has a run or an abort out,
/// and is left to it. Every combination the table does not name does nothing.
pub fn reconcile(listing: &Listing, rows: &[Local], busy: &[i64]) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut room = listing
        .plan
        .quota_bytes
        .saturating_sub(listing.usage.used_bytes)
        .saturating_sub(listing.usage.reserved_bytes);
    for row in rows {
        if busy.contains(&row.recording_id) {
            continue;
        }
        let id = row.recording_id;
        match row.state {
            UploadState::Uploading | UploadState::Completing => {
                if let Cloud::Matched(vod) = cloud_of(listing, row)
                    && vod.status == VodStatus::Ready
                {
                    let change = agreed(row, vod, Change::MarkDone(id));
                    let marks = matches!(change, Change::MarkDone(_));
                    changes.push(change);
                    if marks {
                        set_visibility(row, vod, &mut changes);
                    }
                }
            }
            UploadState::Done => match cloud_of(listing, row) {
                Cloud::Matched(vod) if vod.status == VodStatus::Ready => {
                    // The done path made this review due, and a send may
                    // not have landed yet.
                    let fresh = row.done_at.is_some_and(|at| at >= listing.started_at);
                    if vod.review_is_null && !fresh {
                        changes.push(agreed(row, vod, Change::SendReview(id)));
                    }
                    if row.vod_id.as_ref().is_none_or(|own| *own == vod.id) {
                        set_visibility(row, vod, &mut changes);
                    }
                }
                Cloud::Absent if row.done_at.is_some_and(|at| at < listing.started_at) => {
                    changes.push(Change::Remove(id));
                }
                _ => {}
            },
            UploadState::OverQuota => {
                let fits =
                    row.source_bytes <= room && row.source_bytes <= listing.plan.max_vod_bytes;
                if fits {
                    room -= row.source_bytes;
                    changes.push(Change::Requeue(id));
                }
            }
            // The queue's own `GET /v1/uploads/{id}` handles a paused, queued
            // or failed row the cloud lists `ready`, and nothing else is asked.
            UploadState::Queued
            | UploadState::Preparing
            | UploadState::Paused
            | UploadState::Failed
            | UploadState::Cancelled => {}
        }
    }
    changes
}

/// `SetVisibility` when the listing names a visibility other than the row's.
fn set_visibility(row: &Local, vod: &Vod, changes: &mut Vec<Change>) {
    if let Some(visibility) = vod.visibility
        && row.visibility != Some(visibility)
    {
        changes.push(Change::SetVisibility {
            recording_id: row.recording_id,
            visibility,
        });
    }
}

/// What the cloud says about one row's `clientVodId`.
enum Cloud<'a> {
    /// The `ready` VOD, else the `uploading` one.
    Matched(&'a Vod),
    /// A VOD this build cannot read the status of: present, and nothing is
    /// decided about it.
    Unreadable,
    /// No VOD, or only `failed` and `deleting` ones.
    Absent,
}

fn cloud_of<'a>(listing: &'a Listing, row: &Local) -> Cloud<'a> {
    let named = |status: VodStatus| {
        listing
            .vods
            .iter()
            .find(|v| v.client_vod_id == row.client_vod_id && v.status == status)
    };
    if let Some(vod) = named(VodStatus::Ready).or_else(|| named(VodStatus::Uploading)) {
        Cloud::Matched(vod)
    } else if named(VodStatus::Unknown).is_some() {
        Cloud::Unreadable
    } else {
        Cloud::Absent
    }
}

/// `change`, unless the row holds a VOD id and the listed VOD is another.
fn agreed(row: &Local, vod: &Vod, change: Change) -> Change {
    match &row.vod_id {
        Some(own) if *own != vod.id => Change::Mismatch {
            recording_id: row.recording_id,
            listed: vod.id.clone(),
        },
        _ => change,
    }
}

// -------------------------------------------------------------------- when

/// What the queue knows when it asks whether a sync runs.
#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    /// A token is stored.
    pub linked: bool,
    pub client_too_old: bool,
    pub phase: Option<&'a GameflowPhase>,
    /// The queue has heard a phase or its start grace is over.
    pub ready: bool,
    /// A fetch is running.
    pub in_flight: bool,
    /// Something asked for a sync: the start, or an upload that completed.
    pub requested: bool,
    /// The timer: the next sync is due at this time.
    pub next_at: i64,
    /// No sync starts before this time (a `429` wait), or zero.
    pub not_before: i64,
    pub now: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Start,
    /// Drop the fetch in flight. It only reads, so nothing is lost, and it
    /// stays due.
    Stop,
    WakeAt(i64),
    Idle,
}

/// No call during a game, none while unlinked, before the queue is ready or
/// once the server has refused this build. A sync due in a game waits for the
/// end of it. Otherwise one runs when asked for or when the timer is up, and
/// never before the server's wait is over.
pub fn when(i: &Inputs<'_>) -> When {
    let blocked = !i.linked || !i.ready || i.client_too_old || plan::in_game(i.phase);
    if blocked {
        return if i.in_flight { When::Stop } else { When::Idle };
    }
    if i.in_flight {
        return When::Idle;
    }
    let due_at = if i.requested {
        i.not_before
    } else {
        i.next_at.max(i.not_before)
    };
    if i.now >= due_at {
        When::Start
    } else {
        When::WakeAt(due_at)
    }
}

// ------------------------------------------------------------------- fetch

/// How a fetch ended.
#[derive(Debug)]
pub enum Fetched {
    /// Every page, and the plan and usage, with the account unchanged.
    Complete(Listing),
    /// A `429`, with the server's wait in seconds when it gave one.
    RateLimited(Option<u64>),
    /// A `426`: the server has refused this build.
    ClientTooOld,
    /// Anything else. Nothing may be decided from it.
    Incomplete(String),
}

/// Asks for the plan and usage, then for every page of the listing. Reads
/// only: nothing is written to the database. A page that is not understood,
/// a repeated cursor, the account or its address changing, or any failure
/// makes the listing incomplete.
pub async fn fetch(ctx: &Ctx<'_>) -> Fetched {
    let link = match ctx.account.link() {
        Ok(Some(link)) => link,
        Ok(None) => return Fetched::Incomplete("no account is linked".to_string()),
        Err(_) => return Fetched::Incomplete("could not read the linked account".to_string()),
    };
    let started_at = (ctx.now)();

    let body = match get(ctx, &link, "/v1/me").await {
        Ok(body) => body,
        Err(stop) => return stop.into(),
    };
    let Some((plan, usage)) = account::plan_and_usage(&body, &link.token) else {
        return Fetched::Incomplete(NOT_UNDERSTOOD.to_string());
    };

    let mut vods = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen: HashSet<String> = HashSet::new();
    for _ in 0..MAX_PAGES {
        let body = match get(ctx, &link, &page_path(cursor.as_deref())).await {
            Ok(body) => body,
            Err(stop) => return stop.into(),
        };
        let Some((page, next)) = parse_page(&body) else {
            return Fetched::Incomplete(NOT_UNDERSTOOD.to_string());
        };
        vods.extend(page);
        match next {
            None => {
                return Fetched::Complete(Listing {
                    vods,
                    plan,
                    usage,
                    started_at,
                });
            }
            Some(next) => {
                if !seen.insert(next.clone()) {
                    return Fetched::Incomplete("the server repeated a page cursor".to_string());
                }
                cursor = Some(next);
            }
        }
    }
    Fetched::Incomplete(format!(
        "the listing was still going after {MAX_PAGES} pages"
    ))
}

/// Why a call gave nothing to read: [`Fetched`] without the listing, so an
/// error stays small.
enum Stop {
    RateLimited(Option<u64>),
    ClientTooOld,
    Incomplete(String),
}

impl From<Stop> for Fetched {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::RateLimited(s) => Fetched::RateLimited(s),
            Stop::ClientTooOld => Fetched::ClientTooOld,
            Stop::Incomplete(why) => Fetched::Incomplete(why),
        }
    }
}

/// One call. The account is checked against `link` after it, whatever the
/// answer, so nothing read for another account is used.
async fn get(ctx: &Ctx<'_>, link: &StoredLink, path: &str) -> Result<Vec<u8>, Stop> {
    let result = ctx
        .account
        .send(ctx.db, Method::GET, path, link, None)
        .await;
    if !matches!(ctx.account.link(), Ok(Some(now)) if now == *link) {
        return Err(Stop::Incomplete(
            "the account changed while the server was being asked".to_string(),
        ));
    }
    match result {
        Ok(reply) => Ok(reply.body),
        Err(ApiError::Status { status: 426, .. }) => Err(Stop::ClientTooOld),
        Err(ApiError::Status {
            status: 429,
            retry_after_s,
            ..
        }) => Err(Stop::RateLimited(retry_after_s)),
        Err(e) => Err(Stop::Incomplete(e.to_string())),
    }
}

/// `/v1/vods?limit=…[&cursor=…]`, the cursor encoded.
fn page_path(cursor: Option<&str>) -> String {
    let mut url = reqwest::Url::parse("http://localhost/v1/vods").expect("a fixed address");
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("limit", &PAGE_LIMIT.to_string());
        if let Some(cursor) = cursor {
            query.append_pair("cursor", cursor);
        }
    }
    format!("{}?{}", url.path(), url.query().unwrap_or(""))
}

/// One page, read strictly: a `vods` array whose every entry has a string
/// `id`, `clientVodId` and `status`, and a `nextCursor` key that is `null` or
/// a non-empty string. A VOD that does not parse is never skipped, because a
/// skipped VOD is an absent one.
fn parse_page(body: &[u8]) -> Option<(Vec<Vod>, Option<String>)> {
    let page: Value = serde_json::from_slice(body).ok()?;
    let page = page.as_object()?;
    let next = match page.get("nextCursor")? {
        Value::Null => None,
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => return None,
    };
    let vods = page
        .get("vods")?
        .as_array()?
        .iter()
        .map(parse_vod)
        .collect::<Option<Vec<_>>>()?;
    Some((vods, next))
}

fn parse_vod(value: &Value) -> Option<Vod> {
    let vod = value.as_object()?;
    let text = |key: &str| vod.get(key)?.as_str().map(str::to_string);
    let status = match vod.get("status")?.as_str()? {
        "uploading" => VodStatus::Uploading,
        "ready" => VodStatus::Ready,
        "failed" => VodStatus::Failed,
        "deleting" => VodStatus::Deleting,
        _ => VodStatus::Unknown,
    };
    Some(Vod {
        id: text("id")?,
        client_vod_id: text("clientVodId")?,
        status,
        review_is_null: matches!(vod.get("review"), Some(Value::Null)),
        visibility: vod
            .get("visibility")
            .and_then(Value::as_str)
            .map(|v| VodVisibility::parse(v).unwrap_or(VodVisibility::Unknown)),
    })
}
