//! The upload queue: one task that reads the rows, asks [`plan::next`] what to
//! do and does it. docs/cloud.md ("Where it sits", "What triggers an upload").
//!
//! The queue decides nothing about when to send, wait or retry. It keeps the
//! facts `plan::next` takes as inputs, which only it can know, and carries out
//! every action in order.
//!
//! ## Automatic upload
//!
//! A settle (`RecordingSettled`) and a pin ([`Handle::pinned`]) each make the
//! queue read the policy and the recording's facts and ask
//! [`auto::decide`]; a yes queues the recording with reason `auto`. A settle
//! plans afterwards whatever the answer, and also when the policy or the facts
//! could not be read, so a row waiting for its recording to settle is let go.
//! A no is logged at debug level only.
//!
//! ## Events
//!
//! The queue and transfer tell the window through one [`Report`]:
//! `uploadStateChanged` after every row write and when the reason a row waits
//! changes, `uploadProgress` as parts are stored (at most twice a second), and
//! `cloudAccountChanged` when the account is linked, unlinked or its cached
//! plan or usage changes, and when pause all changes. The queue owns the timer that sends a figure the
//! rate limit held back.
//!
//! ## What is held in memory
//!
//! - what the server said about a row (`Finished`, `Expired`), from the run's
//!   [`Outcome`];
//! - which rows were started over once (no column holds it);
//! - the account each run began under, and the one a sync read a done for, so a
//!   row is marked done for it only while it is still the linked account;
//! - the account the window was last told of, so a user learned or changed
//!   with no row written is published once;
//! - the read-only and address-changed holds, fed to the plan as an unlinked
//!   account, because transfer leaves the row untouched with no attempt
//!   recorded and the plan has no input for either, so the row would be
//!   prepared again at once. A hold is released by resume all, retry, enqueue,
//!   [`Handle::account_changed`] or a restart;
//! - that the server refused this build's version, for the life of the process;
//! - pause all, which is loaded from `cloud.paused` at start and written there
//!   on each change, so a restart keeps it;
//! - the game phase, as the supervisor publishes it;
//! - whether the connection is metered, as the probe last said, and the choice
//!   and the upload limit from the stored policy (read at start and when
//!   [`Handle::policy_changed`] says it was stored). The probe is read on every
//!   pass, [`Handle::network_changed`] makes a pass, and while any upload is
//!   live it is read again every [`Timing::metered_every`];
//! - the recordings whose review data is due, the backoff of each owed re-send,
//!   and the time before which the server asked for none to be sent (a `429`
//!   with `retryAfter`);
//! - the sync's schedule (asked for, due at, not before), and the plan and
//!   usage the last complete listing read.
//!
//! ## Review data
//!
//! After an upload is `done`, [`review::send`] makes one call, in a slot of its
//! own that `plan::next` decides ([`Action::SendReview`], [`Action::StopReview`]),
//! so it keeps the upload rules: never during a game, while paused, unlinked
//! or too old. A recording is due when its upload is marked `done` and when a
//! later rewrite of its scoreboard or gold curve is reported through
//! [`Handle::review_changed`]. A change while that recording's own send is in
//! flight keeps it due, because the body in flight was built before it.
//!
//! **Those due recordings live in memory only.** A restart forgets them, and a
//! send that fails is dropped. A sync makes a recording due when its VOD's
//! `review` is `null`, which is how a send that was lost is made good. A hold
//! (unlinked, address changed, too old, a game) keeps the recording due; a
//! `429` with a wait keeps it too.
//!
//! **An owed re-send is stored** (`cloud_uploads.review_owed_for`, written by
//! `db::start_repair`) and read from the rows on every pass ([`review::owed`]).
//! A delivery, a `404`, a `400` or a document too large to send clears it.
//! Anything else keeps it: a failure is tried again on the skin's schedule,
//! and a hold or a wait holds it.
//!
//! ## The skin
//!
//! A recording's champion skin is sent for its VOD's cover: [`skin::send`],
//! one call in a slot of its own that `plan::next` decides
//! ([`Action::SendSkin`], [`Action::StopSkin`]), under the same blockers as
//! the review. What is due is worked out from the rows on every pass
//! ([`skin::due`]): a usable `vodId`, a skin, no custom game, and nothing
//! remembered in `cloud_uploads.skin_sent_for` for that `vodId`. That is also
//! how a VOD uploaded before the skin was kept is sent once.
//!
//! **Only the retry schedule is held in memory.** A network error or a `5xx`
//! is tried again on the schedule of [`plan::retry_at`]; a `429` with a wait
//! holds every skin until it is over; a hold keeps it due. A `404` and a `400`
//! are remembered for that `vodId` and not sent again for it. The call never
//! changes the upload.
//!
//! ## Sync
//!
//! [`sync::fetch`] is a future the loop polls, like a review send. It only
//! reads, so a game starting drops it and it stays due. [`sync::when`] decides
//! from the queue's facts whether it starts. When it ends complete, the queue
//! reads the rows again and carries out [`sync::reconcile`]'s changes itself:
//! a row the cloud lists `ready` goes through the done path
//! (`Server::Finished`), a null review goes through
//! [`Handle::review_changed`]'s code, a removed `done` row is deleted by
//! `Db::upload_remove_done`, and an `over_quota` row is `upload_retry`ed.
//! `cloud::sync` writes nothing, and the queue writes a row only after its run
//! has ended; a row with a run or an abort out is not shown to `reconcile` as
//! free. A sync is asked for at start and by each upload that finishes, and
//! otherwise runs every [`Timing::sync_every`].
//!
//! ## The phase
//!
//! `LcuPhase` with a phase sets it. `LcuPhase` with none leaves the last one in
//! place: the supervisor publishes it at every finalize, also when Live Client
//! Data drops in the middle of a game, and the watch starts again afterwards.
//! Only the state machine going `Idle` (the client is gone) clears it. Until a
//! phase has been heard, or `Timing::start_grace` has passed, no plan is made,
//! so a daemon restarted mid-game does not resume a row before it knows a game
//! is on.
//!
//! ## Nothing waits inline
//!
//! The loop awaits only its `select!`. A run (describe, create or resume,
//! parts, complete) and every abort are futures it polls, so a game starting
//! while a `DELETE` is slow still stops the row in flight on time. A row's
//! state is written only after the run's future has ended or been dropped,
//! because transfer writes `completing`, `uploading`, `failed` and
//! `over_quota` without looking at the current state.
//!
//! A game starting (or pause all) gives the run [`Timing::stop_grace`] to end
//! by itself, and then the future is dropped. The deadline is armed once: a
//! later plan that asks again does not move it, and one that stops asking
//! disarms it. Transfer has no cooperative stop, so during the grace a run may
//! start parts that are then dropped, and a resume re-reads and hashes every
//! part the server holds: each stop costs a re-hash of what was sent.
//!
//! `resume` writes `uploading` before it asks the server, also when it then
//! stops as unlinked. The plan's next `Pause` puts such a row back to `paused`.

mod describe;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use describe::fixed::Fixed;
pub use describe::{Describe, OwnReader, Refusal};

use super::account::{self, Account, AccountKey, CloudPlan, CloudUsage, Owner};
use super::address;
use super::audio::{self, Selection, StopOnDrop, UploadCopy};
use super::auto;
use super::pace::Pace;
use super::plan::{self, Action, Answer, WaitReason};
use super::report::{Notice, Report};
use super::review::{self, Sent};
use super::skin;
use super::sync::{self, Fetched};
use super::transfer::{self, AbortResult, Clock, CreateUpload, Ctx, Outcome};
use crate::contract::events::Event;
use crate::db::{
    Adopted, Db, Enqueue, Enqueued, QueueRow, UploadReason, UploadState, VodVisibility,
};
use crate::lcu::GameflowPhase;
use crate::recorder::audio::AudioLayout;
use crate::state_machine::machine::GameState;
use crate::{debug, info, retention, warn};
use futures_util::stream::{FuturesUnordered, StreamExt};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

pub use transfer::Timing as TransferTiming;

/// Two chosen values and transfer's, none of them measured.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// How long a run may finish by itself once it has to stop. docs/cloud.md
    /// says five seconds.
    pub stop_grace: Duration,
    /// How long to wait for a first phase before planning anyway. A client
    /// that is running publishes one within a second or two of the watch
    /// starting; ten seconds is generous and a daemon with no League client
    /// is not held up longer.
    pub start_grace: Duration,
    /// How often a sync runs while linked. docs/cloud.md says thirty minutes.
    pub sync_every: Duration,
    /// How often the connection is asked again whether it is metered, while an
    /// upload is live: the event is the fast path, and this catches one that
    /// was missed.
    pub metered_every: Duration,
    pub transfer: TransferTiming,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            stop_grace: Duration::from_secs(5),
            start_grace: Duration::from_secs(10),
            sync_every: Duration::from_secs(30 * 60),
            metered_every: Duration::from_secs(60),
            transfer: TransferTiming::default(),
        }
    }
}

/// Why a row is waiting, for the list: the plan's reason, or one the queue
/// holds itself.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UploadWait {
    /// The server refused this build's version.
    ClientTooOld,
    /// No account is linked.
    Unlinked,
    PausedByUser,
    /// The connection is metered, and the setting says to wait on one.
    Metered,
    /// A game is on.
    Game,
    NotSettled,
    NoDiskSpace,
    /// Backing off after a failed attempt, until this time (unix milliseconds).
    Backoff {
        until: i64,
    },
    /// Queued behind the upload of another recording.
    #[serde(rename_all = "camelCase")]
    Behind {
        recording_id: i64,
    },
    /// The server said the account is read-only. Held until the user asks again.
    ReadOnly,
    /// `cloud.api_base` is not where the token was issued.
    AddressChanged,
}

impl UploadWait {
    fn from_plan(why: &WaitReason) -> Self {
        match why {
            WaitReason::ClientTooOld => Self::ClientTooOld,
            WaitReason::Unlinked => Self::Unlinked,
            WaitReason::PausedByUser => Self::PausedByUser,
            WaitReason::Metered => Self::Metered,
            WaitReason::Game => Self::Game,
            WaitReason::NotSettled => Self::NotSettled,
            WaitReason::NoDiskSpace => Self::NoDiskSpace,
            WaitReason::Backoff { until } => Self::Backoff { until: *until },
            WaitReason::Behind(other) => Self::Behind {
                recording_id: *other,
            },
        }
    }
}

/// One row of the list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct UploadEntry {
    pub recording_id: i64,
    pub state: UploadState,
    pub reason: UploadReason,
    pub queued_at: i64,
    pub source_bytes: i64,
    /// Finished parts only.
    pub bytes_sent: i64,
    pub attempts: u32,
    pub next_attempt_at: Option<i64>,
    /// The server's text, shortened; shown as text and never as HTML.
    pub last_error: Option<String>,
    pub waiting: Option<UploadWait>,
    /// As of the last sync; `None` before one has read it, and on a row that
    /// is not done.
    pub visibility: Option<VodVisibility>,
    /// The VOD's address on the site, for a done row whose stored link names a
    /// server that has one. See `cloud::address`.
    pub vod_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    ReadOnly,
    AddressChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Server {
    Finished,
    Expired,
}

enum Msg {
    Enqueue(i64, oneshot::Sender<Result<Enqueued, String>>),
    Cancel(i64, oneshot::Sender<Result<(), String>>),
    Retry(i64, oneshot::Sender<Result<bool, String>>),
    PauseAll,
    ResumeAll,
    /// Linked or unlinked. What the link just read, when it read anything.
    AccountChanged(Option<(CloudPlan, CloudUsage)>),
    SyncRequested,
    List(oneshot::Sender<Result<Vec<UploadEntry>, String>>),
    Phase(GameflowPhase),
    Idle,
    /// A recording finished settling.
    Settled(i64),
    /// A recording was pinned.
    Pinned(i64),
    ReviewChanged(Vec<i64>),
    /// A re-send of review data was written to the library: make a pass.
    ReviewOwed,
    /// The stored policy changed: read the cap and the metered choice again.
    PolicyChanged,
    /// Windows says the network changed.
    NetworkChanged,
    CachedAccount(oneshot::Sender<Option<(CloudPlan, CloudUsage)>>),
}

/// What the rest of the daemon holds. Cloneable.
#[derive(Clone)]
pub struct Handle {
    tx: mpsc::UnboundedSender<Msg>,
}

const GONE: &str = "the upload queue is not running";

impl Handle {
    async fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> Msg) -> Result<T, String> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(make(reply)).map_err(|_| GONE.to_string())?;
        answer.await.map_err(|_| GONE.to_string())
    }

    /// Queues a finished recording, as the user asked. A row already live or
    /// done is left alone.
    pub async fn enqueue(&self, recording_id: i64) -> Result<Enqueued, String> {
        self.ask(|r| Msg::Enqueue(recording_id, r)).await?
    }

    /// Cancels an upload, aborting the server's if it has one.
    pub async fn cancel(&self, recording_id: i64) -> Result<(), String> {
        self.ask(|r| Msg::Cancel(recording_id, r)).await?
    }

    /// Asks again for a failed or over-quota upload, or ends a live one's
    /// wait. Answers whether a row changed.
    pub async fn retry(&self, recording_id: i64) -> Result<bool, String> {
        self.ask(|r| Msg::Retry(recording_id, r)).await?
    }

    /// A recording was pinned: under "pinned only" the queue queues it.
    /// Unpinning is not reported, because it cancels nothing.
    pub fn pinned(&self, recording_id: i64) {
        let _ = self.tx.send(Msg::Pinned(recording_id));
    }

    pub fn pause_all(&self) {
        let _ = self.tx.send(Msg::PauseAll);
    }

    /// Also releases the read-only and address-changed holds.
    pub fn resume_all(&self) {
        let _ = self.tx.send(Msg::ResumeAll);
    }

    pub async fn list(&self) -> Result<Vec<UploadEntry>, String> {
        self.ask(Msg::List).await?
    }

    /// The account was linked or unlinked, or a `401` unlinked it: releases
    /// the holds, plans again and tells the window. `read` is the plan and
    /// usage the link just read, kept as the cache while a link is stored.
    pub fn account_changed(&self, read: Option<(CloudPlan, CloudUsage)>) {
        let _ = self.tx.send(Msg::AccountChanged(read));
    }

    /// Asks for a sync as soon as one may run.
    pub fn sync_soon(&self) {
        let _ = self.tx.send(Msg::SyncRequested);
    }

    /// The scoreboard or gold curve of these recordings was rewritten. Each
    /// whose upload is `done` has its review data sent again; the others send
    /// the current data when they complete.
    pub fn review_changed(&self, ids: Vec<i64>) {
        if !ids.is_empty() {
            let _ = self.tx.send(Msg::ReviewChanged(ids));
        }
    }

    /// Makes a pass, which sends what the rows say is owed
    /// (`cloud_uploads.review_owed_for`) and any skin that is due. The ids are
    /// not passed: a pass may already have sent one.
    pub fn review_owed(&self) {
        let _ = self.tx.send(Msg::ReviewOwed);
    }

    /// The upload policy was stored: the speed limit and the metered choice
    /// apply from now (a part in flight finishes at the old limit).
    pub fn policy_changed(&self) {
        let _ = self.tx.send(Msg::PolicyChanged);
    }

    /// Windows says the network changed, so the connection may have become
    /// metered, or stopped being so.
    pub fn network_changed(&self) {
        let _ = self.tx.send(Msg::NetworkChanged);
    }

    /// The plan and usage the last complete sync read, or `None` before one,
    /// after the account changed, and whenever no account is linked.
    pub async fn cached_account(&self) -> Result<Option<(CloudPlan, CloudUsage)>, String> {
        self.ask(Msg::CachedAccount).await
    }

    /// Shown every event the daemon publishes. Only the three the queue acts
    /// on are passed on; nothing else is cloned or queued.
    pub fn on_event(&self, event: &Event) {
        let msg = match event {
            Event::LcuPhase {
                phase: Some(phase), ..
            } => Msg::Phase(phase.clone()),
            Event::StateChanged {
                state: GameState::Idle,
                ..
            } => Msg::Idle,
            Event::RecordingSettled { recording_id } => Msg::Settled(*recording_id),
            _ => return,
        };
        let _ = self.tx.send(msg);
    }
}

type RunFuture = Pin<Box<dyn Future<Output = Outcome> + Send>>;
type ReviewFuture = Pin<Box<dyn Future<Output = Sent> + Send>>;
type SkinFuture = Pin<Box<dyn Future<Output = skin::Sent> + Send>>;
type SyncFuture = Pin<Box<dyn Future<Output = Fetched> + Send>>;
type AbortFuture = Pin<Box<dyn Future<Output = (i64, AbortResult)> + Send>>;

struct Run {
    id: i64,
    future: RunFuture,
}

struct ReviewRun {
    id: i64,
    /// The `vodId` the row owed a re-send for when the call was started.
    owed: Option<String>,
    future: ReviewFuture,
}

struct SkinRun {
    id: i64,
    /// The `vodId` the plan saw when it started the call.
    vod_id: String,
    future: SkinFuture,
}

/// How a skin call, or an owed review send, for one `vodId` is backing off.
/// Memory only.
struct Retry {
    vod_id: String,
    failures: u32,
    /// Not tried again before this time (unix milliseconds).
    not_before: i64,
}

#[derive(Clone, Copy)]
enum RunKind {
    Prepare,
    StartOver,
    Resume,
}

/// Whether the connection is metered now: a probe like the clock, so a test
/// decides it.
pub type MeteredProbe = dyn Fn() -> bool + Send + Sync;

/// Starts the queue's task. The task ends when every [`Handle`] is dropped;
/// the returned join handle lets a test end it sooner.
#[allow(clippy::too_many_arguments)]
pub fn spawn(
    db: Arc<Db>,
    account: Arc<Account>,
    describe: Arc<dyn Describe>,
    recordings_dir: PathBuf,
    now: Arc<Clock>,
    timing: Timing,
    report: Arc<Report>,
    metered: Arc<MeteredProbe>,
    copier: Arc<dyn UploadCopy>,
) -> (Handle, tokio::task::JoinHandle<()>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let now_fn = Arc::clone(&now);
    let paused = db.get_uploads_paused().unwrap_or_else(|e| {
        warn!(
            "cloud",
            "could not read the pause flag, starting unpaused: {e}"
        );
        false
    });
    let policy = db.get_cloud_policy().unwrap_or_else(|e| {
        warn!(
            "cloud",
            "could not read the upload policy, using the default: {e}"
        );
        auto::CloudPolicy::default()
    });
    sweep_copies(&db);
    let pace = Arc::new(Pace::new());
    pace.set_cap(policy.max_upload_kbps);
    let published_key = account.linked_key();
    let queue = Queue {
        pace,
        on_metered: policy.metered,
        metered_probe: metered,
        copier,
        copy_needed: HashMap::new(),
        metered: false,
        metered_recheck_at: None,
        db,
        account,
        describe,
        recordings_dir,
        now,
        timing,
        report,
        server: HashMap::new(),
        started_over: HashSet::new(),
        hold: None,
        client_too_old: false,
        paused,
        phase: None,
        ready: false,
        start_at: Some(Instant::now() + timing.start_grace),
        run: None,
        aborts: FuturesUnordered::new(),
        aborting: HashSet::new(),
        stop_at: None,
        replan: false,
        wake_at: None,
        waits: HashMap::new(),
        reviews_due: Vec::new(),
        visibility_pending: HashMap::new(),
        review: None,
        review_stop_at: None,
        review_not_before: None,
        review_retry: HashMap::new(),
        review_became_due: false,
        skin: None,
        skin_stop_at: None,
        skin_not_before: None,
        skin_retry: HashMap::new(),
        sync: None,
        // The start-up sync is asked for here, and runs once the queue is
        // ready and an account is linked. Unlinked then, the request is
        // dropped, and a link does not bring it back.
        sync_requested: true,
        // Not due at spawn: the first timer sync is a period after the start,
        // and a link restarts the period (`Msg::AccountChanged`).
        sync_next_at: (now_fn)().saturating_add(every_ms(timing)),
        sync_not_before: 0,
        sync_wake_at: None,
        cloud_cache: None,
        done_keys: HashMap::new(),
        published_key,
    };
    (Handle { tx }, tokio::spawn(queue.run(rx)))
}

struct Queue {
    /// The upload speed limit, shared by every part sent at once.
    pace: Arc<Pace>,
    /// What a metered connection does, from the stored policy.
    on_metered: auto::MeteredChoice,
    metered_probe: Arc<MeteredProbe>,
    /// The upload copy's file system and ffmpeg.
    copier: Arc<dyn UploadCopy>,
    /// Rows that need an upload copy there is no room for yet, with the bytes
    /// asked for (the recording's size and the recording floor). Memory only.
    copy_needed: HashMap<i64, u64>,
    /// What the probe said at the last pass.
    metered: bool,
    /// When the probe is asked again, while an upload is live.
    metered_recheck_at: Option<Instant>,
    db: Arc<Db>,
    account: Arc<Account>,
    describe: Arc<dyn Describe>,
    recordings_dir: PathBuf,
    now: Arc<Clock>,
    timing: Timing,
    report: Arc<Report>,
    server: HashMap<i64, Server>,
    started_over: HashSet<i64>,
    hold: Option<Hold>,
    client_too_old: bool,
    paused: bool,
    phase: Option<GameflowPhase>,
    /// A phase has been heard or the start grace has passed.
    ready: bool,
    start_at: Option<Instant>,
    run: Option<Run>,
    aborts: FuturesUnordered<AbortFuture>,
    /// Rows with an abort out. They are not shown to the plan: a row being
    /// cancelled must not take the one slot.
    aborting: HashSet<i64>,
    /// When the run in flight is dropped if it has not ended.
    stop_at: Option<Instant>,
    /// An action dropped the run in flight, so the plan is stale.
    replan: bool,
    wake_at: Option<i64>,
    waits: HashMap<i64, WaitReason>,
    /// Recordings whose review data is to be sent, in the order they became
    /// due, each once. Memory only.
    reviews_due: Vec<i64>,
    /// A visibility a sync read for a row it asked to be marked done. Written
    /// when the row is done, because only a done row takes one. Memory only.
    visibility_pending: HashMap<i64, VodVisibility>,
    review: Option<ReviewRun>,
    /// When the review in flight is dropped if it has not ended.
    review_stop_at: Option<Instant>,
    /// No review data is sent before this time (unix milliseconds).
    review_not_before: Option<i64>,
    /// The backoff of each owed review send that did not settle.
    review_retry: HashMap<i64, Retry>,
    /// An id became due during this pass, so the plan is stale.
    review_became_due: bool,
    /// The skin call in flight. Its own slot: it neither takes nor waits for
    /// the upload's.
    skin: Option<SkinRun>,
    /// When the skin call in flight is dropped if it has not ended.
    skin_stop_at: Option<Instant>,
    /// No skin is sent before this time (unix milliseconds).
    skin_not_before: Option<i64>,
    /// The backoff of each recording whose skin call did not settle.
    skin_retry: HashMap<i64, Retry>,
    /// The listing in flight. It only reads; a game or an account change
    /// drops it.
    sync: Option<SyncFuture>,
    /// Something asked for a sync: the start, or an upload that completed.
    sync_requested: bool,
    /// The timer: the next sync is due then (unix milliseconds).
    sync_next_at: i64,
    /// A `429` on the listing: no sync before this time, or zero.
    sync_not_before: i64,
    sync_wake_at: Option<i64>,
    /// What the last complete sync read of `/v1/me`. Memory only: no column
    /// and no setting hold it.
    cloud_cache: Option<(CloudPlan, CloudUsage)>,
    /// The account held when each run started, or the listing's account for a
    /// done a sync asked for. A row is marked done for it only while it is
    /// still the linked one. Memory only.
    done_keys: HashMap<i64, AccountKey>,
    /// The account the window was last told of, so a key learned or changed
    /// without a row written is published once. Memory only.
    published_key: Option<AccountKey>,
}

/// Records a send for `vod_id` that did not settle: one more step on
/// [`plan::retry_at`]'s schedule, and at least the step after `from`.
fn back_off(retries: &mut HashMap<i64, Retry>, id: i64, vod_id: &str, from: u32, now: i64) {
    let failures = match retries.get(&id) {
        Some(r) if r.vod_id == vod_id => r.failures.max(from).saturating_add(1),
        _ => from.max(1),
    };
    retries.insert(
        id,
        Retry {
            vod_id: vod_id.to_string(),
            failures,
            not_before: plan::retry_at(now, failures, None),
        },
    );
}

fn every_ms(timing: Timing) -> i64 {
    i64::try_from(timing.sync_every.as_millis()).unwrap_or(i64::MAX)
}

async fn next_sync(sync: &mut Option<SyncFuture>) -> Fetched {
    match sync {
        Some(future) => {
            let fetched = future.as_mut().await;
            *sync = None;
            fetched
        }
        None => std::future::pending().await,
    }
}

async fn next_review(review: &mut Option<ReviewRun>) -> (i64, Option<String>, Sent) {
    match review {
        Some(r) => {
            let sent = r.future.as_mut().await;
            let (id, owed) = (r.id, r.owed.take());
            *review = None;
            (id, owed, sent)
        }
        None => std::future::pending().await,
    }
}

async fn next_skin(skin: &mut Option<SkinRun>) -> (i64, String, skin::Sent) {
    match skin {
        Some(s) => {
            let sent = s.future.as_mut().await;
            let (id, vod_id) = (s.id, std::mem::take(&mut s.vod_id));
            *skin = None;
            (id, vod_id, sent)
        }
        None => std::future::pending().await,
    }
}

async fn next_run(run: &mut Option<Run>) -> (i64, Outcome) {
    match run {
        Some(r) => {
            let outcome = r.future.as_mut().await;
            let id = r.id;
            *run = None;
            (id, outcome)
        }
        None => std::future::pending().await,
    }
}

async fn next_abort(aborts: &mut FuturesUnordered<AbortFuture>) -> (i64, AbortResult) {
    match aborts.next().await {
        Some(done) => done,
        None => std::future::pending().await,
    }
}

async fn at(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending().await,
    }
}

impl Queue {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Msg>) {
        loop {
            let wake = self.wake_at.map(|t| {
                Instant::now() + Duration::from_millis(u64::try_from(t - (self.now)()).unwrap_or(0))
            });
            let sync_wake = self.sync_wake_at.map(|t| {
                Instant::now() + Duration::from_millis(u64::try_from(t - (self.now)()).unwrap_or(0))
            });
            tokio::select! {
                msg = rx.recv() => match msg {
                    Some(msg) => self.handle(msg),
                    None => return,
                },
                (id, outcome) = next_run(&mut self.run) => {
                    self.stop_at = None;
                    self.run_ended(id, outcome);
                }
                (id, owed, sent) = next_review(&mut self.review) => {
                    self.review_stop_at = None;
                    self.review_ended(id, owed, sent);
                }
                () = at(self.review_stop_at) => {
                    self.review_stop_at = None;
                    if let Some(run) = self.review.take() {
                        info!("cloud", "review data of recording {}: stopped, the grace is over", run.id);
                        // It was not sent.
                        self.push_due_front(run.id);
                    }
                    self.pass();
                }
                (id, vod_id, sent) = next_skin(&mut self.skin) => {
                    self.skin_stop_at = None;
                    self.skin_ended(id, vod_id, sent);
                }
                () = at(self.skin_stop_at) => {
                    self.skin_stop_at = None;
                    if let Some(run) = self.skin.take() {
                        // Not sent, so it is still due.
                        info!("cloud", "skin of recording {}: stopped, the grace is over", run.id);
                    }
                    self.pass();
                }
                (id, result) = next_abort(&mut self.aborts) => self.abort_ended(id, result),
                // A progress figure the rate limit held back. Only while a run
                // is in flight: nothing else stores parts.
                () = self.report.flush(&*self.now), if self.run.is_some() => {}
                () = at(self.stop_at) => {
                    self.stop_at = None;
                    if let Some(run) = self.run.take() {
                        info!("cloud", "upload {}: stopped, the grace is over", run.id);
                    }
                    self.pass();
                }
                () = at(self.start_at) => {
                    self.start_at = None;
                    self.ready = true;
                    self.pass();
                }
                () = at(wake) => {
                    self.wake_at = None;
                    self.pass();
                }
                fetched = next_sync(&mut self.sync) => self.sync_ended(fetched),
                () = at(sync_wake) => {
                    self.sync_wake_at = None;
                    self.pass();
                }
                () = at(self.metered_recheck_at) => {
                    self.metered_recheck_at = None;
                    // A missed event costs at most this long.
                    if (self.metered_probe)() != self.metered {
                        self.pass();
                    } else {
                        self.arm_metered_recheck(true);
                    }
                }
            }
        }
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Enqueue(id, reply) => {
                let _ = reply.send(self.enqueue(id));
            }
            Msg::Cancel(id, reply) => {
                let _ = reply.send(self.cancel(id));
            }
            Msg::Retry(id, reply) => {
                let _ = reply.send(self.retry(id));
            }
            Msg::PauseAll => self.set_paused(true),
            Msg::ResumeAll => {
                self.hold = None;
                self.set_paused(false);
            }
            Msg::AccountChanged(read) => {
                self.hold = None;
                // What was listed, asked or cached belongs to the old link,
                // and a new one waits a period for its first timed sync.
                self.sync = None;
                self.sync_requested = false;
                self.sync_not_before = 0;
                self.sync_next_at = (self.now)().saturating_add(every_ms(self.timing));
                // What the link read is kept only while the store still holds
                // a link: an unlink, or a `401`, may have come since.
                let linked = matches!(self.account.link(), Ok(Some(_)));
                self.cloud_cache = if linked { read } else { None };
                self.publish_account();
                self.pass();
            }
            Msg::SyncRequested => {
                self.sync_requested = true;
                self.pass();
            }
            Msg::List(reply) => {
                let _ = reply.send(self.list());
            }
            Msg::Phase(phase) => {
                self.phase = Some(phase);
                self.start_at = None;
                self.ready = true;
                self.pass();
            }
            Msg::Idle => {
                self.phase = None;
                self.pass();
            }
            Msg::Settled(id) => {
                self.auto(id, auto::Trigger::Settled);
                // Planning follows whatever the policy said, so a row waiting
                // for this recording to settle is let go.
                self.pass();
            }
            Msg::Pinned(id) => {
                self.auto(id, auto::Trigger::Pinned);
                self.pass();
            }
            Msg::ReviewOwed => self.pass(),
            Msg::ReviewChanged(ids) => {
                self.review_changed(&ids);
                self.pass();
            }
            Msg::PolicyChanged => {
                match self.db.get_cloud_policy() {
                    Ok(policy) => {
                        self.pace.set_cap(policy.max_upload_kbps);
                        self.on_metered = policy.metered;
                        // A copy that waited for room may not be needed under
                        // the new choice; the next prepare asks again.
                        self.copy_needed.clear();
                    }
                    Err(e) => warn!("cloud", "could not read the upload policy: {e}"),
                }
                self.pass();
            }
            Msg::NetworkChanged => self.pass(),
            Msg::CachedAccount(reply) => {
                // A `401` unlinks without a message, so the store decides.
                let linked = matches!(self.account.link(), Ok(Some(_)));
                if !linked {
                    self.cloud_cache = None;
                }
                let _ = reply.send(self.cloud_cache.clone());
            }
        }
    }

    /// Each of these recordings whose upload is `done` and has a vodId is due
    /// for its review data again.
    fn review_changed(&mut self, ids: &[i64]) -> usize {
        let mut due = 0;
        for &id in ids {
            if matches!(
                self.db.upload_row(id),
                Ok(Some(row)) if row.state == UploadState::Done && row.vod_id.is_some()
            ) {
                self.push_due(id);
                due += 1;
            }
        }
        due
    }

    // ------------------------------------------------------------ the user

    fn enqueue(&mut self, id: i64) -> Result<Enqueued, String> {
        let result = self.enqueue_as(id, UploadReason::Manual)?;
        self.pass();
        Ok(result)
    }

    /// Queues the recording itself when the policy says so. Reads the policy
    /// and the row's facts now, and does nothing on a refusal or an error: the
    /// person's own Upload still works. Quiet when the answer is no.
    fn auto(&mut self, id: i64, trigger: auto::Trigger) {
        let policy = match self.db.get_cloud_policy() {
            Ok(policy) => policy,
            Err(e) => {
                warn!("cloud", "automatic upload: could not read the policy: {e}");
                return;
            }
        };
        let facts = match self.db.upload_auto_facts(id) {
            Ok(Some(facts)) => facts,
            Ok(None) => {
                debug!("cloud", "automatic upload: recording {id} is gone");
                return;
            }
            Err(e) => {
                warn!(
                    "cloud",
                    "automatic upload: could not read recording {id}: {e}"
                );
                return;
            }
        };
        let linked = matches!(self.account.link(), Ok(Some(_)));
        if !auto::decide(&policy, trigger, &facts, linked) {
            debug!(
                "cloud",
                "automatic upload: recording {id} not queued ({})",
                trigger.as_str()
            );
            return;
        }
        match self.enqueue_as(id, UploadReason::Auto) {
            Ok(_) => info!(
                "cloud",
                "automatic upload: queued recording {id} ({})",
                trigger.as_str()
            ),
            Err(e) => warn!("cloud", "automatic upload: recording {id} not queued: {e}"),
        }
    }

    /// Writes the row and tells the window; planning is the caller's.
    fn enqueue_as(&mut self, id: i64, reason: UploadReason) -> Result<Enqueued, String> {
        // The abort's answer decides what the row is (`AlreadyFinished`
        // makes it `done`), and a new create would clear the upload it is
        // aborting.
        if self.aborting.contains(&id) {
            return Err(
                "the cancel is still being sent to the server; try again in a moment".to_string(),
            );
        }
        let source = self
            .db
            .upload_source(id)
            .map_err(|e| e.to_string())?
            .ok_or("there is no such recording")?;
        if !source.1 {
            return Err("the recording is still being recorded".to_string());
        }
        let bytes = std::fs::metadata(&source.0)
            .map_err(|e| format!("could not read the recording: {}", e.kind()))?
            .len();
        let bytes = i64::try_from(bytes).map_err(|_| "the recording is too large".to_string())?;
        refused_file_unchanged(&self.db, id)?;
        // A done row of another account starts again on the linked one.
        let restart_done = match self.db.upload_row(id).map_err(|e| e.to_string())? {
            Some(row) if row.state == UploadState::Done => {
                let pair = self.account.linked_pair();
                owner_of(row.account.as_ref(), &pair) == Owner::Other
            }
            _ => false,
        };
        let result = self
            .db
            .upload_enqueue_with(
                id,
                &Enqueue {
                    candidate_id: &uuid::Uuid::new_v4().to_string(),
                    source_path: &source.0,
                    source_bytes: bytes,
                    reason,
                    now: (self.now)(),
                    restart_done,
                },
            )
            .map_err(|e| e.to_string())?;
        if result != Enqueued::AlreadyQueued {
            self.forget(id);
            self.hold = None;
            self.row_written(id);
        }
        Ok(result)
    }

    fn cancel(&mut self, id: i64) -> Result<(), String> {
        let row = self
            .db
            .upload_row(id)
            .map_err(|e| e.to_string())?
            .ok_or("there is no upload for this recording")?;
        if matches!(row.state, UploadState::Done | UploadState::Cancelled) {
            return Ok(());
        }
        self.drop_run_if(id);
        self.begin_cancel(id, row.upload_id.is_some());
        self.pass();
        Ok(())
    }

    fn retry(&mut self, id: i64) -> Result<bool, String> {
        refused_file_unchanged(&self.db, id)?;
        let changed = self.db.upload_retry(id).map_err(|e| e.to_string())?;
        if changed {
            self.forget(id);
            self.hold = None;
            self.row_written(id);
        }
        self.pass();
        Ok(changed)
    }

    fn list(&self) -> Result<Vec<UploadEntry>, String> {
        let rows = self.db.upload_queue_rows().map_err(|e| e.to_string())?;
        let pair = self.account.linked_pair();
        let api_base = pair.0.clone();
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let id = row.upload.recording_id;
                let done = row.upload.state == UploadState::Done;
                let owner = owner_of(row.upload.account.as_ref(), &pair);
                // A copy on another account is not this account's upload.
                if done && owner == Owner::Other {
                    return None;
                }
                let waiting = self.waits.get(&id).map(|why| match (why, self.hold) {
                    (WaitReason::Unlinked, Some(Hold::ReadOnly)) => UploadWait::ReadOnly,
                    (WaitReason::Unlinked, Some(Hold::AddressChanged)) => {
                        UploadWait::AddressChanged
                    }
                    (why, _) => UploadWait::from_plan(why),
                });
                // The VOD id belongs to the server the row names.
                let own_address = row
                    .upload
                    .account
                    .as_ref()
                    .is_some_and(|a| Some(&a.api_base) == api_base.as_ref());
                let vod_url = match (&api_base, &row.upload.vod_id) {
                    (Some(base), Some(vod_id)) if done && own_address => {
                        address::vod_address(base, vod_id)
                    }
                    _ => None,
                };
                Some(UploadEntry {
                    recording_id: id,
                    state: row.upload.state,
                    reason: row.reason,
                    queued_at: row.queued_at,
                    source_bytes: row.upload.source_bytes,
                    bytes_sent: row.upload.bytes_sent,
                    attempts: row.upload.attempts,
                    next_attempt_at: row.upload.next_attempt_at,
                    last_error: row.upload.last_error,
                    waiting,
                    visibility: row.upload.visibility.filter(|_| done),
                    vod_url,
                })
            })
            .collect())
    }

    // ---------------------------------------------------------------- plan

    /// Plans once and carries it out.
    fn pass(&mut self) {
        if !self.ready {
            return;
        }
        let mut rows = match self.db.upload_queue_rows() {
            Ok(rows) => rows,
            Err(e) => {
                warn!("cloud", "could not read the upload queue: {e}");
                return;
            }
        };
        if self.repair_copies(&rows)
            && let Ok(again) = self.db.upload_queue_rows()
        {
            rows = again;
        }
        let live: HashSet<i64> = rows
            .iter()
            .filter(|r| {
                !matches!(
                    r.upload.state,
                    UploadState::Done
                        | UploadState::Failed
                        | UploadState::OverQuota
                        | UploadState::Cancelled
                )
            })
            .map(|r| r.upload.recording_id)
            .collect();
        self.server.retain(|id, _| live.contains(id));
        self.started_over.retain(|id| live.contains(id));
        let pair = self.account.linked_pair();
        if pair.1 != self.published_key {
            // A row becomes the linked account's or another's when the key is
            // learned or changes, though no row was written.
            self.published_key = pair.1.clone();
            self.publish_account();
        }
        let owner_of_row = |r: &QueueRow| owner_of(r.upload.account.as_ref(), &pair);
        // A due review stays while its row exists, is `done`, has a vodId and
        // is not another account's. It is sent only for the linked account's.
        let sendable: HashSet<i64> = rows
            .iter()
            .filter(|r| {
                r.upload.state == UploadState::Done
                    && r.upload.vod_id.is_some()
                    && owner_of_row(r) != Owner::Other
            })
            .map(|r| r.upload.recording_id)
            .collect();
        self.reviews_due.retain(|id| sendable.contains(id));
        let mine: HashSet<i64> = rows
            .iter()
            .filter(|r| r.upload.state == UploadState::Done && owner_of_row(r) == Owner::Mine)
            .map(|r| r.upload.recording_id)
            .collect();
        // Owed re-sends come from the rows, after the ones due in memory;
        // only their backoff is remembered.
        let owed = review::owed(&rows);
        self.review_retry
            .retain(|id, r| owed.iter().any(|(i, v)| i == id && *v == r.vod_id));
        let mut ids: Vec<i64> = self
            .reviews_due
            .iter()
            .copied()
            .filter(|id| mine.contains(id))
            .collect();
        for (id, _) in &owed {
            if mine.contains(id) && !ids.contains(id) {
                ids.push(*id);
            }
        }
        let reviews_now: Vec<plan::Due> = ids
            .into_iter()
            .map(|id| plan::Due {
                recording_id: id,
                not_before_ms: self.review_retry.get(&id).map(|r| r.not_before),
            })
            .collect();
        if let Some(run) = &self.review
            && !rows.iter().any(|r| r.upload.recording_id == run.id)
        {
            self.review = None;
            self.review_stop_at = None;
        }
        // The skins due come from the rows; only the backoff is remembered, and
        // only for the `vodId` it was earned on.
        let skin_rows: Vec<QueueRow> = rows
            .iter()
            .filter(|r| {
                r.upload.state != UploadState::Done || mine.contains(&r.upload.recording_id)
            })
            .cloned()
            .collect();
        let skin_due = skin::due(&skin_rows);
        self.skin_retry
            .retain(|id, r| skin_due.iter().any(|(i, v)| i == id && *v == r.vod_id));
        if let Some(run) = &self.skin
            && !rows.iter().any(|r| r.upload.recording_id == run.id)
        {
            self.skin = None;
            self.skin_stop_at = None;
        }
        let skins_due: Vec<plan::Due> = skin_due
            .iter()
            .map(|(id, _)| plan::Due {
                recording_id: *id,
                not_before_ms: self.skin_retry.get(id).map(|r| r.not_before),
            })
            .collect();
        // A row deleted (retention, or a delete that cascaded) takes its
        // upload with it, so its run stops now. The server's upload is left
        // to expire.
        if let Some(run) = &self.run
            && !live.contains(&run.id)
        {
            warn!(
                "cloud",
                "upload {}: the row is gone, the run is dropped", run.id
            );
            self.run = None;
            self.stop_at = None;
        }

        let plan_rows: Vec<plan::Row> = rows
            .iter()
            .filter(|r| !self.aborting.contains(&r.upload.recording_id))
            .map(|r| self.plan_row(r))
            .collect();
        let linked = self.hold.is_none() && matches!(self.account.link(), Ok(Some(_)));
        let metered = (self.metered_probe)();
        if metered != self.metered {
            self.metered = metered;
            match (metered, self.on_metered) {
                (false, _) => info!("cloud", "the connection is no longer metered"),
                (true, auto::MeteredChoice::Pause) => {
                    info!("cloud", "the connection is metered: uploads wait")
                }
                (true, auto::MeteredChoice::Upload) => {
                    info!(
                        "cloud",
                        "the connection is metered: uploads carry on, as set"
                    )
                }
            }
        }
        let actions = plan::next(&plan::Inputs {
            rows: &plan_rows,
            phase: self.phase.as_ref(),
            settings: plan::Settings {
                paused: self.paused,
                on_metered: self.on_metered,
            },
            metered,
            account: if linked {
                plan::AccountState::Linked
            } else {
                plan::AccountState::Unlinked
            },
            client_too_old: self.client_too_old,
            free_disk_bytes: self.copier.free_bytes(&self.recordings_dir),
            in_flight: self.run.as_ref().map(|r| r.id),
            now_ms: (self.now)(),
            reviews_due: &reviews_now,
            review_in_flight: self.review.as_ref().map(|r| r.id),
            review_not_before_ms: self.review_not_before,
            skins_due: &skins_due,
            skin_in_flight: self.skin.as_ref().map(|r| r.id),
            skin_not_before_ms: self.skin_not_before,
        });
        self.carry_out(actions, &rows);
        self.arm_metered_recheck(!live.is_empty());
        self.plan_sync();
        // An action that ended the run in flight frees the slot, and nothing
        // else would plan again: the other rows were told to wait behind it.
        let replan = std::mem::take(&mut self.replan) && self.run.is_none();
        // A review that became due in this pass was not in the plan it came
        // from, and no run's end is coming to plan again.
        let due = std::mem::take(&mut self.review_became_due);
        if replan || due {
            self.pass();
        }
    }

    fn plan_row(&self, r: &QueueRow) -> plan::Row {
        let id = r.upload.recording_id;
        plan::Row {
            recording_id: id,
            state: r.upload.state,
            reason: r.reason,
            queued_at: r.queued_at,
            attempts: r.upload.attempts,
            next_attempt_at: r.upload.next_attempt_at,
            has_server_upload: r.upload.upload_id.is_some(),
            settle: r.settle,
            finished: r.finished,
            file_present: std::path::Path::new(&r.upload.source_path).is_file(),
            copy_bytes: self.copy_needed.get(&id).copied(),
            answer: self.server.get(&id).map(|s| match s {
                Server::Finished => Answer::Finished,
                Server::Expired => Answer::Expired {
                    after_start_over: self.started_over.contains(&id),
                },
            }),
        }
    }

    fn carry_out(&mut self, actions: Vec<Action>, rows: &[QueueRow]) {
        let mut waits = HashMap::new();
        let mut wants_stop = false;
        let mut wants_review_stop = false;
        let mut wants_skin_stop = false;
        let in_flight = self.run.as_ref().map(|r| r.id);
        self.wake_at = None;
        for action in actions {
            match action {
                Action::Prepare(id) => self.start_run(id, RunKind::Prepare),
                Action::Resume(id) => self.start_run(id, RunKind::Resume),
                Action::StartOver(id) => {
                    self.started_over.insert(id);
                    self.server.remove(&id);
                    self.start_run(id, RunKind::StartOver);
                }
                Action::Pause(id) | Action::Interrupt(id) => {
                    if in_flight == Some(id) {
                        wants_stop = true;
                    } else {
                        let was = rows
                            .iter()
                            .find(|r| r.upload.recording_id == id)
                            .map(|r| r.upload.state);
                        match self.db.upload_mark_paused(id) {
                            Ok(()) => {
                                if was != Some(UploadState::Paused) {
                                    self.row_written(id);
                                    // The row now waits, and the next plan says
                                    // why.
                                    self.replan = true;
                                }
                            }
                            Err(e) => warn!("cloud", "upload {id}: could not write paused: {e}"),
                        }
                    }
                }
                Action::MarkDone(id) => {
                    self.drop_run_if(id);
                    self.mark_done(id);
                }
                Action::Fail(id) => {
                    self.drop_run_if(id);
                    let why = self.failure_reason(id, rows);
                    if let Err(e) = self.db.upload_refused(id, UploadState::Failed, &why) {
                        warn!("cloud", "upload {id}: could not write failed: {e}");
                    }
                    self.row_written(id);
                    info!("cloud", "upload {id}: failed: {why}");
                    self.forget(id);
                }
                Action::Cancel {
                    recording_id,
                    abort_server_upload,
                } => {
                    self.drop_run_if(recording_id);
                    self.begin_cancel(recording_id, abort_server_upload);
                }
                Action::Wait { recording_id, why } => {
                    waits.insert(recording_id, why);
                }
                Action::SendReview(id) => {
                    self.reviews_due.retain(|due| *due != id);
                    // However it became due, a row that owes is paid by this
                    // send.
                    let owed = review::owed(rows)
                        .into_iter()
                        .find_map(|(i, vod_id)| (i == id).then_some(vod_id));
                    self.start_review(id, owed);
                }
                Action::StopReview(_) => wants_review_stop = true,
                Action::SendSkin(id) => {
                    let vod = skin::due(rows)
                        .into_iter()
                        .find_map(|(due, vod)| (due == id).then_some(vod));
                    if let Some(vod) = vod {
                        self.start_skin(id, vod);
                    }
                }
                Action::StopSkin(_) => wants_skin_stop = true,
                Action::WakeAt(at) => self.wake_at = Some(at),
            }
        }
        if wants_review_stop && self.review.is_some() {
            if self.review_stop_at.is_none() {
                self.review_stop_at = Some(Instant::now() + self.timing.stop_grace);
            }
        } else {
            self.review_stop_at = None;
        }
        if wants_skin_stop && self.skin.is_some() {
            if self.skin_stop_at.is_none() {
                self.skin_stop_at = Some(Instant::now() + self.timing.stop_grace);
            }
        } else {
            self.skin_stop_at = None;
        }
        // Armed once; a plan that asks again does not move it, and one that
        // stops asking disarms it.
        if wants_stop && self.run.is_some() {
            if self.stop_at.is_none() {
                self.stop_at = Some(Instant::now() + self.timing.stop_grace);
            }
        } else {
            self.stop_at = None;
        }
        // The row changed when why it waits is set, changes or clears, though
        // its state did not: a backoff, a game, an account, pause all.
        let mut changed = Vec::new();
        for (id, why) in &waits {
            if self.waits.get(id) != Some(why) {
                info!("cloud", "upload {id}: waiting: {}", wait_text(why));
                changed.push(*id);
            }
        }
        changed.extend(
            self.waits
                .keys()
                .filter(|id| !waits.contains_key(id))
                .copied(),
        );
        self.waits = waits;
        for id in changed {
            self.report.waiting(&self.db, id);
        }
    }

    fn failure_reason(&self, id: i64, rows: &[QueueRow]) -> String {
        if self.server.get(&id) == Some(&Server::Expired) && self.started_over.contains(&id) {
            return "the upload expired again after it was started over".to_string();
        }
        let row = rows.iter().find(|r| r.upload.recording_id == id);
        let attempts = row.map_or(plan::MAX_ATTEMPTS, |r| r.upload.attempts);
        match row.and_then(|r| r.upload.last_error.as_deref()) {
            Some(last) => format!("gave up after {attempts} failed attempts: {last}"),
            None => format!("gave up after {attempts} failed attempts"),
        }
    }

    /// Deletes the row's upload copy, when its `source_path` is one. Best
    /// effort.
    fn drop_copy(&self, id: i64) {
        let (Ok(Some(row)), Ok(Some((recording, _)))) =
            (self.db.upload_row(id), self.db.upload_source(id))
        else {
            return;
        };
        if audio::is_copy_of(Path::new(&row.source_path), Path::new(&recording)) {
            audio::remove_copy(Path::new(&recording));
        }
    }

    /// A row whose copy is gone, and which holds no server upload, is pointed
    /// back at its recording so the next prepare makes the copy again. A row
    /// that holds a server upload is left: the plan cancels it with the
    /// abort, because a part must never be resumed against a re-made file.
    /// Answers whether any row changed.
    fn repair_copies(&self, rows: &[QueueRow]) -> bool {
        let mut changed = false;
        for r in rows {
            let up = &r.upload;
            if matches!(up.state, UploadState::Done | UploadState::Cancelled)
                || up.upload_id.is_some()
                || !up.source_path.ends_with(".upload.tmp")
                || Path::new(&up.source_path).exists()
            {
                continue;
            }
            let Ok(Some((recording, _))) = self.db.upload_source(up.recording_id) else {
                continue;
            };
            let recording = PathBuf::from(recording);
            if !audio::is_copy_of(Path::new(&up.source_path), &recording) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&recording) else {
                continue;
            };
            let bytes = i64::try_from(meta.len()).unwrap_or(up.source_bytes);
            if self
                .db
                .upload_set_source(up.recording_id, &recording.to_string_lossy(), bytes)
                .is_ok()
            {
                changed = true;
            }
        }
        changed
    }

    /// Writes a visibility and publishes the row when it changed.
    fn write_visibility(&self, id: i64, visibility: VodVisibility) -> bool {
        match self.db.upload_set_visibility(id, visibility) {
            Ok(true) => {
                self.row_written(id);
                true
            }
            Ok(false) => false,
            Err(e) => {
                warn!(
                    "cloud",
                    "sync: recording {id}: could not write the visibility: {e}"
                );
                false
            }
        }
    }

    fn forget(&mut self, id: i64) {
        self.copy_needed.remove(&id);
        self.visibility_pending.remove(&id);
        self.done_keys.remove(&id);
        self.server.remove(&id);
        self.started_over.remove(&id);
    }

    fn drop_run_if(&mut self, id: i64) {
        if self.run.as_ref().is_some_and(|r| r.id == id) {
            self.run = None;
            self.stop_at = None;
            self.replan = true;
        }
    }

    fn mark_done(&mut self, id: i64) {
        // The account the run began under, while it is still the linked one;
        // otherwise a sync claims the row.
        let key = self
            .done_keys
            .remove(&id)
            .filter(|k| self.account.linked_key().as_ref() == Some(k));
        let marked = match self.db.upload_mark_done(id, (self.now)(), key.as_ref()) {
            Ok(()) => true,
            Err(e) => {
                warn!("cloud", "upload {id}: could not write done: {e}");
                false
            }
        };
        self.row_written(id);
        if marked {
            self.report.notice(Notice::UploadFinished);
        }
        self.drop_copy(id);
        if let Some(visibility) = self.visibility_pending.remove(&id) {
            self.write_visibility(id, visibility);
        }
        // Review data needs a vodId.
        match self.db.upload_row(id) {
            Ok(Some(row)) if row.vod_id.is_none() => {
                warn!("cloud", "upload {id}: done, but the row holds no vodId");
            }
            Ok(Some(_)) => self.push_due(id),
            _ => {}
        }
        self.forget(id);
    }

    /// The recording's review data is to be sent. Checked against the due list
    /// only: a send in flight was built before this change.
    fn push_due(&mut self, id: i64) {
        if !self.reviews_due.contains(&id) {
            self.reviews_due.push(id);
        }
        self.review_became_due = true;
    }

    /// Due again, ahead of the others: it was not sent.
    fn push_due_front(&mut self, id: i64) {
        if !self.reviews_due.contains(&id) {
            self.reviews_due.insert(0, id);
        }
    }

    fn start_review(&mut self, id: i64, owed: Option<String>) {
        if self.review.is_some() {
            warn!(
                "cloud",
                "review data of recording {id}: the plan asked for a second send; ignored"
            );
            self.push_due_front(id);
            return;
        }
        let (db, account, now, timing, report, pace) = (
            Arc::clone(&self.db),
            Arc::clone(&self.account),
            Arc::clone(&self.now),
            self.timing.transfer,
            Arc::clone(&self.report),
            Arc::clone(&self.pace),
        );
        let future = async move {
            let ctx = Ctx {
                account: &account,
                db: &db,
                now: &*now,
                timing,
                report: &report,
                pace,
            };
            review::send(&ctx, id).await
        };
        self.review = Some(ReviewRun {
            id,
            owed,
            future: Box::pin(future),
        });
    }

    /// A hold keeps the recording due; a failure drops it, and so does
    /// everything that was answered.
    ///
    /// `owed` is the `vodId` the row owed a re-send for. A delivery, a `404`,
    /// a `400` and a document too large to ever be sent pay it; anything else
    /// keeps it, and a failure backs off as the skin's does.
    fn review_ended(&mut self, id: i64, owed: Option<String>, sent: Sent) {
        if let Some(vod_id) = owed {
            self.settle_owed(id, &vod_id, &sent);
        }
        match sent {
            Sent::Delivered
            | Sent::TooLarge
            | Sent::Skipped
            | Sent::Gone
            | Sent::Refused(_)
            | Sent::Failed(_) => {}
            Sent::Unlinked => self.push_due_front(id),
            Sent::AddressChanged => {
                self.hold = Some(Hold::AddressChanged);
                self.push_due_front(id);
            }
            Sent::ClientTooOld => {
                self.client_too_old = true;
                self.push_due_front(id);
            }
            Sent::RateLimited(seconds) => {
                // Never longer than the schedule's longest wait: this one is
                // held in memory, and nothing but a restart would end a wait
                // of years.
                let wait = i64::try_from(seconds.saturating_mul(1000))
                    .unwrap_or(i64::MAX)
                    .min(plan::backoff_ms(plan::MAX_ATTEMPTS));
                self.review_not_before = Some((self.now)().saturating_add(wait));
                self.push_due_front(id);
            }
        }
        self.pass();
    }

    /// What an owed send's answer does to the debt and its backoff.
    fn settle_owed(&mut self, id: i64, vod_id: &str, sent: &Sent) {
        let now = (self.now)();
        match sent {
            Sent::Delivered | Sent::TooLarge | Sent::Gone | Sent::Refused(_) => {
                if matches!(sent, Sent::Gone | Sent::Refused(_)) {
                    warn!(
                        "cloud",
                        "review data of recording {id} for VOD {vod_id} was refused ({sent:?}); not sent again for it"
                    );
                }
                if let Err(e) = self.db.upload_clear_review_owed(id, vod_id) {
                    warn!(
                        "cloud",
                        "review data of recording {id}: could not remember that it was settled: {e}"
                    );
                }
                // The first step of the schedule: should the debt still be
                // there, it is not sent at once in a loop.
                self.review_retry.remove(&id);
                back_off(&mut self.review_retry, id, vod_id, 1, now);
            }
            Sent::Failed(_) | Sent::Skipped => back_off(&mut self.review_retry, id, vod_id, 0, now),
            // The holds and the server's wait are all that keep these.
            Sent::Unlinked | Sent::AddressChanged | Sent::ClientTooOld | Sent::RateLimited(_) => {}
        }
    }

    fn start_skin(&mut self, id: i64, vod_id: String) {
        if self.skin.is_some() {
            warn!(
                "cloud",
                "skin of recording {id}: the plan asked for a second send; ignored"
            );
            return;
        }
        let (db, account, now, timing, report, pace) = (
            Arc::clone(&self.db),
            Arc::clone(&self.account),
            Arc::clone(&self.now),
            self.timing.transfer,
            Arc::clone(&self.report),
            Arc::clone(&self.pace),
        );
        let future = async move {
            let ctx = Ctx {
                account: &account,
                db: &db,
                now: &*now,
                timing,
                report: &report,
                pace,
            };
            skin::send(&ctx, id).await
        };
        self.skin = Some(SkinRun {
            id,
            vod_id,
            future: Box::pin(future),
        });
    }

    /// A hold keeps the skin due. A failure backs off on the queue's schedule.
    /// An answer that settles the `vodId` leaves the row not due, because the
    /// call wrote that down; should that write have failed, the row is still
    /// due and the first step of the schedule keeps it from being sent at once
    /// in a loop. `Skipped` backs off the same way, for the same reason.
    fn skin_ended(&mut self, id: i64, vod_id: String, sent: skin::Sent) {
        let now = (self.now)();
        match sent {
            skin::Sent::Delivered | skin::Sent::Gone | skin::Sent::Refused(_) => {
                self.skin_retry.remove(&id);
                back_off(&mut self.skin_retry, id, &vod_id, 1, now);
            }
            skin::Sent::Retry(_) | skin::Sent::Skipped => {
                back_off(&mut self.skin_retry, id, &vod_id, 0, now)
            }
            skin::Sent::Unlinked => {}
            skin::Sent::AddressChanged => self.hold = Some(Hold::AddressChanged),
            skin::Sent::ClientTooOld => self.client_too_old = true,
            skin::Sent::RateLimited(seconds) => {
                // Never longer than the schedule's longest wait, as the
                // review's: it is held in memory.
                let wait = i64::try_from(seconds.saturating_mul(1000))
                    .unwrap_or(i64::MAX)
                    .min(plan::backoff_ms(plan::MAX_ATTEMPTS));
                self.skin_not_before = Some(now.saturating_add(wait));
            }
        }
        self.pass();
    }

    // ---------------------------------------------------------------- sync

    /// Starts, stops or arms the timer of the sync, as [`sync::when`] says.
    /// Reads the store alone for the link: a read-only or address-changed
    /// hold does not stop a read.
    fn plan_sync(&mut self) {
        let linked = matches!(self.account.link(), Ok(Some(_)));
        if !linked {
            self.sync = None;
            self.sync_requested = false;
            self.sync_wake_at = None;
            self.cloud_cache = None;
            return;
        }
        let what = sync::when(&sync::Inputs {
            linked,
            client_too_old: self.client_too_old,
            phase: self.phase.as_ref(),
            ready: self.ready,
            in_flight: self.sync.is_some(),
            requested: self.sync_requested,
            next_at: self.sync_next_at,
            not_before: self.sync_not_before,
            now: (self.now)(),
        });
        self.sync_wake_at = None;
        match what {
            sync::When::Start => self.start_sync(),
            sync::When::Stop => {
                info!(
                    "cloud",
                    "sync: stopped, a game is on or the account cannot be asked"
                );
                self.sync = None;
                // Still due.
                self.sync_requested = true;
            }
            sync::When::WakeAt(at) => self.sync_wake_at = Some(at),
            sync::When::Idle => {}
        }
    }

    fn start_sync(&mut self) {
        // Asked for again while it runs, it runs once more.
        self.sync_requested = false;
        let (db, account, now, timing, report, pace) = (
            Arc::clone(&self.db),
            Arc::clone(&self.account),
            Arc::clone(&self.now),
            self.timing.transfer,
            Arc::clone(&self.report),
            Arc::clone(&self.pace),
        );
        self.sync = Some(Box::pin(async move {
            let ctx = Ctx {
                account: &account,
                db: &db,
                now: &*now,
                timing,
                report: &report,
                pace,
            };
            sync::fetch(&ctx).await
        }));
    }

    /// Whatever the result, the next timed sync is a period away. Only a
    /// complete listing changes anything.
    fn sync_ended(&mut self, fetched: Fetched) {
        let now = (self.now)();
        self.sync_next_at = now.saturating_add(every_ms(self.timing));
        match fetched {
            Fetched::Complete(listing) => self.apply_listing(listing),
            Fetched::RateLimited(seconds) => {
                // The later of the server's wait, capped like the review
                // wait, and the timer.
                if let Some(seconds) = seconds {
                    let wait = i64::try_from(seconds.saturating_mul(1000))
                        .unwrap_or(i64::MAX)
                        .min(plan::backoff_ms(plan::MAX_ATTEMPTS));
                    self.sync_not_before = now.saturating_add(wait);
                }
                info!(
                    "cloud",
                    "sync: the server asked for a wait; nothing changed"
                );
            }
            Fetched::ClientTooOld => {
                self.client_too_old = true;
                info!(
                    "cloud",
                    "sync: the server refused this build's version; nothing changed"
                );
            }
            Fetched::Incomplete(why) => info!(
                "cloud",
                "sync: the listing is incomplete, nothing changed: {why}"
            ),
        }
        self.pass();
    }

    /// Carries out what [`sync::reconcile`] returns, against the rows as they
    /// are now. Every write is one the queue already makes, or the one new
    /// delete of a `done` row.
    fn apply_listing(&mut self, listing: sync::Listing) {
        // Everything a listing writes is for the listing's account.
        if self.account.linked_key().as_ref() != Some(&listing.account) {
            info!(
                "cloud",
                "sync: the linked account is not the one the listing was read for; nothing changed"
            );
            return;
        }
        let read = Some((listing.plan.clone(), listing.usage.clone()));
        let account_changed = self.cloud_cache != read;
        self.cloud_cache = read;
        if account_changed {
            self.publish_account();
        }
        let rows = match self.db.upload_queue_rows() {
            Ok(rows) => rows,
            Err(e) => {
                warn!("cloud", "sync: could not read the upload queue: {e}");
                return;
            }
        };
        let local: Vec<sync::Local> = rows
            .iter()
            .map(|r| sync::Local {
                recording_id: r.upload.recording_id,
                client_vod_id: r.upload.client_vod_id.clone(),
                vod_id: r.upload.vod_id.clone(),
                state: r.upload.state,
                done_at: r.done_at,
                source_bytes: r.upload.source_bytes,
                visibility: r.upload.visibility,
                account: r.upload.account.clone(),
            })
            .collect();
        self.visibility_pending.clear();
        let mut busy: Vec<i64> = self.aborting.iter().copied().collect();
        busy.extend(self.run.as_ref().map(|r| r.id));
        let vod_of = |id: i64| {
            rows.iter()
                .find(|r| r.upload.recording_id == id)
                .and_then(|r| r.upload.vod_id.clone())
                .filter(|v| review::usable(v))
        };
        let (mut done, mut removed, mut due, mut requeued, mut visible) =
            (Vec::new(), Vec::new(), 0, 0, 0);
        let (mut claimed, mut adopted) = (Vec::new(), Vec::new());
        for change in sync::reconcile(&listing, &local, &busy) {
            match change {
                sync::Change::MarkDone(id) => {
                    // The plan's own done path, on its next pass.
                    self.server.insert(id, Server::Finished);
                    self.done_keys.insert(id, listing.account.clone());
                    done.push(describe_ids(id, vod_of(id)));
                }
                sync::Change::Claim(id) => {
                    match self.db.upload_claim(id, &listing.account) {
                        Ok(true) => {
                            // A row made done by a `ready` create before the
                            // VOD id was stored holds none: take the listed one.
                            let listed = listing
                                .vods
                                .iter()
                                .find(|v| {
                                    rows.iter().any(|r| {
                                        r.upload.recording_id == id
                                            && r.upload.client_vod_id == v.client_vod_id
                                    }) && v.status == sync::VodStatus::Ready
                                })
                                .map(|v| v.id.clone())
                                .filter(|v| account::usable_vod_id(v));
                            if vod_of(id).is_none()
                                && let Some(vod) = &listed
                                && let Err(e) = self.db.upload_set_vod_id(id, vod)
                            {
                                warn!(
                                    "cloud",
                                    "sync: recording {id}: could not store the VOD id: {e}"
                                );
                            }
                            self.row_written(id);
                            claimed.push(describe_ids(id, vod_of(id).or(listed)));
                        }
                        Ok(false) => {}
                        Err(e) => warn!(
                            "cloud",
                            "sync: recording {id}: could not claim the row: {e}"
                        ),
                    }
                }
                sync::Change::SendReview(id) => {
                    if !self.review.as_ref().is_some_and(|r| r.id == id) {
                        due += self.review_changed(&[id]);
                    }
                }
                sync::Change::SetVisibility {
                    recording_id: id,
                    visibility,
                } => {
                    let is_done = rows.iter().any(|r| {
                        r.upload.recording_id == id && r.upload.state == UploadState::Done
                    });
                    if is_done {
                        if self.write_visibility(id, visibility) {
                            visible += 1;
                        }
                    } else {
                        self.visibility_pending.insert(id, visibility);
                    }
                }
                sync::Change::Remove(id) => {
                    match self
                        .db
                        .upload_remove_done(id, listing.started_at, &listing.account)
                    {
                        Ok(true) => {
                            self.reviews_due.retain(|due| *due != id);
                            self.forget(id);
                            self.row_written(id);
                            removed.push(describe_ids(id, vod_of(id)));
                        }
                        Ok(false) => {}
                        Err(e) => warn!(
                            "cloud",
                            "sync: recording {id}: could not remove the row: {e}"
                        ),
                    }
                }
                sync::Change::Requeue(id) => match self.db.upload_retry(id) {
                    Ok(true) => {
                        self.forget(id);
                        self.row_written(id);
                        requeued += 1;
                    }
                    Ok(false) => {}
                    Err(e) => warn!(
                        "cloud",
                        "sync: recording {id}: could not queue it again: {e}"
                    ),
                },
                sync::Change::Mismatch {
                    recording_id,
                    listed,
                } => {
                    let own =
                        vod_of(recording_id).map_or(String::new(), |v| format!(" holds {v} and"));
                    let listed = if review::usable(&listed) {
                        format!(" the cloud lists {listed}")
                    } else {
                        String::new()
                    };
                    info!(
                        "cloud",
                        "sync: recording {recording_id}{own}{listed}: not the same VOD; left alone"
                    );
                }
            }
        }
        // Recordings the listing's account already holds a copy of.
        let candidates = match self.db.upload_adoption_candidates() {
            Ok(candidates) => candidates,
            Err(e) => {
                warn!("cloud", "sync: could not read the recordings to adopt: {e}");
                Vec::new()
            }
        };
        let adoption = sync::adopt(&listing, &local, &candidates, &busy);
        for a in &adoption.adopt {
            let id = a.recording_id;
            // A refused create may have left an upload copy beside the file;
            // it goes only once the adoption is written.
            let copy_of = match (self.db.upload_row(id), self.db.upload_source(id)) {
                (Ok(Some(row)), Ok(Some((recording, _))))
                    if audio::is_copy_of(Path::new(&row.source_path), Path::new(&recording)) =>
                {
                    Some(recording)
                }
                _ => None,
            };
            let written = self.db.upload_adopt(&Adopted {
                recording_id: id,
                client_vod_id: &a.client_vod_id,
                vod_id: &a.vod_id,
                size_bytes: a.size_bytes,
                visibility: a.visibility,
                by_time: a.by_time,
                account: &listing.account,
                now: (self.now)(),
            });
            match written {
                Ok(true) => {
                    if let Some(recording) = &copy_of {
                        audio::remove_copy(Path::new(recording));
                    }
                    self.forget(id);
                    self.row_written(id);
                    if a.review_is_null {
                        self.push_due(id);
                        due += 1;
                    }
                    adopted.push(format!(
                        "{} by {}",
                        describe_ids(id, Some(a.vod_id.clone())),
                        if a.by_time { "time" } else { "id" }
                    ));
                }
                Ok(false) => {}
                Err(e) => warn!(
                    "cloud",
                    "sync: recording {id}: could not adopt the VOD: {e}"
                ),
            }
        }
        if !adoption.ambiguous.is_empty() {
            info!(
                "cloud",
                "sync: {} VODs could not be matched to one recording by time; none adopted (recordedAt: {:?})",
                adoption.ambiguous.len(),
                adoption.ambiguous
            );
        }
        info!(
            "cloud",
            "sync: {} VODs listed; marked done: [{}]; claimed: [{}]; adopted: [{}]; removed: [{}]; review data made due: {due}; queued again: {requeued}; visibilities changed: {visible}",
            listing.vods.len(),
            done.join(", "),
            claimed.join(", "),
            adopted.join(", "),
            removed.join(", ")
        );
    }

    // ------------------------------------------------------------ the runs

    fn start_run(&mut self, id: i64, kind: RunKind) {
        if self.run.is_some() {
            warn!(
                "cloud",
                "upload {id}: the plan asked for a second send; ignored"
            );
            return;
        }
        match self.account.linked_key() {
            Some(key) => self.done_keys.insert(id, key),
            None => self.done_keys.remove(&id),
        };
        let (db, account, describe, now, timing, report, pace, copier, recordings_dir) = (
            Arc::clone(&self.db),
            Arc::clone(&self.account),
            Arc::clone(&self.describe),
            Arc::clone(&self.now),
            self.timing.transfer,
            Arc::clone(&self.report),
            Arc::clone(&self.pace),
            Arc::clone(&self.copier),
            self.recordings_dir.clone(),
        );
        let future = async move {
            let ctx = Ctx {
                account: &account,
                db: &db,
                now: &*now,
                timing,
                report: &report,
                pace,
            };
            match kind {
                RunKind::Resume => transfer::resume(&ctx, id).await,
                RunKind::Prepare => {
                    // Held by this future: dropping the run stops a copy.
                    let stop = StopOnDrop(Arc::new(AtomicBool::new(false)));
                    let layout =
                        match prepare_source(&ctx, &copier, &recordings_dir, id, &stop.0).await {
                            Prepared::Ready(layout) => layout,
                            Prepared::NoRoom(bytes) => return Outcome::NoRoomForCopy(bytes),
                            Prepared::Refuse(why) => return refuse(&ctx, id, why),
                            Prepared::Retry(why) => {
                                return transfer::record_retry(&ctx, id, &why, None);
                            }
                        };
                    match describe_row(&db, &describe, id, layout).await {
                        Ok(create) => transfer::prepare(&ctx, id, &create).await,
                        Err(why) => refuse_described(&ctx, id, why),
                    }
                }
                RunKind::StartOver => {
                    let layout = copy_layout(&db, &copier, id);
                    match describe_row(&db, &describe, id, layout).await {
                        Ok(create) => transfer::start_over(&ctx, id, &create).await,
                        Err(why) => refuse_described(&ctx, id, why),
                    }
                }
            }
        };
        self.run = Some(Run {
            id,
            future: Box::pin(future),
        });
    }

    fn run_ended(&mut self, id: i64, outcome: Outcome) {
        if !matches!(outcome, Outcome::NoRoomForCopy(_)) {
            self.copy_needed.remove(&id);
        }
        match outcome {
            Outcome::Finished => {
                self.server.insert(id, Server::Finished);
                self.sync_requested = true;
            }
            Outcome::Expired => {
                self.server.insert(id, Server::Expired);
            }
            Outcome::ReadOnly => self.hold = Some(Hold::ReadOnly),
            Outcome::AddressChanged => self.hold = Some(Hold::AddressChanged),
            Outcome::NoRoomForCopy(bytes) => {
                self.copy_needed.insert(id, bytes);
            }
            Outcome::ClientTooOld => self.client_too_old = true,
            Outcome::OverQuota { storage_full } => {
                if storage_full {
                    self.report.notice(Notice::StorageFull);
                }
            }
            // Transfer wrote what these need: the attempt and the wait, or the
            // refusal. An unlinked account marked itself, and the next pass
            // reads the link.
            Outcome::Retry | Outcome::Failed(_) | Outcome::Unlinked => {}
        }
        self.pass();
    }

    // ------------------------------------------------------------- cancels

    /// Writes `cancelled`, then asks the server to drop its upload when it
    /// has one. The abort is a future the loop polls, never awaited inline.
    ///
    /// `cancelled` goes first, so a daemon that stops while the `DELETE` is
    /// out has still recorded the cancel, and nothing sends the request again:
    /// the server's upload expires on its own and releases its reservation.
    /// The row keeps its `upload_id` for the abort to read. The abort's
    /// answer writes nothing more, except `AlreadyFinished`, which turns the
    /// row `done`: the cloud holds the VOD.
    fn begin_cancel(&mut self, id: i64, abort_server_upload: bool) {
        if self.aborting.contains(&id) {
            return;
        }
        if let Err(e) = self.db.upload_mark_cancelled(id) {
            warn!("cloud", "upload {id}: could not write cancelled: {e}");
            return;
        }
        self.row_written(id);
        self.drop_copy(id);
        if !abort_server_upload {
            self.forget(id);
            return;
        }
        let (db, account, now, timing, report, pace) = (
            Arc::clone(&self.db),
            Arc::clone(&self.account),
            Arc::clone(&self.now),
            self.timing.transfer,
            Arc::clone(&self.report),
            Arc::clone(&self.pace),
        );
        self.aborting.insert(id);
        self.aborts.push(Box::pin(async move {
            let ctx = Ctx {
                account: &account,
                db: &db,
                now: &*now,
                timing,
                report: &report,
                pace,
            };
            (id, transfer::abort(&ctx, id).await)
        }));
    }

    fn abort_ended(&mut self, id: i64, result: AbortResult) {
        self.aborting.remove(&id);
        match result {
            AbortResult::Aborted => {}
            AbortResult::AlreadyFinished => {
                self.mark_done(id);
                self.sync_requested = true;
            }
            AbortResult::TryAgain | AbortResult::NotLinked => {
                info!(
                    "cloud",
                    "upload {id}: cancelled here; the server's upload is left to expire"
                );
            }
        }
        self.forget(id);
        self.pass();
    }

    /// Keeps the metered re-read running while an upload is live, and stops it
    /// when none is. An armed timer is left where it is, so a busy queue does
    /// not push it back.
    fn arm_metered_recheck(&mut self, live: bool) {
        if !live {
            self.metered_recheck_at = None;
        } else if self.metered_recheck_at.is_none() {
            self.metered_recheck_at = Some(Instant::now() + self.timing.metered_every);
        }
    }

    /// Pause all or Resume all. On a change the flag is written to
    /// `settings_kv` before the event goes out and before the pass, so a
    /// `cloud_status` the window asks for after the command (same channel,
    /// handled after this message) reads the new value from the store.
    fn set_paused(&mut self, want: bool) {
        if let Some(now) = paused_after(self.paused, want) {
            self.paused = now;
            // The user asked to stop, so a failed write keeps the change in
            // memory.
            if let Err(e) = self.db.set_uploads_paused(now) {
                warn!("cloud", "could not write the pause flag: {e}");
            }
            self.publish_account();
        }
        self.pass();
    }

    /// `uploadStateChanged` for a row the queue just wrote.
    fn row_written(&self, id: i64) {
        self.report.state(&self.db, id, &*self.now);
    }

    /// `cloudAccountChanged`, from what is stored and what is cached: no call.
    fn publish_account(&self) {
        match self
            .account
            .status_without_asking(&self.db, self.cloud_cache.clone())
        {
            Ok(mut status) => {
                // The queue's own flag, so the event is right even if the
                // write failed.
                status.uploads_paused = self.paused;
                self.report.account(status);
            }
            Err(e) => warn!("cloud", "could not read the account to publish it: {e}"),
        }
    }
}

/// Whose a row is, from the one read of the link.
fn owner_of(row: Option<&AccountKey>, pair: &(Option<String>, Option<AccountKey>)) -> Owner {
    account::owner(row, pair.0.as_deref(), pair.1.as_ref())
}

/// The new pause flag when asking for `want` changes it.
fn paused_after(current: bool, want: bool) -> Option<bool> {
    (current != want).then_some(want)
}

/// A row for the log: the recording id, and its VOD id when it has a usable one.
fn describe_ids(id: i64, vod: Option<String>) -> String {
    match vod {
        Some(vod) => format!("recording {id} / VOD {vod}"),
        None => format!("recording {id}"),
    }
}

/// What preparing a row's file came to.
enum Prepared {
    /// Ready to describe and send. The layout describes the upload copy's
    /// tracks, when the row is pointed at one.
    Ready(Option<AudioLayout>),
    /// The copy needs this many bytes free, and they are not.
    NoRoom(u64),
    /// Nothing is to be sent: the row becomes `failed` with this reason.
    Refuse(String),
    /// The copy could not be made: a failed attempt, tried again later.
    Retry(String),
}

/// The words for a recording that has no game-only track under `game`.
const NO_GAME_STEM: &str = "this recording has no game-only audio track, and Settings → Cloud uploads game audio only; choose Mix or All tracks, then retry";

/// The layout of the row's upload copy under the current choice, when the row
/// is pointed at a copy whose track count agrees with it. A copy made under
/// an earlier choice may not agree: its names then fall back.
fn copy_layout(db: &Db, copier: &Arc<dyn UploadCopy>, id: i64) -> Option<AudioLayout> {
    let row = db.upload_row(id).ok()??;
    let recording = db.get_recording(id).ok()??;
    let rec_path = Path::new(&recording.path);
    if !audio::is_copy_of(Path::new(&row.source_path), rec_path) {
        return None;
    }
    let choice = db.get_cloud_policy().map(|p| p.audio).unwrap_or_default();
    let file_tracks = copier.audio_tracks(rec_path).ok()?;
    match audio::select(choice, recording.audio_tracks_json.as_deref(), file_tracks) {
        Selection::Copy { layout, .. }
            if copier.audio_tracks(Path::new(&row.source_path)).ok()
                == Some(layout.tracks.len()) =>
        {
            Some(layout)
        }
        _ => None,
    }
}

/// Decides which file the row sends and writes `preparing`. When the choice
/// changes the file, makes the copy and points the row at it. A finished copy
/// the row already names is reused as it is.
async fn prepare_source(
    ctx: &Ctx<'_>,
    copier: &Arc<dyn UploadCopy>,
    recordings_dir: &Path,
    id: i64,
    stop: &Arc<AtomicBool>,
) -> Prepared {
    let db = ctx.db;
    let begin = || async {
        match begin_prepare(db, id).await {
            Ok(()) => {
                ctx.report.state(db, id, ctx.now);
                None
            }
            Err(e) => Some(Prepared::Refuse(e)),
        }
    };
    let (Ok(Some(row)), Ok(Some(recording))) = (db.upload_row(id), db.get_recording(id)) else {
        return Prepared::Refuse("could not read the upload row or the recording".to_string());
    };
    let rec_path = PathBuf::from(&recording.path);
    let copy = audio::copy_path(&rec_path);
    let on_copy = Path::new(&row.source_path) == copy;
    if on_copy && copy.is_file() {
        if let Some(refused) = begin().await {
            return refused;
        }
        return Prepared::Ready(copy_layout(db, copier, id));
    }
    // A stale or half-made copy is never reused.
    audio::remove_copy(&rec_path);
    if on_copy && row.upload_id.is_none() {
        let bytes = std::fs::metadata(&rec_path)
            .ok()
            .and_then(|m| i64::try_from(m.len()).ok())
            .unwrap_or(row.source_bytes);
        let _ = db.upload_set_source(id, &rec_path.to_string_lossy(), bytes);
    }
    let choice = db.get_cloud_policy().map(|p| p.audio).unwrap_or_default();
    let selection = match copier.audio_tracks(&rec_path) {
        Ok(file_tracks) => {
            audio::select(choice, recording.audio_tracks_json.as_deref(), file_tracks)
        }
        // Only `all` sends the file whatever its tracks; any other choice must
        // not guess, so an unreadable file is a failed attempt.
        Err(_) if choice == auto::AudioChoice::All => Selection::Keep,
        Err(e) => {
            return Prepared::Retry(format!("could not read the recording's audio tracks: {e}"));
        }
    };
    let (tracks, layout) = match selection {
        Selection::Keep => {
            return match begin().await {
                Some(refused) => refused,
                None => Prepared::Ready(None),
            };
        }
        Selection::NoGameStem => return Prepared::Refuse(NO_GAME_STEM.to_string()),
        Selection::Copy { tracks, layout } => (tracks, layout),
    };
    let size = std::fs::metadata(&rec_path).map_or(0, |m| m.len());
    let floor = retention::min_free_bytes_to_record(db.get_video_quality().unwrap_or_default());
    let needed = size.saturating_add(floor);
    if copier.free_bytes(recordings_dir) < needed {
        return Prepared::NoRoom(needed);
    }
    if let Some(refused) = begin().await {
        return refused;
    }
    let made = {
        let (copier, src, dst, tracks, stop) = (
            Arc::clone(copier),
            rec_path.clone(),
            copy.clone(),
            tracks.clone(),
            Arc::clone(stop),
        );
        tokio::task::spawn_blocking(move || copier.make(&src, &dst, &tracks, &stop)).await
    };
    match made {
        Ok(Ok(())) => {}
        Ok(Err(why)) => return Prepared::Retry(why),
        Err(_) => return Prepared::Retry("making the upload copy was interrupted".to_string()),
    }
    let bytes = std::fs::metadata(&copy).map_or(0, |m| m.len());
    if let Err(e) = db.upload_set_source(
        id,
        &copy.to_string_lossy(),
        i64::try_from(bytes).unwrap_or(i64::MAX),
    ) {
        audio::remove_copy(&rec_path);
        return Prepared::Retry(format!("could not write the upload row: {e}"));
    }
    info!(
        "cloud",
        "upload {id}: made the upload copy, audio tracks {tracks:?} kept, {bytes} bytes"
    );
    Prepared::Ready(Some(layout))
}

/// Removes upload copies no live row names, from the recordings the library
/// knows. A copy a `failed` or `over_quota` row names is kept, so Retry sends
/// the same bytes.
fn sweep_copies(db: &Db) {
    let (Ok(recordings), Ok(rows)) = (db.list_recordings(), db.upload_queue_rows()) else {
        return;
    };
    for recording in recordings {
        let copy = audio::copy_path(Path::new(&recording.path));
        if !copy.exists() {
            continue;
        }
        let named = rows.iter().any(|r| {
            r.upload.recording_id == recording.id
                && !matches!(r.upload.state, UploadState::Done | UploadState::Cancelled)
                && Path::new(&r.upload.source_path) == copy
        });
        if !named {
            info!("cloud", "removing an unused upload copy {}", copy.display());
            audio::remove_copy(Path::new(&recording.path));
        }
    }
}

/// Writes `preparing` before anything is sent, and measures the file again
/// while the server has no upload for it.
async fn begin_prepare(db: &Db, id: i64) -> Result<(), String> {
    let row = db
        .upload_row(id)
        .map_err(|e| format!("could not read the upload row: {e}"))?
        .ok_or("there is no upload row for this recording")?;
    let measured = tokio::fs::metadata(&row.source_path)
        .await
        .ok()
        .and_then(|m| i64::try_from(m.len()).ok())
        .unwrap_or(row.source_bytes);
    db.upload_begin_prepare(id, measured)
        .map_err(|e| format!("could not write the upload row: {e}"))
}

/// Why a row has no create request.
enum NotDescribed {
    /// The file failed the shape check. `stamp` is the file as the check saw
    /// it, when it did not change while being read.
    Shape {
        why: String,
        stamp: Option<(i64, i64)>,
    },
    /// Anything else: the row, the recording or the file could not be read.
    Other(String),
}

/// A file's size and modified time (unix millis), the pair a pre-flight
/// refusal remembers. `None` when the file cannot be read.
fn file_stamp(path: &Path) -> Option<(i64, i64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some((
        i64::try_from(meta.len()).ok()?,
        i64::try_from(modified.as_millis()).ok()?,
    ))
}

/// The create request for a row: what the recording says, and what the file
/// says through the describer.
async fn describe_row(
    db: &Db,
    describe: &Arc<dyn Describe>,
    id: i64,
    layout: Option<AudioLayout>,
) -> Result<CreateUpload, NotDescribed> {
    let other = |why: &str| NotDescribed::Other(why.to_string());
    let upload = db
        .upload_row(id)
        .map_err(|e| NotDescribed::Other(format!("could not read the upload row: {e}")))?
        .ok_or_else(|| other("there is no upload row for this recording"))?;
    let recording = db
        .get_recording(id)
        .map_err(|e| NotDescribed::Other(format!("could not read the recording: {e}")))?
        .ok_or_else(|| other("the recording is gone"))?;
    let reader = Arc::clone(describe);
    let path = PathBuf::from(upload.source_path);
    let mut row = recording.clone();
    // The copy's tracks are named from its own layout.
    if let Some(layout) = &layout {
        row.audio_tracks_json = serde_json::to_string(layout).ok();
    }
    let (read, stamp) = tokio::task::spawn_blocking(move || {
        let before = file_stamp(&path);
        let read = reader.media(&path, &row);
        // A file written during the read may have been read half way: its
        // refusal is not remembered, so a retry is not held back.
        (read, before.filter(|b| Some(*b) == file_stamp(&path)))
    })
    .await
    .map_err(|_| other("reading the recording was interrupted"))?;
    match read {
        Ok((video, audio)) => {
            describe::create_upload(&recording, video, audio).map_err(NotDescribed::Other)
        }
        Err(Refusal::Shape(why)) => Err(NotDescribed::Shape { why, stamp }),
        Err(Refusal::Unreadable(why)) => Err(NotDescribed::Other(why)),
    }
}

/// The one rule for a refused file: it is not queued again until it changes.
/// Every way into the queue asks it, so a later automatic policy does too.
/// A row with no stamp, or whose file cannot be read now, is let through:
/// the plan's own rules deal with a missing file.
fn refused_file_unchanged(db: &Db, id: i64) -> Result<(), String> {
    let Some(refused) = db.upload_refused_stamp(id).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let Some(row) = db.upload_row(id).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    match file_stamp(Path::new(&row.source_path)) {
        Some(now) if now == (refused.bytes, refused.mtime_ms) => Err(format!(
            "the file has not changed since it was refused: {}",
            refused.why
        )),
        _ => Ok(()),
    }
}

fn refuse_described(ctx: &Ctx<'_>, id: i64, why: NotDescribed) -> Outcome {
    match why {
        NotDescribed::Shape { why, stamp } => {
            // A copy that fails the check is deleted, and the refusal is
            // remembered against the recording, which is what Retry compares.
            let stamp = unwind_copy(ctx.db, id).unwrap_or(stamp);
            if let Err(e) = ctx.db.upload_preflight_refused(id, &why, stamp) {
                warn!("cloud", "upload {id}: could not write failed: {e}");
            }
            ctx.report.state(ctx.db, id, ctx.now);
            Outcome::Failed(why)
        }
        NotDescribed::Other(why) => refuse(ctx, id, why),
    }
}

/// When the row is pointed at its upload copy: deletes the copy, points the
/// row back at the recording and answers the recording's stamp.
fn unwind_copy(db: &Db, id: i64) -> Option<Option<(i64, i64)>> {
    let row = db.upload_row(id).ok()??;
    let recording = db.get_recording(id).ok()??;
    let rec_path = Path::new(&recording.path);
    if !audio::is_copy_of(Path::new(&row.source_path), rec_path) {
        return None;
    }
    audio::remove_copy(rec_path);
    let stamp = file_stamp(rec_path);
    let bytes = stamp.map_or(row.source_bytes, |s| s.0);
    if let Err(e) = db.upload_set_source(id, &recording.path, bytes) {
        warn!("cloud", "upload {id}: could not point the row back: {e}");
    }
    Some(stamp)
}

/// A row that cannot be described is `failed`, and nothing is sent.
fn refuse(ctx: &Ctx<'_>, id: i64, why: String) -> Outcome {
    if let Err(e) = ctx.db.upload_refused(id, UploadState::Failed, &why) {
        warn!("cloud", "upload {id}: could not write failed: {e}");
    }
    ctx.report.state(ctx.db, id, ctx.now);
    Outcome::Failed(why)
}

/// A wait reason in words, for the log.
fn wait_text(why: &WaitReason) -> String {
    match why {
        WaitReason::ClientTooOld => "this build is too old for the server".to_string(),
        WaitReason::Unlinked => "no account is linked".to_string(),
        WaitReason::PausedByUser => "uploads are paused".to_string(),
        WaitReason::Metered => "the connection is metered".to_string(),
        WaitReason::Game => "a game is on".to_string(),
        WaitReason::NotSettled => "the recording is not settled".to_string(),
        WaitReason::NoDiskSpace => "not enough disk space".to_string(),
        WaitReason::Backoff { until } => format!("backing off until {until}"),
        WaitReason::Behind(other) => format!("behind the upload of recording {other}"),
    }
}
