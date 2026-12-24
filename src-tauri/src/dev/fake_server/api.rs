//! The fake `kage-api` and object store as a plain state machine: a request
//! goes in, an answer comes out. No socket, no clock and no task, so every
//! route can be tested directly. The listener in `mod.rs` owns the I/O.
//!
//! Routes, codes and bodies are `docs/cloud.md`'s. The two device-code routes
//! and the link page take no token. Bytes are never kept: the
//! store records each part's ETag and size and forgets the rest.

use std::collections::BTreeMap;

use base64::Engine as _;
use md5::{Digest, Md5};
use serde::Serialize;
use serde_json::{Value, json};

use crate::cloud::fake_wire::{Reply, Req, reply};

/// The token the portal links with. Not a secret: the fake knows no other.
pub const FAKE_TOKEN: &str = "kgd_devtools_fake_server";

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
/// The figures `/v1/me` gives. Large enough for a real recording.
pub const QUOTA_BYTES: u64 = 50 * GIB;
pub const MAX_VOD_BYTES: u64 = 8 * GIB;
const MAX_PARTS: u64 = 10_000;
const PART_SIZE: u64 = 16 * MIB;
const MAX_CONCURRENT_PARTS: u64 = 4;
const IDLE_EXPIRY_MS: i64 = 48 * 3600 * 1000;
const URL_TTL_MS: i64 = 3600 * 1000;
const MAX_SAFE_INT: i64 = (1 << 53) - 1;
const CODE_LIFE_S: i64 = 600;
const POLL_INTERVAL_S: u64 = 5;

/// What a request is answered with.
pub enum Answer {
    Reply(Reply),
    /// A store `PUT` the stall holds. The listener waits until `is_held` says
    /// no, then asks `store_part`.
    Hold {
        ticket: u64,
        upload_id: String,
        part: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VodStatus {
    Uploading,
    Ready,
    Failed,
    Deleting,
}

impl VodStatus {
    fn text(self) -> &'static str {
        match self {
            VodStatus::Uploading => "uploading",
            VodStatus::Ready => "ready",
            VodStatus::Failed => "failed",
            VodStatus::Deleting => "deleting",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadState {
    Live,
    Ready,
    Expired,
    Cancelled,
}

struct Vod {
    id: String,
    seq: u64,
    client_vod_id: String,
    status: VodStatus,
    size_bytes: u64,
    duration_s: f64,
    recorded_at: i64,
    created_at: i64,
    ready_at: Option<i64>,
    game: Value,
    review_updated_at: Option<i64>,
    /// Who can open it. Every VOD starts private, as the real server's do.
    visibility: &'static str,
    /// A deleting VOD is listed once and then left out, so the sync path for a
    /// cloud copy that went away can be tried.
    listed_deleting: bool,
}

struct Upload {
    id: String,
    vod_id: String,
    part_size: u64,
    part_count: u32,
    expires_at: i64,
    state: UploadState,
    /// The ETag and size of each part the store holds. Never the bytes.
    parts: BTreeMap<u32, (String, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stall {
    Off,
    /// The next store `PUT` to arrive, once.
    Next,
    /// Every store `PUT` of this part, until released.
    Part(u32),
}

struct Held {
    ticket: u64,
    upload_id: String,
    part: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeState {
    Pending,
    Approved,
    /// The account is at its device limit: the next poll says so.
    Refused,
    /// Expired or used: the server says it knows no such code.
    Gone,
}

struct LinkCode {
    device_code: String,
    user_code: String,
    expires_at: i64,
    state: CodeState,
}

pub struct FakeApi {
    port: u16,
    codes: Vec<LinkCode>,
    revoked: bool,
    vods: Vec<Vod>,
    uploads: Vec<Upload>,
    quota_exceeded: bool,
    stall: Stall,
    held: Vec<Held>,
    next_ticket: u64,
    requests: u64,
}

// -------------------------------------------------------------------- status

#[derive(Debug, Serialize)]
pub struct UploadView {
    pub upload_id: String,
    pub vod_id: String,
    pub state: UploadState,
    pub parts_held: u32,
    pub part_count: u32,
    pub expires_at: i64,
}

#[derive(Debug, Serialize)]
pub struct VodView {
    pub vod_id: String,
    pub client_vod_id: String,
    pub status: VodStatus,
    pub size_bytes: u64,
    pub has_review: bool,
}

#[derive(Debug, Serialize)]
pub struct CodeView {
    pub user_code: String,
    pub state: CodeState,
}

#[derive(Debug, Serialize)]
pub struct HeldView {
    pub upload_id: String,
    pub part: u32,
}

/// The fake's own part of what the panel shows.
#[derive(Debug, Serialize)]
pub struct FakeApiStatus {
    pub quota_exceeded: bool,
    pub token_revoked: bool,
    /// The next store `PUT` will be held.
    pub stall_next: bool,
    /// Every store `PUT` of this part is held.
    pub stall_part: Option<u32>,
    pub uploads: Vec<UploadView>,
    pub vods: Vec<VodView>,
    pub held: Vec<HeldView>,
    pub codes: Vec<CodeView>,
}

// ------------------------------------------------------------------- helpers

/// A 26-character Crockford base32 identifier from 128 random bits.
fn mint_id() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut n = uuid::Uuid::new_v4().as_u128();
    let mut out = [b'0'; 26];
    for slot in out.iter_mut().rev() {
        *slot = ALPHABET[(n & 31) as usize];
        n >>= 5;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn json_reply(status: u16, body: &Value) -> Reply {
    reply(status, &body.to_string()).header("Content-Type", "application/json")
}

fn error(status: u16, code: &str, message: &str, rid: &str, extra: Value) -> Reply {
    let mut inner = json!({ "code": code, "message": message, "requestId": rid });
    if let (Some(inner), Some(extra)) = (inner.as_object_mut(), extra.as_object()) {
        for (k, v) in extra {
            inner.insert(k.clone(), v.clone());
        }
    }
    json_reply(status, &json!({ "error": inner }))
}

/// The answer to a body over its cap.
pub fn too_large_reply() -> Reply {
    error(
        400,
        "VALIDATION",
        "the request body is too large",
        "fake-req-oversize",
        Value::Null,
    )
    .header("X-Request-Id", "fake-req-oversize")
}

/// The store's own refusal: plain, not the API's envelope.
fn store_refusal(status: u16, text: &str) -> Reply {
    reply(status, text)
}

fn int_in(v: &Value, key: &str, min: i64, max: i64) -> Result<i64, String> {
    match v.get(key) {
        Some(n) if n.is_i64() || n.is_u64() => match n.as_i64() {
            Some(i) if (min..=max).contains(&i) => Ok(i),
            _ => Err(format!("{key} must be an integer from {min} to {max}")),
        },
        _ => Err(format!("{key} must be an integer")),
    }
}

fn positive_number(v: &Value, key: &str) -> Result<f64, String> {
    match v.get(key).and_then(Value::as_f64) {
        Some(f) if f.is_finite() && f > 0.0 => Ok(f),
        _ => Err(format!("{key} must be a number above 0")),
    }
}

fn text_up_to(v: &Value, key: &str, max: usize) -> Result<(), String> {
    match v.get(key).and_then(Value::as_str) {
        Some(s) if !s.is_empty() && s.chars().count() <= max => Ok(()),
        _ => Err(format!("{key} must be 1 to {max} characters")),
    }
}

fn client_vod_id_ok(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// What a create request must hold, one message for the first thing wrong.
fn check_create(body: &Value) -> Result<(u64, f64, i64), String> {
    if !body.is_object() {
        return Err("the body must be a JSON object".into());
    }
    match body.get("clientVodId").and_then(Value::as_str) {
        Some(s) if client_vod_id_ok(s) => {}
        _ => {
            return Err(
                "clientVodId must be 1 to 64 characters from A-Z, a-z, 0-9, _ and -".into(),
            );
        }
    }
    let size = int_in(body, "sizeBytes", 1, MAX_SAFE_INT)?;
    let duration = positive_number(body, "durationS")?;
    let recorded_at = int_in(body, "recordedAt", 0, MAX_SAFE_INT)?;
    if let Some(sha) = body.get("clientSha256") {
        let ok = sha.as_str().is_some_and(|s| {
            s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        if !ok {
            return Err("clientSha256 must be 64 lower-case hexadecimal digits".into());
        }
    }
    if body.get("game").is_some_and(|g| !g.is_object()) {
        return Err("game must be an object".into());
    }
    let video = body
        .get("video")
        .filter(|v| v.is_object())
        .ok_or("video is required")?;
    text_up_to(video, "codec", 32).map_err(|e| format!("video.{e}"))?;
    int_in(video, "width", 1, 16384).map_err(|e| format!("video.{e}"))?;
    int_in(video, "height", 1, 16384).map_err(|e| format!("video.{e}"))?;
    positive_number(video, "fps").map_err(|e| format!("video.{e}"))?;
    int_in(video, "bitrateKbps", 1, MAX_SAFE_INT).map_err(|e| format!("video.{e}"))?;
    let audio = body
        .get("audio")
        .and_then(Value::as_array)
        .ok_or("audio is required")?;
    if !(1..=8).contains(&audio.len()) {
        return Err("audio must have 1 to 8 tracks".into());
    }
    for (i, track) in audio.iter().enumerate() {
        let at = |e: String| format!("audio[{i}].{e}");
        int_in(track, "index", 0, MAX_SAFE_INT).map_err(at)?;
        text_up_to(track, "name", 100).map_err(at)?;
        text_up_to(track, "codec", 32).map_err(at)?;
        int_in(track, "bitrateKbps", 1, MAX_SAFE_INT).map_err(at)?;
    }
    Ok((size as u64, duration, recorded_at))
}

fn query_of(path: &str, key: &str) -> Option<String> {
    let query = path.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == key).then(|| v.to_string())
    })
}

fn etag_of(body: &[u8]) -> String {
    let digest = Md5::digest(body);
    let mut hex = String::with_capacity(34);
    hex.push('"');
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex.push('"');
    hex
}

impl FakeApi {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            codes: Vec::new(),
            revoked: false,
            vods: Vec::new(),
            uploads: Vec::new(),
            quota_exceeded: false,
            stall: Stall::Off,
            held: Vec::new(),
            next_ticket: 1,
            requests: 0,
        }
    }

    // ---------------------------------------------------------------- knobs

    /// `approve`, `refuse` or `expire` the newest code that is still waiting.
    pub fn link_code(&mut self, action: &str) -> Result<(), String> {
        let to = match action {
            "approve" => CodeState::Approved,
            "refuse" => CodeState::Refused,
            "expire" => CodeState::Gone,
            _ => return Err("the action is approve, refuse or expire".into()),
        };
        let code = self
            .codes
            .iter_mut()
            .rev()
            .find(|c| c.state == CodeState::Pending)
            .ok_or("no code is waiting: press Link this PC first")?;
        code.state = to;
        Ok(())
    }

    /// `Some(n)` holds every store `PUT` of part `n`, a re-sent one included,
    /// until `release`. `None` holds the next one to arrive, one only.
    pub fn stall(&mut self, part: Option<u32>) {
        self.stall = match part {
            Some(n) => Stall::Part(n),
            None => Stall::Next,
        };
    }

    /// Lets every held `PUT` go and clears the stall.
    pub fn release(&mut self) {
        self.stall = Stall::Off;
        self.held.clear();
    }

    /// Forgets a held `PUT` whose client went away.
    pub fn drop_held(&mut self, ticket: u64) {
        self.held.retain(|h| h.ticket != ticket);
    }

    /// Whether a held `PUT` is still held.
    pub fn is_held(&self, ticket: u64) -> bool {
        self.held.iter().any(|h| h.ticket == ticket)
    }

    /// Every live upload expires and its VOD fails, which releases its bytes.
    pub fn expire_all(&mut self) {
        for up in self
            .uploads
            .iter_mut()
            .filter(|u| u.state == UploadState::Live)
        {
            up.state = UploadState::Expired;
            if let Some(v) = self.vods.iter_mut().find(|v| v.id == up.vod_id) {
                v.status = VodStatus::Failed;
            }
        }
    }

    pub fn set_quota_exceeded(&mut self, on: bool) {
        self.quota_exceeded = on;
    }

    pub fn status(&self) -> FakeApiStatus {
        FakeApiStatus {
            codes: self
                .codes
                .iter()
                .map(|c| CodeView {
                    user_code: c.user_code.clone(),
                    state: c.state,
                })
                .collect(),
            quota_exceeded: self.quota_exceeded,
            token_revoked: self.revoked,
            stall_next: self.stall == Stall::Next,
            stall_part: match self.stall {
                Stall::Part(n) => Some(n),
                _ => None,
            },
            uploads: self
                .uploads
                .iter()
                .map(|u| UploadView {
                    upload_id: u.id.clone(),
                    vod_id: u.vod_id.clone(),
                    state: u.state,
                    parts_held: u.parts.len() as u32,
                    part_count: u.part_count,
                    expires_at: u.expires_at,
                })
                .collect(),
            vods: self
                .vods
                .iter()
                .map(|v| VodView {
                    vod_id: v.id.clone(),
                    client_vod_id: v.client_vod_id.clone(),
                    status: v.status,
                    size_bytes: v.size_bytes,
                    has_review: v.review_updated_at.is_some(),
                })
                .collect(),
            held: self
                .held
                .iter()
                .map(|h| HeldView {
                    upload_id: h.upload_id.clone(),
                    part: h.part,
                })
                .collect(),
        }
    }

    // ---------------------------------------------------------------- usage

    fn used_bytes(&self) -> u64 {
        self.vods
            .iter()
            .filter(|v| v.status == VodStatus::Ready)
            .map(|v| v.size_bytes)
            .sum()
    }

    fn reserved_bytes(&self) -> u64 {
        self.vods
            .iter()
            .filter(|v| v.status == VodStatus::Uploading)
            .map(|v| v.size_bytes)
            .sum()
    }

    fn expire_due(&mut self, now_ms: i64) {
        for up in self
            .uploads
            .iter_mut()
            .filter(|u| u.state == UploadState::Live && now_ms >= u.expires_at)
        {
            up.state = UploadState::Expired;
            if let Some(v) = self.vods.iter_mut().find(|v| v.id == up.vod_id) {
                v.status = VodStatus::Failed;
            }
        }
    }

    fn upload_index(&self, id: &str) -> Option<usize> {
        self.uploads.iter().position(|u| u.id == id)
    }

    // -------------------------------------------------------------- routing

    pub fn answer(&mut self, req: &Req, now_ms: i64) -> Answer {
        self.requests += 1;
        let rid = format!("fake-req-{:06}", self.requests);
        let (path, _) = req.path.split_once('?').unwrap_or((req.path.as_str(), ""));
        if let Some(rest) = path.strip_prefix("/store/") {
            self.expire_due(now_ms);
            return self.store(req, rest, now_ms);
        }
        self.expire_due(now_ms);
        let linking = match (req.method.as_str(), path) {
            ("POST", "/v1/device/code") => Some(self.device_code(req, now_ms, &rid)),
            ("POST", "/v1/device/token") => Some(self.device_token(req, now_ms, &rid)),
            ("GET", "/link") => Some(
                reply(
                    200,
                    "The fake server's link page. Approve the code in the dev portal.",
                )
                .header("Content-Type", "text/plain; charset=utf-8"),
            ),
            _ => None,
        };
        let reply = if let Some(reply) = linking {
            reply
        } else if self.authorised(req) {
            self.api(req, path, now_ms, &rid)
        } else {
            error(
                401,
                "UNAUTHORIZED",
                "missing or unknown token",
                &rid,
                Value::Null,
            )
        };
        Answer::Reply(reply.header("X-Request-Id", &rid))
    }

    fn authorised(&self, req: &Req) -> bool {
        let mut auth = req
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        let (Some((_, v)), None) = (auth.next(), auth.next()) else {
            return false;
        };
        !self.revoked && v.strip_prefix("Bearer ") == Some(FAKE_TOKEN)
    }

    fn api(&mut self, req: &Req, path: &str, now: i64, rid: &str) -> Reply {
        let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        match (req.method.as_str(), segs.as_slice()) {
            ("GET", ["v1", "me"]) => self.me(),
            ("DELETE", ["v1", "device"]) => {
                self.revoked = true;
                reply(204, "")
            }
            ("POST", ["v1", "uploads"]) => self.create(req, now, rid),
            ("GET", ["v1", "uploads", id]) => self.get_upload(id, rid),
            ("POST", ["v1", "uploads", id, "parts"]) => self.part_urls(req, id, now, rid),
            ("POST", ["v1", "uploads", id, "complete"]) => self.complete(req, id, now, rid),
            ("DELETE", ["v1", "uploads", id]) => self.cancel(id, rid),
            ("PUT", ["v1", "vods", id, "review"]) => self.review(req, id, now, rid),
            ("PUT", ["v1", "vods", id, "skin"]) => self.skin(req, id, rid),
            ("GET", ["v1", "vods"]) => self.list(req, rid),
            ("DELETE", ["v1", "vods", id]) => self.delete_vod(id, rid),
            _ => error(404, "NOT_FOUND", "no such route", rid, Value::Null),
        }
    }

    fn device_code(&mut self, req: &Req, now: i64, rid: &str) -> Reply {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let name_ok = body["deviceName"].as_str().is_some_and(|n| {
            (1..=64).contains(&n.chars().count()) && !n.chars().any(char::is_control)
        });
        let version_ok = body
            .get("appVersion")
            .is_none_or(|v| v.as_str().is_some_and(|v| v.chars().count() <= 32));
        if !name_ok || !version_ok {
            return error(400, "VALIDATION", "a field is not usable", rid, Value::Null);
        }
        let device_code = mint_id();
        let user_code = format!("FAKE-{}", &mint_id()[22..]);
        let uri = format!("http://127.0.0.1:{}/link?code={user_code}", self.port);
        self.codes.push(LinkCode {
            device_code: device_code.clone(),
            user_code: user_code.clone(),
            expires_at: now + CODE_LIFE_S * 1000,
            state: CodeState::Pending,
        });
        json_reply(
            200,
            &json!({
                "deviceCode": device_code, "userCode": user_code, "verificationUri": uri,
                "interval": POLL_INTERVAL_S, "expiresIn": CODE_LIFE_S,
            }),
        )
    }

    /// An approved or refused code is used up by the poll that says so. The
    /// fake has one token, which approval makes good again.
    fn device_token(&mut self, req: &Req, now: i64, rid: &str) -> Reply {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let Some(wanted) = body["deviceCode"].as_str() else {
            return error(
                400,
                "VALIDATION",
                "deviceCode is required",
                rid,
                Value::Null,
            );
        };
        let code = self
            .codes
            .iter_mut()
            .find(|c| c.device_code == wanted && now < c.expires_at);
        match code.map(|c| (c.state, c)) {
            Some((CodeState::Pending, _)) => error(
                428,
                "AUTHORIZATION_PENDING",
                "not approved yet",
                rid,
                Value::Null,
            ),
            Some((CodeState::Approved, code)) => {
                code.state = CodeState::Gone;
                self.revoked = false;
                json_reply(
                    200,
                    &json!({
                        "deviceToken": FAKE_TOKEN, "deviceId": "fake-device",
                        "user": { "id": "fake-user", "displayName": "Fake Kage",
                                  "homeRegion": "euw" },
                    }),
                )
            }
            Some((CodeState::Refused, code)) => {
                code.state = CodeState::Gone;
                error(403, "FORBIDDEN", "too many devices", rid, Value::Null)
            }
            _ => error(404, "NOT_FOUND", "no such code", rid, Value::Null),
        }
    }

    fn me(&self) -> Reply {
        let used = self.used_bytes();
        let reserved = self.reserved_bytes();
        // With the knob on the plan has no room left, so a sync sees none.
        let quota = if self.quota_exceeded {
            used + reserved
        } else {
            QUOTA_BYTES
        };
        json_reply(
            200,
            &json!({
                "user": { "id": "fake-user", "displayName": "Fake Kage", "homeRegion": "euw" },
                "device": { "id": "fake-device", "name": "Dev portal" },
                "plan": { "id": "fake", "status": "active", "quotaBytes": quota,
                          "maxVodBytes": MAX_VOD_BYTES, "retentionDays": null, "maxDevices": 3 },
                "usage": { "usedBytes": used, "reservedBytes": reserved,
                           "vodCount": self.vods.iter().filter(|v| v.status == VodStatus::Ready).count() },
                "limits": { "partSize": PART_SIZE, "maxParts": MAX_PARTS,
                            "maxConcurrentParts": MAX_CONCURRENT_PARTS, "partUrlTtlS": 3600,
                            "uploadIdleExpiryH": 48, "maxReviewBytes": 2 * MIB },
            }),
        )
        .header("Cache-Control", "no-store")
    }

    fn create_body(&self, vod: &Vod, up: &Upload) -> Value {
        json!({
            "vodId": vod.id, "uploadId": up.id, "status": vod.status.text(),
            "partSize": up.part_size, "partCount": up.part_count,
            "maxConcurrentParts": MAX_CONCURRENT_PARTS, "expiresAt": up.expires_at,
        })
    }

    fn create(&mut self, req: &Req, now: i64, rid: &str) -> Reply {
        let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
            return error(400, "VALIDATION", "the body is not JSON", rid, Value::Null);
        };
        let (size, duration, recorded_at) = match check_create(&body) {
            Ok(v) => v,
            Err(m) => return error(400, "VALIDATION", &m, rid, Value::Null),
        };
        let client_vod_id = body["clientVodId"].as_str().unwrap_or_default().to_string();

        let repeat = self.vods.iter().find(|v| {
            v.client_vod_id == client_vod_id
                && matches!(v.status, VodStatus::Uploading | VodStatus::Ready)
        });
        if let Some(vod) = repeat {
            if vod.size_bytes != size {
                return error(
                    400,
                    "VALIDATION",
                    "sizeBytes differs from the upload already made",
                    rid,
                    Value::Null,
                );
            }
            let up = self
                .uploads
                .iter()
                .rev()
                .find(|u| u.vod_id == vod.id && u.state != UploadState::Cancelled);
            if let Some(up) = up {
                return json_reply(200, &self.create_body(vod, up));
            }
        }

        let part_size = PART_SIZE.min(size.div_ceil(8)).max(1);
        let part_count = size.div_ceil(part_size);
        if size > MAX_VOD_BYTES || part_count > MAX_PARTS {
            return error(
                413,
                "VOD_TOO_LARGE",
                "the recording is larger than the plan allows",
                rid,
                Value::Null,
            );
        }
        let (used, reserved) = (self.used_bytes(), self.reserved_bytes());
        if self.quota_exceeded || used + reserved + size > QUOTA_BYTES {
            let quota = if self.quota_exceeded {
                used + reserved
            } else {
                QUOTA_BYTES
            };
            return error(
                409,
                "QUOTA_EXCEEDED",
                "this upload does not fit in the plan's quota",
                rid,
                json!({ "quotaBytes": quota, "usedBytes": used, "reservedBytes": reserved, "neededBytes": size }),
            );
        }

        let vod = Vod {
            id: mint_id(),
            seq: self.vods.last().map_or(1, |v| v.seq + 1),
            client_vod_id,
            status: VodStatus::Uploading,
            size_bytes: size,
            duration_s: duration,
            recorded_at,
            created_at: now,
            ready_at: None,
            game: body.get("game").cloned().unwrap_or(Value::Null),
            review_updated_at: None,
            visibility: "private",
            listed_deleting: false,
        };
        let up = Upload {
            id: mint_id(),
            vod_id: vod.id.clone(),
            part_size,
            part_count: part_count as u32,
            expires_at: now + IDLE_EXPIRY_MS,
            state: UploadState::Live,
            parts: BTreeMap::new(),
        };
        let out = json_reply(201, &self.create_body(&vod, &up));
        self.vods.push(vod);
        self.uploads.push(up);
        out
    }

    /// The refusal for an upload that is not live, or `None` for one that is.
    fn not_live(&self, i: Option<usize>, rid: &str, ready_is_forbidden: bool) -> Option<Reply> {
        let Some(i) = i else {
            return Some(error(404, "NOT_FOUND", "no such upload", rid, Value::Null));
        };
        match self.uploads[i].state {
            UploadState::Live => None,
            UploadState::Cancelled => {
                Some(error(404, "NOT_FOUND", "no such upload", rid, Value::Null))
            }
            UploadState::Expired => Some(error(
                410,
                "UPLOAD_EXPIRED",
                "the upload has expired",
                rid,
                Value::Null,
            )),
            UploadState::Ready if ready_is_forbidden => Some(error(
                403,
                "FORBIDDEN",
                "the upload has finished",
                rid,
                Value::Null,
            )),
            UploadState::Ready => None,
        }
    }

    fn get_upload(&self, id: &str, rid: &str) -> Reply {
        let i = self.upload_index(id);
        if let Some(refusal) = self.not_live(i, rid, false) {
            return refusal;
        }
        let up = &self.uploads[i.unwrap_or_default()];
        let ready = up.state == UploadState::Ready;
        let parts: Vec<Value> = if ready {
            Vec::new()
        } else {
            up.parts
                .iter()
                .map(
                    |(n, (etag, size))| json!({ "partNumber": n, "etag": etag, "sizeBytes": size }),
                )
                .collect()
        };
        json_reply(
            200,
            &json!({
                "uploadId": up.id, "vodId": up.vod_id, "status": if ready { "ready" } else { "uploading" },
                "partSize": up.part_size, "partCount": up.part_count, "expiresAt": up.expires_at,
                "parts": parts,
            }),
        )
    }

    fn part_urls(&mut self, req: &Req, id: &str, now: i64, rid: &str) -> Reply {
        let i = self.upload_index(id);
        if let Some(refusal) = self.not_live(i, rid, true) {
            return refusal;
        }
        let Some(i) = i else {
            return error(404, "NOT_FOUND", "no such upload", rid, Value::Null);
        };
        let bad = |m: &str| error(400, "VALIDATION", m, rid, Value::Null);
        let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
            return bad("the body is not JSON");
        };
        let Some(list) = body.get("partNumbers").and_then(Value::as_array) else {
            return bad("partNumbers must be an array");
        };
        if !(1..=100).contains(&list.len()) {
            return bad("partNumbers must hold 1 to 100 numbers");
        }
        let count = i64::from(self.uploads[i].part_count);
        let mut numbers = Vec::new();
        for n in list {
            match n.as_i64().filter(|_| n.is_i64() || n.is_u64()) {
                Some(n) if (1..=count).contains(&n) && !numbers.contains(&n) => numbers.push(n),
                _ => return bad("partNumbers must be distinct integers from 1 to partCount"),
            }
        }
        self.uploads[i].expires_at = now + IDLE_EXPIRY_MS;
        let urls: Vec<Value> = numbers
            .iter()
            .map(|n| json!({ "partNumber": n, "url": format!("http://127.0.0.1:{}/store/{id}/{n}", self.port) }))
            .collect();
        json_reply(200, &json!({ "urls": urls, "expiresAt": now + URL_TTL_MS }))
            .header("Cache-Control", "no-store")
    }

    fn complete_body(&self, up: &Upload) -> Value {
        let vod = self.vods.iter().find(|v| v.id == up.vod_id);
        json!({
            "vodId": up.vod_id, "status": "ready", "verification": "pending",
            "sizeBytes": vod.map_or(0, |v| v.size_bytes), "readyAt": vod.and_then(|v| v.ready_at),
        })
    }

    fn complete(&mut self, req: &Req, id: &str, now: i64, rid: &str) -> Reply {
        let i = self.upload_index(id);
        if let Some(refusal) = self.not_live(i, rid, false) {
            return refusal;
        }
        let Some(i) = i else {
            return error(404, "NOT_FOUND", "no such upload", rid, Value::Null);
        };
        if self.uploads[i].state == UploadState::Ready {
            return json_reply(200, &self.complete_body(&self.uploads[i]));
        }
        let parts_wrong =
            |m: &str| error(400, "VALIDATION", &format!("parts: {m}"), rid, Value::Null);
        let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
            return error(400, "VALIDATION", "the body is not JSON", rid, Value::Null);
        };
        let Some(sent) = body.get("parts").and_then(Value::as_array) else {
            return parts_wrong("parts must be an array");
        };
        // A complete the store refuses counts as activity.
        self.uploads[i].expires_at = now + IDLE_EXPIRY_MS;
        let up = &self.uploads[i];
        if sent.len() != up.part_count as usize {
            return parts_wrong("every part from 1 to partCount must be listed");
        }
        for (k, entry) in sent.iter().enumerate() {
            let number = (k + 1) as u32;
            let n = entry.get("partNumber").and_then(Value::as_u64);
            let etag = entry.get("etag").and_then(Value::as_str);
            if n != Some(u64::from(number)) {
                return parts_wrong("part numbers must run from 1 in ascending order");
            }
            match up.parts.get(&number) {
                Some((held, _)) if Some(held.as_str()) == etag => {}
                _ => return parts_wrong(&format!("part {number} is missing or its ETag is wrong")),
            }
        }
        let total: u64 = up.parts.values().map(|(_, size)| *size).sum();
        let declared = self
            .vods
            .iter()
            .find(|v| v.id == up.vod_id)
            .map_or(0, |v| v.size_bytes);
        if total != declared {
            let vod_id = up.vod_id.clone();
            self.uploads[i].state = UploadState::Expired;
            if let Some(v) = self.vods.iter_mut().find(|v| v.id == vod_id) {
                v.status = VodStatus::Failed;
            }
            return error(
                422,
                "UPLOAD_MISMATCH",
                "the object is not the declared size",
                rid,
                Value::Null,
            );
        }
        self.uploads[i].state = UploadState::Ready;
        let vod_id = self.uploads[i].vod_id.clone();
        if let Some(v) = self.vods.iter_mut().find(|v| v.id == vod_id) {
            v.status = VodStatus::Ready;
            v.ready_at = Some(now);
        }
        json_reply(200, &self.complete_body(&self.uploads[i]))
    }

    fn cancel(&mut self, id: &str, rid: &str) -> Reply {
        let Some(i) = self.upload_index(id) else {
            return error(404, "NOT_FOUND", "no such upload", rid, Value::Null);
        };
        if self.uploads[i].state == UploadState::Ready {
            return error(
                403,
                "FORBIDDEN",
                "the upload has finished",
                rid,
                Value::Null,
            );
        }
        if self.uploads[i].state == UploadState::Live {
            let vod_id = self.uploads[i].vod_id.clone();
            if let Some(v) = self.vods.iter_mut().find(|v| v.id == vod_id) {
                v.status = VodStatus::Failed;
            }
        }
        self.uploads[i].state = UploadState::Cancelled;
        reply(204, "")
    }

    fn review(&mut self, req: &Req, id: &str, now: i64, rid: &str) -> Reply {
        match serde_json::from_slice::<Value>(&req.body) {
            Ok(v) if v.is_object() => {}
            _ => {
                return error(
                    400,
                    "VALIDATION",
                    "the review data must be a JSON object",
                    rid,
                    Value::Null,
                );
            }
        }
        match self.vods.iter_mut().find(|v| v.id == id) {
            Some(v) if matches!(v.status, VodStatus::Uploading | VodStatus::Ready) => {
                v.review_updated_at = Some(now);
                reply(204, "")
            }
            _ => error(404, "NOT_FOUND", "no such VOD", rid, Value::Null),
        }
    }

    /// The skin for a VOD's cover. The body is `{"skinId": 0 to 999 | null}`;
    /// nothing else is kept, because the fake draws no cover.
    fn skin(&mut self, req: &Req, id: &str, rid: &str) -> Reply {
        let valid = match serde_json::from_slice::<Value>(&req.body) {
            Ok(Value::Object(body)) => match body.get("skinId") {
                Some(Value::Null) => true,
                Some(n) => n.as_i64().is_some_and(|n| (0..=999).contains(&n)),
                None => false,
            },
            _ => false,
        };
        if !valid {
            return error(
                400,
                "VALIDATION",
                "skinId must be an integer from 0 to 999, or null",
                rid,
                Value::Null,
            );
        }
        match self.vods.iter().find(|v| v.id == id) {
            Some(v) if matches!(v.status, VodStatus::Uploading | VodStatus::Ready) => {
                reply(204, "")
            }
            _ => error(404, "NOT_FOUND", "no such VOD", rid, Value::Null),
        }
    }

    fn list(&mut self, req: &Req, rid: &str) -> Reply {
        let bad = |m: &str| error(400, "VALIDATION", m, rid, Value::Null);
        let limit = match query_of(&req.path, "limit") {
            None => 50,
            Some(s) => match s.parse::<usize>() {
                Ok(n) if (1..=200).contains(&n) => n,
                _ => return bad("limit must be an integer from 1 to 200"),
            },
        };
        let after = match query_of(&req.path, "cursor") {
            None => 0,
            Some(c) => match c.strip_prefix('c').and_then(|n| n.parse::<u64>().ok()) {
                Some(n) => n,
                None => return bad("the cursor is not one this server handed out"),
            },
        };
        let mut page = Vec::new();
        let mut next = None;
        let mut last_seq = 0;
        for v in self
            .vods
            .iter_mut()
            .filter(|v| v.seq > after && !(v.status == VodStatus::Deleting && v.listed_deleting))
        {
            if page.len() == limit {
                next = Some(format!("c{last_seq}"));
                break;
            }
            if v.status == VodStatus::Deleting {
                v.listed_deleting = true;
            }
            last_seq = v.seq;
            page.push(json!({
                "id": v.id, "clientVodId": v.client_vod_id, "status": v.status.text(),
                "sizeBytes": v.size_bytes, "durationS": v.duration_s, "recordedAt": v.recorded_at,
                "createdAt": v.created_at, "readyAt": v.ready_at, "game": v.game,
                "review": v.review_updated_at.map_or(Value::Null, |t| json!({ "updatedAt": t })),
                "visibility": v.visibility,
            }));
        }
        json_reply(200, &json!({ "vods": page, "nextCursor": next }))
            .header("Cache-Control", "no-store")
    }

    fn delete_vod(&mut self, id: &str, rid: &str) -> Reply {
        match self.vods.iter_mut().find(|v| v.id == id) {
            None => error(404, "NOT_FOUND", "no such VOD", rid, Value::Null),
            Some(v) if v.status == VodStatus::Uploading => error(
                403,
                "FORBIDDEN",
                "the VOD is still uploading: cancel the upload",
                rid,
                Value::Null,
            ),
            Some(v) => {
                v.status = VodStatus::Deleting;
                reply(204, "")
            }
        }
    }

    // ---------------------------------------------------------------- store

    /// `PUT /store/<uploadId>/<n>`: validates, then holds or stores.
    fn store(&mut self, req: &Req, rest: &str, now: i64) -> Answer {
        let mut it = rest.split('?').next().unwrap_or("").split('/');
        let (Some(upload_id), Some(n), None) = (it.next(), it.next(), it.next()) else {
            return Answer::Reply(store_refusal(404, "no such object"));
        };
        let Some(part) = n.parse::<u32>().ok().filter(|n| *n >= 1) else {
            return Answer::Reply(store_refusal(404, "no such object"));
        };
        if req.method != "PUT" {
            return Answer::Reply(store_refusal(405, "only PUT"));
        }
        if let Some(refusal) = self.store_check(req, upload_id, part) {
            return Answer::Reply(refusal);
        }
        let held = match self.stall {
            Stall::Next => {
                self.stall = Stall::Off;
                true
            }
            Stall::Part(p) => p == part,
            Stall::Off => false,
        };
        if held {
            let ticket = self.next_ticket;
            self.next_ticket += 1;
            self.held.push(Held {
                ticket,
                upload_id: upload_id.to_string(),
                part,
            });
            return Answer::Hold {
                ticket,
                upload_id: upload_id.to_string(),
                part,
            };
        }
        Answer::Reply(self.store_part(req, upload_id, part, now))
    }

    /// The store's refusal of a part, or `None` for one it takes.
    fn store_check(&self, req: &Req, upload_id: &str, part: u32) -> Option<Reply> {
        let live = self
            .upload_index(upload_id)
            .map(|i| &self.uploads[i])
            .filter(|u| u.state == UploadState::Live && (1..=u.part_count).contains(&part));
        if live.is_none() {
            return Some(store_refusal(404, "no such object"));
        }
        let md5 = base64::engine::general_purpose::STANDARD.encode(Md5::digest(&req.body));
        if req.header("content-md5") != Some(md5.as_str()) {
            return Some(store_refusal(
                400,
                "the Content-MD5 does not match the body",
            ));
        }
        None
    }

    /// Records a part and answers with its ETag. Checked again here, because a
    /// held `PUT` may find its upload expired when it is let go.
    pub fn store_part(&mut self, req: &Req, upload_id: &str, part: u32, now: i64) -> Reply {
        self.expire_due(now);
        if let Some(refusal) = self.store_check(req, upload_id, part) {
            return refusal;
        }
        let etag = etag_of(&req.body);
        if let Some(i) = self.upload_index(upload_id) {
            self.uploads[i]
                .parts
                .insert(part, (etag.clone(), req.body.len() as u64));
        }
        reply(200, "").header("ETag", &etag)
    }
}
