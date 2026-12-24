//! Linking this PC with a code: docs/cloud.md ("Linking with a code").
//!
//! The daemon asks the server for a code, the person approves it on the site,
//! and the daemon polls until the server hands over a device token, which is
//! then checked and stored as a pasted one is. One attempt runs at a time and
//! it lives in memory only.
//!
//! What each answer means ([`next`]), the name sent ([`device_name`]) and
//! which address may be opened ([`link_page`]) are pure. Everything else here
//! is the thin I/O around them.
//!
//! The device code is a secret until the code is used up: it is held in a
//! [`DeviceToken`], so it cannot be printed or serialised, and every error from
//! the poll is scrubbed of it. Neither code is logged or saved to the database.

use super::{
    ADDRESS_CHANGED_WHILE_LINKING, ALREADY_LINKED, Account, ApiError, CloudStatus, LinkError,
    Reply, api_base_for_link, current_api_base, parse_token, scrub_opt, store::DeviceToken,
};
use crate::cloud::address::site_host;
use crate::db::Db;
use crate::{info, warn};
use reqwest::{Method, Url};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Notify, oneshot};

/// One second of the server's figures. Shorter in a test, so a link from start
/// to finish does not wait on a real clock.
#[cfg(not(test))]
const SECOND: Duration = Duration::from_secs(1);
#[cfg(test)]
const SECOND: Duration = Duration::from_millis(10);

const MAX_INTERVAL_S: u64 = 60;
const MAX_EXPIRES_S: u64 = 3600;
const MAX_DEVICE_CODE_CHARS: usize = 128;
const MAX_ADDRESS_CHARS: usize = 512;
const MAX_NAME_CHARS: usize = 64;
const MAX_VERSION_CHARS: usize = 32;
const MAX_MESSAGE_CHARS: usize = 200;
const REVOKE_TRIES: u32 = 3;
/// Sent when this PC gives no name.
const FALLBACK_NAME: &str = "Windows PC";

const MAY_BE_LISTED: &str = "the server's answer could not be used. This PC may already be listed \
                             on your account; you can remove it there";
const NOT_FINISHED: &str = "the link could not be finished; try again";

/// Where a code link stands. What the window and the dev portal are told: it
/// has no field for the device code or the token.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LinkState {
    /// Nothing is under way.
    #[default]
    Idle,
    /// The server is being asked for a code.
    Asking,
    /// The code waits to be approved.
    Waiting {
        #[serde(rename = "userCode")]
        user_code: String,
        /// What is opened in the browser. `None` when the server's address
        /// failed the rule; it is then neither opened nor shown.
        address: Option<String>,
        /// The same address as written on screen: host and path only.
        shown: Option<String>,
        /// Unix milliseconds.
        #[serde(rename = "expiresAt")]
        expires_at: i64,
        #[serde(rename = "deviceName")]
        device_name: String,
        /// The last poll got no usable answer.
        unreachable: bool,
    },
    /// Approved; the token is being checked and stored.
    Finishing,
    Linked,
    /// `early` when the server dropped the code before its time: it was used
    /// up, so this PC may already be listed on the account.
    Expired {
        early: bool,
    },
    TooManyDevices,
    ClientTooOld,
    /// The server does not offer linking by code.
    NotAvailable,
    /// No answer when asking for a code.
    Unreachable,
    /// A token was minted, was not stored and could not be revoked.
    LeftOnAccount,
    Failed {
        message: String,
    },
}

impl LinkState {
    fn failed(message: &str) -> Self {
        LinkState::Failed {
            message: scrub_opt(message, None, MAX_MESSAGE_CHARS),
        }
    }

    fn under_way(&self) -> bool {
        matches!(
            self,
            LinkState::Asking | LinkState::Waiting { .. } | LinkState::Finishing
        )
    }
}

// ---------------------------------------------------------------------- pure

/// One answer to `POST /v1/device/token`.
pub(super) enum Polled {
    /// A success that carried a token.
    Token(String),
    /// A success that could not be read. The code is used up.
    Unreadable,
    Refused {
        status: u16,
        code: String,
        retry_after_s: Option<u64>,
    },
    NoAnswer,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Next {
    Wait { wait: Duration, unreachable: bool },
    Approved(DeviceToken),
    End(LinkState),
}

/// Pure: what an answer to the poll means, with `remaining` of the code's life
/// left and `interval` between polls.
pub(super) fn next(answer: Polled, remaining: Duration, interval: Duration) -> Next {
    let wait = |after_s: Option<u64>, unreachable: bool| {
        let after = after_s.map_or(Duration::ZERO, |s| {
            SECOND.saturating_mul(u32::try_from(s).unwrap_or(u32::MAX))
        });
        let wait = interval.max(after);
        if wait >= remaining {
            Next::End(LinkState::Expired { early: false })
        } else {
            Next::Wait { wait, unreachable }
        }
    };
    match answer {
        Polled::Token(raw) => match parse_token(&raw) {
            Ok(token) => Next::Approved(token),
            Err(_) => Next::End(LinkState::failed(MAY_BE_LISTED)),
        },
        Polled::Unreadable => Next::End(LinkState::failed(MAY_BE_LISTED)),
        Polled::NoAnswer => wait(None, true),
        Polled::Refused {
            status,
            code,
            retry_after_s,
        } => match status {
            428 => wait(None, false),
            429 => wait(retry_after_s, false),
            404 => Next::End(LinkState::Expired {
                early: !remaining.is_zero(),
            }),
            403 if code == "FORBIDDEN" => Next::End(LinkState::TooManyDevices),
            426 => Next::End(LinkState::ClientTooOld),
            500..=599 => wait(retry_after_s, true),
            _ => Next::End(LinkState::failed(&format!(
                "the server answered {status}; try again"
            ))),
        },
    }
}

/// Pure: this PC's name as the server takes it.
pub(crate) fn device_name(raw: Option<&str>) -> String {
    let clean: String = raw
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let cut: String = clean.trim().chars().take(MAX_NAME_CHARS).collect();
    match cut.trim() {
        "" => FALLBACK_NAME.to_string(),
        name => name.to_string(),
    }
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// Pure: the server's `verificationUri`, parsed, when it may be opened and
/// shown. For an API at `api.<host>` it must be `https` on `<host>`, and for
/// any other on the API's own host. `allow_loopback` (the devtools build) lets
/// a loopback API name any loopback page, over `http` too. Ports and paths are
/// not compared.
pub(crate) fn link_page(uri: &str, api_base: &str, allow_loopback: bool) -> Option<Url> {
    if uri.chars().count() > MAX_ADDRESS_CHARS {
        return None;
    }
    let url = Url::parse(uri).ok()?;
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let api = Url::parse(api_base).ok()?;
    let api_host = api.host_str()?.to_ascii_lowercase();
    let allowed = if allow_loopback && is_loopback(&api_host) {
        is_loopback(&host) && matches!(url.scheme(), "http" | "https")
    } else {
        url.scheme() == "https" && host == site_host(&api_host).unwrap_or(&api_host)
    };
    allowed.then_some(url)
}

/// Pure: the second look the window takes before opening an address.
pub(crate) fn openable(address: &str, allow_loopback: bool) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    let ok = match url.scheme() {
        "https" => true,
        "http" => allow_loopback && url.host_str().is_some_and(is_loopback),
        _ => false,
    };
    (ok && url.username().is_empty() && url.password().is_none()).then_some(url)
}

/// The address as written on screen: no query, which only repeats the code.
fn written(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    format!("{host}{port}{}", url.path())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeWire {
    device_code: String,
    user_code: String,
    verification_uri: String,
    interval: u64,
    expires_in: u64,
}

struct Code {
    device_code: DeviceToken,
    user_code: String,
    verification_uri: String,
    interval_s: u64,
    expires_s: u64,
}

/// Pure: a `/v1/device/code` answer, checked before any of it is used.
fn read_code(body: &[u8]) -> Option<Code> {
    let wire: CodeWire = serde_json::from_slice(body).ok()?;
    let device = &wire.device_code;
    let device_ok = !device.is_empty()
        && device.len() <= MAX_DEVICE_CODE_CHARS
        && device.bytes().all(|b| (0x21..=0x7e).contains(&b));
    let user_ok = (4..=16).contains(&wire.user_code.len())
        && wire
            .user_code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !device_ok || !user_ok || wire.interval == 0 || wire.expires_in == 0 {
        return None;
    }
    Some(Code {
        device_code: DeviceToken::new(wire.device_code),
        user_code: wire.user_code,
        verification_uri: wire.verification_uri,
        interval_s: wire.interval.min(MAX_INTERVAL_S),
        expires_s: wire.expires_in.min(MAX_EXPIRES_S),
    })
}

/// How an answer to asking for a code that was not a success ends the attempt.
fn refused_start(error: &ApiError) -> LinkState {
    match error {
        ApiError::Network(_) => LinkState::Unreachable,
        ApiError::Status {
            status,
            code,
            retry_after_s,
            ..
        } => match *status {
            503 if code == "UPSTREAM_UNAVAILABLE" => LinkState::NotAvailable,
            404 | 405 => LinkState::NotAvailable,
            426 => LinkState::ClientTooOld,
            429 => LinkState::failed(&match retry_after_s {
                Some(s) => format!("too many requests; try again in {s} seconds"),
                None => "too many requests; try again shortly".to_string(),
            }),
            status => LinkState::failed(&format!("the server answered {status}; try again")),
        },
        _ => LinkState::failed("the server did not give a code; try again"),
    }
}

// ------------------------------------------------------------------- attempt

/// The one attempt, or how the last one ended.
#[derive(Default)]
pub(super) struct Attempt {
    id: u64,
    /// False once cancelled: nothing of it may be stored any more.
    live: bool,
    state: LinkState,
    cancel: Arc<Notify>,
}

/// Told every change of state, in order. Called with the attempt's lock held,
/// so it must not call back into the account.
pub(super) type LinkHook = Box<dyn Fn(LinkState) + Send + Sync>;

/// What runs after a code link stored its token, with what `/v1/me` said.
pub type LinkedThen = Box<dyn FnOnce(CloudStatus) + Send>;

/// The code's life on two clocks: the monotonic one may not count the time a PC
/// spends asleep, and the wall clock may be changed.
#[derive(Clone, Copy)]
struct Deadline {
    mono: Instant,
    wall: SystemTime,
}

impl Deadline {
    fn after(life: Duration) -> Self {
        Self {
            mono: Instant::now() + life,
            wall: SystemTime::now() + life,
        }
    }

    fn remaining(&self) -> Duration {
        let mono = self.mono.saturating_duration_since(Instant::now());
        let wall = self
            .wall
            .duration_since(SystemTime::now())
            .unwrap_or_default();
        mono.min(wall)
    }

    fn unix_ms(&self) -> i64 {
        self.wall
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    }
}

/// What one attempt's task works with.
struct Run {
    id: u64,
    cancel: Arc<Notify>,
    api_base: String,
}

impl Account {
    pub fn set_on_link_changed(&mut self, hook: LinkHook) {
        self.on_link_changed = Some(hook);
    }

    fn attempt(&self) -> MutexGuard<'_, Attempt> {
        self.attempt.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_state(&self, attempt: &mut Attempt, state: LinkState) {
        if attempt.state == state {
            return;
        }
        attempt.state = state.clone();
        if let Some(hook) = self.on_link_changed.as_ref() {
            hook(state);
        }
    }

    /// Moves attempt `id` on, unless it was cancelled or replaced.
    fn advance(&self, id: u64, state: LinkState) -> bool {
        let mut attempt = self.attempt();
        if attempt.id != id || !attempt.live {
            return false;
        }
        if !state.under_way() {
            info!("cloud", "linking with a code ended: {}", outcome(&state));
        }
        self.set_state(&mut attempt, state);
        true
    }

    fn is_current(&self, id: u64) -> bool {
        let attempt = self.attempt();
        attempt.id == id && attempt.live
    }

    pub(super) fn link_attempt_active(&self) -> bool {
        let attempt = self.attempt();
        attempt.live && attempt.state.under_way()
    }

    /// An unlink leaves no "linked" behind to show.
    pub(super) fn forget_linked_attempt(&self) {
        let mut attempt = self.attempt();
        if attempt.state == LinkState::Linked {
            self.set_state(&mut attempt, LinkState::Idle);
        }
    }

    /// Where the attempt stands. A `linked` one whose token has since left the
    /// store by another route than an unlink or a `401` (removed from
    /// Credential Manager by hand, say) is `idle` again, so the window offers
    /// to link. A store that cannot be read changes nothing.
    pub fn link_status(&self) -> LinkState {
        // `store_lock` first, so no save can come between the read and the
        // change.
        let _guard = self.store_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut attempt = self.attempt();
        if attempt.state == LinkState::Linked && matches!(self.store.load(), Ok(None)) {
            self.set_state(&mut attempt, LinkState::Idle);
        }
        attempt.state.clone()
    }

    /// Stops the attempt. A poll already sent is left to finish, and a token it
    /// brings is revoked, not stored.
    pub fn link_cancel(&self) -> LinkState {
        let mut attempt = self.attempt();
        if attempt.state != LinkState::Linked {
            if attempt.live && attempt.state.under_way() {
                info!("cloud", "linking with a code was cancelled");
            }
            attempt.live = false;
            attempt.cancel.notify_one();
            self.set_state(&mut attempt, LinkState::Idle);
        }
        attempt.state.clone()
    }

    /// Asks the server for a code and starts polling for its token, answering
    /// once the code is known or refused. While an attempt is under way this
    /// answers it and asks for nothing. The work is its own task, so a caller
    /// that goes away does not leave it half done.
    pub async fn link_start(
        self: &Arc<Self>,
        db: Arc<Db>,
        name: String,
        then: LinkedThen,
    ) -> Result<LinkState, String> {
        match self.store.load() {
            Ok(None) => {}
            Ok(Some(_)) => return Err(ALREADY_LINKED.to_string()),
            Err(e) => return Err(format!("could not read the stored token: {e}")),
        }
        let api_base = api_base_for_link(&db)?;
        let run = {
            let mut attempt = self.attempt();
            if attempt.live && attempt.state.under_way() {
                return Ok(attempt.state.clone());
            }
            attempt.id += 1;
            attempt.live = true;
            attempt.cancel = Arc::new(Notify::new());
            info!("cloud", "linking with a code: asking for one");
            self.set_state(&mut attempt, LinkState::Asking);
            Run {
                id: attempt.id,
                cancel: Arc::clone(&attempt.cancel),
                api_base,
            }
        };
        let (answer, answered) = oneshot::channel();
        let account = Arc::clone(self);
        tokio::spawn(async move { account.run_link(db, run, name, answer, then).await });
        answered
            .await
            .map_err(|_| "linking stopped unexpectedly".to_string())
    }

    async fn run_link(
        &self,
        db: Arc<Db>,
        run: Run,
        name: String,
        answer: oneshot::Sender<LinkState>,
        then: LinkedThen,
    ) {
        let mut body = serde_json::json!({ "deviceName": name });
        let version = env!("CARGO_PKG_VERSION");
        if version.len() <= MAX_VERSION_CHARS {
            body["appVersion"] = version.into();
        }
        // Counted from before the request, so this deadline is never after the
        // server's: a `404` before it means the code was used up.
        let asked = Deadline::after(Duration::ZERO);
        let reply = self
            .request(
                Method::POST,
                &run.api_base,
                "/v1/device/code",
                None,
                None,
                Some(body.to_string().as_bytes()),
            )
            .await;
        let code = match reply {
            Ok(Reply { body, .. }) => read_code(&body).ok_or_else(|| {
                LinkState::failed("the server's answer was not understood; try again")
            }),
            Err(e) => {
                warn!("cloud", "asking for a code: {e}");
                Err(refused_start(&e))
            }
        };
        let code = match code {
            Ok(code) => code,
            Err(state) => {
                self.advance(run.id, state);
                let _ = answer.send(self.link_status());
                return;
            }
        };
        let life = SECOND.saturating_mul(code.expires_s as u32);
        let deadline = Deadline {
            mono: asked.mono + life,
            wall: asked.wall + life,
        };
        let page = link_page(
            &code.verification_uri,
            &run.api_base,
            cfg!(feature = "devtools"),
        )
        .filter(|url| !url.as_str().contains(code.device_code.expose()));
        let waiting = |unreachable: bool| LinkState::Waiting {
            user_code: code.user_code.clone(),
            address: page.as_ref().map(|u| u.as_str().to_string()),
            shown: page.as_ref().map(written),
            expires_at: deadline.unix_ms(),
            device_name: name.clone(),
            unreachable,
        };
        let shown = self.advance(run.id, waiting(false));
        let _ = answer.send(self.link_status());
        if !shown {
            return;
        }

        let interval = SECOND.saturating_mul(code.interval_s as u32);
        let mut wait = interval;
        let token = loop {
            tokio::select! {
                () = tokio::time::sleep(wait.min(deadline.remaining())) => {}
                () = run.cancel.notified() => return,
            }
            if !self.is_current(run.id) {
                return;
            }
            if deadline.remaining().is_zero() {
                self.advance(run.id, LinkState::Expired { early: false });
                return;
            }
            if current_api_base(&db) != run.api_base {
                self.advance(run.id, LinkState::failed(ADDRESS_CHANGED_WHILE_LINKING));
                return;
            }
            let polled = self.poll(&run.api_base, &code.device_code).await;
            match next(polled, deadline.remaining(), interval) {
                Next::Wait {
                    wait: longer,
                    unreachable,
                } => {
                    wait = longer;
                    if !self.advance(run.id, waiting(unreachable)) {
                        return;
                    }
                }
                Next::Approved(token) => break token,
                Next::End(state) => {
                    self.advance(run.id, state);
                    return;
                }
            }
        };
        self.finish_link(&db, &run, token, deadline, interval, then)
            .await;
    }

    async fn poll(&self, api_base: &str, device_code: &DeviceToken) -> Polled {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct TokenWire {
            device_token: String,
        }
        let body = serde_json::json!({ "deviceCode": device_code.expose() }).to_string();
        let reply = self
            .request(
                Method::POST,
                api_base,
                "/v1/device/token",
                None,
                Some(device_code),
                Some(body.as_bytes()),
            )
            .await;
        let refused = |status, code, retry_after_s| Polled::Refused {
            status,
            code,
            retry_after_s,
        };
        match reply {
            Ok(reply) => match serde_json::from_slice::<TokenWire>(&reply.body) {
                Ok(wire) => Polled::Token(wire.device_token),
                Err(_) => Polled::Unreadable,
            },
            Err(ApiError::Network(_)) => Polled::NoAnswer,
            Err(ApiError::Unauthorized { .. }) => refused(401, String::new(), None),
            Err(ApiError::Forbidden { code, .. }) => refused(403, code, None),
            Err(ApiError::Status {
                status,
                code,
                retry_after_s,
                ..
            }) => refused(status, code, retry_after_s),
            Err(ApiError::Local(_) | ApiError::AddressChanged) => refused(0, String::new(), None),
        }
    }

    /// Checks and stores an approved token, asking `/v1/me` again while the
    /// code lasts if it cannot be asked. A token that is not stored is revoked.
    async fn finish_link(
        &self,
        db: &Db,
        run: &Run,
        token: DeviceToken,
        deadline: Deadline,
        interval: Duration,
        then: LinkedThen,
    ) {
        let why = loop {
            if !self.advance(run.id, LinkState::Finishing) {
                break NOT_FINISHED.to_string();
            }
            let stored = self
                .check_and_store(db, token.clone(), Some(&run.api_base), |save| {
                    // `store_lock` is held, and then the attempt's: a cancel
                    // comes wholly before the save or wholly after it.
                    let mut attempt = self.attempt();
                    if attempt.id != run.id || !attempt.live {
                        return Err(LinkError::Gone);
                    }
                    save()?;
                    info!("cloud", "linking with a code ended: linked");
                    self.set_state(&mut attempt, LinkState::Linked);
                    Ok(())
                })
                .await;
            match stored {
                Ok(status) => return then(status),
                Err(LinkError::Retry { why, after_s }) => {
                    let after = SECOND.saturating_mul(after_s.unwrap_or(0).min(3600) as u32);
                    let wait = interval.max(after);
                    if wait >= deadline.remaining() {
                        break why;
                    }
                    tokio::select! {
                        () = tokio::time::sleep(wait) => {}
                        () = run.cancel.notified() => break why,
                    }
                }
                Err(e) => break e.into_text(),
            }
        };
        if self.revoke_unstored(&run.api_base, &token).await {
            self.advance(run.id, LinkState::failed(&format!("{NOT_FINISHED}: {why}")));
            return;
        }
        warn!(
            "cloud",
            "a token that was not stored could not be revoked; this PC may be listed on the account"
        );
        // Said even after a cancel, unless a newer attempt has taken over.
        let mut attempt = self.attempt();
        if attempt.id == run.id {
            self.set_state(&mut attempt, LinkState::LeftOnAccount);
        }
    }

    /// `DELETE /v1/device` for a token that will not be stored, tried a few
    /// times. A `401` means the server no longer knows it, which will do.
    async fn revoke_unstored(&self, api_base: &str, token: &DeviceToken) -> bool {
        for attempt in 1..=REVOKE_TRIES {
            match self
                .send_raw(Method::DELETE, api_base, "/v1/device", token, None)
                .await
            {
                Ok(_) | Err(ApiError::Unauthorized { .. }) => return true,
                Err(e) => warn!("cloud", "revoking an unused token: {e}"),
            }
            if attempt < REVOKE_TRIES {
                tokio::time::sleep(SECOND.saturating_mul(3)).await;
            }
        }
        false
    }
}

/// An ending as it is logged: a fixed word, never the server's text.
fn outcome(state: &LinkState) -> &'static str {
    match state {
        LinkState::Expired { early: false } => "the code expired",
        LinkState::Expired { early: true } => "the code was gone before its time",
        LinkState::TooManyDevices => "the account has too many devices",
        LinkState::ClientTooOld => "this recorder is too old",
        LinkState::NotAvailable => "the server does not offer it",
        LinkState::Unreachable => "the server could not be reached",
        _ => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(100);
    const INTERVAL: Duration = SECOND.saturating_mul(5);

    fn refused(status: u16, code: &str, retry_after_s: Option<u64>) -> Polled {
        Polled::Refused {
            status,
            code: code.to_string(),
            retry_after_s,
        }
    }

    #[test]
    fn each_answer_to_the_poll_has_one_meaning() {
        let wait = |s: u32, unreachable| Next::Wait {
            wait: SECOND * s,
            unreachable,
        };
        let end = Next::End;
        let lost = end(LinkState::failed(MAY_BE_LISTED));
        let cases = [
            (refused(428, "AUTHORIZATION_PENDING", None), wait(5, false)),
            (
                Polled::Token("kgd_minted".into()),
                Next::Approved(DeviceToken::new("kgd_minted".into())),
            ),
            (Polled::Token("not a token".into()), lost),
            (Polled::Unreadable, end(LinkState::failed(MAY_BE_LISTED))),
            (
                refused(404, "NOT_FOUND", None),
                end(LinkState::Expired { early: true }),
            ),
            (
                refused(403, "FORBIDDEN", None),
                end(LinkState::TooManyDevices),
            ),
            (
                refused(403, "", None),
                end(LinkState::failed("the server answered 403; try again")),
            ),
            (refused(429, "", Some(2)), wait(5, false)),
            (refused(429, "", Some(30)), wait(30, false)),
            (
                refused(426, "CLIENT_TOO_OLD", None),
                end(LinkState::ClientTooOld),
            ),
            (
                refused(400, "VALIDATION", None),
                end(LinkState::failed("the server answered 400; try again")),
            ),
            (
                refused(302, "", None),
                end(LinkState::failed("the server answered 302; try again")),
            ),
            (refused(502, "", None), wait(5, true)),
            (refused(503, "", Some(20)), wait(20, true)),
            (Polled::NoAnswer, wait(5, true)),
        ];
        for (i, (answer, meaning)) in cases.into_iter().enumerate() {
            assert_eq!(next(answer, LONG, INTERVAL), meaning, "case {i}");
        }
    }

    #[test]
    fn the_codes_end_bounds_every_wait() {
        let expired = Next::End(LinkState::Expired { early: false });
        let left = SECOND * 4;
        assert_eq!(next(Polled::NoAnswer, left, INTERVAL), expired);
        assert_eq!(
            next(refused(429, "", Some(u64::MAX)), LONG, INTERVAL),
            expired
        );
        assert_eq!(
            next(refused(404, "", None), Duration::ZERO, INTERVAL),
            expired
        );
    }

    #[test]
    fn the_device_name_fits_what_the_server_takes() {
        assert_eq!(device_name(Some("DESKTOP-7")), "DESKTOP-7");
        assert_eq!(device_name(Some("  a\u{7}b\n ")), "ab");
        assert_eq!(device_name(Some(&"é".repeat(70))), "é".repeat(64));
        let cut_at_a_space = format!("{} tail", "x".repeat(63));
        assert_eq!(device_name(Some(&cut_at_a_space)), "x".repeat(63));
        for empty in [None, Some(""), Some("   "), Some("\u{1}\u{2}")] {
            assert_eq!(device_name(empty), FALLBACK_NAME, "{empty:?}");
        }
    }

    #[test]
    fn only_the_sites_own_address_is_opened() {
        let ok = |uri, api, loopback| link_page(uri, api, loopback).is_some();
        let prod = "https://api.kagerec.gg";
        assert!(ok("https://kagerec.gg/link?code=AB-12", prod, false));
        assert!(ok("https://KageRec.gg/any/path/link?code=AB", prod, false));
        assert!(ok(
            "https://kage.example/site/link",
            "https://kage.example",
            false
        ));
        for bad in [
            "http://kagerec.gg/link",
            "https://www.kagerec.gg/link",
            "https://evil.example/link",
            "https://api.kagerec.gg/link",
            "https://user@kagerec.gg/link",
            "https://:pw@kagerec.gg/link",
            "file:///etc/passwd",
            "http://127.0.0.1:9/link",
            "not an address",
        ] {
            assert!(!ok(bad, prod, false), "{bad}");
            assert!(!ok(bad, prod, true), "{bad}");
        }
        let long = format!("https://kagerec.gg/{}", "a".repeat(600));
        assert!(!ok(&long, prod, false));

        let local = "http://127.0.0.1:41000";
        for uri in [
            "http://127.0.0.1:41000/link",
            "http://localhost:5173/link",
            "http://[::1]:1/link",
        ] {
            assert!(ok(uri, local, true), "{uri}");
            assert!(!ok(uri, local, false), "{uri}");
        }
        assert!(!ok("http://kagerec.gg/link", local, true));
        assert!(openable("http://127.0.0.1:1/link", false).is_none());
        assert!(openable("http://127.0.0.1:1/link", true).is_some());
        assert!(openable("http://kagerec.gg/link", true).is_none());
        assert!(openable("https://kagerec.gg/link", false).is_some());
    }

    /// Either clock ends the code: the monotonic one may stand still while the
    /// PC sleeps, and the wall clock may be set back.
    #[test]
    fn a_deadline_ends_when_either_clock_says_so() {
        let ahead = Duration::from_secs(600);
        let now = Deadline::after(Duration::ZERO);
        let slept = Deadline {
            mono: now.mono + ahead,
            wall: now.wall - Duration::from_secs(1),
        };
        assert_eq!(slept.remaining(), Duration::ZERO);
        let set_back = Deadline {
            mono: now.mono,
            wall: now.wall + ahead,
        };
        assert_eq!(set_back.remaining(), Duration::ZERO);
        assert!(!Deadline::after(ahead).remaining().is_zero());
    }

    #[test]
    fn what_is_written_on_screen_has_no_query() {
        let url = link_page(
            "https://kagerec.gg/link?code=AB-12",
            "https://api.kagerec.gg",
            false,
        )
        .unwrap();
        assert_eq!(written(&url), "kagerec.gg/link");
    }

    #[test]
    fn a_code_answer_is_checked_before_use() {
        let answer = |device: &str, user: &str, interval: u64, expires: u64| {
            read_code(
                serde_json::json!({
                    "deviceCode": device, "userCode": user,
                    "verificationUri": "https://kagerec.gg/link",
                    "interval": interval, "expiresIn": expires,
                })
                .to_string()
                .as_bytes(),
            )
        };
        let code = answer("dc", "ABCD-1234", 600, 99_999).unwrap();
        assert_eq!((code.interval_s, code.expires_s), (60, 3600));
        for bad in [
            answer("", "ABCD", 5, 600),
            answer("a b", "ABCD", 5, 600),
            answer(&"d".repeat(129), "ABCD", 5, 600),
            answer("dc", "ABC", 5, 600),
            answer("dc", &"A".repeat(17), 5, 600),
            answer("dc", "AB<>", 5, 600),
            answer("dc", "ABCD", 0, 600),
            answer("dc", "ABCD", 5, 0),
        ] {
            assert!(bad.is_none());
        }
        assert!(read_code(br#"{"deviceCode":"d","userCode":"ABCD"}"#).is_none());
    }
}
