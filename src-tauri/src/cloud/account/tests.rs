//! Link, status and unlink against a local fake of `kage-api`, over the
//! in-memory store. What proves the Windows store is the test in
//! `credential_manager.rs`, not anything here.
//!
//! Every async test goes through `within`, so a deadlock fails the test
//! instead of hanging the gate.

use super::*;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TOKEN: &str = "kgd_test_secret_token_value";
const OTHER_TOKEN: &str = "kgd_another_secret_value";

async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .expect("timed out: a lock was probably held across an await")
}

// ------------------------------------------------------------------ the fake

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    authorization: Option<String>,
    client: Option<String>,
    body: String,
}

struct Answer {
    status: u16,
    body: String,
    headers: Vec<(&'static str, String)>,
}

fn answer(status: u16, body: &str) -> Answer {
    Answer {
        status,
        body: body.to_string(),
        headers: Vec::new(),
    }
}

fn me_body(name: &str) -> String {
    format!(
        r#"{{"user":{{"id":"u","displayName":"{name}","homeRegion":"euw"}},
            "device":{{"id":"d","name":"PC"}},
            "plan":{{"id":"free","status":"active","quotaBytes":1000,"maxVodBytes":500,
                     "retentionDays":null,"maxDevices":2}},
            "usage":{{"usedBytes":10,"reservedBytes":5,"vodCount":3}},
            "limits":{{"partSize":16777216}}}}"#
    )
}

struct Fake {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Fake {
    async fn start(handler: impl Fn(&Seen) -> Answer + Send + Sync + 'static) -> Fake {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let handler = Arc::new(handler);
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let handler = Arc::clone(&handler);
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut chunk = [0u8; 1024];
                    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => raw.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                    let length = String::from_utf8_lossy(&raw[..head_end])
                        .split("\r\n")
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    while raw.len() < head_end + length {
                        match socket.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => raw.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let text = String::from_utf8_lossy(&raw).to_string();
                    let mut lines = text.split("\r\n");
                    let mut first = lines.next().unwrap_or("").split(' ');
                    let method = first.next().unwrap_or("").to_string();
                    let path = first.next().unwrap_or("").to_string();
                    let header = |name: &str| {
                        text.split("\r\n").find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
                        })
                    };
                    let seen = Seen {
                        method,
                        path,
                        authorization: header("authorization"),
                        client: header("x-kage-client"),
                        body: text[head_end.min(text.len())..].to_string(),
                    };
                    let reply = handler(&seen);
                    log.lock().unwrap().push(seen);
                    // A slow answer, and one that never arrives.
                    if let Some((_, ms)) = reply.headers.iter().find(|(k, _)| *k == "x-delay") {
                        tokio::time::sleep(Duration::from_millis(ms.parse().unwrap())).await;
                    }
                    if reply.status == 0 {
                        return;
                    }
                    let mut head = format!(
                        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                        reply.status,
                        reply.body.len()
                    );
                    for (k, v) in &reply.headers {
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(reply.body.as_bytes()).await;
                });
            }
        });
        Fake { base, seen }
    }

    /// `GET /v1/me` answers `me`, `DELETE /v1/device` answers `delete`.
    async fn server(me: u16, delete: u16) -> Fake {
        Fake::start(move |s| match (s.method.as_str(), s.path.as_str()) {
            ("GET", "/v1/me") if me == 200 => answer(200, &me_body("Ada")),
            ("GET", "/v1/me") => answer(
                me,
                r#"{"error":{"code":"X","message":"no","requestId":"req1"}}"#,
            ),
            ("DELETE", "/v1/device") => answer(delete, ""),
            _ => answer(404, ""),
        })
        .await
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

/// An address nothing is listening on.
async fn closed_base() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

// ------------------------------------------------------------------- helpers

fn db() -> Db {
    Db::open_temporary().unwrap()
}

fn point_at(db: &Db, base: &str) {
    db.set_ui_pref(API_BASE_KEY, base).unwrap();
}

fn counting(account: &mut Account) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    account.set_on_unlinked(Box::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    count
}

fn stored(account: &Account) -> Option<StoredLink> {
    account.store.load().unwrap()
}

fn store_directly(account: &Account, base: &str, token: &str) {
    account
        .store
        .save(&StoredLink {
            api_base: base.to_string(),
            token: DeviceToken::new(token.into()),
        })
        .unwrap();
}

/// Every text value this build can read back out of SQLite. With the devtools
/// feature that is every column of every table; without it, the settings.
fn all_stored_text(db: &Db) -> Vec<String> {
    #[cfg(feature = "devtools")]
    {
        use rusqlite::types::ValueRef;
        let conn = db.conn();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let mut out = Vec::new();
        for table in tables {
            let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
            let columns = stmt.column_count();
            let mut rows = stmt.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for i in 0..columns {
                    match row.get_ref(i).unwrap() {
                        ValueRef::Text(t) | ValueRef::Blob(t) => {
                            out.push(String::from_utf8_lossy(t).to_string())
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }
    #[cfg(not(feature = "devtools"))]
    {
        db.get_ui_prefs()
            .unwrap()
            .into_iter()
            .flat_map(|(k, v)| [k, v])
            .collect()
    }
}

// --------------------------------------------------------------------- tests

#[tokio::test]
async fn a_never_linked_status_sends_nothing() {
    within(async {
        let fake = Fake::server(200, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let account = Account::new();
        let status = account.status(&db).await.unwrap();
        assert!(!status.linked);
        assert_eq!(status.api_base, fake.base);
        assert_eq!(fake.count(), 0);
    })
    .await;
}

#[tokio::test]
async fn linking_sends_the_token_and_the_version_then_stores_it() {
    within(async {
        let fake = Fake::server(200, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let account = Account::new();

        let status = account
            .link_with_token(&db, &format!("  {TOKEN}\n"))
            .await
            .unwrap();

        let seen = fake.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (seen[0].method.as_str(), seen[0].path.as_str()),
            ("GET", "/v1/me")
        );
        assert_eq!(
            seen[0].authorization.as_deref(),
            Some(format!("Bearer {TOKEN}").as_str())
        );
        assert_eq!(seen[0].client.as_deref(), Some(env!("CARGO_PKG_VERSION")));

        assert!(status.linked);
        assert_eq!(status.display_name.as_deref(), Some("Ada"));
        let plan = status.plan.unwrap();
        assert_eq!(
            (plan.id.as_str(), plan.quota_bytes, plan.retention_days),
            ("free", 1000, None)
        );
        assert_eq!(status.usage.unwrap().vod_count, 3);

        let link = stored(&account).expect("the token is stored");
        assert_eq!(link.api_base, fake.base);
        assert_eq!(link.token.expose(), TOKEN);
        assert_eq!(cached_name(&db).as_deref(), Some("Ada"));

        for text in all_stored_text(&db) {
            assert!(!text.contains(TOKEN), "the token is in SQLite: {text}");
        }
    })
    .await;
}

#[tokio::test]
async fn nothing_returned_carries_the_token() {
    within(async {
        let fake = Fake::server(200, 500).await;
        let db = db();
        point_at(&db, &fake.base);
        let account = Account::new();

        let linked = account.link_with_token(&db, TOKEN).await.unwrap();
        let status = account.status(&db).await.unwrap();
        let unlinked = account.unlink(&db).await.unwrap();
        for s in [linked, status, unlinked] {
            let json = serde_json::to_string(&s).unwrap();
            assert!(!json.contains(TOKEN), "{json}");
            assert!(!format!("{s:?}").contains(TOKEN));
        }

        // A server that echoes the token in its message does not get it into
        // ours.
        let echo = Fake::start(|_| {
            answer(
                500,
                &format!(
                    r#"{{"error":{{"code":"INTERNAL","message":"bad {TOKEN}","requestId":"r"}}}}"#
                ),
            )
        })
        .await;
        point_at(&db, &echo.base);
        let err = account.link_with_token(&db, TOKEN).await.unwrap_err();
        assert!(!err.contains(TOKEN), "{err}");
        assert!(err.contains("500"), "{err}");
    })
    .await;
}

#[tokio::test]
async fn a_server_that_refuses_the_token_leaves_nothing_stored() {
    within(async {
        let db = db();
        cache_name(&db, "Ada");
        let mut account = Account::new();
        let hook = counting(&mut account);

        let rejecting = Fake::server(401, 204).await;
        point_at(&db, &rejecting.base);
        let err = account.link_with_token(&db, TOKEN).await.unwrap_err();
        assert!(err.contains("did not accept"), "{err}");
        assert!(!err.contains(TOKEN));
        assert_eq!(stored(&account), None);
        // A candidate's 401 is not an account being unlinked.
        assert_eq!(hook.load(Ordering::SeqCst), 0);
        assert_eq!(cached_name(&db).as_deref(), Some("Ada"));

        let forbidding = Fake::server(403, 204).await;
        point_at(&db, &forbidding.base);
        let err = account.link_with_token(&db, TOKEN).await.unwrap_err();
        assert!(err.contains("not a device token"), "{err}");
        assert_eq!(stored(&account), None);
        assert_eq!(hook.load(Ordering::SeqCst), 0);

        point_at(&db, &closed_base().await);
        let err = account.link_with_token(&db, TOKEN).await.unwrap_err();
        assert!(err.contains("could not reach"), "{err}");
        assert_eq!(stored(&account), None);
    })
    .await;
}

#[tokio::test]
async fn a_malformed_token_is_refused_without_a_request_or_an_echo() {
    within(async {
        let fake = Fake::server(200, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let account = Account::new();
        let long = format!("kgd_{}", "a".repeat(600));
        for bad in [
            "",
            "not-a-device-token",
            "kgd_has space",
            "kgd_naïve",
            long.as_str(),
        ] {
            let err = account.link_with_token(&db, bad).await.unwrap_err();
            assert!(err.contains("not a Kage device token"), "{err}");
            if !bad.is_empty() {
                assert!(!err.contains(bad), "the refusal echoes what was pasted");
            }
        }
        assert_eq!(fake.count(), 0);
        assert_eq!(stored(&account), None);
    })
    .await;
}

#[tokio::test]
async fn linking_while_linked_changes_nothing() {
    within(async {
        let fake = Fake::server(200, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let account = Account::new();
        account.link_with_token(&db, TOKEN).await.unwrap();

        let err = account.link_with_token(&db, OTHER_TOKEN).await.unwrap_err();
        assert!(err.contains("already linked"), "{err}");
        assert_eq!(stored(&account).unwrap().token.expose(), TOKEN);
        assert_eq!(fake.count(), 1, "the second token is not sent anywhere");
    })
    .await;
}

#[tokio::test]
async fn unlink_revokes_on_the_server_then_deletes_locally() {
    within(async {
        let fake = Fake::server(200, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let mut account = Account::new();
        let hook = counting(&mut account);
        account.link_with_token(&db, TOKEN).await.unwrap();

        let status = account.unlink(&db).await.unwrap();

        let seen = fake.seen();
        assert_eq!(
            (seen[1].method.as_str(), seen[1].path.as_str()),
            ("DELETE", "/v1/device")
        );
        assert_eq!(
            seen[1].authorization.as_deref(),
            Some(format!("Bearer {TOKEN}").as_str())
        );
        assert!(!status.linked);
        assert_eq!(stored(&account), None);
        assert_eq!(cached_name(&db), None);
        assert_eq!(
            hook.load(Ordering::SeqCst),
            0,
            "the person's own unlink raises nothing"
        );
    })
    .await;
}

#[tokio::test]
async fn unlink_deletes_locally_whatever_the_server_does() {
    within(async {
        // Answered 500, answered 401 (which must not run the hook), and
        // unreachable.
        for case in ["500", "401", "closed"] {
            let db = db();
            let mut account = Account::new();
            let hook = counting(&mut account);
            let fake = match case {
                "500" => Fake::server(200, 500).await,
                _ => Fake::server(200, 401).await,
            };
            let base = if case == "closed" {
                closed_base().await
            } else {
                fake.base.clone()
            };
            point_at(&db, &base);
            store_directly(&account, &base, TOKEN);
            cache_name(&db, "Ada");

            let status = account.unlink(&db).await.unwrap();

            assert!(!status.linked, "{case}");
            assert_eq!(stored(&account), None, "{case}");
            assert_eq!(cached_name(&db), None, "{case}");
            assert_eq!(hook.load(Ordering::SeqCst), 0, "{case}");
            assert_eq!(fake.count(), if case == "closed" { 0 } else { 1 }, "{case}");
        }
    })
    .await;
}

#[tokio::test]
async fn unlink_revokes_at_the_address_the_token_came_from() {
    within(async {
        let first = Fake::server(200, 204).await;
        let second = Fake::server(200, 204).await;
        let db = db();
        point_at(&db, &first.base);
        let account = Account::new();
        account.link_with_token(&db, TOKEN).await.unwrap();

        point_at(&db, &second.base);
        let status = account.unlink(&db).await.unwrap();

        assert!(!status.linked);
        assert_eq!(stored(&account), None);
        assert_eq!(first.seen().last().unwrap().method, "DELETE");
        assert_eq!(
            second.count(),
            0,
            "the token is not sent to the new address"
        );
    })
    .await;
}

#[tokio::test]
async fn unlinking_when_not_linked_is_fine() {
    within(async {
        let db = db();
        let account = Account::new();
        assert!(!account.unlink(&db).await.unwrap().linked);
    })
    .await;
}

#[tokio::test]
async fn a_401_unlinks_once_and_a_second_status_sends_nothing() {
    within(async {
        let fake = Fake::server(401, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let mut account = Account::new();
        let hook = counting(&mut account);
        store_directly(&account, &fake.base, TOKEN);
        cache_name(&db, "Ada");

        let status = account.status(&db).await.unwrap();
        assert!(!status.linked);
        assert_eq!(stored(&account), None);
        assert_eq!(cached_name(&db), None);
        assert_eq!(hook.load(Ordering::SeqCst), 1);
        assert_eq!(fake.count(), 1);

        assert!(!account.status(&db).await.unwrap().linked);
        assert_eq!(fake.count(), 1);
        assert_eq!(hook.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn two_concurrent_401s_unlink_once() {
    within(async {
        let fake = Fake::server(401, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let mut account = Account::new();
        let hook = counting(&mut account);
        store_directly(&account, &fake.base, TOKEN);

        let (a, b) = tokio::join!(account.status(&db), account.status(&db));
        assert!(!a.unwrap().linked);
        assert!(!b.unwrap().linked);
        assert_eq!(hook.load(Ordering::SeqCst), 1);
        assert_eq!(stored(&account), None);
    })
    .await;
}

#[tokio::test]
async fn a_401_for_a_replaced_token_leaves_the_new_link_alone() {
    let db = db();
    let mut account = Account::new();
    let hook = counting(&mut account);
    store_directly(&account, "http://127.0.0.1:1", OTHER_TOKEN);
    cache_name(&db, "Ada");

    let removed = account.forget_if_current(&db, &DeviceToken::new(TOKEN.into()));

    assert!(!removed);
    assert_eq!(stored(&account).unwrap().token.expose(), OTHER_TOKEN);
    assert_eq!(cached_name(&db).as_deref(), Some("Ada"));
    assert_eq!(hook.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_failing_server_keeps_the_account_linked() {
    within(async {
        let fake = Fake::server(500, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let mut account = Account::new();
        let hook = counting(&mut account);
        store_directly(&account, &fake.base, TOKEN);
        cache_name(&db, "Ada");

        let status = account.status(&db).await.unwrap();
        assert!(status.linked);
        assert_eq!(status.display_name.as_deref(), Some("Ada"));
        assert!(status.plan.is_none());
        let error = status.error.unwrap();
        assert!(error.contains("500") && error.contains("req1"), "{error}");
        assert!(stored(&account).is_some());
        assert_eq!(hook.load(Ordering::SeqCst), 0);
    })
    .await;
}

#[tokio::test]
async fn nothing_is_sent_once_the_address_has_changed() {
    within(async {
        let first = Fake::server(200, 204).await;
        let second = Fake::server(200, 204).await;
        let db = db();
        point_at(&db, &first.base);
        let account = Account::new();
        account.link_with_token(&db, TOKEN).await.unwrap();

        point_at(&db, &second.base);
        let status = account.status(&db).await.unwrap();

        assert!(status.linked, "only the store decides");
        assert!(status.error.unwrap().contains("address changed"));
        assert_eq!(first.count(), 1);
        assert_eq!(second.count(), 0);
        assert!(stored(&account).is_some());
    })
    .await;
}

#[tokio::test]
async fn a_redirect_is_an_error_and_is_not_followed() {
    within(async {
        let target = Fake::server(200, 204).await;
        let location = format!("{}/v1/me", target.base);
        let redirecting = Fake::start(move |_| Answer {
            status: 302,
            body: String::new(),
            headers: vec![("Location", location.clone())],
        })
        .await;
        let db = db();
        point_at(&db, &redirecting.base);
        let account = Account::new();
        store_directly(&account, &redirecting.base, TOKEN);

        let status = account.status(&db).await.unwrap();

        assert!(status.linked);
        assert!(status.error.unwrap().contains("302"));
        assert_eq!(redirecting.count(), 1);
        assert_eq!(target.count(), 0);
    })
    .await;
}

#[test]
fn the_api_base_defaults_and_is_validated() {
    let with = |value: &str| {
        let mut prefs = HashMap::new();
        prefs.insert(API_BASE_KEY.to_string(), value.to_string());
        api_base_from_prefs(&prefs)
    };
    assert_eq!(api_base_from_prefs(&HashMap::new()), DEFAULT_API_BASE);
    assert_eq!(with(""), DEFAULT_API_BASE);
    assert_eq!(with("  "), DEFAULT_API_BASE);
    assert_eq!(with("not an address"), DEFAULT_API_BASE);
    assert_eq!(with("ftp://api.example"), DEFAULT_API_BASE);
    assert_eq!(
        with("http://api.example"),
        DEFAULT_API_BASE,
        "http to another host"
    );
    assert_eq!(with("https://api.example/v1"), DEFAULT_API_BASE, "a path");
    assert_eq!(
        with("https://api.example/?a=b"),
        DEFAULT_API_BASE,
        "a query"
    );
    assert_eq!(
        with("https://user:pw@api.example"),
        DEFAULT_API_BASE,
        "credentials"
    );
    assert_eq!(
        with(&format!("https://{}.example", "a".repeat(260))),
        DEFAULT_API_BASE,
        "too long"
    );

    assert_eq!(with("https://api.example"), "https://api.example");
    assert_eq!(
        with("https://api.example/"),
        "https://api.example",
        "trailing slash"
    );
    assert_eq!(with("https://api.example:8443"), "https://api.example:8443");
    assert_eq!(with("http://127.0.0.1:8080/"), "http://127.0.0.1:8080");
    assert_eq!(with("http://localhost:8080"), "http://localhost:8080");
    assert_eq!(with("http://[::1]:8080"), "http://[::1]:8080");
}

#[test]
fn the_client_version_is_a_pep_440_shape() {
    let version = env!("CARGO_PKG_VERSION");
    let (release, pre) = match version.split_once('-') {
        Some((release, pre)) => (release, Some(pre)),
        None => (version, None),
    };
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    assert!(
        release.split('.').count() == 3 && release.split('.').all(numeric),
        "{version}"
    );
    if let Some(pre) = pre {
        let (label, n) = pre.split_once('.').unwrap_or((pre, ""));
        assert!(label == "alpha" && numeric(n), "{version}");
    }
    assert!((1..=64).contains(&version.len()));
}

#[test]
fn a_token_in_a_debug_print_is_redacted() {
    let link = StoredLink {
        api_base: "https://x".into(),
        token: DeviceToken::new(TOKEN.into()),
    };
    assert!(!format!("{link:?}").contains(TOKEN));
    let err = ApiError::Status {
        status: 500,
        code: "X".into(),
        message: "m".into(),
        request_id: None,
        retry_after_s: None,
    };
    assert!(!format!("{err:?}{err}").contains(TOKEN));
}

#[tokio::test]
async fn a_server_that_echoes_the_token_gets_it_nowhere() {
    within(async {
        let db = db();

        // In the envelope's code and request id.
        let in_envelope = Fake::start(|_| {
            answer(
                500,
                &format!(r#"{{"error":{{"code":"{TOKEN}","message":"m","requestId":"{TOKEN}"}}}}"#),
            )
        })
        .await;
        point_at(&db, &in_envelope.base);
        let account = Account::new();
        let err = account.link_with_token(&db, TOKEN).await.unwrap_err();
        assert!(!err.contains(TOKEN), "{err}");

        // In the request id header, with no body, on a call for a stored link.
        let in_header = Fake::start(|_| Answer {
            status: 403,
            body: String::new(),
            headers: vec![("X-Request-Id", TOKEN.to_string())],
        })
        .await;
        point_at(&db, &in_header.base);
        store_directly(&account, &in_header.base, TOKEN);
        let status = account.status(&db).await.unwrap();
        let error = status.error.unwrap();
        assert!(!error.contains(TOKEN), "{error}");
        account.store.delete().unwrap();

        // As the display name, which is cached in SQLite.
        let as_name = Fake::start(|_| answer(200, &me_body(TOKEN))).await;
        point_at(&db, &as_name.base);
        let linked = account.link_with_token(&db, TOKEN).await.unwrap();
        let again = account.status(&db).await.unwrap();
        for s in [linked, again] {
            assert!(!serde_json::to_string(&s).unwrap().contains(TOKEN));
        }
        for text in all_stored_text(&db) {
            assert!(!text.contains(TOKEN), "the token is in SQLite: {text}");
        }
    })
    .await;
}

#[tokio::test]
async fn linking_refuses_an_unusable_address_and_sends_nothing() {
    within(async {
        let db = db();
        // Plain http to another machine: `current_api_base` would fall back to
        // the default address, and the pasted token would go there.
        point_at(&db, "http://192.168.1.5:8080");
        let account = Account::new();

        let err = account.link_with_token(&db, TOKEN).await.unwrap_err();

        assert!(err.contains("not usable"), "{err}");
        assert!(!err.contains(TOKEN));
        assert_eq!(stored(&account), None);
    })
    .await;
}

#[tokio::test]
async fn a_401_while_the_person_unlinks_raises_nothing() {
    within(async {
        let fake = Fake::server(401, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let mut account = Account::new();
        let hook = counting(&mut account);
        store_directly(&account, &fake.base, TOKEN);

        // What a call still out sees once `unlink` has revoked the token.
        account.unlinking.store(true, Ordering::SeqCst);
        let status = account.status(&db).await.unwrap();

        assert!(!status.linked);
        assert_eq!(stored(&account), None);
        assert_eq!(hook.load(Ordering::SeqCst), 0);
    })
    .await;
}

#[tokio::test]
async fn an_answer_for_a_link_that_is_gone_is_not_cached() {
    within(async {
        let db = db();
        let account = Arc::new(Account::new());
        // The link is removed while `GET /v1/me` is out, as an unlink would.
        let inside = Arc::clone(&account);
        let fake = Fake::start(move |_| {
            inside.store.delete().unwrap();
            answer(200, &me_body("Ada"))
        })
        .await;
        point_at(&db, &fake.base);
        store_directly(&account, &fake.base, TOKEN);

        let status = account.status(&db).await.unwrap();

        assert!(!status.linked);
        assert_eq!(cached_name(&db), None);
    })
    .await;
}

#[test]
fn a_logged_path_has_no_query() {
    assert_eq!(path_for_log("/v1/vods?limit=200&cursor=abc"), "/v1/vods");
    assert_eq!(path_for_log("/v1/me"), "/v1/me");
}

#[test]
fn plan_and_usage_only_parses() {
    let token = DeviceToken::new(TOKEN.into());
    let (plan, usage) = plan_and_usage(me_body("Sam").as_bytes(), &token).expect("parsed");
    assert!(plan.quota_bytes > 0);
    assert!(usage.used_bytes >= 0);
    assert!(plan_and_usage(b"{}", &token).is_none());
    assert!(plan_and_usage(b"not json", &token).is_none());
}

fn me_with_plan_text(id: &str, status: &str) -> String {
    me_body("Ada").replace(
        r#""id":"free","status":"active""#,
        &format!(r#""id":"{id}","status":"{status}""#),
    )
}

#[tokio::test]
async fn the_plan_text_is_capped_and_scrubbed_on_every_path() {
    within(async {
        let db = db();
        // The token leads `plan.id`, so a cap alone would keep part of it, and
        // is the whole of `plan.status`.
        let id = format!("{TOKEN}{}", "p".repeat(500));
        let echoing = Fake::start({
            let id = id.clone();
            move |_| answer(200, &me_with_plan_text(&id, TOKEN))
        })
        .await;
        point_at(&db, &echoing.base);
        let account = Account::new();
        let linked = account.link_with_token(&db, TOKEN).await.unwrap();
        let again = account.status(&db).await.unwrap();
        let body = reqwest::Client::new()
            .get(format!("{}/v1/me", echoing.base))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        let (cached, _) = plan_and_usage(&body, &DeviceToken::new(TOKEN.into())).unwrap();
        for plan in [linked.plan.unwrap(), again.plan.unwrap(), cached] {
            assert_eq!(plan.id.chars().count(), 64);
            assert!(plan.id.starts_with("<redacted>p"), "{}", plan.id);
            assert_eq!(plan.status, "<redacted>");
        }
    })
    .await;
}

#[tokio::test]
async fn status_without_asking_makes_no_call_and_says_what_it_knows() {
    within(async {
        let fake = Fake::server(200, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let account = Account::new();
        let token = DeviceToken::new(TOKEN.into());
        let (plan, usage) = plan_and_usage(me_body("Ada").as_bytes(), &token).unwrap();

        let unlinked = account
            .status_without_asking(&db, Some((plan.clone(), usage.clone())))
            .unwrap();
        assert!(!unlinked.linked);
        assert!(unlinked.plan.is_none() && unlinked.usage.is_none());

        store_directly(&account, &fake.base, TOKEN);
        let cached = account
            .status_without_asking(&db, Some((plan.clone(), usage.clone())))
            .unwrap();
        assert!(cached.linked);
        assert_eq!(cached.plan.as_ref(), Some(&plan));
        assert_eq!(cached.usage.as_ref(), Some(&usage));
        let none = account.status_without_asking(&db, None).unwrap();
        assert!(none.linked && none.plan.is_none() && none.error.is_none());

        // The address moved: no plan, and the reason `status` gives.
        point_at(&db, "http://127.0.0.1:1");
        let moved = account
            .status_without_asking(&db, Some((plan, usage)))
            .unwrap();
        assert!(moved.linked);
        assert!(moved.plan.is_none() && moved.usage.is_none());
        assert_eq!(moved.error, Some(ApiError::AddressChanged.to_string()));
        assert_eq!(account.status(&db).await.unwrap().error, moved.error);

        assert_eq!(fake.count(), 0);
    })
    .await;
}

#[tokio::test]
async fn status_without_asking_reports_the_stored_pause() {
    within(async {
        let fake = Fake::server(200, 204).await;
        let db = db();
        point_at(&db, &fake.base);
        let account = Account::new();
        assert!(
            !account
                .status_without_asking(&db, None)
                .unwrap()
                .uploads_paused
        );

        db.set_uploads_paused(true).unwrap();
        let unlinked = account.status_without_asking(&db, None).unwrap();
        assert!(!unlinked.linked && unlinked.uploads_paused);

        store_directly(&account, &fake.base, TOKEN);
        assert!(
            account
                .status_without_asking(&db, None)
                .unwrap()
                .uploads_paused
        );
        db.set_uploads_paused(false).unwrap();
        assert!(
            !account
                .status_without_asking(&db, None)
                .unwrap()
                .uploads_paused
        );
    })
    .await;
}

fn vods_fake(answer_with: u16) -> impl Fn(&Seen) -> Answer + Send + Sync + 'static {
    move |s| match (s.method.as_str(), s.path.as_str()) {
        ("DELETE", "/v1/vods/vod_1") if answer_with == 204 => answer(204, ""),
        ("DELETE", "/v1/vods/vod_1") if answer_with == 403 => answer(
            403,
            &format!(r#"{{"error":{{"code":"{TOKEN}","message":"m"}}}}"#),
        ),
        ("DELETE", "/v1/vods/vod_1") => answer(
            answer_with,
            &format!(r#"{{"error":{{"code":"X","message":"{TOKEN}"}}}}"#),
        ),
        _ => answer(404, ""),
    }
}

#[tokio::test]
async fn delete_vod_answers_each_status() {
    // One server, library and client serve every status, so the only waits are
    // the four loopback exchanges. The order is load-bearing: 401 unlinks the
    // account, so it must stay last. The progress lines show only when the test
    // fails, and name the status that was running and how long each step took.
    within(async {
        let setup = std::time::Instant::now();
        let answer_with = Arc::new(AtomicU16::new(0));
        let fake = Fake::start({
            let answer_with = Arc::clone(&answer_with);
            move |s| vods_fake(answer_with.load(Ordering::SeqCst))(s)
        })
        .await;
        let db = db();
        point_at(&db, &fake.base);
        let account = Account::new();
        store_directly(&account, &fake.base, TOKEN);
        eprintln!("delete_vod setup: {} ms", setup.elapsed().as_millis());

        for (i, (status, expect)) in [
            (204u16, Ok(())),
            (
                404,
                Err("the cloud has no such copy, or it belongs to another account"),
            ),
            (403, Err("the upload has not finished; cancel it instead")),
            (401, Err("this PC is not linked")),
        ]
        .into_iter()
        .enumerate()
        {
            answer_with.store(status, Ordering::SeqCst);
            eprintln!("delete_vod status {status}: start");
            let started = std::time::Instant::now();
            let got = account.delete_vod(&db, "vod_1").await;
            eprintln!(
                "delete_vod status {status}: {} ms",
                started.elapsed().as_millis()
            );

            assert_eq!(got, expect.map_err(str::to_string), "status {status}");
            let seen = fake.seen();
            assert_eq!(seen.len(), i + 1, "status {status}");
            assert_eq!(
                (seen[i].method.as_str(), seen[i].path.as_str()),
                ("DELETE", "/v1/vods/vod_1")
            );
            if let Err(e) = got {
                assert!(!e.contains(TOKEN));
            }
        }
    })
    .await;
}

#[tokio::test]
async fn delete_vod_refuses_an_unusable_id_or_no_link_and_sends_nothing() {
    within(async {
        let fake = Fake::start(vods_fake(204)).await;
        let db = db();
        point_at(&db, &fake.base);
        let account = Account::new();
        assert_eq!(
            account.delete_vod(&db, "vod_1").await.unwrap_err(),
            "this PC is not linked"
        );
        store_directly(&account, &fake.base, TOKEN);
        for bad in ["", "../x", "a/b", "a?b"] {
            assert!(account.delete_vod(&db, bad).await.is_err());
        }
        assert_eq!(fake.count(), 0);
        // An answer that is not 2xx, 403, 404 or 401 is the error's text.
        let broken = Fake::start(vods_fake(500)).await;
        point_at(&db, &broken.base);
        store_directly(&account, &broken.base, TOKEN);
        let e = account.delete_vod(&db, "vod_1").await.unwrap_err();
        assert!(!e.contains(TOKEN), "{e}");
    })
    .await;
}

// ------------------------------------------------------------- the account key

fn key(base: &str, user: &str) -> AccountKey {
    AccountKey {
        api_base: base.into(),
        user_id: user.into(),
    }
}

#[test]
fn the_owner_of_a_row_is_decided_from_its_address_and_user() {
    let row = key("https://a", "u1");
    let same = key("https://a", "u1");
    let other_user = key("https://a", "u2");
    assert_eq!(
        owner(None, Some("https://a"), Some(&same)),
        Owner::Unclaimed
    );
    assert_eq!(owner(None, None, None), Owner::Unclaimed);
    assert_eq!(owner(Some(&row), None, None), Owner::Unknown);
    assert_eq!(owner(Some(&row), Some("https://b"), None), Owner::Other);
    assert_eq!(owner(Some(&row), Some("https://a"), None), Owner::Unknown);
    assert_eq!(
        owner(Some(&row), Some("https://a"), Some(&same)),
        Owner::Mine
    );
    assert_eq!(
        owner(Some(&row), Some("https://a"), Some(&other_user)),
        Owner::Other
    );
}

#[test]
fn a_user_id_is_read_only_when_it_has_the_shape_and_is_not_the_token() {
    let token = DeviceToken::new("kgd_secret-token_value".into());
    let body = |id: &str| {
        format!(
            r#"{{"user":{{"id":"{id}","displayName":"x"}},"plan":{{"id":"free","status":"active","quotaBytes":1,"maxVodBytes":1,"retentionDays":null,"maxDevices":1}},"usage":{{"usedBytes":0,"reservedBytes":0,"vodCount":0}}}}"#
        )
    };
    assert_eq!(
        user_id(body("01JABCDEF").as_bytes(), &token).as_deref(),
        Some("01JABCDEF")
    );
    assert_eq!(
        user_id(body("dev-local").as_bytes(), &token).as_deref(),
        Some("dev-local")
    );
    for bad in [
        "",
        "has space",
        "a/b",
        "kgd_secret-token_value",
        "xkgd_secret-token_valuex",
    ] {
        assert_eq!(user_id(body(bad).as_bytes(), &token), None, "{bad:?}");
    }
    assert_eq!(user_id(&[b'x'; 3], &token), None);
    let missing = br#"{"user":{"displayName":"x"},"plan":{"id":"free","status":"active","quotaBytes":1,"maxVodBytes":1,"retentionDays":null,"maxDevices":1},"usage":{"usedBytes":0,"reservedBytes":0,"vodCount":0}}"#;
    assert_eq!(user_id(missing, &token), None);
    assert!(!usable_user_id(&"x".repeat(129)));
}

#[test]
fn the_key_is_held_only_for_the_link_it_was_read_under() {
    let account = Account::new();
    assert_eq!(account.linked_pair(), (None, None));
    account.link_for_test_as("https://a", "kgd_one", "u1");
    assert_eq!(account.linked_key(), Some(key("https://a", "u1")));
    // Another token at the same address: the user is not read yet.
    account.link_for_test("https://a", "kgd_two");
    account.forget_key_for_test();
    assert_eq!(account.linked_pair(), (Some("https://a".to_string()), None));
    // A read under a link that is no longer stored is not kept.
    let stale = account.link().unwrap().unwrap();
    account.link_for_test("https://a", "kgd_three");
    assert!(!account.remember_key(&stale, "u9".into()));
    let now = account.link().unwrap().unwrap();
    assert!(account.remember_key(&now, "u3".into()));
    assert_eq!(account.linked_key(), Some(key("https://a", "u3")));
    account.unlink_for_test();
    assert_eq!(account.linked_key(), None);
}

// ------------------------------------------------------------- linking by code

use super::code::LinkState;

const DEVICE_CODE: &str = "device-code-secret-value";

/// What the two routes and `/v1/me` answer, changed while a test runs. Each
/// queue is used up one answer at a time, and its last answer repeats.
#[derive(Default)]
struct Script {
    polls: Mutex<Vec<(u16, String, u64)>>,
    me: Mutex<Vec<u16>>,
    delete: AtomicU16,
}

fn take<T: Clone>(queue: &Mutex<Vec<T>>) -> T {
    let mut queue = queue.lock().unwrap();
    if queue.len() > 1 {
        queue.remove(0)
    } else {
        queue[0].clone()
    }
}

fn pending() -> (u16, String, u64) {
    (
        428,
        r#"{"error":{"code":"AUTHORIZATION_PENDING"}}"#.into(),
        0,
    )
}

fn minted() -> (u16, String, u64) {
    (
        200,
        format!(r#"{{"deviceToken":"{TOKEN}","deviceId":"d"}}"#),
        0,
    )
}

fn failing(status: u16, code: &str) -> (u16, String, u64) {
    (status, format!(r#"{{"error":{{"code":"{code}"}}}}"#), 0)
}

fn code_body(expires_in: u64) -> String {
    format!(
        r#"{{"deviceCode":"{DEVICE_CODE}","userCode":"ABCD-1234",
            "verificationUri":"http://127.0.0.1:1/link?code=ABCD-1234",
            "interval":1,"expiresIn":{expires_in}}}"#
    )
}

struct Linking {
    account: Arc<Account>,
    db: Arc<Db>,
    fake: Fake,
    script: Arc<Script>,
    states: Arc<Mutex<Vec<LinkState>>>,
    told: Arc<AtomicUsize>,
}

async fn linking_with(polls: Vec<(u16, String, u64)>, expires_in: u64) -> Linking {
    let script = Arc::new(Script {
        polls: Mutex::new(polls),
        me: Mutex::new(vec![200]),
        delete: AtomicU16::new(204),
    });
    let served = Arc::clone(&script);
    let fake = Fake::start(move |s| match (s.method.as_str(), s.path.as_str()) {
        ("POST", "/v1/device/code") => answer(200, &code_body(expires_in)),
        ("POST", "/v1/device/token") => {
            let (status, body, delay) = take(&served.polls);
            let mut reply = answer(status, &body);
            reply.headers.push(("x-delay", delay.to_string()));
            reply
        }
        ("GET", "/v1/me") => match take(&served.me) {
            200 => answer(200, &me_body("Ada")),
            // Asks for a wait longer than any code here lives.
            503 => {
                let mut reply = answer(503, "");
                reply.headers.push(("retry-after", "3600".into()));
                reply
            }
            status => answer(status, ""),
        },
        ("DELETE", "/v1/device") => answer(served.delete.load(Ordering::SeqCst), ""),
        _ => answer(404, ""),
    })
    .await;
    let db = Arc::new(db());
    point_at(&db, &fake.base);
    let states: Arc<Mutex<Vec<LinkState>>> = Arc::default();
    let sink = Arc::clone(&states);
    let mut account = Account::new();
    account.set_on_link_changed(Box::new(move |state| sink.lock().unwrap().push(state)));
    Linking {
        account: Arc::new(account),
        db,
        fake,
        script,
        states,
        told: Arc::default(),
    }
}

impl Linking {
    async fn start(&self) -> Result<LinkState, String> {
        let told = Arc::clone(&self.told);
        self.account
            .link_start(
                Arc::clone(&self.db),
                "PC".to_string(),
                Box::new(move |_| {
                    told.fetch_add(1, Ordering::SeqCst);
                }),
            )
            .await
    }

    async fn until(&self, want: impl Fn() -> bool) {
        within(async {
            while !want() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
    }

    async fn ending(&self) -> LinkState {
        self.until(|| {
            !matches!(
                self.account.link_status(),
                LinkState::Asking | LinkState::Waiting { .. } | LinkState::Finishing
            )
        })
        .await;
        self.account.link_status()
    }

    fn sent(&self, method: &str, path: &str) -> Vec<Seen> {
        let mut seen = self.fake.seen();
        seen.retain(|s| s.method == method && s.path == path);
        seen
    }

    fn polls(&self) -> usize {
        self.sent("POST", "/v1/device/token").len()
    }

    fn revokes(&self) -> usize {
        self.sent("DELETE", "/v1/device").len()
    }

    /// Neither secret is in a state, an event or the database.
    fn assert_nothing_leaked(&self) {
        let mut text = format!(
            "{:?}{:?}",
            self.states.lock().unwrap(),
            self.account.link_status()
        );
        text.push_str(&serde_json::to_string(&*self.states.lock().unwrap()).unwrap());
        text.push_str(&all_stored_text(&self.db).join(" "));
        for secret in [TOKEN, DEVICE_CODE] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(!all_stored_text(&self.db).join(" ").contains("ABCD-1234"));
    }
}

#[tokio::test]
async fn an_approved_code_links_and_neither_secret_shows() {
    let l = linking_with(vec![pending(), minted()], 600).await;
    let first = l.start().await.unwrap();
    assert!(matches!(&first, LinkState::Waiting { user_code, .. } if user_code == "ABCD-1234"));
    // A second start answers the running one and asks for no second code.
    assert_eq!(l.start().await.unwrap(), first);
    // A pasted token is refused meanwhile.
    let pasted = l.account.link_with_token(&l.db, OTHER_TOKEN).await;
    assert!(pasted.unwrap_err().contains("code is under way"));
    assert_eq!(l.ending().await, LinkState::Linked);
    l.until(|| l.told.load(Ordering::SeqCst) == 1).await;

    assert_eq!(l.sent("POST", "/v1/device/code").len(), 1);
    for request in l.fake.seen() {
        assert!(request.client.is_some(), "{request:?}");
        if request.path.starts_with("/v1/device/") {
            assert_eq!(request.authorization, None, "{request:?}");
        }
    }
    let asked = &l.sent("POST", "/v1/device/code")[0].body;
    assert!(asked.contains(r#""deviceName":"PC""#), "{asked}");
    assert!(
        l.sent("POST", "/v1/device/token")[0]
            .body
            .contains(DEVICE_CODE)
    );
    assert_eq!(stored(&l.account).unwrap().token.expose(), TOKEN);
    assert!(l.start().await.unwrap_err().contains("already linked"));
    l.assert_nothing_leaked();

    l.account.unlink(&l.db).await.unwrap();
    assert_eq!(l.account.link_status(), LinkState::Idle);
}

#[tokio::test]
async fn an_unusable_address_is_refused_before_any_request() {
    let l = linking_with(vec![pending()], 600).await;
    point_at(&l.db, "http://example.com");
    assert!(l.start().await.unwrap_err().contains("not usable"));
    assert_eq!(l.fake.count(), 0);
    assert_eq!(l.account.link_status(), LinkState::Idle);
}

#[tokio::test]
async fn each_answer_to_asking_for_a_code_has_its_own_ending() {
    for (status, code, ending) in [
        (503, "UPSTREAM_UNAVAILABLE", LinkState::NotAvailable),
        (404, "NOT_FOUND", LinkState::NotAvailable),
        (405, "", LinkState::NotAvailable),
        (426, "CLIENT_TOO_OLD", LinkState::ClientTooOld),
    ] {
        let body = failing(status, code).1;
        let fake = Fake::start(move |_| answer(status, &body)).await;
        let db = Arc::new(db());
        point_at(&db, &fake.base);
        let account = Arc::new(Account::new());
        let got = account
            .link_start(db, "PC".into(), Box::new(|_| {}))
            .await
            .unwrap();
        assert_eq!(got, ending, "{status}");
    }
    let db = Arc::new(db());
    point_at(&db, &closed_base().await);
    let account = Arc::new(Account::new());
    let got = account.link_start(db, "PC".into(), Box::new(|_| {})).await;
    assert_eq!(got.unwrap(), LinkState::Unreachable);
}

#[tokio::test]
async fn a_dropped_connection_does_not_end_the_attempt() {
    let l = linking_with(vec![(0, String::new(), 0), pending(), minted()], 600).await;
    l.start().await.unwrap();
    assert_eq!(l.ending().await, LinkState::Linked);
    let states = l.states.lock().unwrap();
    assert!(states.iter().any(|s| matches!(
        s,
        LinkState::Waiting {
            unreachable: true,
            ..
        }
    )));
}

#[tokio::test]
async fn an_answer_lost_after_minting_ends_as_expired_early() {
    let l = linking_with(vec![(0, String::new(), 0), failing(404, "NOT_FOUND")], 600).await;
    l.start().await.unwrap();
    assert_eq!(l.ending().await, LinkState::Expired { early: true });
    assert!(stored(&l.account).is_none());
}

#[tokio::test]
async fn a_code_nobody_approves_expires_and_is_no_longer_polled() {
    let l = linking_with(vec![pending()], 10).await;
    l.start().await.unwrap();
    assert_eq!(l.ending().await, LinkState::Expired { early: false });
    let polls = l.polls();
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(l.polls(), polls);
}

#[tokio::test]
async fn a_server_that_echoes_the_device_code_gets_it_nowhere() {
    let echo = format!(
        r#"{{"error":{{"code":"{DEVICE_CODE}","message":"{DEVICE_CODE}","requestId":"{DEVICE_CODE}"}}}}"#
    );
    for status in [400, 403, 500] {
        let l = linking_with(vec![(status, echo.clone(), 0), failing(404, "")], 600).await;
        l.start().await.unwrap();
        l.ending().await;
        l.assert_nothing_leaked();
        let error = l
            .account
            .request(
                Method::POST,
                &l.fake.base,
                "/v1/device/token",
                None,
                Some(&DeviceToken::new(DEVICE_CODE.into())),
                None,
            )
            .await
            .err()
            .unwrap();
        assert!(
            !format!("{error} {error:?}").contains(DEVICE_CODE),
            "{error:?}"
        );
    }
}

#[tokio::test]
async fn cancel_stops_the_polling() {
    let l = linking_with(vec![pending()], 600).await;
    l.start().await.unwrap();
    l.until(|| l.polls() > 0).await;
    assert_eq!(l.account.link_cancel(), LinkState::Idle);
    tokio::time::sleep(Duration::from_millis(30)).await;
    let polls = l.polls();
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(l.polls(), polls);
}

#[tokio::test]
async fn a_token_that_arrives_after_a_cancel_is_revoked_not_stored() {
    let (status, body, _) = minted();
    let l = linking_with(vec![(status, body, 100), pending()], 600).await;
    l.start().await.unwrap();
    l.until(|| l.polls() == 1).await;
    l.account.link_cancel();
    // A new attempt at once: the old one's approval must not move it.
    let second = l.start().await.unwrap();
    assert!(matches!(second, LinkState::Waiting { .. }));
    l.until(|| l.revokes() == 1).await;
    assert!(matches!(l.account.link_status(), LinkState::Waiting { .. }));
    assert!(stored(&l.account).is_none());
    assert_eq!(
        l.sent("DELETE", "/v1/device")[0].authorization,
        Some(format!("Bearer {TOKEN}"))
    );
    assert_eq!(l.told.load(Ordering::SeqCst), 0);
    l.account.link_cancel();
}

#[tokio::test]
async fn a_revoke_that_never_gets_through_is_said_even_after_a_cancel() {
    let (status, body, _) = minted();
    let l = linking_with(vec![(status, body, 100)], 600).await;
    l.script.delete.store(500, Ordering::SeqCst);
    l.start().await.unwrap();
    l.until(|| l.polls() == 1).await;
    l.account.link_cancel();
    l.until(|| l.account.link_status() == LinkState::LeftOnAccount)
        .await;
    assert_eq!(l.revokes(), 3);
    assert!(stored(&l.account).is_none());
}

#[tokio::test]
async fn me_failing_and_then_working_still_links() {
    let l = linking_with(vec![minted()], 600).await;
    *l.script.me.lock().unwrap() = vec![500, 429, 200];
    l.start().await.unwrap();
    assert_eq!(l.ending().await, LinkState::Linked);
    assert_eq!(l.sent("GET", "/v1/me").len(), 3);
    assert_eq!(l.revokes(), 0);
}

#[tokio::test]
async fn a_token_that_cannot_be_stored_is_revoked() {
    // Refused at once, and told to wait past the end of the code.
    for me in [403, 503] {
        let l = linking_with(vec![minted()], 600).await;
        *l.script.me.lock().unwrap() = vec![me];
        l.start().await.unwrap();
        let ending = l.ending().await;
        assert!(matches!(ending, LinkState::Failed { .. }), "{ending:?}");
        assert_eq!(l.sent("GET", "/v1/me").len(), 1, "{me}");
        assert_eq!(l.revokes(), 1);
        assert!(stored(&l.account).is_none());
        l.assert_nothing_leaked();
    }
}

#[tokio::test]
async fn cancel_while_me_is_being_retried_revokes() {
    let l = linking_with(vec![minted()], 600).await;
    *l.script.me.lock().unwrap() = vec![500];
    l.start().await.unwrap();
    l.until(|| !l.sent("GET", "/v1/me").is_empty()).await;
    // Unlink is not held up by the wait between tries.
    within(l.account.unlink(&l.db)).await.unwrap();
    l.account.link_cancel();
    l.until(|| l.revokes() == 1).await;
    assert_eq!(l.account.link_status(), LinkState::Idle);
    assert!(stored(&l.account).is_none());
}

#[tokio::test]
async fn a_changed_address_ends_the_attempt() {
    let l = linking_with(vec![pending()], 600).await;
    l.start().await.unwrap();
    point_at(&l.db, "https://api.example.com");
    let ending = l.ending().await;
    assert!(matches!(ending, LinkState::Failed { message } if message.contains("address changed")));
}

#[tokio::test]
async fn a_redirected_poll_ends_the_attempt() {
    let l = linking_with(vec![failing(302, "")], 600).await;
    l.start().await.unwrap();
    assert!(matches!(l.ending().await, LinkState::Failed { .. }));
    assert_eq!(l.polls(), 1);
}

/// A fake whose code and `/v1/me` answers are slow, to cancel in the middle of.
async fn slow(code_ms: u64, me_ms: u64) -> Linking {
    let mut l = linking_with(vec![pending()], 600).await;
    l.fake = Fake::start(move |s| {
        let (mut reply, delay) = match s.path.as_str() {
            "/v1/device/code" => (answer(200, &code_body(600)), code_ms),
            "/v1/device/token" => {
                let (status, body, _) = minted();
                (answer(status, &body), 0)
            }
            "/v1/me" => (answer(200, &me_body("Ada")), me_ms),
            _ => (answer(204, ""), 0),
        };
        reply.headers.push(("x-delay", delay.to_string()));
        reply
    })
    .await;
    point_at(&l.db, &l.fake.base);
    l
}

#[tokio::test]
async fn cancel_while_asking_drops_the_code_that_then_arrives() {
    let l = slow(100, 0).await;
    let (started, ()) = tokio::join!(l.start(), async {
        l.until(|| l.fake.count() == 1).await;
        l.account.link_cancel();
    });
    assert_eq!(started.unwrap(), LinkState::Idle);
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(l.polls(), 0);
    assert_eq!(l.account.link_status(), LinkState::Idle);
}

#[tokio::test]
async fn cancel_while_me_is_being_asked_stores_nothing_and_revokes() {
    let l = slow(0, 100).await;
    l.start().await.unwrap();
    l.until(|| !l.sent("GET", "/v1/me").is_empty()).await;
    l.account.link_cancel();
    l.until(|| l.revokes() == 1).await;
    assert!(stored(&l.account).is_none());
    assert_eq!(l.account.link_status(), LinkState::Idle);
    assert_eq!(l.told.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_token_removed_outside_kage_leaves_no_linked_state_behind() {
    let l = linking_with(vec![minted()], 600).await;
    l.start().await.unwrap();
    assert_eq!(l.ending().await, LinkState::Linked);
    l.account.unlink_for_test();
    assert_eq!(l.account.link_status(), LinkState::Idle);
    assert_eq!(l.states.lock().unwrap().last(), Some(&LinkState::Idle));
    assert!(matches!(
        l.start().await.unwrap(),
        LinkState::Waiting { .. }
    ));
    assert_eq!(l.ending().await, LinkState::Linked);
}
