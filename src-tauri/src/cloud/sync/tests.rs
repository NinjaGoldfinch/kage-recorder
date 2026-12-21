//! `reconcile` and `when` as data, and `fetch` against the loopback fake. No
//! network, no clock: the time is a number the test passes.

use super::*;
use crate::cloud::account::{API_BASE_KEY, Account, AccountKey};
use crate::cloud::report::Report;
use crate::cloud::transfer::Timing;
use crate::cloud::transfer::fake::{Fake, Pages, Req, me, reply, vod as listed};
use crate::db::{AdoptionRow, Db, HeldRow};
use UploadState::*;
use serde_json::json;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const T: i64 = 1_000_000;

async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), work)
        .await
        .expect("timed out")
}

// ---------------------------------------------------------------- reconcile

fn plan_of(quota: i64, max_vod: i64) -> CloudPlan {
    CloudPlan {
        id: "free".into(),
        status: "active".into(),
        quota_bytes: quota,
        max_vod_bytes: max_vod,
        retention_days: None,
        max_devices: 2,
    }
}

fn listing(vods: Vec<Vod>) -> Listing {
    Listing {
        vods,
        plan: plan_of(1000, 500),
        usage: CloudUsage {
            used_bytes: 0,
            reserved_bytes: 0,
            vod_count: 0,
        },
        started_at: T,
        account: acct(),
    }
}

fn acct() -> AccountKey {
    AccountKey {
        api_base: "https://api.example".into(),
        user_id: "user-a".into(),
    }
}

fn other_acct() -> AccountKey {
    AccountKey {
        api_base: "https://api.example".into(),
        user_id: "user-b".into(),
    }
}

fn vod(id: &str, client: &str, status: VodStatus, review_is_null: bool) -> Vod {
    Vod {
        id: id.into(),
        client_vod_id: client.into(),
        status,
        review_is_null,
        visibility: None,
        recorded_at: None,
        platform_id: None,
        game_id: None,
        size_bytes: None,
    }
}

fn row(id: i64, state: UploadState, done_at: Option<i64>) -> Local {
    Local {
        recording_id: id,
        client_vod_id: format!("c{id}"),
        vod_id: None,
        state,
        done_at,
        source_bytes: 100,
        visibility: None,
        account: Some(acct()),
    }
}

use VodStatus::{Deleting, Ready, Unknown};

/// Every local state against every cloud shape for a row `c1`, with the
/// change the table asks for (none when it says nothing).
#[test]
fn the_table_one_state_against_one_cloud_shape() {
    let shapes: Vec<(&str, Vec<Vod>)> = vec![
        ("ready, review null", vec![vod("V1", "c1", Ready, true)]),
        ("ready, review set", vec![vod("V1", "c1", Ready, false)]),
        (
            "uploading",
            vec![vod("V1", "c1", VodStatus::Uploading, true)],
        ),
        (
            "failed only",
            vec![vod("V1", "c1", VodStatus::Failed, true)],
        ),
        ("deleting", vec![vod("V1", "c1", Deleting, true)]),
        ("absent", vec![vod("V9", "other", Ready, true)]),
        ("unknown status", vec![vod("V1", "c1", Unknown, true)]),
        (
            "failed and ready",
            vec![
                vod("V0", "c1", VodStatus::Failed, true),
                vod("V1", "c1", Ready, true),
            ],
        ),
        (
            "deleting and unknown",
            vec![
                vod("V0", "c1", Deleting, true),
                vod("V1", "c1", Unknown, true),
            ],
        ),
    ];
    let done_before = Some(T - 1);
    // (state, done_at, expected per shape)
    let none = || None::<Change>;
    let cases: Vec<(UploadState, Option<i64>, Vec<Option<Change>>)> = vec![
        // The table: uploading or completing and `ready` is done.
        (
            Uploading,
            None,
            vec![
                Some(Change::MarkDone(1)),
                Some(Change::MarkDone(1)),
                none(),
                none(),
                none(),
                none(),
                none(),
                Some(Change::MarkDone(1)),
                none(),
            ],
        ),
        (
            Completing,
            None,
            vec![
                Some(Change::MarkDone(1)),
                Some(Change::MarkDone(1)),
                none(),
                none(),
                none(),
                none(),
                none(),
                Some(Change::MarkDone(1)),
                none(),
            ],
        ),
        // Done: `ready` with a null review sends it; gone from the cloud
        // removes the row; the rest does nothing.
        (
            Done,
            done_before,
            vec![
                Some(Change::SendReview(1)),
                none(),
                none(),
                Some(Change::Remove(1)),
                Some(Change::Remove(1)),
                Some(Change::Remove(1)),
                none(),
                Some(Change::SendReview(1)),
                none(),
            ],
        ),
        // The queue's own resume handles these against a `ready` VOD.
        (Paused, None, vec![none(); 9]),
        (Queued, None, vec![none(); 9]),
        (Failed, None, vec![none(); 9]),
        (Preparing, None, vec![none(); 9]),
        (Cancelled, None, vec![none(); 9]),
    ];
    for (state, done_at, expected) in cases {
        for ((shape, vods), want) in shapes.iter().zip(expected) {
            let got = reconcile(&listing(vods.clone()), &[row(1, state, done_at)], &[]);
            assert_eq!(
                got,
                want.into_iter().collect::<Vec<_>>(),
                "{state:?} against {shape}"
            );
        }
    }
}

#[test]
fn a_done_row_is_removed_only_when_it_was_done_before_the_listing_began() {
    let gone = listing(vec![]);
    let at = |done_at| reconcile(&gone, &[row(1, Done, done_at)], &[]);
    assert_eq!(at(Some(T - 1)), vec![Change::Remove(1)]);
    assert_eq!(at(Some(T)), vec![]);
    assert_eq!(at(Some(T + 1)), vec![]);
    assert_eq!(at(None), vec![]);
    // Only for the account the row records: another account's row, and a row
    // that records none, are never removed.
    let mut other = row(1, Done, Some(T - 1));
    other.account = Some(other_acct());
    assert_eq!(reconcile(&gone, &[other], &[]), vec![]);
    let mut unclaimed = row(1, Done, Some(T - 1));
    unclaimed.account = None;
    assert_eq!(reconcile(&gone, &[unclaimed], &[]), vec![]);
}

#[test]
fn a_row_of_another_account_gets_nothing_and_one_with_no_account_is_claimed_first() {
    let mut ready = vod("V1", "c1", Ready, true);
    ready.visibility = Some(VodVisibility::Public);
    let l = listing(vec![ready]);
    let mut other = row(1, Done, Some(T - 1));
    other.account = Some(other_acct());
    assert_eq!(reconcile(&l, &[other], &[]), vec![]);
    let mut unclaimed = row(1, Done, Some(T - 1));
    unclaimed.account = None;
    assert_eq!(
        reconcile(&l, &[unclaimed], &[]),
        vec![
            Change::Claim(1),
            Change::SendReview(1),
            Change::SetVisibility {
                recording_id: 1,
                visibility: VodVisibility::Public
            }
        ]
    );
    // Not listed ready: nothing to claim by.
    let mut unclaimed = row(1, Done, Some(T - 1));
    unclaimed.account = None;
    let l = listing(vec![vod("V1", "c1", Deleting, true)]);
    assert_eq!(reconcile(&l, &[unclaimed], &[]), vec![]);
}

// ------------------------------------------------------------------- adopt

fn cand(id: i64, own: Option<&str>, started: i64, held: HeldRow) -> AdoptionRow {
    AdoptionRow {
        recording_id: id,
        client_vod_id: own.map(str::to_string),
        started_at: started,
        platform: None,
        game_id: None,
        finished: true,
        held,
    }
}

fn timed(id: &str, client: &str, at: i64) -> Vod {
    let mut v = vod(id, client, Ready, false);
    v.recorded_at = Some(at);
    v
}

fn adopted_ids(a: &Adoption) -> Vec<(i64, &str, bool)> {
    a.adopt
        .iter()
        .map(|x| (x.recording_id, x.vod_id.as_str(), x.by_time))
        .collect()
}

#[test]
fn a_ready_vod_with_a_recordings_own_id_is_adopted_by_id() {
    let l = listing(vec![timed("V1", "own1", 5)]);
    let c = [cand(1, Some("own1"), 999, HeldRow::None)];
    assert_eq!(
        adopted_ids(&adopt(&l, &[], &c, &[])),
        vec![(1, "V1", false)]
    );
    // A cancelled row, a refused create and a row of another account are taken.
    for held in [
        HeldRow::Cancelled,
        HeldRow::FailedNoUpload,
        HeldRow::DoneFor(other_acct()),
    ] {
        let c = [cand(1, Some("own1"), 999, held)];
        assert_eq!(
            adopted_ids(&adopt(&l, &[], &c, &[])),
            vec![(1, "V1", false)]
        );
    }
    // A row already the listing's account's is left alone, and so is a busy one.
    let c = [cand(1, Some("own1"), 999, HeldRow::DoneFor(acct()))];
    assert!(adopt(&l, &[], &c, &[]).adopt.is_empty());
    let c = [cand(1, Some("own1"), 999, HeldRow::None)];
    assert!(adopt(&l, &[], &c, &[1]).adopt.is_empty());
    // Only a ready VOD.
    let l = listing(vec![vod("V1", "own1", Deleting, false)]);
    assert!(adopt(&l, &[], &c, &[]).adopt.is_empty());
}

#[test]
fn a_vod_or_id_that_cannot_be_stored_adopts_nothing() {
    let c = [cand(1, None, 5, HeldRow::None)];
    let l = listing(vec![timed("V 1", "own1", 5)]);
    assert!(adopt(&l, &[], &c, &[]).adopt.is_empty());
    let l = listing(vec![timed("V1", &"x".repeat(65), 5)]);
    assert!(adopt(&l, &[], &c, &[]).adopt.is_empty());
}

#[test]
fn a_vod_with_no_recording_is_adopted_by_time_when_one_recording_matches() {
    let l = listing(vec![timed("V1", "lost", 500)]);
    let c = [
        cand(1, Some("own1"), 500, HeldRow::None),
        cand(2, None, 600, HeldRow::None),
    ];
    let a = adopt(&l, &[], &c, &[]);
    assert_eq!(adopted_ids(&a), vec![(1, "V1", true)]);
    assert_eq!(a.adopt[0].client_vod_id, "lost");
    assert!(a.ambiguous.is_empty());
    // Not by time: a recording with a done or failed row, an unfinished one,
    // and a busy one.
    for held in [HeldRow::DoneFor(other_acct()), HeldRow::FailedNoUpload] {
        let c = [cand(1, Some("own1"), 500, held)];
        assert!(adopt(&l, &[], &c, &[]).adopt.is_empty());
    }
    let mut c1 = cand(1, None, 500, HeldRow::None);
    c1.finished = false;
    assert!(adopt(&l, &[], &[c1], &[]).adopt.is_empty());
    assert!(
        adopt(&l, &[], &[cand(1, None, 500, HeldRow::None)], &[1])
            .adopt
            .is_empty()
    );
}

#[test]
fn adoption_by_time_needs_platform_and_game_to_agree_where_both_are_known() {
    let mut v = timed("V1", "lost", 500);
    v.platform_id = Some("EUW1".into());
    v.game_id = Some(77);
    let l = listing(vec![v]);
    let with = |platform: Option<&str>, game: Option<i64>| {
        let mut c = cand(1, None, 500, HeldRow::None);
        c.platform = platform.map(str::to_string);
        c.game_id = game;
        adopt(&l, &[], &[c], &[]).adopt.len()
    };
    assert_eq!(with(Some("EUW1"), Some(77)), 1);
    assert_eq!(with(None, None), 1);
    assert_eq!(with(Some("EUW1"), None), 1);
    assert_eq!(with(Some("NA1"), Some(77)), 0);
    assert_eq!(with(Some("EUW1"), Some(78)), 0);
}

#[test]
fn an_ambiguous_match_adopts_nothing_and_is_reported() {
    // Two recordings for one VOD.
    let l = listing(vec![timed("V1", "lost", 500)]);
    let c = [
        cand(1, None, 500, HeldRow::None),
        cand(2, None, 500, HeldRow::None),
    ];
    let a = adopt(&l, &[], &c, &[]);
    assert!(a.adopt.is_empty());
    assert_eq!(a.ambiguous, vec![500]);
    // Two VODs for one recording.
    let l = listing(vec![timed("V1", "lost1", 500), timed("V2", "lost2", 500)]);
    let a = adopt(&l, &[], &[cand(1, None, 500, HeldRow::None)], &[]);
    assert!(a.adopt.is_empty());
    assert_eq!(a.ambiguous, vec![500]);
}

#[test]
fn a_recording_whose_own_id_is_listed_in_any_status_is_not_matched_by_time() {
    let l = listing(vec![
        vod("V0", "own1", Deleting, false),
        timed("V1", "lost", 500),
    ]);
    let c = [cand(1, Some("own1"), 500, HeldRow::None)];
    assert!(adopt(&l, &[], &c, &[]).adopt.is_empty());
}

#[test]
fn a_vod_whose_client_id_is_a_rows_is_never_matched_by_time() {
    let l = listing(vec![timed("V1", "c9", 500)]);
    let c = [cand(1, None, 500, HeldRow::None)];
    let rows = [row(9, Done, Some(1))];
    // `c9` belongs to recording 9's row.
    let mut rows = rows.to_vec();
    rows[0].client_vod_id = "c9".into();
    assert!(adopt(&l, &rows, &c, &[]).adopt.is_empty());
}

#[test]
fn the_owners_pc_is_claimed_adopted_by_time_and_the_older_copy_left_alone() {
    // Recording 24's row is done under its newer id, no account. Its older
    // copy is listed under an id no recording holds, with the same time.
    let l = listing(vec![
        timed("V24new", "c24", 900),
        timed("V24old", "old24", 900),
        timed("V1", "lost1", 100),
        timed("V2", "lost2", 200),
    ]);
    let mut r24 = row(24, Done, Some(T - 1));
    r24.client_vod_id = "c24".into();
    r24.account = None;
    let c = [
        cand(1, None, 100, HeldRow::None),
        cand(2, None, 200, HeldRow::None),
    ];
    assert_eq!(reconcile(&l, &[r24.clone()], &[])[0], Change::Claim(24));
    let a = adopt(&l, &[r24], &c, &[]);
    assert_eq!(adopted_ids(&a), vec![(1, "V1", true), (2, "V2", true)]);
    assert!(a.ambiguous.is_empty());
}

#[test]
fn a_review_is_not_sent_for_a_row_done_since_the_listing_began() {
    let ready = listing(vec![vod("V1", "c1", Ready, true)]);
    let at = |done_at| reconcile(&ready, &[row(1, Done, done_at)], &[]);
    assert_eq!(at(Some(T - 1)), vec![Change::SendReview(1)]);
    assert_eq!(at(Some(T)), vec![]);
    assert_eq!(at(Some(T + 5)), vec![]);
}

#[test]
fn a_busy_row_is_left_to_its_run() {
    let ready = listing(vec![
        vod("V1", "c1", Ready, true),
        vod("V2", "c2", Ready, true),
    ]);
    let rows = [
        row(1, Uploading, None),
        row(2, Uploading, None),
        row(3, Done, Some(T - 1)),
        row(4, OverQuota, None),
    ];
    assert_eq!(
        reconcile(&ready, &rows, &[1, 3, 4]),
        vec![Change::MarkDone(2)],
        "rows 1, 3 and 4 are busy"
    );
}

#[test]
fn a_vod_with_another_id_than_the_rows_is_not_acted_on() {
    let ready = listing(vec![vod("V2", "c1", Ready, true)]);
    let mut own = row(1, Uploading, None);
    own.vod_id = Some("V1".into());
    assert_eq!(
        reconcile(&ready, &[own.clone()], &[]),
        vec![Change::Mismatch {
            recording_id: 1,
            listed: "V2".into()
        }]
    );
    own.state = Done;
    own.done_at = Some(T - 1);
    assert_eq!(
        reconcile(&ready, &[own.clone()], &[]),
        vec![Change::Mismatch {
            recording_id: 1,
            listed: "V2".into()
        }]
    );
    // The same id, or none held, is acted on.
    own.vod_id = Some("V2".into());
    assert_eq!(
        reconcile(&ready, &[own.clone()], &[]),
        vec![Change::SendReview(1)]
    );
    own.vod_id = None;
    assert_eq!(reconcile(&ready, &[own], &[]), vec![Change::SendReview(1)]);
}

#[test]
fn a_vod_with_no_row_does_nothing() {
    assert_eq!(
        reconcile(&listing(vec![vod("V1", "c1", Ready, true)]), &[], &[]),
        vec![]
    );
}

#[test]
fn the_ready_vod_wins_over_an_uploading_one_for_the_same_client_id() {
    let l = listing(vec![
        vod("V0", "c1", VodStatus::Uploading, true),
        vod("V1", "c1", Ready, true),
    ]);
    assert_eq!(
        reconcile(&l, &[row(1, Uploading, None)], &[]),
        vec![Change::MarkDone(1)]
    );
}

fn over(id: i64, bytes: i64) -> Local {
    Local {
        source_bytes: bytes,
        ..row(id, OverQuota, None)
    }
}

fn with_room(quota: i64, used: i64, reserved: i64, max_vod: i64) -> Listing {
    Listing {
        plan: plan_of(quota, max_vod),
        usage: CloudUsage {
            used_bytes: used,
            reserved_bytes: reserved,
            vod_count: 0,
        },
        ..listing(vec![])
    }
}

#[test]
fn over_quota_rows_take_the_room_oldest_first() {
    let l = with_room(1000, 300, 100, 1000); // room 600
    let rows = [over(1, 400), over(2, 300), over(3, 200), over(4, 100)];
    // 400 fits (200 left); 300 does not; 200 fits (0 left); 100 does not.
    assert_eq!(
        reconcile(&l, &rows, &[]),
        vec![Change::Requeue(1), Change::Requeue(3)]
    );
}

#[test]
fn a_row_that_does_not_fit_leaves_room_for_a_smaller_one_after_it() {
    let l = with_room(1000, 500, 0, 1000);
    assert_eq!(
        reconcile(&l, &[over(1, 800), over(2, 500)], &[]),
        vec![Change::Requeue(2)]
    );
}

#[test]
fn no_room_or_less_than_none_requeues_nothing() {
    let rows = [over(1, 1), over(2, 100)];
    assert_eq!(
        reconcile(&with_room(1000, 1000, 0, 1000), &rows, &[]),
        vec![]
    );
    assert_eq!(
        reconcile(&with_room(1000, 900, 300, 1000), &rows, &[]),
        vec![]
    );
    assert_eq!(
        reconcile(&with_room(1000, i64::MAX, i64::MAX, 1000), &rows, &[]),
        vec![]
    );
}

#[test]
fn a_row_larger_than_the_plans_vod_limit_is_never_queued_again() {
    let l = with_room(10_000, 0, 0, 500);
    assert_eq!(
        reconcile(&l, &[over(1, 501), over(2, 500)], &[]),
        vec![Change::Requeue(2)]
    );
}

// --------------------------------------------------------------------- when

fn base() -> Inputs<'static> {
    Inputs {
        linked: true,
        client_too_old: false,
        phase: None,
        ready: true,
        in_flight: false,
        requested: false,
        next_at: 500,
        not_before: 0,
        now: 100,
    }
}

#[test]
fn a_sync_starts_when_asked_for_or_when_the_timer_is_up() {
    assert_eq!(
        when(&Inputs {
            requested: true,
            ..base()
        }),
        When::Start
    );
    assert_eq!(when(&Inputs { now: 500, ..base() }), When::Start);
    assert_eq!(when(&Inputs { now: 900, ..base() }), When::Start);
    assert_eq!(when(&base()), When::WakeAt(500));
}

#[test]
fn a_servers_wait_holds_a_sync_until_the_later_of_it_and_the_timer() {
    assert_eq!(
        when(&Inputs {
            requested: true,
            not_before: 300,
            ..base()
        }),
        When::WakeAt(300)
    );
    assert_eq!(
        when(&Inputs {
            requested: true,
            not_before: 300,
            now: 300,
            ..base()
        }),
        When::Start
    );
    assert_eq!(
        when(&Inputs {
            not_before: 300,
            ..base()
        }),
        When::WakeAt(500)
    );
    assert_eq!(
        when(&Inputs {
            not_before: 800,
            now: 600,
            ..base()
        }),
        When::WakeAt(800)
    );
    assert_eq!(
        when(&Inputs {
            not_before: 800,
            now: 800,
            ..base()
        }),
        When::Start
    );
}

#[test]
fn nothing_starts_unlinked_before_ready_when_too_old_or_in_a_game() {
    use crate::lcu::GameflowPhase as P;
    let due = Inputs {
        requested: true,
        now: 900,
        ..base()
    };
    assert_eq!(
        when(&Inputs {
            linked: false,
            ..due
        }),
        When::Idle
    );
    assert_eq!(
        when(&Inputs {
            ready: false,
            ..due
        }),
        When::Idle
    );
    assert_eq!(
        when(&Inputs {
            client_too_old: true,
            ..due
        }),
        When::Idle
    );
    for game in [
        P::ChampSelect,
        P::GameStart,
        P::InProgress,
        P::Reconnect,
        P::WaitingForStats,
    ] {
        assert_eq!(
            when(&Inputs {
                phase: Some(&game),
                ..due
            }),
            When::Idle,
            "{game:?}"
        );
    }
    for calm in [P::Lobby, P::EndOfGame, P::None] {
        assert_eq!(
            when(&Inputs {
                phase: Some(&calm),
                ..due
            }),
            When::Start,
            "{calm:?}"
        );
    }
}

#[test]
fn a_sync_in_flight_runs_on_and_is_stopped_by_a_game_or_a_refusal() {
    use crate::lcu::GameflowPhase as P;
    let running = Inputs {
        in_flight: true,
        requested: true,
        now: 900,
        ..base()
    };
    assert_eq!(when(&running), When::Idle);
    assert_eq!(
        when(&Inputs {
            phase: Some(&P::InProgress),
            ..running
        }),
        When::Stop
    );
    assert_eq!(
        when(&Inputs {
            linked: false,
            ..running
        }),
        When::Stop
    );
    assert_eq!(
        when(&Inputs {
            client_too_old: true,
            ..running
        }),
        When::Stop
    );
}

// -------------------------------------------------------------------- fetch

const TOKEN: &str = "kgd_sync_test_token_value";

struct Env {
    db: Arc<Db>,
    account: Arc<Account>,
    fake: Fake,
    clock: Arc<AtomicI64>,
}

type Handler = dyn Fn(&Req) -> crate::cloud::transfer::fake::Reply + Send + Sync;

impl Env {
    async fn new(
        handler: impl Fn(&Req) -> crate::cloud::transfer::fake::Reply + Send + Sync + 'static,
    ) -> Env {
        let handler: Arc<Handler> = Arc::new(handler);
        let fake = Fake::start(move |_| move |req: &Req| handler(req)).await;
        let db = Arc::new(Db::open_temporary().unwrap());
        db.set_ui_pref(API_BASE_KEY, &fake.base).unwrap();
        let account = Account::new();
        account.link_for_test(&fake.base, TOKEN);
        Env {
            db,
            account: Arc::new(account),
            fake,
            clock: Arc::new(AtomicI64::new(T)),
        }
    }

    async fn paged(pages: Pages) -> Env {
        Env::new(move |req| match req.path.split('?').next().unwrap() {
            "/v1/me" => reply(200, &me(1000, 10, 5).to_string()),
            "/v1/vods" => pages.answer(req),
            _ => reply(404, "{}"),
        })
        .await
    }

    async fn fetch(&self) -> Fetched {
        let clock = Arc::clone(&self.clock);
        let now = move || clock.load(Ordering::SeqCst);
        let ctx = Ctx {
            account: &self.account,
            db: &self.db,
            now: &now,
            timing: Timing::default(),
            report: &Report::silent(),
            pace: Default::default(),
        };
        fetch(&ctx).await
    }
}

fn page(ids: &[&str], next: Option<&str>) -> (Vec<serde_json::Value>, Option<String>) {
    (
        ids.iter()
            .map(|id| listed(id, &format!("c-{id}"), "ready", true))
            .collect(),
        next.map(str::to_string),
    )
}

fn incomplete(f: &Fetched) -> bool {
    matches!(f, Fetched::Incomplete(_))
}

#[tokio::test]
async fn every_page_is_read_though_the_first_is_short() {
    within(async {
        // The first page holds fewer VODs than the limit and still has a cursor.
        let pages = Pages(vec![
            page(&["A"], Some("cur/+= &1")),
            page(&["B", "C"], Some("cur2")),
            page(&[], None),
        ]);
        let env = Env::paged(pages).await;
        let Fetched::Complete(got) = env.fetch().await else {
            panic!("not complete")
        };
        let ids: Vec<_> = got.vods.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, vec!["A", "B", "C"]);
        assert_eq!(got.started_at, T);
        assert_eq!(
            (
                got.plan.quota_bytes,
                got.usage.used_bytes,
                got.usage.reserved_bytes
            ),
            (1000, 10, 5)
        );
        assert!(
            got.vods
                .iter()
                .all(|v| !v.review_is_null && v.status == Ready)
        );
        // The limit on each call, and the cursor sent back exactly, encoded.
        assert_eq!(
            Pages::asked(&env.fake),
            vec![
                (Some("200".to_string()), None),
                (Some("200".to_string()), Some("cur/+= &1".to_string())),
                (Some("200".to_string()), Some("cur2".to_string())),
            ]
        );
        let raw = env.fake.calls("GET", "/v1/vods")[1].path.clone();
        assert!(
            raw.contains("cursor=cur%2F%2B%3D+%26") || raw.contains("cursor=cur%2F%2B%3D%20%26"),
            "{raw}"
        );
    })
    .await;
}

#[tokio::test]
async fn a_failing_later_page_is_incomplete() {
    within(async {
        // The server fails the page after the first.
        let failing = Env::new({
            let pages = Pages(vec![page(&["A"], Some("c1")), page(&["B"], None)]);
            move |req| match req.path.split('?').next().unwrap() {
                "/v1/me" => reply(200, &me(1000, 0, 0).to_string()),
                _ if req.path.contains("cursor=c1") => reply(500, "{}"),
                _ => pages.answer(req),
            }
        })
        .await;
        assert!(incomplete(&failing.fetch().await));
        // A cursor the server never handed out is a 404.
        let env = Env::paged(Pages(vec![page(&["A"], Some("c1"))])).await;
        assert!(
            incomplete(&env.fetch().await),
            "a cursor the server does not know"
        );
    })
    .await;
}

#[tokio::test]
async fn a_401_is_incomplete_and_unlinks_once() {
    within(async {
        let env = Env::new(|_| {
            reply(
                401,
                r#"{"error":{"code":"UNAUTHORIZED","message":"no","requestId":"r"}}"#,
            )
        })
        .await;
        assert!(incomplete(&env.fetch().await));
        assert!(matches!(env.account.link(), Ok(None)));
        assert_eq!(env.fake.requests().len(), 1);
    })
    .await;
}

#[tokio::test]
async fn a_429_gives_the_wait_or_none() {
    within(async {
        let limited = |retry: Option<u64>| {
            let mut e =
                json!({ "error": { "code": "RATE_LIMITED", "message": "slow", "requestId": "r" } });
            if let Some(s) = retry {
                e["error"]["retryAfter"] = json!(s);
            }
            e.to_string()
        };
        let env = Env::new({
            let body = limited(Some(90));
            move |_| reply(429, &body)
        })
        .await;
        assert!(matches!(env.fetch().await, Fetched::RateLimited(Some(90))));
        let env = Env::new({
            let body = limited(None);
            move |_| reply(429, &body)
        })
        .await;
        assert!(matches!(env.fetch().await, Fetched::RateLimited(None)));
        // On the listing, after a good `/v1/me`.
        let env = Env::new({
            let body = limited(Some(5));
            move |req| {
                if req.path.starts_with("/v1/me") {
                    reply(200, &me(1, 0, 0).to_string())
                } else {
                    reply(429, &body)
                }
            }
        })
        .await;
        assert!(matches!(env.fetch().await, Fetched::RateLimited(Some(5))));
    })
    .await;
}

#[tokio::test]
async fn a_426_is_the_client_being_too_old() {
    within(async {
        let env = Env::new(|_| {
            reply(
                426,
                r#"{"error":{"code":"CLIENT_TOO_OLD","message":"old","requestId":"r"}}"#,
            )
        })
        .await;
        assert!(matches!(env.fetch().await, Fetched::ClientTooOld));
        let env = Env::new(|req| {
            if req.path.starts_with("/v1/me") {
                reply(200, &me(1, 0, 0).to_string())
            } else {
                reply(
                    426,
                    r#"{"error":{"code":"CLIENT_TOO_OLD","message":"old","requestId":"r"}}"#,
                )
            }
        })
        .await;
        assert!(matches!(env.fetch().await, Fetched::ClientTooOld));
    })
    .await;
}

#[tokio::test]
async fn an_account_unlinked_or_replaced_during_a_page_is_incomplete() {
    within(async {
        let pages = Pages(vec![page(&["A"], Some("c1")), page(&["B"], None)]);
        let slow = Arc::new(AtomicBool::new(false));
        let env = Env::new({
            let slow = Arc::clone(&slow);
            move |req| match req.path.split('?').next().unwrap() {
                "/v1/me" => reply(200, &me(1000, 0, 0).to_string()),
                _ => {
                    let answer = pages.answer(req);
                    if req.path.contains("cursor=c1") && slow.load(Ordering::SeqCst) {
                        answer.delayed(Duration::from_millis(300))
                    } else {
                        answer
                    }
                }
            }
        })
        .await;
        slow.store(true, Ordering::SeqCst);
        let (account, base) = (Arc::clone(&env.account), env.fake.base.clone());
        let swap = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            account.link_for_test(&base, "kgd_somebody_else");
        });
        assert!(incomplete(&env.fetch().await), "relinked");
        swap.await.unwrap();

        env.account.link_for_test(&env.fake.base, TOKEN);
        let account = Arc::clone(&env.account);
        let unlink = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            account.unlink_for_test();
        });
        assert!(incomplete(&env.fetch().await), "unlinked");
        unlink.await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn an_unlinked_account_or_a_changed_address_makes_no_call() {
    within(async {
        let env = Env::paged(Pages(vec![page(&["A"], None)])).await;
        env.db
            .set_ui_pref(API_BASE_KEY, "http://127.0.0.1:1")
            .unwrap();
        assert!(incomplete(&env.fetch().await));
        assert!(env.fake.requests().is_empty());

        let env = Env::paged(Pages(vec![page(&["A"], None)])).await;
        env.account.unlink_for_test();
        assert!(incomplete(&env.fetch().await));
        assert!(env.fake.requests().is_empty());
    })
    .await;
}

#[tokio::test]
async fn a_repeated_cursor_or_too_many_pages_is_incomplete() {
    within(async {
        // Page one hands out "c1"; the page for "c1" hands out "c1" again.
        let env = Env::new(|req| match req.path.split('?').next().unwrap() {
            "/v1/me" => reply(200, &me(1000, 0, 0).to_string()),
            _ => reply(200, &json!({ "vods": [], "nextCursor": "c1" }).to_string()),
        })
        .await;
        assert!(incomplete(&env.fetch().await));
        assert_eq!(env.fake.calls("GET", "/v1/vods").len(), 2);

        // A new cursor every time stops at the cap.
        let counter = Arc::new(Mutex::new(0u32));
        let env = Env::new(move |req| match req.path.split('?').next().unwrap() {
            "/v1/me" => reply(200, &me(1000, 0, 0).to_string()),
            _ => {
                let mut n = counter.lock().unwrap();
                *n += 1;
                reply(
                    200,
                    &json!({ "vods": [], "nextCursor": format!("c{n}") }).to_string(),
                )
            }
        })
        .await;
        let got = env.fetch().await;
        let Fetched::Incomplete(why) = got else {
            panic!("not incomplete")
        };
        assert!(why.contains(&MAX_PAGES.to_string()), "{why}");
        assert_eq!(env.fake.calls("GET", "/v1/vods").len(), MAX_PAGES);
    })
    .await;
}

#[tokio::test]
async fn a_page_that_is_not_read_strictly_is_incomplete() {
    within(async {
        let good = listed("V1", "c1", "ready", true);
        let bodies = [
            ("no nextCursor key", json!({ "vods": [] })),
            ("an empty cursor", json!({ "vods": [], "nextCursor": "" })),
            ("a cursor that is not text", json!({ "vods": [], "nextCursor": 5 })),
            ("no vods key", json!({ "nextCursor": null })),
            ("vods not an array", json!({ "vods": {}, "nextCursor": null })),
            ("no clientVodId", json!({ "vods": [good.clone(), { "id": "V2", "status": "ready", "review": null }], "nextCursor": null })),
            ("no id", json!({ "vods": [{ "clientVodId": "c", "status": "ready" }], "nextCursor": null })),
            ("no status", json!({ "vods": [{ "id": "V", "clientVodId": "c" }], "nextCursor": null })),
            ("an id that is not text", json!({ "vods": [{ "id": 5, "clientVodId": "c", "status": "ready" }], "nextCursor": null })),
            ("not json", json!("kgd_secret")),
        ];
        for (what, body) in bodies {
            let text = body.to_string();
            let env = Env::new(move |req| {
                if req.path.starts_with("/v1/me") {
                    reply(200, &me(1000, 0, 0).to_string())
                } else {
                    reply(200, &text)
                }
            })
            .await;
            match env.fetch().await {
                Fetched::Incomplete(why) => {
                    assert!(!why.contains("kgd_"), "{what}: {why}");
                }
                other => panic!("{what}: {other:?}"),
            }
        }
        // A me that is not understood.
        let env = Env::new(|_| reply(200, r#"{"user":"kgd_secret"}"#)).await;
        let Fetched::Incomplete(why) = env.fetch().await else { panic!("not incomplete") };
        assert_eq!(why, NOT_UNDERSTOOD);
    })
    .await;
}

#[tokio::test]
async fn a_missing_review_key_is_not_a_null_review() {
    within(async {
        let env = Env::new(|req| {
            if req.path.starts_with("/v1/me") {
                reply(200, &me(1000, 0, 0).to_string())
            } else {
                let body = json!({ "vods": [
                    { "id": "V1", "clientVodId": "c1", "status": "ready" },
                    { "id": "V2", "clientVodId": "c2", "status": "ready", "review": null },
                    { "id": "V3", "clientVodId": "c3", "status": "mystery", "review": {} },
                ], "nextCursor": null });
                reply(200, &body.to_string())
            }
        })
        .await;
        let Fetched::Complete(got) = env.fetch().await else {
            panic!("not complete")
        };
        assert_eq!(
            got.vods
                .iter()
                .map(|v| (v.review_is_null, v.status))
                .collect::<Vec<_>>(),
            vec![(false, Ready), (true, Ready), (false, Unknown)]
        );
        let l = got;
        let mut r1 = row(1, Done, Some(T - 1));
        r1.client_vod_id = "c1".into();
        assert_eq!(
            reconcile(&l, &[r1], &[]),
            vec![],
            "no review key: nothing is sent"
        );
    })
    .await;
}

// -------------------------------------------------------------- visibility

use VodVisibility::{Private, Public, Unlisted};

fn seen(mut v: Vod, visibility: VodVisibility) -> Vod {
    v.visibility = Some(visibility);
    v
}

fn held(mut r: Local, visibility: VodVisibility) -> Local {
    r.visibility = Some(visibility);
    r
}

fn set(id: i64, visibility: VodVisibility) -> Change {
    Change::SetVisibility {
        recording_id: id,
        visibility,
    }
}

#[test]
fn a_done_row_takes_a_visibility_that_differs_from_its_own() {
    let l = listing(vec![seen(vod("V1", "c1", Ready, false), Unlisted)]);
    let done = row(1, Done, Some(T - 1));
    // Not read yet, and read as something else.
    assert_eq!(reconcile(&l, &[done.clone()], &[]), vec![set(1, Unlisted)]);
    assert_eq!(
        reconcile(&l, &[held(done.clone(), Private)], &[]),
        vec![set(1, Unlisted)]
    );
    // The same value, a busy row, another VOD's id, a row that is not done.
    assert!(reconcile(&l, &[held(done.clone(), Unlisted)], &[]).is_empty());
    assert!(reconcile(&l, &[done.clone()], &[1]).is_empty());
    let other = Local {
        vod_id: Some("V9".into()),
        ..done
    };
    assert!(reconcile(&l, &[other], &[]).is_empty());
    for state in [Queued, Paused, Failed, Cancelled, OverQuota] {
        assert!(
            reconcile(&l, &[row(1, state, None)], &[])
                .iter()
                .all(|c| !matches!(c, Change::SetVisibility { .. })),
            "{state:?}"
        );
    }
}

#[test]
fn a_visibility_comes_with_the_review_and_never_from_an_unreadable_vod() {
    let l = listing(vec![seen(vod("V1", "c1", Ready, true), Public)]);
    assert_eq!(
        reconcile(&l, &[row(1, Done, Some(T - 1))], &[]),
        vec![Change::SendReview(1), set(1, Public)]
    );
    let unreadable = listing(vec![seen(vod("V1", "c1", Unknown, false), Public)]);
    assert!(reconcile(&unreadable, &[row(1, Done, Some(T - 1))], &[]).is_empty());
    // A listing that says nothing about visibility changes nothing.
    let silent = listing(vec![vod("V1", "c1", Ready, false)]);
    assert!(reconcile(&silent, &[held(row(1, Done, Some(T - 1)), Public)], &[]).is_empty());
}

#[test]
fn a_row_marked_done_gets_its_visibility_right_after() {
    let l = listing(vec![seen(vod("V1", "c1", Ready, false), Unlisted)]);
    for state in [Uploading, Completing] {
        assert_eq!(
            reconcile(&l, &[row(1, state, None)], &[]),
            vec![Change::MarkDone(1), set(1, Unlisted)]
        );
    }
    // A mismatch marks nothing, so it sets nothing either.
    let other = Local {
        vod_id: Some("V9".into()),
        ..row(1, Uploading, None)
    };
    assert_eq!(
        reconcile(&l, &[other], &[]),
        vec![Change::Mismatch {
            recording_id: 1,
            listed: "V1".into()
        }]
    );
}

#[test]
fn a_listing_reads_visibility_and_anything_unknown_as_unknown() {
    let body = |entry: serde_json::Value| {
        serde_json::to_vec(&json!({ "vods": [entry], "nextCursor": null })).unwrap()
    };
    let read = |entry: serde_json::Value| parse_page(&body(entry)).unwrap().0[0].visibility;
    for (text, want) in [
        ("private", VodVisibility::Private),
        ("unlisted", VodVisibility::Unlisted),
        ("shared", VodVisibility::Shared),
        ("public", VodVisibility::Public),
        ("members_only", VodVisibility::Unknown),
        ("", VodVisibility::Unknown),
    ] {
        assert_eq!(
            read(crate::cloud::transfer::fake::vod_visible(
                "V", "c", "ready", true, text
            )),
            Some(want),
            "{text:?}"
        );
    }
    let bare = json!({ "id": "V", "clientVodId": "c", "status": "ready" });
    assert_eq!(read(bare.clone()), None);
    let mut null = bare.clone();
    null["visibility"] = json!(null);
    assert_eq!(read(null), None);
    let mut number = bare;
    number["visibility"] = json!(3);
    assert_eq!(read(number), None);
}
