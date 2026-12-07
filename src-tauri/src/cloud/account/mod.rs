//! The device account: which Kage account this PC uploads to.
//!
//! The daemon owns it, because an upload outlives the window. What it holds is
//! one thing, the device token, which a person pastes from the site. The token
//! lives in a [`TokenStore`] (Windows Credential Manager in a shipped build,
//! memory in a test) and nowhere else: not in SQLite, not in a log, not in an
//! event or a command result, and not in an error message.
//!
//! ## Three operations and one rule
//!
//! - [`Account::link_with_token`] checks a candidate against `GET /v1/me` and
//!   stores it only if the server accepts it as a device token.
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
//! compare-and-delete; `gate` is never taken by `send`.
//!
//! ## The server address
//!
//! `cloud.api_base` is read on every call. A token is stored with the address
//! it was issued by and is sent nowhere else: if the setting has changed since,
//! every call but unlink refuses, and unlink revokes at the stored address.

pub mod store;

#[cfg(target_os = "windows")]
pub mod credential_manager;

use crate::db::Db;
use crate::{info, warn};
use reqwest::header::{HeaderValue, AUTHORIZATION};
use reqwest::Method;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Mutex;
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
            warn!("cloud", "{API_BASE_KEY} is not usable ({why}); using the default");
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

fn current_api_base(db: &Db) -> String {
    match db.get_ui_prefs() {
        Ok(prefs) => api_base_from_prefs(&prefs),
        Err(e) => {
            warn!("cloud", "could not read {API_BASE_KEY}, using the default: {e}");
            DEFAULT_API_BASE.to_string()
        }
    }
}

// --------------------------------------------------------------------- types

/// What the window and the dev portal are told. Never carries the token.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
pub struct CloudPlan {
    pub id: String,
    pub status: String,
    pub quota_bytes: i64,
    pub max_vod_bytes: i64,
    pub retention_days: Option<i64>,
    pub max_devices: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
pub struct CloudUsage {
    pub used_bytes: i64,
    pub reserved_bytes: i64,
    pub vod_count: i64,
}

impl CloudStatus {
    fn unlinked(api_base: String) -> Self {
        Self {
            linked: false,
            api_base,
            display_name: None,
            plan: None,
            usage: None,
            error: None,
        }
    }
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

fn status_from_me(api_base: String, me: MeWire) -> CloudStatus {
    CloudStatus {
        linked: true,
        api_base,
        display_name: Some(me.user.display_name),
        plan: Some(CloudPlan {
            id: me.plan.id,
            status: me.plan.status,
            quota_bytes: me.plan.quota_bytes,
            max_vod_bytes: me.plan.max_vod_bytes,
            retention_days: me.plan.retention_days,
            max_devices: me.plan.max_devices,
        }),
        usage: Some(CloudUsage {
            used_bytes: me.usage.used_bytes,
            reserved_bytes: me.usage.reserved_bytes,
            vod_count: me.usage.vod_count,
        }),
        error: None,
    }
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
    Forbidden { request_id: Option<String> },
    /// Any other non-success status, a redirect included.
    Status { status: u16, code: String, message: String, request_id: Option<String> },
    /// Something on this PC stopped the request being made.
    Local(&'static str),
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
            ApiError::AddressChanged => f.write_str(
                "the server address changed since this PC was linked; link it again",
            ),
            ApiError::Network(why) => write!(f, "could not reach the server: {why}"),
            ApiError::Unauthorized { request_id } => {
                write!(f, "the server does not accept this token{}", with_request(request_id))
            }
            ApiError::Forbidden { request_id } => {
                write!(f, "the server refused this token{}", with_request(request_id))
            }
            ApiError::Status { status, code, message, request_id } => {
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
    pub body: Vec<u8>,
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

/// The error for a non-success answer. `message` is the server's text,
/// shortened, and has the token blanked in case a server echoes what it was
/// sent.
fn error_from_answer(
    status: u16,
    header_request_id: Option<String>,
    body: &[u8],
    token: &DeviceToken,
) -> ApiError {
    let envelope: Envelope = serde_json::from_slice(body).unwrap_or_default();
    let request_id = envelope.error.request_id.or(header_request_id);
    match status {
        401 => ApiError::Unauthorized { request_id },
        403 => ApiError::Forbidden { request_id },
        _ => {
            let message: String = envelope
                .error
                .message
                .replace(token.expose(), "<redacted>")
                .chars()
                .take(200)
                .collect();
            let code: String = envelope.error.code.chars().take(64).collect();
            ApiError::Status { status, code, message, request_id }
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
    on_unlinked: Option<UnlinkedHook>,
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
            on_unlinked: None,
        }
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

    /// Builds and sends one request, and does nothing else: no store access, no
    /// setting, no hook. The one place the token becomes a header.
    async fn send_raw(
        &self,
        method: Method,
        api_base: &str,
        path: &str,
        token: &DeviceToken,
    ) -> Result<Reply, ApiError> {
        let client = self.client()?;
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
            .map_err(|_| ApiError::Local("the stored token cannot be sent"))?;
        auth.set_sensitive(true);
        let version = HeaderValue::from_str(env!("CARGO_PKG_VERSION"))
            .map_err(|_| ApiError::Local("the app version cannot be sent"))?;

        let response = client
            .request(method, format!("{api_base}{path}"))
            .header(AUTHORIZATION, auth)
            .header("x-kage-client", version)
            .send()
            .await
            .map_err(|e| ApiError::Network(describe(e)))?;

        let status = response.status();
        let header_request_id = response
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.chars().take(64).collect::<String>());
        let body = response.bytes().await;
        if status.is_success() {
            let body = body.map_err(|e| ApiError::Network(describe(e)))?;
            Ok(Reply { body: body.to_vec() })
        } else {
            let body = body.map(|b| b.to_vec()).unwrap_or_default();
            Err(error_from_answer(status.as_u16(), header_request_id, &body, token))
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
    ) -> Result<Reply, ApiError> {
        if current_api_base(db) != link.api_base {
            return Err(ApiError::AddressChanged);
        }
        let result = self.send_raw(method.clone(), &link.api_base, path, &link.token).await;
        match &result {
            Err(ApiError::Unauthorized { .. }) => {
                if self.forget_if_current(db, &link.token) {
                    info!("cloud", "{method} {path}: the server rejected the token; unlinked");
                    if let Some(hook) = self.on_unlinked.as_ref() {
                        hook();
                    }
                }
            }
            Err(e) => warn!("cloud", "{method} {path}: {e}"),
            Ok(_) => {}
        }
        result
    }

    /// Removes the stored token if it is still `used`, and clears what was
    /// cached about it. True only for the caller that removed it, which is
    /// what makes "unlinked, once" hold when several calls get a `401`
    /// together or when the token was replaced since.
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
        clear_cached_name(db);
        true
    }

    // -------------------------------------------------------------- operations

    pub async fn status(&self, db: &Db) -> Result<CloudStatus, String> {
        let api_base = current_api_base(db);
        let link = self.store.load().map_err(|e| e.to_string())?;
        let Some(link) = link else {
            return Ok(CloudStatus::unlinked(api_base));
        };
        let failed = |why: String| CloudStatus {
            linked: true,
            api_base: api_base.clone(),
            display_name: cached_name(db),
            plan: None,
            usage: None,
            error: Some(why),
        };
        match self.send(db, Method::GET, "/v1/me", &link).await {
            Ok(reply) => match serde_json::from_slice::<MeWire>(&reply.body) {
                Ok(me) => {
                    cache_name(db, &me.user.display_name);
                    Ok(status_from_me(api_base, me))
                }
                Err(_) => Ok(failed("the server's answer was not understood".to_string())),
            },
            Err(ApiError::Unauthorized { .. }) => match self.store.load() {
                // Replaced by a newer link while this call was out.
                Ok(Some(_)) => Ok(failed(ApiError::Unauthorized { request_id: None }.to_string())),
                _ => Ok(CloudStatus::unlinked(api_base)),
            },
            Err(e) => Ok(failed(e.to_string())),
        }
    }

    pub async fn link_with_token(&self, db: &Db, token: &str) -> Result<CloudStatus, String> {
        let token = parse_token(token).map_err(str::to_string)?;
        let _gate = self.gate.lock().await;

        match self.store.load() {
            Ok(None) => {}
            Ok(Some(_)) => return Err("this PC is already linked; unlink it first".to_string()),
            Err(e) => return Err(format!("could not read the stored token: {e}")),
        }

        let api_base = current_api_base(db);
        let reply = match self.send_raw(Method::GET, &api_base, "/v1/me", &token).await {
            Ok(reply) => reply,
            Err(ApiError::Unauthorized { .. }) => {
                return Err("the server did not accept this token".to_string())
            }
            Err(ApiError::Forbidden { .. }) => {
                return Err("this is not a device token".to_string())
            }
            Err(e) => {
                warn!("cloud", "linking: {e}");
                return Err(e.to_string());
            }
        };
        let me: MeWire = serde_json::from_slice(&reply.body)
            .map_err(|_| "the server's answer was not understood".to_string())?;

        {
            let _guard = self.store_lock.lock().unwrap_or_else(|e| e.into_inner());
            self.store
                .save(&StoredLink { api_base: api_base.clone(), token })
                .map_err(|e| format!("could not store the token: {e}"))?;
        }
        cache_name(db, &me.user.display_name);
        info!("cloud", "linked");
        Ok(status_from_me(api_base, me))
    }

    /// Revokes at the address stored with the token, whatever `cloud.api_base`
    /// says now: that is the server the token belongs to. Then deletes it
    /// locally, whatever the server answered, including a `401`. Never runs
    /// the unlinked hook.
    pub async fn unlink(&self, db: &Db) -> Result<CloudStatus, String> {
        let _gate = self.gate.lock().await;

        match self.store.load() {
            Ok(Some(link)) => {
                match self
                    .send_raw(Method::DELETE, &link.api_base, "/v1/device", &link.token)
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
            self.store.delete().map_err(|e| format!("could not delete the stored token: {e}"))?;
        }
        clear_cached_name(db);
        info!("cloud", "unlinked");
        Ok(CloudStatus::unlinked(current_api_base(db)))
    }
}

fn cached_name(db: &Db) -> Option<String> {
    let prefs = db.get_ui_prefs().ok()?;
    prefs.get(DISPLAY_NAME_KEY).filter(|v| !v.is_empty()).cloned()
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
