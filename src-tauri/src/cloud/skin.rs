//! The champion skin sent for a VOD's cover: docs/cloud.md ("Sending the
//! skin").
//!
//! This file is the one place for the route, the body and what each answer
//! means: [`path`], [`body`] and [`outcome`]. [`due`] and [`outcome`] are
//! pure; [`send`] reads the library, makes the one call and remembers the
//! answer. `plan::next` decides when [`send`] runs, so it follows the rules
//! uploads do, in a slot of its own.
//!
//! The call never changes the upload: its state, attempts and `last_error`
//! are not written here. A chroma's number is sent as the game reported it.

use super::account::ApiError;
use super::review::usable;
use super::transfer::Ctx;
use crate::db::{QueueRow, UploadState};
use crate::{info, warn};
use reqwest::Method;

/// The route for one VOD.
pub fn path(vod_id: &str) -> String {
    format!("/v1/vods/{vod_id}/skin")
}

/// The body for a skin number. Never `null`: a recording with no skin makes no
/// call.
pub fn body(skin_num: i64) -> Vec<u8> {
    format!("{{\"skinId\":{skin_num}}}").into_bytes()
}

/// How a send ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    /// `204`. Remembered for this `vodId`.
    Delivered,
    /// `404`: not this account's VOD, or gone. Remembered for this `vodId`.
    Gone,
    /// `400`: the body was refused. Remembered for this `vodId`.
    Refused(String),
    /// No link, or the server did not know the token.
    Unlinked,
    AddressChanged,
    ClientTooOld,
    /// `429` with a wait, in seconds.
    RateLimited(u64),
    /// Tried again on the queue's backoff: a network error, a `5xx`, a `429`
    /// without a wait, a `403` and any other answer. The recorder's own
    /// choice for the statuses the contract does not name.
    Retry(String),
    /// Nothing was sent: the row is not one to send for, or could not be read.
    Skipped,
}

/// What an answer means. Pure.
pub(crate) fn outcome<T>(answer: Result<T, ApiError>) -> Sent {
    match answer {
        Ok(_) => Sent::Delivered,
        Err(ApiError::Unauthorized { .. }) => Sent::Unlinked,
        Err(ApiError::AddressChanged) => Sent::AddressChanged,
        Err(ApiError::Status { status: 404, .. }) => Sent::Gone,
        Err(ApiError::Status {
            status: 400,
            code,
            message,
            ..
        }) => Sent::Refused(format!("{code}: {message}")),
        Err(ApiError::Status { status: 426, .. }) => Sent::ClientTooOld,
        // A wait of zero is no wait: it would be sent again at once, for as
        // long as the server answers so. It is a failure like any other.
        Err(ApiError::Status {
            status: 429,
            retry_after_s: Some(s),
            ..
        }) if s > 0 => Sent::RateLimited(s),
        Err(e) => Sent::Retry(e.to_string()),
    }
}

/// The rows whose skin is to be sent: `(recording id, vod id)`. A row with a
/// usable `vodId`, a skin that is not for a custom game, an upload that has
/// started or finished, and nothing remembered for that `vodId`. Pure.
pub fn due(rows: &[QueueRow]) -> Vec<(i64, String)> {
    rows.iter()
        .filter(|r| {
            matches!(
                r.upload.state,
                UploadState::Uploading
                    | UploadState::Paused
                    | UploadState::Completing
                    | UploadState::Done
            )
        })
        .filter(|r| r.skin_num.is_some() && !r.custom)
        .filter_map(|r| {
            let vod_id = r.upload.vod_id.as_deref().filter(|v| usable(v))?;
            (r.skin_sent_for.as_deref() != Some(vod_id))
                .then(|| (r.upload.recording_id, vod_id.to_string()))
        })
        .collect()
}

/// Sends the skin of one recording, for the `vodId` its row holds now. Reads
/// the row and the skin again, because the plan may be a moment old. An answer
/// that settles the `vodId` (`204`, `404`, `400`) is remembered; the upload is
/// not touched.
pub async fn send(ctx: &Ctx<'_>, recording_id: i64) -> Sent {
    let read = (|| {
        let row = ctx.db.upload_row(recording_id)?;
        let skin = ctx.db.recording_skin(recording_id)?;
        let facts = ctx.db.upload_auto_facts(recording_id)?;
        Ok::<_, crate::db::DbError>((row, skin, facts))
    })();
    let (row, skin, facts) = match read {
        Ok(read) => read,
        Err(e) => {
            warn!(
                "cloud",
                "skin of recording {recording_id}: could not read it: {e}"
            );
            return Sent::Skipped;
        }
    };
    let (Some(row), Some(skin), Some(facts)) = (row, skin, facts) else {
        return Sent::Skipped;
    };
    if facts.is_custom || facts.queue == Some(0) {
        return Sent::Skipped;
    }
    let Some(vod_id) = row.vod_id.as_deref().filter(|v| usable(v)) else {
        return Sent::Skipped;
    };
    let link = match ctx.account.link() {
        Ok(Some(link)) => link,
        Ok(None) => return Sent::Unlinked,
        Err(why) => return Sent::Retry(why.to_string()),
    };
    let sent = outcome(
        ctx.account
            .send(ctx.db, Method::PUT, &path(vod_id), &link, Some(&body(skin)))
            .await,
    );
    let remember = |what: &str| {
        // Matches on the `vodId` too: a start over meanwhile has a new one.
        if let Err(e) = ctx.db.upload_set_skin_sent(recording_id, vod_id) {
            warn!(
                "cloud",
                "skin of recording {recording_id}: could not remember that it was {what}: {e}"
            );
        }
    };
    match &sent {
        Sent::Delivered => {
            info!(
                "cloud",
                "skin of recording {recording_id} sent for VOD {vod_id}: {skin}"
            );
            remember("sent");
        }
        Sent::Gone => {
            warn!(
                "cloud",
                "skin of recording {recording_id} for VOD {vod_id}: the server has no such VOD (404); not sent again for it"
            );
            remember("given up");
        }
        Sent::Refused(why) => {
            warn!(
                "cloud",
                "skin {skin} of recording {recording_id} for VOD {vod_id} was refused (400): {why}; not sent again for it"
            );
            remember("refused");
        }
        Sent::Retry(why) => {
            warn!(
                "cloud",
                "skin of recording {recording_id} for VOD {vod_id}: {why}; will try again"
            );
        }
        _ => {}
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{UploadReason, UploadRow};
    use crate::settle::States;

    fn error(status: u16, retry_after_s: Option<u64>) -> ApiError {
        ApiError::Status {
            status,
            code: "CODE".into(),
            message: "message".into(),
            request_id: None,
            retry_after_s,
        }
    }

    fn row(id: i64, state: UploadState, vod: Option<&str>) -> QueueRow {
        QueueRow {
            upload: UploadRow {
                recording_id: id,
                client_vod_id: format!("client-{id}"),
                vod_id: vod.map(str::to_string),
                upload_id: None,
                state,
                source_path: "a.mp4".into(),
                source_bytes: 10,
                part_size: None,
                bytes_sent: 0,
                attempts: 0,
                next_attempt_at: None,
                last_error: None,
                account: None,
                visibility: None,
            },
            reason: UploadReason::Auto,
            queued_at: 0,
            done_at: None,
            finished: true,
            settle: States::SETTLED,
            skin_num: Some(6),
            skin_sent_for: None,
            review_owed_for: None,
            custom: false,
        }
    }

    #[test]
    fn the_route_and_the_body_are_written_once() {
        assert_eq!(path("VOD1"), "/v1/vods/VOD1/skin");
        assert_eq!(body(23), br#"{"skinId":23}"#);
        assert_eq!(body(0), br#"{"skinId":0}"#);
    }

    #[test]
    fn each_answer_means_one_thing() {
        assert_eq!(outcome(Ok(())), Sent::Delivered);
        assert_eq!(outcome::<()>(Err(error(404, None))), Sent::Gone);
        assert_eq!(
            outcome::<()>(Err(error(400, None))),
            Sent::Refused("CODE: message".into())
        );
        assert_eq!(outcome::<()>(Err(error(426, None))), Sent::ClientTooOld);
        assert_eq!(
            outcome::<()>(Err(ApiError::Unauthorized { request_id: None })),
            Sent::Unlinked
        );
        assert_eq!(
            outcome::<()>(Err(ApiError::AddressChanged)),
            Sent::AddressChanged
        );
        assert_eq!(
            outcome::<()>(Err(error(429, Some(30)))),
            Sent::RateLimited(30)
        );
        for retried in [
            error(429, Some(0)),
            error(429, None),
            error(500, None),
            error(503, None),
            error(405, None),
            error(302, None),
        ] {
            assert!(matches!(outcome::<()>(Err(retried)), Sent::Retry(_)));
        }
        assert!(matches!(
            outcome::<()>(Err(ApiError::Network("down".into()))),
            Sent::Retry(_)
        ));
        assert!(matches!(
            outcome::<()>(Err(ApiError::Forbidden {
                code: "FORBIDDEN".into(),
                request_id: None
            })),
            Sent::Retry(_)
        ));
        assert!(matches!(
            outcome::<()>(Err(ApiError::Local("no"))),
            Sent::Retry(_)
        ));
    }

    #[test]
    fn a_row_is_due_with_a_skin_and_a_vod_id_nothing_is_remembered_for() {
        let rows = [
            row(1, UploadState::Done, Some("VOD1")),
            row(2, UploadState::Uploading, Some("VOD2")),
        ];
        assert_eq!(
            due(&rows),
            vec![(1, "VOD1".to_string()), (2, "VOD2".to_string())]
        );
    }

    #[test]
    fn no_skin_a_sent_skin_or_a_custom_game_is_not_due() {
        let mut none = row(1, UploadState::Done, Some("VOD1"));
        none.skin_num = None;
        let mut sent = row(2, UploadState::Done, Some("VOD2"));
        sent.skin_sent_for = Some("VOD2".into());
        let mut custom = row(3, UploadState::Done, Some("VOD3"));
        custom.custom = true;
        assert!(due(&[none, sent, custom]).is_empty());
    }

    #[test]
    fn a_new_vod_id_is_due_again() {
        let mut r = row(1, UploadState::Done, Some("VOD9"));
        r.skin_sent_for = Some("VOD1".into());
        assert_eq!(due(&[r]), vec![(1, "VOD9".to_string())]);
    }

    #[test]
    fn an_unusable_or_missing_vod_id_is_not_due() {
        let rows = [
            row(1, UploadState::Done, None),
            row(2, UploadState::Done, Some("a/b")),
            row(3, UploadState::Done, Some("")),
        ];
        assert!(due(&rows).is_empty());
    }

    #[test]
    fn only_a_started_or_finished_upload_is_due() {
        for (state, want) in [
            (UploadState::Queued, false),
            (UploadState::Preparing, false),
            (UploadState::Uploading, true),
            (UploadState::Paused, true),
            (UploadState::Completing, true),
            (UploadState::Done, true),
            (UploadState::Failed, false),
            (UploadState::OverQuota, false),
            (UploadState::Cancelled, false),
        ] {
            assert_eq!(
                !due(&[row(1, state, Some("VOD1"))]).is_empty(),
                want,
                "{state:?}"
            );
        }
    }
}
