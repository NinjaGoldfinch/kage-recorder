//! The HTTP layer the two loopback fakes share: the one in `transfer::fake`
//! that the tests script, and the stateful one in the dev portal. It reads one
//! request from a socket and writes one answer, and never panics on what a
//! client sends: a bad request is dropped or reported, not unwrapped.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The most a request's head (request line and headers) may take.
const MAX_HEAD: usize = 64 * 1024;
/// A body over its cap is read and thrown away up to this much, so the answer
/// is not lost to a reset; past it the connection is dropped.
const MAX_DRAIN: usize = 64 * 1024 * 1024;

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
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

pub struct Reply {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
    /// Held back before the answer is written. The tests' fake only.
    #[cfg(test)]
    pub delay: Option<std::time::Duration>,
}

pub fn reply(status: u16, body: &str) -> Reply {
    Reply {
        status,
        body: body.to_string(),
        headers: Vec::new(),
        #[cfg(test)]
        delay: None,
    }
}

impl Reply {
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_string(), v.to_string()));
        self
    }

    #[cfg(test)]
    pub fn delayed(mut self, d: std::time::Duration) -> Self {
        self.delay = Some(d);
        self
    }
}

/// What reading a request came to.
pub enum Read {
    Request(Req),
    /// The body is longer than the cap for its path. The path is kept so a
    /// caller can answer; the body is not.
    TooLarge(String),
    /// A request that could not be read: closed early, garbled, or a head or
    /// body no answer is owed for.
    Dropped,
}

/// Reads one request. `max_body` is asked, with the path, how many body bytes
/// that path may carry.
pub async fn read_request(socket: &mut TcpStream, max_body: impl Fn(&str) -> usize) -> Read {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if raw.len() > MAX_HEAD {
            return Read::Dropped;
        }
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return Read::Dropped,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_string();
    let path = first.next().unwrap_or("").to_string();
    if method.is_empty() || path.is_empty() {
        return Read::Dropped;
    }
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.to_string(), v.trim().to_string()))
        })
        .collect();
    let length = match headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
    {
        None => 0,
        Some((_, v)) => match v.parse::<usize>() {
            Ok(n) => n,
            Err(_) => return Read::Dropped,
        },
    };
    let cap = max_body(&path);
    let mut body = raw[head_end..].to_vec();
    if length > cap {
        if length > MAX_DRAIN {
            return Read::Dropped;
        }
        // Counted, not kept.
        let mut seen = body.len();
        while seen < length {
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => return Read::Dropped,
                Ok(n) => seen += n,
            }
        }
        return Read::TooLarge(path);
    }
    while body.len() < length {
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return Read::Dropped,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    Read::Request(Req {
        method,
        path,
        headers,
        body,
    })
}

/// Writes one answer and closes after it. A write that fails is the client's
/// loss, not an error here.
pub async fn write_reply(socket: &mut TcpStream, answer: &Reply) {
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
