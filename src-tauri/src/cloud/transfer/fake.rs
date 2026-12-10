//! One loopback listener that plays `kage-api` and the object store, for the
//! transfer tests. It records every request in full, can hold part `PUT`s
//! until a number of them are in flight together, and can delay an answer.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Debug)]
pub struct Req {
    pub method: String,
    /// Path and query, as sent.
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }

    pub fn is_store(&self) -> bool {
        self.path.starts_with("/store/")
    }
}

pub struct Reply {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
    pub delay: Option<Duration>,
}

pub fn reply(status: u16, body: &str) -> Reply {
    Reply { status, body: body.to_string(), headers: Vec::new(), delay: None }
}

impl Reply {
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_string(), v.to_string()));
        self
    }

    pub fn delayed(mut self, d: Duration) -> Self {
        self.delay = Some(d);
        self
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
                let Ok((socket, _)) = listener.accept().await else { return };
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
        self.requests().into_iter().filter(|r| r.method == "PUT" && r.is_store()).collect()
    }

    pub fn calls(&self, method: &str, path_suffix: &str) -> Vec<Req> {
        self.requests()
            .into_iter()
            .filter(|r| r.method == method && r.path.split('?').next().unwrap().ends_with(path_suffix))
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
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_string();
    let path = first.next().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.to_string(), v.trim().to_string())))
        .collect();
    let length = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = raw[head_end..].to_vec();
    while body.len() < length {
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    let req = Req { method, path, headers, body };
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
    let mut out = format!(
        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
        answer.status,
        answer.body.len()
    );
    for (k, v) in &answer.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    let _ = socket.write_all(out.as_bytes()).await;
    let _ = socket.write_all(answer.body.as_bytes()).await;
}

// ------------------------------------------------------------------ listings

/// One entry of `GET /v1/vods`. `review_set` false is the `null` that sync
/// looks for.
pub fn vod(id: &str, client_vod_id: &str, status: &str, review_set: bool) -> serde_json::Value {
    let review = if review_set { serde_json::json!({ "schemaVersion": 1 }) } else { serde_json::Value::Null };
    serde_json::json!({
        "id": id, "clientVodId": client_vod_id, "status": status, "sizeBytes": 1000,
        "review": review,
    })
}

/// `GET /v1/me`, with the plan and usage figures sync reads.
pub fn me(quota: i64, used: i64, reserved: i64) -> serde_json::Value {
    serde_json::json!({
        "user": { "id": "u", "displayName": "Sam", "homeRegion": "euw" },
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
            Some(c) => self.0.iter().position(|(_, next)| next.as_deref() == Some(c.as_str())).map(|i| i + 1),
        };
        match at.and_then(|i| self.0.get(i)) {
            Some((vods, next)) => reply(200, &serde_json::json!({ "vods": vods, "nextCursor": next }).to_string()),
            None => reply(404, r#"{"error":{"code":"NOT_FOUND","message":"no","requestId":"r"}}"#),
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
    url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.to_string())
}
