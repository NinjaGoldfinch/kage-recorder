//! A fake `kage-api` and object store for the dev portal, so the upload queue
//! can be driven end to end with no server: stall a part, expire an upload,
//! answer "quota exceeded", and start a game in the middle of one.
//!
//! `api` is the state machine; this module is the listener, the commands, and
//! the care taken to put the person's settings back. The listener binds
//! 127.0.0.1 only, and nothing here is compiled without `devtools`.
//!
//! ## How the daemon is pointed at the fake
//!
//! `start` saves the current `cloud.api_base` (absent is recorded as absent),
//! writes the fake's address, and links the fake's token through the same
//! function the link command runs, so the queue is told. `stop` unlinks that
//! link and restores the address. The setting and the token are persistent, so
//! `stop` also works after a restart, when nothing is listening any more.

mod api;
#[cfg(test)]
mod tests;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::async_runtime::JoinHandle;
use tokio::net::TcpStream;
use tokio::sync::Notify;

use crate::cloud::account::API_BASE_KEY;
use crate::cloud::fake_wire::{Read, read_request, write_reply};
use crate::core::Ctx;
use api::{Answer, FAKE_TOKEN, FakeApi, FakeApiStatus};

/// `settings_kv`: what `cloud.api_base` was before the fake took it, as
/// `{"previous": null}` for absent or `{"previous": "<address>"}`. Its
/// presence is what says the fake owns the setting, so a second start cannot
/// save the fake's own address over the real one.
const PREVIOUS_KEY: &str = "dev.fake_server.previous_api_base";
/// `settings_kv`: the address the fake was started at, for a stop after a
/// restart, when nothing is running to ask.
const ADDRESS_KEY: &str = "dev.fake_server.address";

const API_BODY_CAP: usize = 1024 * 1024;
const REVIEW_BODY_CAP: usize = 2 * 1024 * 1024;
/// Larger than any part this fake hands out.
const STORE_BODY_CAP: usize = 32 * 1024 * 1024;

/// What the connection tasks share with the commands.
struct Shared {
    api: Mutex<FakeApi>,
    released: Notify,
}

impl Shared {
    fn api(&self) -> MutexGuard<'_, FakeApi> {
        self.api.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn release(&self) {
        self.api().release();
        self.released.notify_waiters();
    }

    async fn wait_released(&self, ticket: u64) {
        loop {
            let notified = self.released.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.api().is_held(ticket) {
                return;
            }
            notified.await;
        }
    }
}

/// A fake that is listening. Dropping the handle does not stop it; `stop` does.
pub(crate) struct Running {
    addr: SocketAddr,
    shared: Arc<Shared>,
    handle: JoinHandle<()>,
}

impl Running {
    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn shut_down(self) {
        self.shared.release();
        // The accept loop owns every connection task, so this ends them too.
        self.handle.abort();
    }
}

pub type Slot = Mutex<Option<Running>>;

fn slot_lock(slot: &Slot) -> MutexGuard<'_, Option<Running>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

// ------------------------------------------------------------------ listener

fn body_cap(path: &str) -> usize {
    let path = path.split('?').next().unwrap_or("");
    if path.starts_with("/store/") {
        STORE_BODY_CAP
    } else if path.starts_with("/v1/vods/") && path.ends_with("/review") {
        REVIEW_BODY_CAP
    } else {
        API_BODY_CAP
    }
}

async fn accept_loop(listener: std::net::TcpListener, shared: Arc<Shared>) {
    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
        return;
    };
    let mut connections = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((socket, _)) => {
                    connections.spawn(serve(socket, Arc::clone(&shared)));
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn serve(mut socket: TcpStream, shared: Arc<Shared>) {
    let req = match read_request(&mut socket, body_cap).await {
        Read::Request(req) => req,
        Read::TooLarge(path) => {
            // The store answers plainly; the API in its envelope.
            let out = if path.starts_with("/store/") {
                crate::cloud::fake_wire::reply(400, "the body is too large")
            } else {
                api::too_large_reply()
            };
            write_reply(&mut socket, &out).await;
            return;
        }
        Read::Dropped => return,
    };
    let answer = shared.api().answer(&req, now_ms());
    let out = match answer {
        Answer::Reply(reply) => reply,
        Answer::Hold {
            ticket,
            upload_id,
            part,
        } => {
            if !wait_released_or_gone(&mut socket, &shared, ticket).await {
                return;
            }
            shared.api().store_part(&req, &upload_id, part, now_ms())
        }
    };
    write_reply(&mut socket, &out).await;
}

/// Waits for a held `PUT` to be released. Returns false, with the hold
/// forgotten, when the client closes the connection first.
async fn wait_released_or_gone(socket: &mut TcpStream, shared: &Shared, ticket: u64) -> bool {
    use tokio::io::AsyncReadExt;
    let mut byte = [0u8; 1];
    let released = shared.wait_released(ticket);
    tokio::pin!(released);
    loop {
        tokio::select! {
            () = &mut released => return true,
            read = socket.read(&mut byte) => {
                if matches!(read, Ok(0) | Err(_)) {
                    shared.api().drop_held(ticket);
                    return false;
                }
            }
        }
    }
}

/// Binds 127.0.0.1 on a free port and starts answering.
fn listen() -> Result<Running, String> {
    let socket = std::net::TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| format!("could not listen on 127.0.0.1: {e}"))?;
    socket
        .set_nonblocking(true)
        .map_err(|e| format!("could not set up the listener: {e}"))?;
    let addr = socket
        .local_addr()
        .map_err(|e| format!("could not read the listener's address: {e}"))?;
    let shared = Arc::new(Shared {
        api: Mutex::new(FakeApi::new(addr.port())),
        released: Notify::new(),
    });
    let handle = tauri::async_runtime::spawn(accept_loop(socket, Arc::clone(&shared)));
    Ok(Running {
        addr,
        shared,
        handle,
    })
}

// -------------------------------------------------------------------- status

/// What the panel shows: the fake's own state, and the settings and link that
/// point the daemon at it.
#[derive(Debug, Serialize)]
pub struct FakeServerStatus {
    pub running: bool,
    /// Where the running fake listens.
    pub address: Option<String>,
    /// Where the fake was started, as saved; it outlives a restart.
    pub saved_address: Option<String>,
    /// `cloud.api_base` as stored, `None` when absent.
    pub api_base: Option<String>,
    /// The address saved to be put back. Set only when `previous_saved`.
    pub previous_api_base: Option<String>,
    pub previous_saved: bool,
    pub linked: bool,
    pub linked_api_base: Option<String>,
    /// The daemon points at a fake address and nothing is listening there.
    pub points_at_dead_fake: bool,
    /// What the last start or stop did that the caller should know.
    pub note: Option<String>,
    pub fake: Option<FakeApiStatus>,
}

/// The saved previous address: `None` for nothing saved, `Some(None)` for "was
/// absent".
fn saved_previous(prefs: &std::collections::HashMap<String, String>) -> Option<Option<String>> {
    let raw = prefs.get(PREVIOUS_KEY)?;
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    Some(
        value
            .get("previous")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    )
}

fn status_of(ctx: &Ctx, slot: &Slot, note: Option<String>) -> Result<FakeServerStatus, String> {
    let prefs = ctx.db.get_ui_prefs().map_err(|e| e.to_string())?;
    let link = ctx.cloud.link()?;
    let (running, address, fake) = {
        let guard = slot_lock(slot);
        match guard.as_ref() {
            Some(r) => (true, Some(r.base()), Some(r.shared.api().status())),
            None => (false, None, None),
        }
    };
    let saved_address = prefs.get(ADDRESS_KEY).cloned();
    let api_base = prefs.get(API_BASE_KEY).cloned();
    let previous = saved_previous(&prefs);
    let points_at_dead_fake = !running
        && api_base.is_some()
        && (api_base == saved_address
            || link
                .as_ref()
                .is_some_and(|l| Some(&l.api_base) == saved_address.as_ref()));
    Ok(FakeServerStatus {
        running,
        address,
        saved_address,
        api_base,
        previous_saved: previous.is_some(),
        previous_api_base: previous.flatten(),
        linked: link.is_some(),
        linked_api_base: link.map(|l| l.api_base),
        points_at_dead_fake,
        note,
        fake,
    })
}

// ----------------------------------------------------------------- lifecycle

/// Writes the saved address back, or removes it when there was none.
fn restore_api_base(ctx: &Ctx, previous: Option<String>) -> Result<(), String> {
    match previous {
        Some(v) => ctx.db.set_ui_pref(API_BASE_KEY, &v),
        None => ctx.db.delete_ui_pref(API_BASE_KEY),
    }
    .map_err(|e| format!("could not put {API_BASE_KEY} back: {e}"))
}

fn forget_saved(ctx: &Ctx) {
    let _ = ctx.db.delete_ui_pref(PREVIOUS_KEY);
    let _ = ctx.db.delete_ui_pref(ADDRESS_KEY);
}

/// Starts the fake, points `cloud.api_base` at it and links the fake token.
pub(crate) async fn start(ctx: &Ctx, slot: &Slot) -> Result<FakeServerStatus, String> {
    if slot_lock(slot).is_some() {
        return Err("a fake server is already running".into());
    }
    if ctx.cloud.link()?.is_some() {
        return Err("this PC holds a link: unlink it first, the portal never revokes a token it did not make".into());
    }
    let prefs = ctx.db.get_ui_prefs().map_err(|e| e.to_string())?;
    let running = listen()?;
    let base = running.base();

    // Saved only when nothing is: a second start must not record the fake's own
    // address as the one to put back.
    let saved_now = if prefs.contains_key(PREVIOUS_KEY) {
        false
    } else {
        let saved = serde_json::json!({ "previous": prefs.get(API_BASE_KEY) }).to_string();
        let saved = ctx
            .db
            .set_ui_pref(PREVIOUS_KEY, &saved)
            .map_err(|e| e.to_string());
        if let Err(e) = saved {
            running.shut_down();
            return Err(e);
        }
        true
    };
    let (old_base, old_address) = (
        prefs.get(API_BASE_KEY).cloned(),
        prefs.get(ADDRESS_KEY).cloned(),
    );
    // Puts back what this attempt found, so a failed start changes nothing.
    let undo = |ctx: &Ctx| {
        let _ = restore_api_base(ctx, old_base.clone());
        let _ = match &old_address {
            Some(a) => ctx.db.set_ui_pref(ADDRESS_KEY, a),
            None => ctx.db.delete_ui_pref(ADDRESS_KEY),
        };
        if saved_now {
            let _ = ctx.db.delete_ui_pref(PREVIOUS_KEY);
        }
    };
    let wrote = ctx
        .db
        .set_ui_pref(ADDRESS_KEY, &base)
        .and_then(|()| ctx.db.set_ui_pref(API_BASE_KEY, &base))
        .map_err(|e| e.to_string());
    if let Err(e) = wrote {
        undo(ctx);
        running.shut_down();
        return Err(e);
    }
    if let Err(e) = crate::core::cloud_link_with_token(ctx, FAKE_TOKEN.to_string()).await {
        undo(ctx);
        running.shut_down();
        return Err(format!("could not link to the fake server: {e}"));
    }
    {
        let mut guard = slot_lock(slot);
        if guard.is_some() {
            drop(guard);
            running.shut_down();
            return Err("a fake server is already running".into());
        }
        *guard = Some(running);
    }
    status_of(ctx, slot, None)
}

/// Unlinks what the fake linked, puts `cloud.api_base` back and stops the fake.
pub(crate) async fn stop(ctx: &Ctx, slot: &Slot) -> Result<FakeServerStatus, String> {
    // Every read that can fail comes before the fake leaves its slot, so an
    // error never orphans a listener.
    let prefs = ctx.db.get_ui_prefs().map_err(|e| e.to_string())?;
    let link = ctx.cloud.link()?;
    let running_base = slot_lock(slot).as_ref().map(Running::base);
    let fake_base = running_base.or_else(|| prefs.get(ADDRESS_KEY).cloned());
    let Some(fake_base) = fake_base else {
        return status_of(ctx, slot, Some("no fake server is running".into()));
    };

    let mut notes = Vec::new();
    // Only a link the fake made: after a restart the person may have linked a
    // real server since, and that is not ours to revoke.
    match link {
        Some(link) if link.api_base == fake_base => {
            if let Err(e) = crate::core::cloud_unlink(ctx).await {
                notes.push(format!("could not unlink: {e}"));
            }
        }
        Some(link) => notes.push(format!(
            "left the link to {} alone: the fake server did not make it",
            link.api_base
        )),
        None => {}
    }
    if let Some(running) = slot_lock(slot).take() {
        running.shut_down();
    }

    let current = prefs
        .get(API_BASE_KEY)
        .map(|v| v.trim().trim_end_matches('/').to_string());
    if current.as_deref() == Some(fake_base.as_str()) {
        match saved_previous(&prefs) {
            Some(previous) => {
                if let Err(e) = restore_api_base(ctx, previous) {
                    notes.push(e);
                }
            }
            None => notes.push(format!(
                "no address was saved, so {API_BASE_KEY} was left as it is"
            )),
        }
    } else if prefs.contains_key(API_BASE_KEY) {
        notes.push(format!(
            "left {API_BASE_KEY} alone: it no longer names the fake server"
        ));
    }
    forget_saved(ctx);
    status_of(ctx, slot, (!notes.is_empty()).then(|| notes.join("; ")))
}

// ------------------------------------------------------------------ commands

fn with_fake(
    ctx: &Ctx,
    slot: &Slot,
    act: impl FnOnce(&Shared),
) -> Result<FakeServerStatus, String> {
    {
        let guard = slot_lock(slot);
        let Some(running) = guard.as_ref() else {
            return Err("no fake server is running: start it first".into());
        };
        act(&running.shared);
    }
    status_of(ctx, slot, None)
}

pub fn dev_fake_server_status(ctx: &Ctx) -> Result<FakeServerStatus, String> {
    status_of(ctx, &super::dev_state().fake_server, None)
}

pub async fn dev_fake_server_start(ctx: &Ctx) -> Result<FakeServerStatus, String> {
    start(ctx, &super::dev_state().fake_server).await
}

pub async fn dev_fake_server_stop(ctx: &Ctx) -> Result<FakeServerStatus, String> {
    stop(ctx, &super::dev_state().fake_server).await
}

/// `None` holds the next store `PUT` to arrive; a number holds every `PUT` of
/// that part until `dev_fake_server_release`.
pub fn dev_fake_server_stall(
    ctx: &Ctx,
    part_number: Option<i64>,
) -> Result<FakeServerStatus, String> {
    let part = match part_number {
        None => None,
        Some(n) => Some(
            u32::try_from(n)
                .ok()
                .filter(|n| *n >= 1)
                .ok_or("a part number is 1 or more")?,
        ),
    };
    with_fake(ctx, &super::dev_state().fake_server, |s| {
        s.api().stall(part)
    })
}

pub fn dev_fake_server_release(ctx: &Ctx) -> Result<FakeServerStatus, String> {
    with_fake(ctx, &super::dev_state().fake_server, Shared::release)
}

pub fn dev_fake_server_expire(ctx: &Ctx) -> Result<FakeServerStatus, String> {
    with_fake(ctx, &super::dev_state().fake_server, |s| {
        s.api().expire_all()
    })
}

pub fn dev_fake_server_link_code(ctx: &Ctx, action: String) -> Result<FakeServerStatus, String> {
    let mut outcome = Ok(());
    let status = with_fake(ctx, &super::dev_state().fake_server, |s| {
        outcome = s.api().link_code(&action);
    })?;
    outcome.map(|()| status)
}

pub fn dev_fake_server_quota(ctx: &Ctx, exceeded: bool) -> Result<FakeServerStatus, String> {
    with_fake(ctx, &super::dev_state().fake_server, |s| {
        s.api().set_quota_exceeded(exceeded)
    })
}
