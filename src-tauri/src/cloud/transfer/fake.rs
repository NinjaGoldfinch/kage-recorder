//! One loopback listener that plays `kage-api` and the object store, for the
//! transfer tests. It records every request in full, can hold part `PUT`s
//! until a number of them are in flight together, and can delay an answer.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::cloud::fake_wire::{Read, read_request, write_reply};
pub use crate::cloud::fake_wire::{Reply, Req, reply};

impl Req {
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }

    pub fn is_store(&self) -> bool {
        self.path.starts_with("/store/")
    }
}

#[derive(Default)]
struct Shared {
    requests: Mutex<Vec<Req>>,
    in_flight: AtomicUsize,
    peak: AtomicUsize,
    arrived: AtomicUsize,
    /// A store `PUT` waits until this many have arrived, in waves of this many. Zero
    /// holds nothing.
    wave: AtomicUsize,
    changed: tokio::sync::Notify,
}

pub struct Fake {
    pub base: String,
    shared: Arc<Shared>,
}

impl Fake {
    /// `make` gets the server's own address, which signed URLs are built from.
    pub async fn start<H>(make: impl FnOnce(String) -> H) -> Fake
    where
        H: Fn(&Req) -> Reply + Send + Sync + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handler = Arc::new(make(base.clone()));
        let shared = Arc::new(Shared::default());
        let state = Arc::clone(&shared);
        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let handler = Arc::clone(&handler);
                let shared = Arc::clone(&state);
                tokio::spawn(serve(socket, handler, shared));
            }
        });
        Fake { base, shared }
    }

    pub fn requests(&self) -> Vec<Req> {
        self.shared.requests.lock().unwrap().clone()
    }

    /// The parts sent to the store. A `PUT` to the API (the review data) is
    /// not one: see `calls`.
    pub fn puts(&self) -> Vec<Req> {
        self.requests()
            .into_iter()
            .filter(|r| r.method == "PUT" && r.is_store())
            .collect()
    }

    pub fn calls(&self, method: &str, path_suffix: &str) -> Vec<Req> {
        self.requests()
            .into_iter()
            .filter(|r| {
                r.method == method && r.path.split('?').next().unwrap().ends_with(path_suffix)
            })
            .collect()
    }

    /// The most store `PUT`s that were in the server at once.
    pub fn peak(&self) -> usize {
        self.shared.peak.load(Ordering::SeqCst)
    }

    /// Holds each store `PUT` until `n` have arrived, then lets that wave go.
    pub fn hold_in_waves_of(&self, n: usize) {
        self.shared.wave.store(n, Ordering::SeqCst);
    }
}

async fn serve<H>(mut socket: tokio::net::TcpStream, handler: Arc<H>, shared: Arc<Shared>)
where
    H: Fn(&Req) -> Reply + Send + Sync + 'static,
{
    let req = match read_request(&mut socket, |_| usize::MAX).await {
        Read::Request(req) => req,
        Read::TooLarge(_) | Read::Dropped => return,
    };
    let is_put = req.method == "PUT" && req.is_store();
    shared.requests.lock().unwrap().push(req.clone());

    if is_put {
        let now = shared.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        shared.peak.fetch_max(now, Ordering::SeqCst);
        let ordinal = shared.arrived.fetch_add(1, Ordering::SeqCst) + 1;
        shared.changed.notify_waiters();
        let wave = shared.wave.load(Ordering::SeqCst);
        if wave > 0 {
            let needed = ordinal.div_ceil(wave) * wave;
            loop {
                let notified = shared.changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if shared.arrived.load(Ordering::SeqCst) >= needed {
                    break;
                }
                notified.await;
            }
        }
    }

    let answer = handler(&req);
    if let Some(delay) = answer.delay {
        tokio::time::sleep(delay).await;
    }
    // Before the answer goes out, so the next request cannot be counted
    // beside this one.
    if is_put {
        shared.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
    write_reply(&mut socket, &answer).await;
}

// ------------------------------------------------------------------ listings

/// One entry of `GET /v1/vods`. `review_set` false is the `null` that sync
/// looks for.
pub fn vod(id: &str, client_vod_id: &str, status: &str, review_set: bool) -> serde_json::Value {
    vod_visible(id, client_vod_id, status, review_set, "private")
}

/// [`vod`] with the visibility the listing names.
pub fn vod_visible(
    id: &str,
    client_vod_id: &str,
    status: &str,
    review_set: bool,
    visibility: &str,
) -> serde_json::Value {
    let review = if review_set {
        serde_json::json!({ "schemaVersion": 1 })
    } else {
        serde_json::Value::Null
    };
    serde_json::json!({
        "id": id, "clientVodId": client_vod_id, "status": status, "sizeBytes": 1000,
        "review": review, "visibility": visibility,
    })
}

/// `GET /v1/me`, with the plan and usage figures sync reads.
pub fn me(quota: i64, used: i64, reserved: i64) -> serde_json::Value {
    me_for("u", quota, used, reserved)
}

/// `GET /v1/me` for the user `user`.
pub fn me_for(user: &str, quota: i64, used: i64, reserved: i64) -> serde_json::Value {
    serde_json::json!({
        "user": { "id": user, "displayName": "Sam", "homeRegion": "euw" },
        "device": { "id": "d", "name": "PC" },
        "plan": { "id": "free", "status": "active", "quotaBytes": quota, "maxVodBytes": 500_000,
                  "retentionDays": null, "maxDevices": 2 },
        "usage": { "usedBytes": used, "reservedBytes": reserved, "vodCount": 3 },
        "limits": { "partSize": 16_777_216 },
    })
}

/// A paged `GET /v1/vods`: each entry is a page's VODs and the cursor that
/// asks for the next one. No cursor asks for the first. A cursor no page
/// handed out is answered `404`.
#[derive(Default, Clone)]
pub struct Pages(pub Vec<(Vec<serde_json::Value>, Option<String>)>);

impl Pages {
    pub fn answer(&self, req: &Req) -> Reply {
        let cursor = query_of(&req.path, "cursor");
        let at = match cursor {
            None => Some(0),
            Some(c) => self
                .0
                .iter()
                .position(|(_, next)| next.as_deref() == Some(c.as_str()))
                .map(|i| i + 1),
        };
        match at.and_then(|i| self.0.get(i)) {
            Some((vods, next)) => reply(
                200,
                &serde_json::json!({ "vods": vods, "nextCursor": next }).to_string(),
            ),
            None => reply(
                404,
                r#"{"error":{"code":"NOT_FOUND","message":"no","requestId":"r"}}"#,
            ),
        }
    }

    /// The `limit` and `cursor` of each listing call the fake has seen.
    pub fn asked(fake: &Fake) -> Vec<(Option<String>, Option<String>)> {
        fake.calls("GET", "/v1/vods")
            .iter()
            .map(|r| (query_of(&r.path, "limit"), query_of(&r.path, "cursor")))
            .collect()
    }
}

fn query_of(path: &str, key: &str) -> Option<String> {
    let url = reqwest::Url::parse(&format!("http://fake{path}")).unwrap();
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.to_string())
}
