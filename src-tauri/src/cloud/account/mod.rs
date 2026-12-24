//! The device account: which Kage account this PC uploads to.
//!
//! The daemon owns it, because an upload outlives the window. What it holds is
//! one thing, the device token, which the server mints for a code a person
//! approves on the site ([`code`]; a devtools build may also paste one). The
//! token lives in a [`TokenStore`] (Windows Credential Manager in a shipped build,
//! memory in a test) and nowhere else: not in SQLite, not in a log, not in an
//! event or a command result, and not in an error message.
//!
//! ## The account key
//!
//! An [`AccountKey`] is the stored link's address and the `user.id` of a
//! `GET /v1/me` answer read under that link. The user is held in memory only,
//! with the link it was read under, and [`Account::linked_key`] answers only
//! while the stored link is still that one. [`owner`] is the pure decision of
//! whose a row is. The token is never part of a key.
//!
//! ## Three operations and one rule
//!
//! - [`Account::link_with_token`] and a code link ([`Account::link_start`])
//!   both check a candidate against `GET /v1/me` and store it only if the
//!   server accepts it as a device token.
//! - [`Account::unlink`] revokes the token with `DELETE /v1/device`, then
//!   deletes it locally whatever the server said.
//! - [`Account::status`] says whether this PC is linked, and who to.
//! - A `401` from any call made through [`Account::send`] means the server no
//!   longer knows the token. The account is then unlinked, once.
//!
//! ## Two layers, and which lock guards what
//!
//! `send_raw` builds and sends a request and has no other effect. `send` is
//! `send_raw` plus the `401` rule. Link and unlink hold `gate` (so two of them
//! cannot interleave) and use `send_raw`, because the `401` rule takes
//! `store_lock`, and a function that took a lock its caller already held would
//! never return. `store_lock` is the only lock around the store's
//! compare-and-delete; `gate` is never taken by `send`. The code attempt's
//! lock is taken after `store_lock`, never before it, and neither is held
//! across an `await`.
//!
//! ## The server address
//!
//! `cloud.api_base` is read on every call. A token is stored with the address
//! it was issued by and is sent nowhere else: if the setting has changed since,
//! every call but unlink refuses, and unlink revokes at the stored address.

pub mod code;
pub mod store;

#[cfg(target_os = "windows")]
pub mod credential_manager;

use super::pace::{self, Pace};
use crate::db::Db;
use crate::{info, warn};
use reqwest::Method;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{DeviceToken, MemoryStore, StoredLink, TokenStore};

/// `settings_kv` key: where `kage-api` is.
pub const API_BASE_KEY: &str = "cloud.api_base";
/// The production address, used when the setting is absent or unusable.
pub const DEFAULT_API_BASE: &str = "https://api.kagerec.gg";
/// `settings_kv` key: the display name the server last gave, for showing when
/// it cannot be asked. A cache, never an input: whether this PC is linked is
/// the store's answer alone.
pub const DISPLAY_NAME_KEY: &str = "cloud.display_name";

/// The longest address accepted. Credential Manager limits the user name field
/// it is stored in to 513 characters, and a save that fails after the server
/// has accepted the token is the worst place to find that out.
const MAX_API_BASE_CHARS: usize = 255;
const MAX_TOKEN_CHARS: usize = 512;
const TOKEN_PREFIX: &str = "kgd_";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

// ------------------------------------------------------------------ settings

/// The server address to use, from the saved preferences.
///
/// Absent or empty means the default. So does anything unusable, with a
/// warning: a wrong address must not stop the account from working, and the
/// token is pinned to the address it was linked against, so a fallback cannot
/// send it anywhere new.
pub fn api_base_from_prefs(prefs: &HashMap<String, String>) -> String {
    let raw = match prefs.get(API_BASE_KEY).map(|v| v.trim()) {
        Some(v) if !v.is_empty() => v,
        _ => return DEFAULT_API_BASE.to_string(),
    };
    match validate_api_base(raw) {
        Ok(base) => base,
        Err(why) => {
            warn!(
                "cloud",
                "{API_BASE_KEY} is not usable ({why}); using the default"
            );
            DEFAULT_API_BASE.to_string()
        }
    }
}

/// `https`, or `http` to this machine only; a host and optionally a port, and
/// nothing after it. Returns the address without a trailing slash.
fn validate_api_base(raw: &str) -> Result<String, &'static str> {
    if raw.chars().count() > MAX_API_BASE_CHARS {
        return Err("longer than 255 characters");
    }
    let url = reqwest::Url::parse(raw).map_err(|_| "not an address")?;
    match url.scheme() {
        "https" => {}
        "http" => {
            let loopback = matches!(
                url.host_str().map(str::to_ascii_lowercase).as_deref(),
                Some("localhost" | "127.0.0.1" | "[::1]")
            );
            if !loopback {
                return Err("http is allowed only to this machine");
            }
        }
        _ => return Err("not an http or https address"),
    }
    if url.host_str().is_none() {
        return Err("no host");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("has a user name or password in it");
    }
    if !matches!(url.path(), "" | "/") {
        return Err("has a path");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("has a query or fragment");
    }
    // A trailing slash is trimmed because the server answers one with a
    // redirect, and a redirect is not followed.
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// The address a new link is made against. Unlike `current_api_base`, an
/// unusable setting is refused here: falling back would send a token the
/// person meant for their own server to the default one.
fn api_base_for_link(db: &Db) -> Result<String, String> {
    let prefs = db
        .get_ui_prefs()
        .map_err(|e| format!("could not read {API_BASE_KEY}: {e}"))?;
    match prefs.get(API_BASE_KEY).map(|v| v.trim()) {
        Some(raw) if !raw.is_empty() => validate_api_base(raw).map_err(|why| {
            format!("{API_BASE_KEY} is not usable ({why}); correct it or clear it, then link")
        }),
        _ => Ok(DEFAULT_API_BASE.to_string()),
    }
}

/// Whether a signed URL may be sent a part: `https`, or `http` to this machine.
pub(crate) fn check_store_url(raw: &str) -> Result<(), &'static str> {
    let url = reqwest::Url::parse(raw).map_err(|_| "the store's address is not an address")?;
    match url.scheme() {
        "https" => Ok(()),
        "http"
            if matches!(
                url.host_str().map(str::to_ascii_lowercase).as_deref(),
                Some("localhost" | "127.0.0.1" | "[::1]")
            ) =>
        {
            Ok(())
        }
        _ => Err("the store's address is not https"),
    }
}

fn current_api_base(db: &Db) -> String {
    match db.get_ui_prefs() {
        Ok(prefs) => api_base_from_prefs(&prefs),
        Err(e) => {
            warn!(
                "cloud",
                "could not read {API_BASE_KEY}, using the default: {e}"
            );
            DEFAULT_API_BASE.to_string()
        }
    }
}

// --------------------------------------------------------------------- types

/// What the window and the dev portal are told. Never carries the token.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct CloudStatus {
    /// Whether a token is stored. Nothing else decides this.
    pub linked: bool,
    /// The server address in force.
    pub api_base: String,
    pub display_name: Option<String>,
    pub plan: Option<CloudPlan>,
    pub usage: Option<CloudUsage>,
    /// Why the server could not be asked, when it could not. The account is
    /// still linked then.
    pub error: Option<String>,
    /// Whether the user paused uploads (Pause all), from `cloud.paused`; kept
    /// until Resume all, also across a restart. Reported whether or not linked.
    pub uploads_paused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct CloudPlan {
    pub id: String,
    pub status: String,
    pub quota_bytes: i64,
    pub max_vod_bytes: i64,
    pub retention_days: Option<i64>,
    pub max_devices: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct CloudUsage {
    pub used_bytes: i64,
    pub reserved_bytes: i64,
    pub vod_count: i64,
}

impl CloudStatus {
    fn unlinked(api_base: String, uploads_paused: bool) -> Self {
        Self {
            linked: false,
            api_base,
            display_name: None,
            plan: None,
            usage: None,
            error: None,
            uploads_paused,
        }
    }
}

/// The stored Pause all, for a status; not paused, with a warning, when the
/// store cannot be read.
fn stored_pause(db: &Db) -> bool {
    db.get_uploads_paused().unwrap_or_else(|e| {
        warn!("cloud", "could not read the pause flag: {e}");
        false
    })
}

/// `GET /v1/me`, the parts this module reads. Unknown fields are ignored.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeWire {
    user: UserWire,
    plan: PlanWire,
    usage: UsageWire,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserWire {
    display_name: String,
    #[serde(default)]
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanWire {
    id: String,
    status: String,
    quota_bytes: i64,
    max_vod_bytes: i64,
    retention_days: Option<i64>,
    max_devices: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageWire {
    used_bytes: i64,
    reserved_bytes: i64,
    vod_count: i64,
}

/// The longest `plan.id` or `plan.status` kept. Both are the server's text and
/// reach the window, which interpolates them and never renders them as HTML.
const PLAN_TEXT_CHARS: usize = 64;
/// The longest display name kept.
const NAME_CHARS: usize = 200;

/// The display name, the plan and the usage of one `/v1/me` answer. The
/// server's text is scrubbed of `token` and shortened here, whichever path
/// reads the answer.
fn split_me(me: MeWire, token: &DeviceToken) -> (String, CloudPlan, CloudUsage) {
    (
        scrub(&me.user.display_name, token, NAME_CHARS),
        CloudPlan {
            id: scrub(&me.plan.id, token, PLAN_TEXT_CHARS),
            status: scrub(&me.plan.status, token, PLAN_TEXT_CHARS),
            quota_bytes: me.plan.quota_bytes,
            max_vod_bytes: me.plan.max_vod_bytes,
            retention_days: me.plan.retention_days,
            max_devices: me.plan.max_devices,
        },
        CloudUsage {
            used_bytes: me.usage.used_bytes,
            reserved_bytes: me.usage.reserved_bytes,
            vod_count: me.usage.vod_count,
        },
    )
}

/// The plan and usage of a `/v1/me` answer, for a caller that keeps them. It
/// only parses: nothing is cached or written, and the name is not returned.
pub(crate) fn plan_and_usage(body: &[u8], token: &DeviceToken) -> Option<(CloudPlan, CloudUsage)> {
    let me: MeWire = serde_json::from_slice(body).ok()?;
    let (_, plan, usage) = split_me(me, token);
    Some((plan, usage))
}

fn status_from_me(
    api_base: String,
    me: MeWire,
    token: &DeviceToken,
    uploads_paused: bool,
) -> CloudStatus {
    let (display_name, plan, usage) = split_me(me, token);
    CloudStatus {
        linked: true,
        api_base,
        display_name: Some(display_name),
        plan: Some(plan),
        usage: Some(usage),
        error: None,
        uploads_paused,
    }
}

/// The user id of a `/v1/me` answer, when it is fit to store and compare: the
/// shape of [`usable_user_id`], and not the token. `None` otherwise, and the
/// caller stores and logs nothing.
pub(crate) fn user_id(body: &[u8], token: &DeviceToken) -> Option<String> {
    let me: MeWire = serde_json::from_slice(body).ok()?;
    user_id_of(me.user.id?, token)
}

fn user_id_of(id: String, token: &DeviceToken) -> Option<String> {
    (usable_user_id(&id) && !id.contains(token.expose())).then_some(id)
}

/// A request path as it is logged: without its query, which may hold a cursor.
pub(crate) fn path_for_log(path: &str) -> &str {
    path.split('?').next().unwrap_or(path)
}

/// The error envelope: `{ "error": { "code", "message", "requestId" } }`.
#[derive(Deserialize, Default)]
struct Envelope {
    #[serde(default)]
    error: EnvelopeError,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct EnvelopeError {
    code: String,
    message: String,
    request_id: Option<String>,
    /// Seconds. Read loosely, so a figure of another shape costs only itself
    /// and not the rest of the envelope.
    retry_after: Option<serde_json::Value>,
}

/// Why a call to the server did not give an answer to use. Its `Display` never
/// carries the token or a header.
#[derive(Debug)]
pub(crate) enum ApiError {
    /// `cloud.api_base` is not the address the token was issued by.
    AddressChanged,
    /// No answer: unreachable, timed out, or cut off.
    Network(String),
    /// `401`: the server does not know the token.
    Unauthorized { request_id: Option<String> },
    /// `403`.
    Forbidden {
        code: String,
        request_id: Option<String>,
    },
    /// Any other non-success status, a redirect included. `retry_after_s` is
    /// the server's wait in seconds, from the envelope or the header.
    Status {
        status: u16,
        code: String,
        message: String,
        request_id: Option<String>,
        retry_after_s: Option<u64>,
    },
    /// Something on this PC stopped the request being made.
    Local(&'static str),
}

/// A server's own text, made safe to log, return or store: the token blanked
/// in case the server echoes what it was sent, then shortened. Blanked before
/// it is cut, so a cut cannot leave the start of a token behind.
fn scrub(text: &str, secret: &DeviceToken, max_chars: usize) -> String {
    scrub_opt(text, Some(secret), max_chars)
}

/// `scrub` for a call that may hold no secret. `None` blanks nothing: an empty
/// string to look for would put the marker between every character.
fn scrub_opt(text: &str, secret: Option<&DeviceToken>, max_chars: usize) -> String {
    match secret.map(DeviceToken::expose).filter(|s| !s.is_empty()) {
        Some(secret) => text.replace(secret, "<redacted>"),
        None => text.to_string(),
    }
    .chars()
    .take(max_chars)
    .collect()
}

fn with_request(request_id: &Option<String>) -> String {
    match request_id {
        Some(id) => format!(" (request {id})"),
        None => String::new(),
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::AddressChanged => {
                f.write_str("the server address changed since this PC was linked; link it again")
            }
            ApiError::Network(why) => write!(f, "could not reach the server: {why}"),
            ApiError::Unauthorized { request_id } => {
                write!(
                    f,
                    "the server does not accept this token{}",
                    with_request(request_id)
                )
            }
            ApiError::Forbidden { request_id, .. } => {
                write!(
                    f,
                    "the server refused this token{}",
                    with_request(request_id)
                )
            }
            ApiError::Status {
                status,
                code,
                message,
                request_id,
                ..
            } => {
                write!(f, "the server answered {status}")?;
                if !code.is_empty() {
                    write!(f, " {code}")?;
                }
                if !message.is_empty() {
                    write!(f, ": {message}")?;
                }
                f.write_str(&with_request(request_id))
            }
            ApiError::Local(why) => f.write_str(why),
        }
    }
}

/// A successful answer.
pub(crate) struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The store's answer to a part: the status and the `ETag` header, nothing
/// else of it is read.
pub(crate) struct PartAnswer {
    pub status: u16,
    pub etag: Option<String>,
}

fn describe(e: reqwest::Error) -> String {
    let e = e.without_url();
    if e.is_timeout() {
        "the request timed out".to_string()
    } else if e.is_connect() {
        "the connection failed".to_string()
    } else {
        "the request failed".to_string()
    }
}

/// The error for a non-success answer. The request id, the code and the
/// message are the server's text, so each goes through `scrub`.
fn error_from_answer(
    status: u16,
    header_request_id: Option<String>,
    header_retry_after: Option<u64>,
    body: &[u8],
    secret: Option<&DeviceToken>,
) -> ApiError {
    let envelope: Envelope = serde_json::from_slice(body).unwrap_or_default();
    let request_id = envelope
        .error
        .request_id
        .or(header_request_id)
        .map(|id| scrub_opt(&id, secret, 64));
    match status {
        401 => ApiError::Unauthorized { request_id },
        403 => ApiError::Forbidden {
            code: scrub_opt(&envelope.error.code, secret, 64),
            request_id,
        },
        _ => {
            let message = scrub_opt(&envelope.error.message, secret, 200);
            let code = scrub_opt(&envelope.error.code, secret, 64);
            let retry_after_s = envelope
                .error
                .retry_after
                .as_ref()
                .and_then(|v| v.as_u64())
                .or(header_retry_after);
            ApiError::Status {
                status,
                code,
                message,
                request_id,
                retry_after_s,
            }
        }
    }
}

/// A candidate token that is not even shaped like one. The refusal never says
/// what was pasted.
fn parse_token(raw: &str) -> Result<DeviceToken, &'static str> {
    let raw = raw.trim();
    let shaped = raw.starts_with(TOKEN_PREFIX)
        && raw.len() <= MAX_TOKEN_CHARS
        && raw.bytes().all(|b| (0x21..=0x7e).contains(&b));
    if shaped {
        Ok(DeviceToken::new(raw.to_string()))
    } else {
        Err("that is not a Kage device token: it starts with kgd_ and has no spaces")
    }
}

// ------------------------------------------------------------------- account

type UnlinkedHook = Box<dyn Fn() + Send + Sync>;

pub struct Account {
    store: Box<dyn TokenStore>,
    /// Built on first use, so a client that cannot be built is an error from a
    /// cloud command and not a panic when the daemon starts. Follows no
    /// redirect: a bearer token goes only where the user pointed it.
    client: Mutex<Option<reqwest::Client>>,
    /// Held by link and unlink for their whole length. Never taken by `send`.
    gate: tokio::sync::Mutex<()>,
    /// Held across every compare-and-delete or write of the store, so a late
    /// `401` for a replaced token cannot remove its replacement.
    store_lock: Mutex<()>,
    /// True while `unlink` runs. Revoking the token makes any call still out
    /// with it come back `401`; that is the person's own doing, not news.
    unlinking: AtomicBool,
    /// Set once a failed read of the store has been logged, so a store that
    /// stays broken is not logged on every list.
    store_error_logged: AtomicBool,
    on_unlinked: Option<UnlinkedHook>,
    /// The user id read from `/v1/me` under a stored link, memory only. Used
    /// only while the stored link equals the one it was read under. Never held
    /// across `store_lock` or an `await`.
    known: Mutex<Option<(StoredLink, String)>>,
    /// The code link under way, or how the last one ended. Memory only.
    attempt: Mutex<code::Attempt>,
    on_link_changed: Option<code::LinkHook>,
}

/// The account a row was uploaded to or a listing was read from: the address
/// of the link and the server's user id. Never holds the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountKey {
    pub api_base: String,
    pub user_id: String,
}

/// Whose a row is, relative to the linked account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// The row's account is the linked one.
    Mine,
    /// The row's account is another.
    Other,
    /// The row records no account.
    Unclaimed,
    /// The row's account is at the linked address and the linked user is not
    /// read yet, or nothing is linked.
    Unknown,
}

/// Pure: whose a row is. `linked_base` is the stored link's address, `linked`
/// the key once the user is read under that link.
pub fn owner(
    row: Option<&AccountKey>,
    linked_base: Option<&str>,
    linked: Option<&AccountKey>,
) -> Owner {
    let Some(row) = row else {
        return Owner::Unclaimed;
    };
    let Some(base) = linked_base else {
        return Owner::Unknown;
    };
    if row.api_base != base {
        return Owner::Other;
    }
    match linked {
        None => Owner::Unknown,
        Some(key) if key == row => Owner::Mine,
        Some(_) => Owner::Other,
    }
}

impl Account {
    /// With the in-memory store. A shipped Windows daemon swaps in Credential
    /// Manager (`set_store`); nothing a test builds can reach it.
    pub fn new() -> Self {
        Self {
            store: Box::new(MemoryStore::default()),
            client: Mutex::new(None),
            gate: tokio::sync::Mutex::new(()),
            store_lock: Mutex::new(()),
            unlinking: AtomicBool::new(false),
            store_error_logged: AtomicBool::new(false),
            on_unlinked: None,
            known: Mutex::new(None),
            attempt: Mutex::new(code::Attempt::default()),
            on_link_changed: None,
        }
    }

    fn set_known(&self, link: &StoredLink, user_id: String) {
        *self.known.lock().unwrap_or_else(|e| e.into_inner()) = Some((link.clone(), user_id));
    }

    fn clear_known(&self) {
        *self.known.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Remembers the user a `/v1/me` answer named under `link`, only while
    /// `link` is still the stored one. True when it is kept.
    pub(crate) fn remember_key(&self, link: &StoredLink, user_id: String) -> bool {
        let _guard = self.store_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !matches!(self.store.load(), Ok(Some(stored)) if stored == *link) {
            return false;
        }
        self.set_known(link, user_id);
        true
    }

    /// The stored link's address and, once its user is read under that very
    /// link, the account. One read of the store.
    pub fn linked_pair(&self) -> (Option<String>, Option<AccountKey>) {
        let Some(stored) = self.store.load().ok().flatten() else {
            return (None, None);
        };
        let known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        let key = match known.as_ref() {
            Some((link, user_id)) if *link == stored => Some(AccountKey {
                api_base: stored.api_base.clone(),
                user_id: user_id.clone(),
            }),
            _ => None,
        };
        (Some(stored.api_base), key)
    }

    /// The linked account, once its user is read under the link that is stored
    /// now. One read of the store.
    pub fn linked_key(&self) -> Option<AccountKey> {
        self.linked_pair().1
    }

    #[cfg(target_os = "windows")]
    pub fn set_store(&mut self, store: Box<dyn TokenStore>) {
        self.store = store;
    }

    /// What runs, once, when the server's `401` unlinks the account. Not run
    /// when the person unlinks.
    pub fn set_on_unlinked(&mut self, hook: UnlinkedHook) {
        self.on_unlinked = Some(hook);
    }

    fn client(&self) -> Result<reqwest::Client, ApiError> {
        let mut cell = self.client.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(client) = cell.as_ref() {
            return Ok(client.clone());
        }
        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ApiError::Local("could not set up the network client"))?;
        *cell = Some(client.clone());
        Ok(client)
    }

    /// A link made without asking a server, for a test of something that sends.
    #[cfg(test)]
    pub(crate) fn link_for_test(&self, api_base: &str, token: &str) {
        let link = StoredLink {
            api_base: api_base.to_string(),
            token: DeviceToken::new(token.into()),
        };
        self.store.save(&link).unwrap();
        self.set_known(&link, "u".to_string());
    }

    /// A link made without asking a server, with the user it belongs to read.
    #[cfg(test)]
    pub(crate) fn link_for_test_as(&self, api_base: &str, token: &str, user_id: &str) {
        self.link_for_test(api_base, token);
        let link = self.store.load().unwrap().unwrap();
        self.set_known(&link, user_id.to_string());
    }

    /// The user is forgotten, as after a daemon start.
    #[cfg(test)]
    pub(crate) fn forget_key_for_test(&self) {
        self.clear_known();
    }

    /// The link removed without asking a server.
    #[cfg(test)]
    pub(crate) fn unlink_for_test(&self) {
        self.store.delete().unwrap();
    }

    /// The stored link, for a caller that sends through `send`.
    pub(crate) fn link(&self) -> Result<Option<StoredLink>, String> {
        self.store
            .load()
            .map_err(|e| format!("could not read the stored token: {e}"))
    }

    /// Sends one part to a signed URL of the object store. The token goes
    /// nowhere near it: no `Authorization`, no `X-Kage-Client`. The URL must be
    /// `https`, or `http` to this machine, and no redirect is followed. An error
    /// never carries the URL, which holds the store's credentials.
    /// `Content-Length` is the body's: set by the client, or, for a body paced
    /// through `pace`, by us, so the store sees a fixed-length `PUT` and not a
    /// chunked one.
    pub(crate) async fn put_part(
        &self,
        url: &str,
        body: Vec<u8>,
        content_md5: &str,
        timeout: Duration,
        pace: Option<(Arc<Pace>, u32)>,
    ) -> Result<PartAnswer, ApiError> {
        check_store_url(url).map_err(ApiError::Local)?;
        let client = self.client()?;
        let request = client
            .put(url)
            .header("content-md5", content_md5)
            .timeout(timeout);
        let request = match pace {
            None => request.body(body),
            Some((pace, kbps)) => request
                .header(reqwest::header::CONTENT_LENGTH, body.len())
                .body(reqwest::Body::wrap_stream(pace::paced(body, pace, kbps))),
        };
        let response = request
            .send()
            .await
            .map_err(|e| ApiError::Network(describe(e)))?;
        let etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        Ok(PartAnswer {
            status: response.status().as_u16(),
            etag,
        })
    }

    /// One request for the linked token: `request` with it as both the header
    /// and the text to scrub.
    async fn send_raw(
        &self,
        method: Method,
        api_base: &str,
        path: &str,
        token: &DeviceToken,
        body: Option<&[u8]>,
    ) -> Result<Reply, ApiError> {
        self.request(method, api_base, path, Some(token), Some(token), body)
            .await
    }

    /// Builds and sends one request, and does nothing else: no store access, no
    /// setting, no hook. The one place the token becomes a header. With no
    /// `token` there is no `Authorization`; `secret` is what an error answer is
    /// scrubbed of.
    async fn request(
        &self,
        method: Method,
        api_base: &str,
        path: &str,
        token: Option<&DeviceToken>,
        secret: Option<&DeviceToken>,
        body: Option<&[u8]>,
    ) -> Result<Reply, ApiError> {
        let client = self.client()?;
        let version = HeaderValue::from_str(env!("CARGO_PKG_VERSION"))
            .map_err(|_| ApiError::Local("the app version cannot be sent"))?;

        let mut request = client
            .request(method, format!("{api_base}{path}"))
            .header("x-kage-client", version);
        if let Some(token) = token {
            let mut auth = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                .map_err(|_| ApiError::Local("the stored token cannot be sent"))?;
            auth.set_sensitive(true);
            request = request.header(AUTHORIZATION, auth);
        }
        if let Some(body) = body {
            request = request
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_vec());
        }
        let response = request
            .send()
            .await
            .map_err(|e| ApiError::Network(describe(e)))?;

        let status = response.status();
        let header_request_id = response
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let header_retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let body = response.bytes().await;
        if status.is_success() {
            let body = body.map_err(|e| ApiError::Network(describe(e)))?;
            Ok(Reply {
                status: status.as_u16(),
                body: body.to_vec(),
            })
        } else {
            let body = body.map(|b| b.to_vec()).unwrap_or_default();
            Err(error_from_answer(
                status.as_u16(),
                header_request_id,
                header_retry_after,
                &body,
                secret,
            ))
        }
    }

    /// A call for the linked account: refuses if the address has changed, and
    /// unlinks the account on a `401`. What later modules call.
    ///
    /// Not for link or unlink, which hold `gate`; see the module header.
    pub(crate) async fn send(
        &self,
        db: &Db,
        method: Method,
        path: &str,
        link: &StoredLink,
        body: Option<&[u8]>,
    ) -> Result<Reply, ApiError> {
        if current_api_base(db) != link.api_base {
            return Err(ApiError::AddressChanged);
        }
        let result = self
            .send_raw(method.clone(), &link.api_base, path, &link.token, body)
            .await;
        match &result {
            Err(ApiError::Unauthorized { .. }) => {
                if self.forget_if_current(db, &link.token) && !self.unlinking.load(Ordering::SeqCst)
                {
                    info!(
                        "cloud",
                        "{method} {}: the server rejected the token; unlinked",
                        path_for_log(path)
                    );
                    if let Some(hook) = self.on_unlinked.as_ref() {
                        hook();
                    }
                }
            }
            Err(e) => warn!("cloud", "{method} {}: {e}", path_for_log(path)),
            Ok(_) => {}
        }
        result
    }

    /// Removes the stored token if it is still `used`, and clears what was
    /// cached about it. True only for the caller that removed it, which is
    /// what makes "unlinked, once" hold when several calls get a `401`
    /// together or when the token was replaced since.
    /// Caches the display name, unless `used` has stopped being the stored
    /// token while its call was out (an unlink, or a `401` on another call).
    /// False then, and nothing is written: the answer is about a link that is
    /// gone.
    fn cache_name_if_current(&self, db: &Db, used: &DeviceToken, name: &str) -> bool {
        let _guard = self.store_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !matches!(self.store.load(), Ok(Some(stored)) if &stored.token == used) {
            return false;
        }
        cache_name(db, name);
        true
    }

    fn forget_if_current(&self, db: &Db, used: &DeviceToken) -> bool {
        let _guard = self.store_lock.lock().unwrap_or_else(|e| e.into_inner());
        match self.store.load() {
            Ok(Some(stored)) if &stored.token == used => {}
            Ok(_) => return false,
            Err(e) => {
                warn!("cloud", "could not read the token store: {e}");
                return false;
            }
        }
        if let Err(e) = self.store.delete() {
            warn!("cloud", "could not delete the rejected token: {e}");
            return false;
        }
        self.clear_known();
        clear_cached_name(db);
        self.forget_linked_attempt();
        true
    }

    /// The address the stored link was made under, and nothing else: the token
    /// does not leave this module. A store that cannot be read, or no link, is
    /// `None`; the first read error of a run is logged.
    pub fn linked_api_base(&self) -> Option<String> {
        match self.store.load() {
            Ok(link) => link.map(|l| l.api_base),
            Err(e) => {
                if !self.store_error_logged.swap(true, Ordering::Relaxed) {
                    warn!("cloud", "could not read the stored link: {e}");
                }
                None
            }
        }
    }

    // -------------------------------------------------------------- operations

    /// What `status` says, from what is already known and with no call: the
    /// store, the cached display name and the plan and usage the caller holds.
    /// A token that is not stored is unlinked; an address that is not the one
    /// the token was issued by answers as `status` does, with no plan.
    pub fn status_without_asking(
        &self,
        db: &Db,
        cached: Option<(CloudPlan, CloudUsage)>,
    ) -> Result<CloudStatus, String> {
        let api_base = current_api_base(db);
        let Some(link) = self.store.load().map_err(|e| e.to_string())? else {
            return Ok(CloudStatus::unlinked(api_base, stored_pause(db)));
        };
        let (plan, usage, error) = if link.api_base != api_base {
            (None, None, Some(ApiError::AddressChanged.to_string()))
        } else {
            match cached {
                Some((plan, usage)) => (Some(plan), Some(usage), None),
                None => (None, None, None),
            }
        };
        Ok(CloudStatus {
            linked: true,
            api_base,
            display_name: cached_name(db),
            plan,
            usage,
            error,
            uploads_paused: stored_pause(db),
        })
    }

    /// Asks the server to delete a VOD (`DELETE /v1/vods/{id}`). Writes
    /// nothing here: the caller decides what follows.
    pub async fn delete_vod(&self, db: &Db, vod_id: &str) -> Result<(), String> {
        if !usable_vod_id(vod_id) {
            return Err("the VOD id is not usable".to_string());
        }
        let link = match self.store.load() {
            Ok(Some(link)) => link,
            Ok(None) => return Err(NOT_LINKED.to_string()),
            Err(e) => return Err(e.to_string()),
        };
        let path = format!("/v1/vods/{vod_id}");
        match self.send(db, Method::DELETE, &path, &link, None).await {
            Ok(_) => Ok(()),
            Err(ApiError::Unauthorized { .. }) => Err(NOT_LINKED.to_string()),
            Err(ApiError::Forbidden { .. }) => {
                Err("the upload has not finished; cancel it instead".to_string())
            }
            Err(ApiError::Status { status: 404, .. }) => {
                Err("the cloud has no such copy, or it belongs to another account".to_string())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    pub async fn status(&self, db: &Db) -> Result<CloudStatus, String> {
        let api_base = current_api_base(db);
        let link = self.store.load().map_err(|e| e.to_string())?;
        let Some(link) = link else {
            return Ok(CloudStatus::unlinked(api_base, stored_pause(db)));
        };
        let failed = |why: String| CloudStatus {
            linked: true,
            api_base: api_base.clone(),
            display_name: cached_name(db),
            plan: None,
            usage: None,
            error: Some(why),
            uploads_paused: stored_pause(db),
        };
        match self.send(db, Method::GET, "/v1/me", &link, None).await {
            Ok(reply) => match serde_json::from_slice::<MeWire>(&reply.body) {
                Ok(me) => {
                    let user = me
                        .user
                        .id
                        .clone()
                        .and_then(|id| user_id_of(id, &link.token));
                    let status =
                        status_from_me(api_base.clone(), me, &link.token, stored_pause(db));
                    let name = status.display_name.clone().unwrap_or_default();
                    if !self.cache_name_if_current(db, &link.token, &name) {
                        return Ok(match self.store.load() {
                            // Unlinked and linked again while this call was out.
                            Ok(Some(_)) => failed(
                                "this PC was linked again while the server was being asked"
                                    .to_string(),
                            ),
                            _ => CloudStatus::unlinked(api_base, stored_pause(db)),
                        });
                    }
                    if let Some(user) = user {
                        self.remember_key(&link, user);
                    }
                    Ok(status)
                }
                Err(_) => Ok(failed("the server's answer was not understood".to_string())),
            },
            Err(ApiError::Unauthorized { .. }) => match self.store.load() {
                // Replaced by a newer link while this call was out.
                Ok(Some(_)) => Ok(failed(
                    ApiError::Unauthorized { request_id: None }.to_string(),
                )),
                _ => Ok(CloudStatus::unlinked(api_base, stored_pause(db))),
            },
            Err(e) => Ok(failed(e.to_string())),
        }
    }

    pub async fn link_with_token(&self, db: &Db, token: &str) -> Result<CloudStatus, String> {
        let token = parse_token(token).map_err(str::to_string)?;
        self.check_and_store(db, token, None, |save| save())
            .await
            .map_err(LinkError::into_text)
    }

    /// Checks a candidate against `GET /v1/me` and stores it, for a pasted
    /// link and a code link alike. `expected_base` is the address a code
    /// attempt began with; a pasted link has none, and is refused while such an
    /// attempt runs. `commit` is called with `store_lock` held and decides
    /// whether to call `save`, so a cancelled attempt stores nothing.
    async fn check_and_store(
        &self,
        db: &Db,
        token: DeviceToken,
        expected_base: Option<&str>,
        commit: impl FnOnce(&dyn Fn() -> Result<(), LinkError>) -> Result<(), LinkError>,
    ) -> Result<CloudStatus, LinkError> {
        let _gate = self.gate.lock().await;

        if expected_base.is_none() && self.link_attempt_active() {
            return Err(LinkError::fatal(
                "a link with a code is under way; cancel it first",
            ));
        }
        match self.store.load() {
            Ok(None) => {}
            Ok(Some(_)) => return Err(LinkError::fatal(ALREADY_LINKED)),
            Err(e) => {
                return Err(LinkError::Final(format!(
                    "could not read the stored token: {e}"
                )));
            }
        }

        let api_base = api_base_for_link(db).map_err(LinkError::Final)?;
        if expected_base.is_some_and(|expected| expected != api_base) {
            return Err(LinkError::fatal(ADDRESS_CHANGED_WHILE_LINKING));
        }
        let reply = match self
            .send_raw(Method::GET, &api_base, "/v1/me", &token, None)
            .await
        {
            Ok(reply) => reply,
            Err(ApiError::Unauthorized { .. }) => {
                return Err(LinkError::fatal("the server did not accept this token"));
            }
            Err(ApiError::Forbidden { .. }) => {
                return Err(LinkError::fatal("this is not a device token"));
            }
            Err(e) => {
                warn!("cloud", "linking: {e}");
                return Err(match &e {
                    ApiError::Network(_) => LinkError::Retry {
                        why: e.to_string(),
                        after_s: None,
                    },
                    ApiError::Status {
                        status,
                        retry_after_s,
                        ..
                    } if *status == 429 || *status >= 500 => LinkError::Retry {
                        why: e.to_string(),
                        after_s: *retry_after_s,
                    },
                    _ => LinkError::Final(e.to_string()),
                });
            }
        };
        let me: MeWire = serde_json::from_slice(&reply.body)
            .map_err(|_| LinkError::fatal("the server's answer was not understood"))?;
        let user = me.user.id.clone().and_then(|id| user_id_of(id, &token));
        let status = status_from_me(api_base.clone(), me, &token, stored_pause(db));

        {
            let _guard = self.store_lock.lock().unwrap_or_else(|e| e.into_inner());
            let link = StoredLink { api_base, token };
            commit(&|| {
                self.store
                    .save(&link)
                    .map_err(|e| LinkError::Final(format!("could not store the token: {e}")))?;
                match &user {
                    Some(user) => self.set_known(&link, user.clone()),
                    None => self.clear_known(),
                }
                Ok(())
            })?;
        }
        cache_name(db, status.display_name.as_deref().unwrap_or_default());
        info!("cloud", "linked");
        Ok(status)
    }

    /// Revokes at the address stored with the token, whatever `cloud.api_base`
    /// says now: that is the server the token belongs to. Then deletes it
    /// locally, whatever the server answered, including a `401`. Never runs
    /// the unlinked hook.
    pub async fn unlink(&self, db: &Db) -> Result<CloudStatus, String> {
        let _gate = self.gate.lock().await;
        // Cleared when this returns, on every path.
        struct Unlinking<'a>(&'a AtomicBool);
        impl Drop for Unlinking<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        self.unlinking.store(true, Ordering::SeqCst);
        let _unlinking = Unlinking(&self.unlinking);

        match self.store.load() {
            Ok(Some(link)) => {
                match self
                    .send_raw(
                        Method::DELETE,
                        &link.api_base,
                        "/v1/device",
                        &link.token,
                        None,
                    )
                    .await
                {
                    Ok(_) => info!("cloud", "the server revoked the token"),
                    Err(e) => warn!("cloud", "could not revoke the token on the server: {e}"),
                }
            }
            Ok(None) => {}
            Err(e) => warn!("cloud", "could not read the stored token to revoke it: {e}"),
        }

        {
            let _guard = self.store_lock.lock().unwrap_or_else(|e| e.into_inner());
            self.store
                .delete()
                .map_err(|e| format!("could not delete the stored token: {e}"))?;
            self.clear_known();
            self.forget_linked_attempt();
        }
        clear_cached_name(db);
        info!("cloud", "unlinked");
        Ok(CloudStatus::unlinked(
            current_api_base(db),
            stored_pause(db),
        ))
    }
}

const NOT_LINKED: &str = "this PC is not linked";
const ALREADY_LINKED: &str = "this PC is already linked; unlink it first";
const ADDRESS_CHANGED_WHILE_LINKING: &str = "the server address changed while linking; try again";

/// Why a candidate token was not stored.
enum LinkError {
    /// No answer, a `5xx` or a `429` from `/v1/me`: asking again may work.
    Retry { why: String, after_s: Option<u64> },
    /// Asking again will not help.
    Final(String),
    /// The attempt the token belongs to was cancelled or replaced.
    Gone,
}

impl LinkError {
    fn fatal(why: &str) -> Self {
        LinkError::Final(why.to_string())
    }

    fn into_text(self) -> String {
        match self {
            LinkError::Retry { why, .. } | LinkError::Final(why) => why,
            LinkError::Gone => "the link was cancelled".to_string(),
        }
    }
}

/// A VOD id fit for a path: the same characters as an upload id.
pub(crate) fn usable_vod_id(vod_id: &str) -> bool {
    !vod_id.is_empty()
        && vod_id.len() <= 128
        && vod_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A user id fit to store and compare: the same shape as a VOD id.
pub(crate) fn usable_user_id(user_id: &str) -> bool {
    usable_vod_id(user_id)
}

fn cached_name(db: &Db) -> Option<String> {
    let prefs = db.get_ui_prefs().ok()?;
    prefs
        .get(DISPLAY_NAME_KEY)
        .filter(|v| !v.is_empty())
        .cloned()
}

fn cache_name(db: &Db, name: &str) {
    if let Err(e) = db.set_ui_pref(DISPLAY_NAME_KEY, name) {
        warn!("cloud", "could not cache the display name: {e}");
    }
}

/// Empty means unset, as for every other preference.
fn clear_cached_name(db: &Db) {
    cache_name(db, "");
}

#[cfg(test)]
mod tests;
