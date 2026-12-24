//! The fake's routes, called directly with a fixed clock, then the listener,
//! then the real account, transfer and queue run against it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine as _;
use md5::{Digest, Md5};
use serde_json::{Value, json};

use super::api::{Answer, FAKE_TOKEN, FakeApi};
use super::*;
use crate::cloud::account::API_BASE_KEY;
use crate::cloud::account::code::LinkState;
use crate::cloud::fake_wire::{Reply, Req};
use crate::cloud::queue::{self, OwnReader, Timing};
use crate::cloud::report::Report;
use crate::contract::events::Event;
use crate::db::{Db, NewRecording, UploadState};
use crate::lcu::GameflowPhase;
use crate::recorder::{Recorder, stub::StubRecorder};
use crate::state_machine;

const NOW: i64 = 1_765_000_000_000;
const HOUR: i64 = 3600 * 1000;

fn req(method: &str, path: &str, body: &[u8], auth: bool) -> Req {
    let mut headers = Vec::new();
    if auth {
        headers.push(("Authorization".to_string(), format!("Bearer {FAKE_TOKEN}")));
    }
    Req {
        method: method.into(),
        path: path.into(),
        headers,
        body: body.to_vec(),
    }
}

fn reply_of(answer: Answer) -> Reply {
    match answer {
        Answer::Reply(r) => r,
        Answer::Hold { .. } => panic!("the part was held"),
    }
}

fn call_at(api: &mut FakeApi, now: i64, method: &str, path: &str, body: Value) -> (u16, Value) {
    let r = reply_of(api.answer(&req(method, path, body.to_string().as_bytes(), true), now));
    let json = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    (r.status, json)
}

fn call(api: &mut FakeApi, method: &str, path: &str, body: Value) -> (u16, Value) {
    call_at(api, NOW, method, path, body)
}

fn create_body(client_vod_id: &str, size: u64) -> Value {
    json!({
        "clientVodId": client_vod_id, "sizeBytes": size, "durationS": 12.5, "recordedAt": NOW,
        "video": { "codec": "avc1", "width": 1920, "height": 1080, "fps": 60.0, "bitrateKbps": 8000 },
        "audio": [ { "index": 0, "name": "Everything", "codec": "mp4a", "bitrateKbps": 160 } ],
    })
}

fn code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("")
}

fn put_part(api: &mut FakeApi, upload: &str, n: u32, bytes: &[u8]) -> Answer {
    let md5 = base64::engine::general_purpose::STANDARD.encode(Md5::digest(bytes));
    let mut r = req("PUT", &format!("/store/{upload}/{n}"), bytes, false);
    r.headers.push(("Content-MD5".into(), md5));
    api.answer(&r, NOW)
}

/// Creates an upload of `size` bytes and returns its create answer.
fn created(api: &mut FakeApi, client_vod_id: &str, size: u64) -> Value {
    let (status, body) = call(api, "POST", "/v1/uploads", create_body(client_vod_id, size));
    assert_eq!(status, 201, "{body}");
    body
}

/// Sends every part of an upload, `size` bytes in all, and returns the ETags.
fn send_all(api: &mut FakeApi, up: &Value, size: u64) -> Vec<Value> {
    let (id, part_size, count) = (
        up["uploadId"].as_str().unwrap(),
        up["partSize"].as_u64().unwrap(),
        up["partCount"].as_u64().unwrap(),
    );
    let mut parts = Vec::new();
    for n in 1..=count {
        let len = (size - (n - 1) * part_size).min(part_size) as usize;
        let r = reply_of(put_part(api, id, n as u32, &vec![n as u8; len]));
        assert_eq!(r.status, 200);
        let etag = r
            .headers
            .iter()
            .find(|(k, _)| k == "ETag")
            .unwrap()
            .1
            .clone();
        parts.push(json!({ "partNumber": n, "etag": etag }));
    }
    parts
}

// ---------------------------------------------------------------------- auth

#[test]
fn a_missing_wrong_or_revoked_token_is_401_and_the_store_needs_none() {
    let mut api = FakeApi::new(1);
    let anon = reply_of(api.answer(&req("GET", "/v1/me", b"", false), NOW));
    assert_eq!(anon.status, 401);
    assert!(anon.headers.iter().any(|(k, _)| k == "X-Request-Id"));
    let mut wrong = req("GET", "/v1/me", b"", false);
    wrong
        .headers
        .push(("Authorization".into(), "Bearer kgd_other".into()));
    assert_eq!(reply_of(api.answer(&wrong, NOW)).status, 401);
    let mut twice = req("GET", "/v1/me", b"", true);
    twice
        .headers
        .push(("Authorization".into(), format!("Bearer {FAKE_TOKEN}")));
    assert_eq!(reply_of(api.answer(&twice, NOW)).status, 401);

    assert_eq!(call(&mut api, "GET", "/v1/me", Value::Null).0, 200);
    assert_eq!(call(&mut api, "DELETE", "/v1/device", Value::Null).0, 204);
    let (status, body) = call(&mut api, "GET", "/v1/me", Value::Null);
    assert_eq!((status, code(&body)), (401, "UNAUTHORIZED"));
}

#[test]
fn me_has_the_documented_shape_and_usage_follows_the_vods() {
    let mut api = FakeApi::new(1);
    let (_, me) = call(&mut api, "GET", "/v1/me", Value::Null);
    for key in ["user", "device", "plan", "usage", "limits"] {
        assert!(me[key].is_object(), "{key}");
    }
    assert!(me["plan"]["retentionDays"].is_null());
    created(&mut api, "a", 1000);
    let (_, me) = call(&mut api, "GET", "/v1/me", Value::Null);
    assert_eq!(me["usage"]["reservedBytes"], 1000);
    assert_eq!(me["usage"]["usedBytes"], 0);
}

// -------------------------------------------------------------------- create

#[test]
fn create_answers_201_with_geometry_transfer_accepts_and_a_repeat_200() {
    let mut api = FakeApi::new(1);
    for size in [1u64, 7, 1000, 100 * 1024 * 1024, 3 * 1024 * 1024 * 1024] {
        let body = created(&mut api, &format!("c{size}"), size);
        let (ps, pc) = (
            body["partSize"].as_u64().unwrap(),
            body["partCount"].as_u64().unwrap(),
        );
        assert!(ps >= 1 && ps <= 16 * 1024 * 1024);
        assert_eq!(pc, size.div_ceil(ps), "{size}");
        assert_eq!(body["maxConcurrentParts"], 4);
        assert_eq!(body["expiresAt"], NOW + 48 * HOUR);
        assert_eq!(body["vodId"].as_str().unwrap().len(), 26);
        assert!(crate::cloud::account::usable_vod_id(
            body["vodId"].as_str().unwrap()
        ));
    }
    let first = created(&mut api, "again", 500);
    let (status, repeat) = call(&mut api, "POST", "/v1/uploads", create_body("again", 500));
    assert_eq!(status, 200);
    assert_eq!(repeat, first);
    let (status, body) = call(&mut api, "POST", "/v1/uploads", create_body("again", 501));
    assert_eq!((status, code(&body)), (400, "VALIDATION"));
}

#[test]
fn a_create_that_is_not_the_documented_shape_is_a_validation_error() {
    let mut api = FakeApi::new(1);
    let mut bad = Vec::new();
    let mut b = create_body("a", 10);
    b["clientVodId"] = json!("has space");
    bad.push(b);
    let mut b = create_body("a", 10);
    b["sizeBytes"] = json!("10");
    bad.push(b);
    let mut b = create_body("a", 10);
    b["sizeBytes"] = json!(10.0);
    bad.push(b);
    let mut b = create_body("a", 10);
    b["audio"] = json!([]);
    bad.push(b);
    let mut b = create_body("a", 10);
    b["video"]["width"] = json!(0);
    bad.push(b);
    let mut b = create_body("a", 10);
    b.as_object_mut().unwrap().remove("durationS");
    bad.push(b);
    bad.push(json!([1, 2]));
    for body in bad {
        let (status, answer) = call(&mut api, "POST", "/v1/uploads", body.clone());
        assert_eq!((status, code(&answer)), (400, "VALIDATION"), "{body}");
    }
    let r = reply_of(api.answer(&req("POST", "/v1/uploads", b"not json", true), NOW));
    assert_eq!(r.status, 400);
}

#[test]
fn quota_exceeded_answers_409_with_the_four_figures_and_the_plan_has_no_room() {
    let mut api = FakeApi::new(1);
    created(&mut api, "held", 4000);
    api.set_quota_exceeded(true);
    let (status, body) = call(&mut api, "POST", "/v1/uploads", create_body("new", 1000));
    assert_eq!((status, code(&body)), (409, "QUOTA_EXCEEDED"));
    let e = &body["error"];
    assert_eq!(e["quotaBytes"], 4000);
    assert_eq!(e["usedBytes"], 0);
    assert_eq!(e["reservedBytes"], 4000);
    assert_eq!(e["neededBytes"], 1000);
    let (_, me) = call(&mut api, "GET", "/v1/me", Value::Null);
    assert_eq!(me["plan"]["quotaBytes"], 4000);
    api.set_quota_exceeded(false);
    assert_eq!(
        call(&mut api, "POST", "/v1/uploads", create_body("new", 1000)).0,
        201
    );
}

#[test]
fn a_file_over_the_plans_largest_is_413() {
    let mut api = FakeApi::new(1);
    let (status, body) = call(
        &mut api,
        "POST",
        "/v1/uploads",
        create_body("big", 9 * 1024 * 1024 * 1024),
    );
    assert_eq!((status, code(&body)), (413, "VOD_TOO_LARGE"));
}

// ------------------------------------------------------------------- expiry

#[test]
fn expire_makes_get_parts_and_complete_410_and_frees_the_reservation() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap();
    api.expire_all();
    for (method, path) in [
        ("GET", format!("/v1/uploads/{id}")),
        ("POST", format!("/v1/uploads/{id}/parts")),
        ("POST", format!("/v1/uploads/{id}/complete")),
    ] {
        let (status, body) = call(
            &mut api,
            method,
            &path,
            json!({ "partNumbers": [1], "parts": [] }),
        );
        assert_eq!(
            (status, code(&body)),
            (410, "UPLOAD_EXPIRED"),
            "{method} {path}"
        );
    }
    let (_, me) = call(&mut api, "GET", "/v1/me", Value::Null);
    assert_eq!(me["usage"]["reservedBytes"], 0);
    // Starting again is a new VOD under the same clientVodId.
    let again = created(&mut api, "a", 1000);
    assert_ne!(again["uploadId"], up["uploadId"]);
    assert_ne!(again["vodId"], up["vodId"]);
}

#[test]
fn an_upload_past_its_idle_expiry_is_expired_by_the_clock() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap();
    let later = NOW + 48 * HOUR;
    let (status, body) = call_at(
        &mut api,
        later - 1,
        "GET",
        &format!("/v1/uploads/{id}"),
        Value::Null,
    );
    assert_eq!(status, 200, "{body}");
    let (status, body) = call_at(
        &mut api,
        later,
        "GET",
        &format!("/v1/uploads/{id}"),
        Value::Null,
    );
    assert_eq!((status, code(&body)), (410, "UPLOAD_EXPIRED"));
    let (status, _) = call_at(
        &mut api,
        later,
        "POST",
        "/v1/uploads",
        create_body("a", 1000),
    );
    assert_eq!(status, 201);
}

// -------------------------------------------------------------------- upload

#[test]
fn a_whole_upload_goes_ready_and_every_later_call_says_so() {
    let mut api = FakeApi::new(7);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap().to_string();
    let count = up["partCount"].as_u64().unwrap();

    let numbers: Vec<u64> = (1..=count).collect();
    let (status, urls) = call(
        &mut api,
        "POST",
        &format!("/v1/uploads/{id}/parts"),
        json!({ "partNumbers": numbers }),
    );
    assert_eq!(status, 200);
    assert_eq!(
        urls["urls"][0]["url"],
        format!("http://127.0.0.1:7/store/{id}/1")
    );
    assert_eq!(urls["expiresAt"], NOW + HOUR);

    let parts = send_all(&mut api, &up, 1000);
    let (_, got) = call(&mut api, "GET", &format!("/v1/uploads/{id}"), Value::Null);
    assert_eq!(got["parts"].as_array().unwrap().len(), count as usize);

    let (status, done) = call(
        &mut api,
        "POST",
        &format!("/v1/uploads/{id}/complete"),
        json!({ "parts": parts }),
    );
    assert_eq!(status, 200, "{done}");
    assert_eq!(
        (done["status"].as_str(), done["verification"].as_str()),
        (Some("ready"), Some("pending"))
    );
    assert_eq!(done["sizeBytes"], 1000);
    assert_eq!(done["readyAt"], NOW);
    let (status, again) = call(
        &mut api,
        "POST",
        &format!("/v1/uploads/{id}/complete"),
        json!({ "parts": parts }),
    );
    assert_eq!((status, &again), (200, &done));

    let (status, got) = call(&mut api, "GET", &format!("/v1/uploads/{id}"), Value::Null);
    assert_eq!(
        (
            status,
            got["status"].as_str(),
            got["parts"].as_array().map(Vec::len)
        ),
        (200, Some("ready"), Some(0))
    );
    let (status, body) = call(
        &mut api,
        "POST",
        &format!("/v1/uploads/{id}/parts"),
        json!({ "partNumbers": [1] }),
    );
    assert_eq!((status, code(&body)), (403, "FORBIDDEN"));
    let (status, body) = call(
        &mut api,
        "DELETE",
        &format!("/v1/uploads/{id}"),
        Value::Null,
    );
    assert_eq!((status, code(&body)), (403, "FORBIDDEN"));
    let (status, repeat) = call(&mut api, "POST", "/v1/uploads", create_body("a", 1000));
    assert_eq!((status, repeat["status"].as_str()), (200, Some("ready")));
}

#[test]
fn part_numbers_are_checked() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap();
    let count = up["partCount"].as_u64().unwrap();
    for numbers in [
        json!([]),
        json!([0]),
        json!([count + 1]),
        json!([1, 1]),
        json!(["1"]),
        json!([1.5]),
        json!(1),
    ] {
        let (status, body) = call(
            &mut api,
            "POST",
            &format!("/v1/uploads/{id}/parts"),
            json!({ "partNumbers": numbers }),
        );
        assert_eq!((status, code(&body)), (400, "VALIDATION"), "{numbers}");
    }
    let many: Vec<u32> = (1..=101).collect();
    let (status, _) = call(
        &mut api,
        "POST",
        &format!("/v1/uploads/{id}/parts"),
        json!({ "partNumbers": many }),
    );
    assert_eq!(status, 400);
}

#[test]
fn complete_with_a_wrong_etag_is_400_parts_and_the_upload_stays_usable() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap();
    let mut parts = send_all(&mut api, &up, 1000);
    parts[0]["etag"] = json!("\"00000000000000000000000000000000\"");
    let (status, body) = call(
        &mut api,
        "POST",
        &format!("/v1/uploads/{id}/complete"),
        json!({ "parts": parts }),
    );
    assert_eq!((status, code(&body)), (400, "VALIDATION"));
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("parts:")
    );
    let (status, _) = call(&mut api, "GET", &format!("/v1/uploads/{id}"), Value::Null);
    assert_eq!(status, 200);
    let (status, body) = call(
        &mut api,
        "POST",
        &format!("/v1/uploads/{id}/complete"),
        json!({ "parts": [] }),
    );
    assert_eq!(status, 400);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("parts:")
    );
}

#[test]
fn complete_with_the_wrong_total_is_422_and_the_attempt_has_failed() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap();
    let count = up["partCount"].as_u64().unwrap();
    let part_size = up["partSize"].as_u64().unwrap();
    // Every part one byte short.
    let mut parts = Vec::new();
    for n in 1..=count {
        let len = (part_size as usize).min(1000) - 1;
        let r = reply_of(put_part(&mut api, id, n as u32, &vec![1u8; len.max(1)]));
        parts.push(json!({ "partNumber": n, "etag": r.headers.iter().find(|(k, _)| k == "ETag").unwrap().1 }));
    }
    let (status, body) = call(
        &mut api,
        "POST",
        &format!("/v1/uploads/{id}/complete"),
        json!({ "parts": parts }),
    );
    assert_eq!((status, code(&body)), (422, "UPLOAD_MISMATCH"));
    let (status, body) = call(&mut api, "GET", &format!("/v1/uploads/{id}"), Value::Null);
    assert_eq!((status, code(&body)), (410, "UPLOAD_EXPIRED"));
}

#[test]
fn cancel_is_204_then_404_for_get_and_parts() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap();
    assert_eq!(
        call(
            &mut api,
            "DELETE",
            &format!("/v1/uploads/{id}"),
            Value::Null
        )
        .0,
        204
    );
    assert_eq!(
        call(
            &mut api,
            "DELETE",
            &format!("/v1/uploads/{id}"),
            Value::Null
        )
        .0,
        204
    );
    assert_eq!(
        call(&mut api, "GET", &format!("/v1/uploads/{id}"), Value::Null).0,
        404
    );
    assert_eq!(
        call(
            &mut api,
            "POST",
            &format!("/v1/uploads/{id}/parts"),
            json!({ "partNumbers": [1] })
        )
        .0,
        404
    );
    assert_eq!(
        call(&mut api, "GET", "/v1/uploads/nope", Value::Null).0,
        404
    );
    let (_, me) = call(&mut api, "GET", "/v1/me", Value::Null);
    assert_eq!(me["usage"]["reservedBytes"], 0);
}

// --------------------------------------------------------------------- store

#[test]
fn the_store_refuses_plainly_a_bad_md5_and_an_upload_that_is_not_live() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap().to_string();

    let mut bad = req("PUT", &format!("/store/{id}/1"), b"data", false);
    bad.headers.push(("Content-MD5".into(), "AAAA".into()));
    let r = reply_of(api.answer(&bad, NOW));
    assert_eq!(r.status, 400);
    assert!(!r.body.contains("requestId"), "the store has no envelope");
    assert_eq!(
        reply_of(api.answer(&req("PUT", &format!("/store/{id}/1"), b"data", false), NOW)).status,
        400
    );

    assert_eq!(reply_of(put_part(&mut api, "unknown", 1, b"x")).status, 404);
    assert_eq!(reply_of(put_part(&mut api, &id, 99, b"x")).status, 404);
    assert_eq!(reply_of(put_part(&mut api, &id, 1, b"x")).status, 200);
    api.expire_all();
    let r = reply_of(put_part(&mut api, &id, 1, b"x"));
    assert_eq!(r.status, 404);
    assert!(!r.body.contains("error"));
}

fn held_ticket(answer: Answer) -> u64 {
    match answer {
        Answer::Hold { ticket, .. } => ticket,
        Answer::Reply(r) => panic!("not held: {}", r.status),
    }
}

#[test]
fn stalling_a_part_holds_every_put_of_it_until_released() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap().to_string();
    api.stall(Some(2));
    assert_eq!(reply_of(put_part(&mut api, &id, 1, b"x")).status, 200);
    let first = held_ticket(put_part(&mut api, &id, 2, b"x"));
    let again = held_ticket(put_part(&mut api, &id, 2, b"x"));
    assert!(api.is_held(first) && api.is_held(again));
    let status = api.status();
    assert_eq!(status.held.len(), 2);
    assert_eq!(
        (status.held[0].part, status.held[0].upload_id.as_str()),
        (2, id.as_str())
    );
    assert_eq!(status.stall_part, Some(2));

    api.release();
    assert!(!api.is_held(first) && !api.is_held(again));
    assert_eq!(api.status().stall_part, None);
    assert_eq!(reply_of(put_part(&mut api, &id, 2, b"x")).status, 200);
}

#[test]
fn stalling_with_no_part_holds_the_next_put_only() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap().to_string();
    api.stall(None);
    assert!(api.status().stall_next);
    let ticket = held_ticket(put_part(&mut api, &id, 3, b"x"));
    assert_eq!(reply_of(put_part(&mut api, &id, 4, b"x")).status, 200);
    assert_eq!(api.status().held.len(), 1);
    api.release();
    assert!(!api.is_held(ticket));
}

#[test]
fn a_held_put_released_after_its_upload_expired_stores_nothing() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let id = up["uploadId"].as_str().unwrap().to_string();
    api.stall(Some(1));
    let held = put_part(&mut api, &id, 1, b"x");
    assert!(matches!(held, Answer::Hold { .. }));
    api.expire_all();
    api.release();
    let md5 = base64::engine::general_purpose::STANDARD.encode(Md5::digest(b"x"));
    let mut r = req("PUT", &format!("/store/{id}/1"), b"x", false);
    r.headers.push(("Content-MD5".into(), md5));
    assert_eq!(api.store_part(&r, &id, 1, NOW).status, 404);
    assert_eq!(api.status().uploads[0].parts_held, 0);
}

// ------------------------------------------------------------ review, listing

#[test]
fn review_data_is_204_for_a_live_vod_and_404_or_400_otherwise() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let vod = up["vodId"].as_str().unwrap();
    assert_eq!(
        call(
            &mut api,
            "PUT",
            &format!("/v1/vods/{vod}/review"),
            json!({ "schemaVersion": 1 })
        )
        .0,
        204
    );
    assert!(api.status().vods[0].has_review);
    assert_eq!(
        call(
            &mut api,
            "PUT",
            &format!("/v1/vods/{vod}/review"),
            json!([1])
        )
        .0,
        400
    );
    assert_eq!(
        call(&mut api, "PUT", "/v1/vods/nope/review", json!({})).0,
        404
    );
}

#[test]
fn the_skin_is_204_for_a_live_vod_and_404_or_400_otherwise() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "a", 1000);
    let path = format!("/v1/vods/{}/skin", up["vodId"].as_str().unwrap());
    for ok in [
        json!({ "skinId": 0 }),
        json!({ "skinId": 999 }),
        json!({ "skinId": null }),
    ] {
        assert_eq!(call(&mut api, "PUT", &path, ok.clone()).0, 204, "{ok}");
    }
    for bad in [
        json!({ "skinId": 1000 }),
        json!({ "skinId": -1 }),
        json!({ "skinId": "3" }),
        json!({ "skinId": 2.5 }),
        json!({}),
        json!([3]),
    ] {
        let (status, body) = call(&mut api, "PUT", &path, bad.clone());
        assert_eq!((status, code(&body)), (400, "VALIDATION"), "{bad}");
    }
    assert_eq!(
        call(
            &mut api,
            "PUT",
            "/v1/vods/nope/skin",
            json!({ "skinId": 3 })
        )
        .0,
        404
    );
}

#[test]
fn the_listing_pages_oldest_first_and_a_deleting_vod_is_listed_once() {
    let mut api = FakeApi::new(1);
    let mut vods = Vec::new();
    for n in 0..5 {
        vods.push(
            created(&mut api, &format!("c{n}"), 100)["vodId"]
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    let (status, page) = call(&mut api, "GET", "/v1/vods?limit=2", Value::Null);
    assert_eq!(status, 200);
    let ids: Vec<_> = page["vods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vods[..2]);
    let first = &page["vods"][0];
    assert_eq!(first["visibility"], "private");
    for key in [
        "id",
        "clientVodId",
        "status",
        "sizeBytes",
        "durationS",
        "recordedAt",
        "createdAt",
        "readyAt",
        "game",
        "review",
        "visibility",
    ] {
        assert!(first.get(key).is_some(), "{key}");
    }
    assert!(first["review"].is_null());
    let cursor = page["nextCursor"].as_str().unwrap().to_string();
    let (_, page) = call(
        &mut api,
        "GET",
        &format!("/v1/vods?limit=2&cursor={cursor}"),
        Value::Null,
    );
    assert_eq!(page["vods"][0]["id"], vods[2]);
    let (_, last) = call(
        &mut api,
        "GET",
        &format!(
            "/v1/vods?limit=10&cursor={}",
            page["nextCursor"].as_str().unwrap()
        ),
        Value::Null,
    );
    assert_eq!(last["vods"].as_array().unwrap().len(), 1);
    assert!(last["nextCursor"].is_null());

    for bad in [
        "/v1/vods?limit=0",
        "/v1/vods?limit=201",
        "/v1/vods?limit=x",
        "/v1/vods?cursor=zz",
    ] {
        assert_eq!(call(&mut api, "GET", bad, Value::Null).0, 400, "{bad}");
    }

    // Uploading is not deletable; a ready one is, and is listed `deleting` once.
    assert_eq!(
        call(
            &mut api,
            "DELETE",
            &format!("/v1/vods/{}", vods[0]),
            Value::Null
        )
        .0,
        403
    );
    api.expire_all();
    assert_eq!(
        call(
            &mut api,
            "DELETE",
            &format!("/v1/vods/{}", vods[0]),
            Value::Null
        )
        .0,
        204
    );
    assert_eq!(
        call(&mut api, "DELETE", "/v1/vods/nope", Value::Null).0,
        404
    );
    let (_, all) = call(&mut api, "GET", "/v1/vods?limit=200", Value::Null);
    assert_eq!(all["vods"][0]["status"], "deleting");
    let (_, all) = call(&mut api, "GET", "/v1/vods?limit=200", Value::Null);
    assert!(
        all["vods"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["id"] != vods[0].as_str())
    );
}

#[test]
fn an_unknown_route_is_404_in_the_envelope() {
    let mut api = FakeApi::new(1);
    for (m, p) in [
        ("GET", "/v1/nothing"),
        ("PATCH", "/v1/me"),
        ("GET", "/"),
        ("GET", "/v1/vods/"),
    ] {
        let (status, body) = call(&mut api, m, p, Value::Null);
        assert_eq!((status, code(&body)), (404, "NOT_FOUND"), "{m} {p}");
    }
}

#[test]
fn nothing_a_client_sends_panics_the_fake() {
    let mut api = FakeApi::new(1);
    let up = created(&mut api, "seed", 1000);
    let id = up["uploadId"].as_str().unwrap().to_string();
    let methods = ["GET", "POST", "PUT", "DELETE", "PATCH", "", "\u{1f600}"];
    let paths = [
        "/v1/me".to_string(),
        "/v1/uploads".to_string(),
        format!("/v1/uploads/{id}"),
        format!("/v1/uploads/{id}/parts"),
        format!("/v1/uploads/{id}/complete"),
        "/v1/vods?limit=-1&cursor=%%".to_string(),
        "/v1/vods/x/review".to_string(),
        format!("/store/{id}/0"),
        format!("/store/{id}/4294967296"),
        "/store/".to_string(),
        "/store//".to_string(),
        "//".to_string(),
        String::new(),
    ];
    let bodies: [&[u8]; 8] = [
        b"",
        b"{",
        b"null",
        b"[]",
        b"{\"partNumbers\":[1e999]}",
        b"{\"parts\":[{}]}",
        &[0xff, 0xfe],
        b"{\"sizeBytes\":1e999}",
    ];
    let mut seed = 12345u64;
    let mut next = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for _ in 0..3000 {
        let r = req(
            methods[next() % methods.len()],
            &paths[next() % paths.len()],
            bodies[next() % bodies.len()],
            next() % 4 != 0,
        );
        let _ = api.answer(&r, NOW + (next() % 1000) as i64);
        if next() % 50 == 0 {
            api.stall(if next() % 2 == 0 { None } else { Some(1) });
        }
        if next() % 80 == 0 {
            api.release();
        }
    }
}

// ------------------------------------------------------------------ listener

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap()
}

fn auth(b: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    b.header("Authorization", format!("Bearer {FAKE_TOKEN}"))
}

#[tokio::test]
async fn the_listener_is_on_loopback_and_answers() {
    let running = listen().unwrap();
    assert_eq!(running.addr.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
    let r = auth(client().get(format!("{}/v1/me", running.base())))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers().contains_key("x-request-id"));
    let r = client()
        .get(format!("{}/v1/me", running.base()))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    running.shut_down();
}

#[tokio::test]
async fn a_body_over_its_cap_is_answered_400_in_the_envelope() {
    let running = listen().unwrap();
    let big = vec![b'a'; 1024 * 1024 + 1];
    let r = auth(client().post(format!("{}/v1/uploads", running.base())))
        .body(big)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let body: Value = r.json().await.unwrap();
    assert_eq!(code(&body), "VALIDATION");
    running.shut_down();
}

#[tokio::test]
async fn a_garbled_request_is_dropped_and_the_listener_goes_on() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let running = listen().unwrap();
    for junk in [
        &b"\r\n\r\n"[..],
        b"GET\r\n\r\n",
        b"POST /v1/uploads HTTP/1.1\r\nContent-Length: abc\r\n\r\n",
        b"\xff\xfe",
    ] {
        let mut s = tokio::net::TcpStream::connect(running.addr).await.unwrap();
        s.write_all(junk).await.unwrap();
        s.shutdown().await.ok();
        let mut sink = Vec::new();
        let _ = s.read_to_end(&mut sink).await;
    }
    let r = auth(client().get(format!("{}/v1/me", running.base())))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    running.shut_down();
}

#[tokio::test]
async fn a_stalled_part_is_held_until_release_and_then_answered() {
    let running = listen().unwrap();
    let base = running.base();
    let c = client();
    let up: Value = auth(c.post(format!("{base}/v1/uploads")))
        .json(&create_body("a", 1000))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = up["uploadId"].as_str().unwrap().to_string();
    running.shared.api().stall(Some(1));

    let md5 = base64::engine::general_purpose::STANDARD.encode(Md5::digest(b"abc"));
    let put = {
        let (c, url) = (c.clone(), format!("{base}/store/{id}/1"));
        tokio::spawn(async move {
            c.put(url)
                .header("Content-MD5", md5)
                .body("abc")
                .send()
                .await
        })
    };
    while running.shared.api().status().held.is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!put.is_finished(), "answered while held");

    running.shared.release();
    let r = put.await.unwrap().unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers().get("etag").is_some());
    assert_eq!(running.shared.api().status().uploads[0].parts_held, 1);
    running.shut_down();
}

// ---------------------------------------------------------- whole lifecycle

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Env {
    ctx: Arc<Ctx>,
    slot: Slot,
    dir: PathBuf,
}

impl Drop for Env {
    fn drop(&mut self) {
        if let Some(running) = slot_lock(&self.slot).take() {
            running.shut_down();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/preflight")
}

/// A context with a temporary library and the real queue, which reads files
/// with the recorder's own reader.
fn env() -> Env {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("kage-fake-server-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let recorder: Arc<std::sync::Mutex<Box<dyn Recorder>>> =
        Arc::new(std::sync::Mutex::new(Box::new(StubRecorder::new())));
    let db = Arc::new(Db::open_temporary().unwrap());
    let supervisor =
        state_machine::Supervisor::new(Arc::clone(&recorder), dir.clone(), Arc::clone(&db));
    let ctx = Arc::new(Ctx::new(
        recorder,
        supervisor,
        db.clone(),
        dir.clone(),
        dir.join("art"),
        None,
    ));
    let report = Arc::new(Report::new(Arc::new(|_| {})));
    let timing = Timing {
        start_grace: Duration::from_millis(20),
        stop_grace: Duration::from_millis(300),
        ..Timing::default()
    };
    let (handle, task) = queue::spawn(
        db,
        Arc::clone(&ctx.cloud),
        Arc::new(OwnReader),
        dir.clone(),
        Arc::new(|| 1_700_000_000_000),
        timing,
        report,
        Arc::new(|| false),
        Arc::new(crate::cloud::audio::fake::FakeCopy::one_track()),
    );
    std::mem::forget(task);
    assert!(ctx.uploads.set(handle).is_ok());
    Env {
        ctx,
        slot: Slot::default(),
        dir,
    }
}

impl Env {
    fn recording(&self) -> i64 {
        let path = self.dir.join("good.mp4");
        std::fs::copy(fixtures().join("good.mp4"), &path).unwrap();
        self.ctx
            .db
            .insert_recording(&NewRecording {
                path: path.to_string_lossy().to_string(),
                started_at: 1_764_870_000_000,
                duration_s: Some(0.5),
                finished_at: Some(1),
                ..Default::default()
            })
            .unwrap()
    }

    fn phase(&self, phase: GameflowPhase) {
        self.ctx.uploads.get().unwrap().on_event(&Event::LcuPhase {
            phase: Some(phase),
            client_present: true,
        });
    }

    fn state(&self, id: i64) -> UploadState {
        self.ctx.db.upload_row(id).unwrap().unwrap().state
    }

    async fn until_state(&self, id: i64, want: UploadState) {
        let wait = async {
            while self.state(id) != want {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(30), wait)
            .await
            .is_err()
        {
            panic!("the row stayed {:?}, wanted {want:?}", self.state(id));
        }
    }

    fn fake(&self) -> FakeApiStatus {
        slot_lock(&self.slot)
            .as_ref()
            .unwrap()
            .shared
            .api()
            .status()
    }

    /// The saved preferences, less the display name the account caches on a
    /// link and empties on an unlink: that is the account's, not the fake's.
    fn prefs(&self) -> std::collections::HashMap<String, String> {
        let mut prefs = self.ctx.db.get_ui_prefs().unwrap();
        prefs.remove("cloud.display_name");
        prefs
    }
}

#[tokio::test]
async fn a_recording_uploads_to_the_fake_and_stop_puts_everything_back() {
    let env = env();
    let before = env.prefs();
    assert!(!before.contains_key(API_BASE_KEY));

    let started = start(&env.ctx, &env.slot).await.unwrap();
    let base = started.address.clone().unwrap();
    assert!(started.running && started.linked);
    assert_eq!(started.api_base.as_deref(), Some(base.as_str()));
    assert!(base.starts_with("http://127.0.0.1:"));
    assert!(started.previous_saved && started.previous_api_base.is_none());
    assert_eq!(env.ctx.cloud.link().unwrap().unwrap().api_base, base);
    assert!(
        start(&env.ctx, &env.slot)
            .await
            .unwrap_err()
            .contains("already running")
    );

    let id = env.recording();
    env.ctx.uploads.get().unwrap().enqueue(id).await.unwrap();
    env.phase(GameflowPhase::Lobby);
    env.until_state(id, UploadState::Done).await;
    let fake = env.fake();
    assert_eq!(fake.vods.len(), 1);
    assert_eq!(
        fake.vods[0].client_vod_id,
        env.ctx.db.upload_row(id).unwrap().unwrap().client_vod_id
    );

    let stopped = stop(&env.ctx, &env.slot).await.unwrap();
    assert!(!stopped.running && !stopped.linked && stopped.note.is_none());
    assert_eq!(env.prefs(), before);
    assert!(env.ctx.cloud.link().unwrap().is_none());
    assert!(slot_lock(&env.slot).is_none());
}

#[tokio::test]
async fn stop_puts_a_custom_address_back_and_start_refuses_while_linked() {
    let env = env();
    env.ctx
        .db
        .set_ui_pref(API_BASE_KEY, "https://api.example.test")
        .unwrap();

    env.ctx
        .cloud
        .link_for_test("https://api.example.test", "kgd_real_token");
    let err = start(&env.ctx, &env.slot).await.unwrap_err();
    assert!(err.contains("unlink"), "{err}");
    assert_eq!(
        env.prefs().get(API_BASE_KEY).map(String::as_str),
        Some("https://api.example.test")
    );
    assert!(!env.prefs().contains_key(PREVIOUS_KEY));
    env.ctx.cloud.unlink_for_test();

    start(&env.ctx, &env.slot).await.unwrap();
    stop(&env.ctx, &env.slot).await.unwrap();
    let prefs = env.prefs();
    assert_eq!(
        prefs.get(API_BASE_KEY).map(String::as_str),
        Some("https://api.example.test")
    );
    assert!(!prefs.contains_key(PREVIOUS_KEY) && !prefs.contains_key(ADDRESS_KEY));
}

/// What a restart leaves: the settings and a link, and no listener.
fn after_a_restart(env: &Env, previous: Value, link_to: Option<&str>) {
    let dead = "http://127.0.0.1:9";
    env.ctx.db.set_ui_pref(ADDRESS_KEY, dead).unwrap();
    env.ctx.db.set_ui_pref(API_BASE_KEY, dead).unwrap();
    env.ctx
        .db
        .set_ui_pref(PREVIOUS_KEY, &previous.to_string())
        .unwrap();
    if let Some(to) = link_to {
        env.ctx.cloud.link_for_test(to, "kgd_a_token");
    }
}

#[tokio::test]
async fn stop_after_a_restart_unlinks_the_fakes_link_and_restores_the_address() {
    let env = env();
    after_a_restart(
        &env,
        json!({ "previous": null }),
        Some("http://127.0.0.1:9"),
    );
    let before = status_of(&env.ctx, &env.slot, None).unwrap();
    assert!(before.points_at_dead_fake && !before.running);

    let stopped = stop(&env.ctx, &env.slot).await.unwrap();
    assert!(!stopped.linked && !stopped.points_at_dead_fake);
    assert!(env.prefs().is_empty(), "{:?}", env.prefs());
}

#[tokio::test]
async fn stop_never_unlinks_a_link_it_did_not_make() {
    let env = env();
    after_a_restart(
        &env,
        json!({ "previous": "https://api.example.test" }),
        Some("https://real.example.test"),
    );
    let stopped = stop(&env.ctx, &env.slot).await.unwrap();
    assert!(stopped.linked, "the real link is kept");
    assert_eq!(
        env.ctx.cloud.link().unwrap().unwrap().api_base,
        "https://real.example.test"
    );
    assert!(stopped.note.unwrap().contains("did not make it"));
    assert_eq!(
        env.prefs().get(API_BASE_KEY).map(String::as_str),
        Some("https://api.example.test")
    );
    assert!(!env.prefs().contains_key(PREVIOUS_KEY));
}

#[tokio::test]
async fn stop_leaves_an_address_that_no_longer_names_the_fake() {
    let env = env();
    after_a_restart(&env, json!({ "previous": null }), None);
    env.ctx
        .db
        .set_ui_pref(API_BASE_KEY, "https://mine.example.test")
        .unwrap();
    let stopped = stop(&env.ctx, &env.slot).await.unwrap();
    assert_eq!(
        env.prefs().get(API_BASE_KEY).map(String::as_str),
        Some("https://mine.example.test")
    );
    assert!(stopped.note.unwrap().contains("no longer names"));
    assert!(!env.prefs().contains_key(ADDRESS_KEY));
}

#[tokio::test]
async fn a_second_start_after_a_restart_keeps_the_address_saved_the_first_time() {
    let env = env();
    env.ctx
        .db
        .set_ui_pref(
            PREVIOUS_KEY,
            &json!({ "previous": "https://api.example.test" }).to_string(),
        )
        .unwrap();
    env.ctx
        .db
        .set_ui_pref(API_BASE_KEY, "http://127.0.0.1:9")
        .unwrap();
    start(&env.ctx, &env.slot).await.unwrap();
    stop(&env.ctx, &env.slot).await.unwrap();
    assert_eq!(
        env.prefs().get(API_BASE_KEY).map(String::as_str),
        Some("https://api.example.test")
    );
}

#[tokio::test]
async fn the_knobs_need_a_running_fake() {
    let env = env();
    let err = with_fake(&env.ctx, &env.slot, |s| s.api().expire_all())
        .err()
        .unwrap();
    assert!(err.contains("no fake server is running"));
}

#[tokio::test]
async fn a_game_in_the_middle_of_an_upload_pauses_it_and_the_end_of_the_game_resumes_it() {
    let env = env();
    start(&env.ctx, &env.slot).await.unwrap();
    // Held at the first byte, so the upload is in flight when the game starts.
    with_fake(&env.ctx, &env.slot, |s| s.api().stall(Some(1))).unwrap();
    let id = env.recording();
    env.ctx.uploads.get().unwrap().enqueue(id).await.unwrap();
    env.phase(GameflowPhase::Lobby);
    while env.fake().held.is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(env.state(id), UploadState::Uploading);

    // What `dev_dispatch` publishes for a simulated phase.
    env.phase(GameflowPhase::ChampSelect);
    env.until_state(id, UploadState::Paused).await;

    with_fake(&env.ctx, &env.slot, Shared::release).unwrap();
    env.phase(GameflowPhase::EndOfGame);
    env.until_state(id, UploadState::Done).await;
    stop(&env.ctx, &env.slot).await.unwrap();
}

#[tokio::test]
async fn an_over_cap_store_put_is_refused_plainly_not_in_the_envelope() {
    let running = listen().unwrap();
    let big = vec![0u8; 32 * 1024 * 1024 + 1];
    let r = client()
        .put(format!("{}/store/x/1", running.base()))
        .body(big)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    assert!(!r.text().await.unwrap().contains("requestId"));
    running.shut_down();
}

#[tokio::test]
async fn a_held_put_whose_client_went_away_is_forgotten() {
    use tokio::io::AsyncWriteExt;
    let running = listen().unwrap();
    let base = running.base();
    let up: Value = auth(client().post(format!("{base}/v1/uploads")))
        .json(&create_body("a", 1000))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = up["uploadId"].as_str().unwrap().to_string();
    running.shared.api().stall(Some(1));

    let md5 = base64::engine::general_purpose::STANDARD.encode(Md5::digest(b"abc"));
    let mut s = tokio::net::TcpStream::connect(running.addr).await.unwrap();
    let head =
        format!("PUT /store/{id}/1 HTTP/1.1\r\nContent-Length: 3\r\nContent-MD5: {md5}\r\n\r\nabc");
    s.write_all(head.as_bytes()).await.unwrap();
    while running.shared.api().status().held.is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    drop(s);
    let wait = async {
        while !running.shared.api().status().held.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the hold was never forgotten");
    running.shut_down();
}

// ------------------------------------------------------------ linking by code

async fn until_link(env: &Env, want: fn(&LinkState) -> bool) -> LinkState {
    let wait = async {
        loop {
            let state = env.ctx.cloud.link_status();
            if want(&state) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .unwrap_or_else(|_| panic!("the link stayed {:?}", env.ctx.cloud.link_status()))
}

fn act(env: &Env, action: &str) {
    slot_lock(&env.slot)
        .as_ref()
        .unwrap()
        .shared
        .api()
        .link_code(action)
        .unwrap();
}

#[tokio::test]
async fn a_code_links_from_start_to_finish_and_the_queue_is_told() {
    let env = env();
    let before = env.prefs();
    start(&env.ctx, &env.slot).await.unwrap();
    crate::core::cloud_unlink(&env.ctx).await.unwrap();

    let waiting = crate::core::cloud_link_start(&env.ctx).await.unwrap();
    let LinkState::Waiting {
        user_code, address, ..
    } = waiting
    else {
        panic!("{waiting:?}");
    };
    // The fake's address passes the rule only where loopback may be opened.
    let address = address.expect("a devtools build opens the fake's page");
    assert!(address.ends_with(&format!("/link?code={user_code}")));
    let page = reqwest::get(&address).await.unwrap();
    assert_eq!(page.status(), 200);

    act(&env, "approve");
    until_link(&env, |s| *s == LinkState::Linked).await;
    assert!(env.ctx.cloud.link().unwrap().is_some());
    let uploads = env.ctx.uploads.get().unwrap();
    let told = async {
        while uploads.cached_account().await.unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), told)
        .await
        .expect("the queue was not told of the link");

    let stopped = stop(&env.ctx, &env.slot).await.unwrap();
    assert!(!stopped.linked && stopped.note.is_none());
    assert_eq!(env.prefs(), before);
}

#[tokio::test]
async fn a_refused_and_an_expired_code_link_nothing() {
    let env = env();
    start(&env.ctx, &env.slot).await.unwrap();
    crate::core::cloud_unlink(&env.ctx).await.unwrap();
    for (action, ending) in [
        ("refuse", LinkState::TooManyDevices),
        ("expire", LinkState::Expired { early: true }),
    ] {
        crate::core::cloud_link_start(&env.ctx).await.unwrap();
        act(&env, action);
        until_link(&env, |s| !matches!(s, LinkState::Waiting { .. })).await;
        assert_eq!(env.ctx.cloud.link_status(), ending, "{action}");
        assert!(env.ctx.cloud.link().unwrap().is_none());
    }
    stop(&env.ctx, &env.slot).await.unwrap();
}
