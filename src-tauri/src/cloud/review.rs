//! The review data sent after an upload is `done`: docs/cloud.md ("Sending the
//! review data").
//!
//! [`document`] and [`encode`] are pure; [`send`] reads the library and makes
//! the one call. `plan::next` decides when [`send`] runs, so it follows the
//! rules uploads do.
//!
//! Only what the document names is read from the recording: its markers, its
//! samples and its scoreboard. `diagnostics_json`, `audio_tracks_json`, the
//! archived match documents and the review tables are never read here, so
//! they cannot be sent.
//!
//! [`send`] writes nothing to the database, and the upload's row stays `done`.
//! The queue decides what an answer means: a failed call is dropped, unless
//! the row owes a re-send ([`owed`]), which is kept and tried again.

use super::account::ApiError;
use super::transfer::Ctx;
use crate::db::{MarkerRow, QueueRow, SampleRow, UploadState};
use crate::{debug, info, warn};
use reqwest::Method;
use serde::Serialize;
use serde_json::Value;

#[cfg(test)]
mod tests;

/// The shape of the document, so a reader knows what it holds.
pub const SCHEMA_VERSION: u32 = 1;
/// The server's limit on the body, as sent.
pub const MAX_BYTES: usize = 2_097_152;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub schema_version: u32,
    /// Worked out from the samples below that are not gold-only, `null` when
    /// the game's start was not measured.
    pub recording_offset_ms: Option<i64>,
    pub markers: Vec<Marker>,
    pub samples: Vec<Sample>,
    /// The parsed `scoreboard_json`, with the recorder's own snake_case keys.
    pub scoreboard: Option<Value>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub kind: String,
    pub game_time_s: Option<f64>,
    pub video_time_s: Option<f64>,
    /// The parsed `payload_json`, `null` when it does not parse.
    pub payload: Value,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub game_time_s: Option<f64>,
    pub video_time_s: Option<f64>,
    pub our_team: Option<String>,
    pub gold_diff: Option<f64>,
    pub kill_diff: Option<i64>,
    pub cs_diff: Option<i64>,
    pub our_gold: Option<f64>,
    pub our_level: Option<i64>,
}

/// A number the server accepts: `NaN` and infinity go as `null`.
fn finite(x: f64) -> Option<f64> {
    x.is_finite().then_some(x)
}

/// What a row's own text says, or `null` when it is not JSON.
fn parsed(text: &str, what: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| {
        debug!("cloud", "review data: the {what} is not JSON; sent as null");
        Value::Null
    })
}

/// The document for a recording's rows. Pure.
pub fn document(
    markers: &[MarkerRow],
    samples: &[SampleRow],
    scoreboard_json: Option<&str>,
) -> Document {
    let points: Vec<(f64, f64)> = samples
        .iter()
        .filter(|s| !s.is_gold_only())
        .map(|s| (s.game_time_s, s.video_time_s))
        .collect();
    Document {
        schema_version: SCHEMA_VERSION,
        recording_offset_ms: crate::db::review::recording_offset_ms(&points),
        markers: markers
            .iter()
            .map(|m| Marker {
                kind: m.kind.clone(),
                game_time_s: finite(m.game_time_s),
                video_time_s: finite(m.video_time_s),
                payload: parsed(&m.payload_json, &format!("payload of marker {}", m.id)),
            })
            .collect(),
        samples: samples
            .iter()
            .map(|s| Sample {
                game_time_s: finite(s.game_time_s),
                video_time_s: finite(s.video_time_s),
                our_team: s.our_team.clone(),
                gold_diff: s.gold_diff.and_then(finite),
                kill_diff: s.kill_diff,
                cs_diff: s.cs_diff,
                our_gold: s.our_gold.and_then(finite),
                our_level: s.our_level,
            })
            .collect(),
        scoreboard: scoreboard_json
            .map(|text| parsed(text, "scoreboard"))
            .filter(|v| !v.is_null()),
    }
}

/// Why a document is not sent.
#[derive(Debug, PartialEq, Eq)]
pub enum Unsendable {
    /// The body in bytes, over [`MAX_BYTES`].
    TooLarge(usize),
    Serialize(String),
}

/// The body as sent. Pure.
pub fn encode(document: &Document) -> Result<Vec<u8>, Unsendable> {
    let body = serde_json::to_vec(document).map_err(|e| Unsendable::Serialize(e.to_string()))?;
    if body.len() > MAX_BYTES {
        return Err(Unsendable::TooLarge(body.len()));
    }
    Ok(body)
}

/// How a send ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    Delivered,
    /// Over [`MAX_BYTES`]; no call was made.
    TooLarge,
    /// The row is not `done`, has no usable `vodId`, or could not be read.
    Skipped,
    /// No link, or the server did not know the token.
    Unlinked,
    AddressChanged,
    ClientTooOld,
    /// `429` with a wait, in seconds.
    RateLimited(u64),
    /// `404`: not this account's VOD, or gone.
    Gone,
    /// `400`: the body was refused.
    Refused(String),
    /// Anything else.
    Failed(String),
}

/// A VOD id fit for a path: the same characters as an upload id.
pub(crate) fn usable(vod_id: &str) -> bool {
    super::account::usable_vod_id(vod_id)
}

/// The rows a re-send of the review data is owed for: `(recording id, vod
/// id)`. A `done` row whose usable `vodId` is the one the debt was written
/// for. Pure.
pub fn owed(rows: &[QueueRow]) -> Vec<(i64, String)> {
    rows.iter()
        .filter(|r| r.upload.state == UploadState::Done)
        .filter_map(|r| {
            let vod_id = r.upload.vod_id.as_deref().filter(|v| usable(v))?;
            (r.review_owed_for.as_deref() == Some(vod_id))
                .then(|| (r.upload.recording_id, vod_id.to_string()))
        })
        .collect()
}

/// Sends the review data of one recording whose upload is `done`. Reads only;
/// the row is not touched. `Account::send` logs a failed call.
pub async fn send(ctx: &Ctx<'_>, recording_id: i64) -> Sent {
    let row = match ctx.db.upload_row(recording_id) {
        Ok(Some(row)) => row,
        Ok(None) => return Sent::Skipped,
        Err(e) => {
            warn!(
                "cloud",
                "review data of recording {recording_id}: could not read the row: {e}"
            );
            return Sent::Skipped;
        }
    };
    let Some(vod_id) = row.vod_id.as_deref().filter(|v| usable(v)) else {
        return Sent::Skipped;
    };
    if row.state != UploadState::Done {
        return Sent::Skipped;
    }
    let read = (|| {
        let markers = ctx.db.get_markers(recording_id)?;
        let samples = ctx.db.get_samples(recording_id)?;
        let scoreboard = ctx
            .db
            .get_recording(recording_id)?
            .and_then(|r| r.scoreboard_json);
        Ok::<_, crate::db::DbError>((markers, samples, scoreboard))
    })();
    let (markers, samples, scoreboard) = match read {
        Ok(read) => read,
        Err(e) => {
            warn!(
                "cloud",
                "review data of recording {recording_id}: could not read it: {e}"
            );
            return Sent::Skipped;
        }
    };
    let body = match encode(&document(&markers, &samples, scoreboard.as_deref())) {
        Ok(body) => body,
        Err(Unsendable::TooLarge(len)) => {
            warn!(
                "cloud",
                "review data of recording {recording_id}: {len} bytes is over the {MAX_BYTES} limit; not sent"
            );
            return Sent::TooLarge;
        }
        Err(Unsendable::Serialize(why)) => {
            warn!(
                "cloud",
                "review data of recording {recording_id}: could not be encoded: {why}"
            );
            return Sent::Skipped;
        }
    };
    let link = match ctx.account.link() {
        Ok(Some(link)) => link,
        Ok(None) => return Sent::Unlinked,
        Err(why) => return Sent::Failed(why.to_string()),
    };
    let path = format!("/v1/vods/{vod_id}/review");
    match ctx
        .account
        .send(ctx.db, Method::PUT, &path, &link, Some(&body))
        .await
    {
        Ok(_) => {
            info!(
                "cloud",
                "review data of recording {recording_id} sent ({} bytes)",
                body.len()
            );
            Sent::Delivered
        }
        Err(ApiError::Unauthorized { .. }) => Sent::Unlinked,
        Err(ApiError::AddressChanged) => Sent::AddressChanged,
        Err(ApiError::Status { status: 426, .. }) => Sent::ClientTooOld,
        // A wait of zero is no wait: it would be sent again at once, for as
        // long as the server answers so. It is a failure like any other.
        Err(ApiError::Status {
            status: 429,
            retry_after_s: Some(s),
            ..
        }) if s > 0 => Sent::RateLimited(s),
        Err(ApiError::Status { status: 404, .. }) => Sent::Gone,
        Err(ApiError::Status {
            status: 400,
            code,
            message,
            ..
        }) => Sent::Refused(format!("{code}: {message}")),
        Err(e) => Sent::Failed(e.to_string()),
    }
}
