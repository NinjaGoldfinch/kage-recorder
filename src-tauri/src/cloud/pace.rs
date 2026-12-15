//! The upload speed limit: docs/cloud.md ("The upload cap and metered
//! connections").
//!
//! One [`Bucket`] is shared by every part sent at once, so the limit is for the
//! upload as a whole and not for each part. [`Bucket::reserve`] is pure: it is
//! given the time and answers when the bytes may go, so the bound is tested
//! without a clock. [`Pace`] is the thin wrapper that reads the clock and
//! sleeps.
//!
//! A bucket holds no credit. Time spent idle does not let a later part go
//! faster than the limit, so over any window the bytes released are at most
//! the limit times the window, plus the one chunk that opens it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::time::Instant;

/// The size of one chunk of a part's body, and so the most a window can run
/// over the limit by. Chosen, not measured.
pub const CHUNK: usize = 64 * 1024;

/// Kilobits a second to bytes a second.
pub fn bytes_per_s(kbps: u32) -> u64 {
    u64::from(kbps) * 125
}

/// When the next byte may be released. Pure.
#[derive(Debug, Default)]
pub struct Bucket {
    next_free_us: i64,
}

impl Bucket {
    /// When `bytes` may be released, given the time now and the limit in bytes
    /// a second. With no limit, now, and nothing is owed afterwards.
    pub fn reserve(&mut self, now_us: i64, bytes: u64, cap_bytes_per_s: Option<u64>) -> i64 {
        let Some(rate) = cap_bytes_per_s.filter(|r| *r > 0) else {
            self.next_free_us = now_us;
            return now_us;
        };
        let release = now_us.max(self.next_free_us);
        // Rounded up, so the integer sum never lets through more than the
        // limit.
        let cost = (u128::from(bytes) * 1_000_000).div_ceil(u128::from(rate));
        let cost = i64::try_from(cost).unwrap_or(i64::MAX);
        self.next_free_us = release.saturating_add(cost);
        release
    }
}

/// The bucket, the clock and the limit, shared by everything that sends a
/// part.
pub struct Pace {
    origin: Instant,
    bucket: Mutex<Bucket>,
    /// Kilobits a second; 0 is no limit.
    kbps: AtomicU32,
}

impl Default for Pace {
    fn default() -> Self {
        Self::new()
    }
}

impl Pace {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            bucket: Mutex::new(Bucket::default()),
            kbps: AtomicU32::new(0),
        }
    }

    pub fn set_cap(&self, kbps: Option<u32>) {
        self.kbps.store(kbps.unwrap_or(0), Ordering::SeqCst);
    }

    pub fn cap(&self) -> Option<u32> {
        match self.kbps.load(Ordering::SeqCst) {
            0 => None,
            n => Some(n),
        }
    }

    /// Waits until `bytes` may be sent at `kbps`. The rate is the caller's,
    /// fixed when its part started, so a limit changed since does not move a
    /// part already sending.
    pub async fn take(&self, bytes: u64, kbps: u32) {
        let now = i64::try_from(self.origin.elapsed().as_micros()).unwrap_or(i64::MAX);
        let release = {
            let mut bucket = self.bucket.lock().unwrap_or_else(|e| e.into_inner());
            bucket.reserve(now, bytes, Some(bytes_per_s(kbps)))
        };
        if release > now {
            let wait = u64::try_from(release).unwrap_or(0);
            tokio::time::sleep_until(self.origin + Duration::from_micros(wait)).await;
        }
    }
}

/// A part's body as a stream of [`CHUNK`]-sized pieces, each let through the
/// bucket before it is yielded, so the parts sent at once share the limit. The
/// part keeps `kbps`, the limit it started with, to its end.
pub fn paced(
    body: Vec<u8>,
    pace: std::sync::Arc<Pace>,
    kbps: u32,
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> + Send + 'static {
    futures_util::stream::unfold((body, 0usize, pace), move |(body, at, pace)| async move {
        if at >= body.len() {
            return None;
        }
        let end = body.len().min(at + CHUNK);
        let chunk = body[at..end].to_vec();
        pace.take(chunk.len() as u64, kbps).await;
        Some((Ok(chunk), (body, end, pace)))
    })
}

/// How long one part's `PUT` may take. With no limit, `base`. With one, the
/// larger of `base` and twice the time the limit alone needs for every part
/// in flight: the parts share it, and the timeout covers the body.
pub fn part_timeout(
    base: Duration,
    cap_kbps: Option<u32>,
    concurrency: usize,
    part_len: u64,
) -> Duration {
    let Some(kbps) = cap_kbps.filter(|k| *k > 0) else {
        return base;
    };
    let bits = 2 * (concurrency.max(1) as u128) * u128::from(part_len) * 8;
    let secs = bits.div_ceil(u128::from(kbps) * 1000);
    base.max(Duration::from_secs(u64::try_from(secs).unwrap_or(u64::MAX)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u64 = 125_000; // 1 Mbit/s

    /// Four parts ask for chunks of mixed sizes. Each sleeps until its release,
    /// then asks again, so the next request is the one made soonest.
    fn simulate(
        rate: Option<u64>,
        chunks: usize,
        idle_at: Option<(usize, i64)>,
    ) -> Vec<(i64, u64)> {
        let mut bucket = Bucket::default();
        let mut ready = [0i64; 4];
        let mut seed = 12345u64;
        let mut out = Vec::new();
        for n in 0..chunks {
            let i = (0..4).min_by_key(|i| ready[*i]).unwrap();
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let bytes = 1 + (seed >> 33) % CHUNK as u64;
            if let Some((at, gap)) = idle_at
                && n == at
            {
                for r in &mut ready {
                    *r += gap;
                }
            }
            let release = bucket.reserve(ready[i], bytes, rate);
            ready[i] = release;
            out.push((release, bytes));
        }
        out
    }

    fn worst_overrun(sent: &[(i64, u64)], rate: u64) -> i128 {
        let mut worst = i128::MIN;
        for a in 0..sent.len() {
            let mut total = 0i128;
            for b in a..sent.len() {
                total += i128::from(sent[b].1);
                let window = i128::from(sent[b].0 - sent[a].0);
                worst = worst.max(total - i128::from(rate) * window / 1_000_000);
            }
        }
        worst
    }

    #[test]
    fn parts_sent_at_once_share_one_budget() {
        let sent = simulate(Some(RATE), 300, None);
        // For every window, the bytes released are at most the rate times the
        // window, plus one chunk.
        assert!(worst_overrun(&sent, RATE) <= CHUNK as i128);
        // And the budget is used: 300 chunks of about 32 KiB take about 79 s.
        let total: u64 = sent.iter().map(|s| s.1).sum();
        let last = sent.last().unwrap().0;
        assert!(last >= ((total - CHUNK as u64) * 1_000_000 / RATE) as i64);
    }

    #[test]
    fn time_spent_idle_adds_no_burst() {
        let sent = simulate(Some(RATE), 300, Some((150, 600_000_000)));
        assert!(worst_overrun(&sent, RATE) <= CHUNK as i128);
        // The pause is in the run: the window across it is long.
        assert!(sent[299].0 - sent[0].0 >= 600_000_000);
    }

    #[test]
    fn no_limit_always_answers_now() {
        let mut bucket = Bucket::default();
        for now in [0, 5, 5, 1_000] {
            assert_eq!(bucket.reserve(now, 1 << 20, None), now);
        }
        assert_eq!(bucket.reserve(7, 1 << 20, Some(0)), 7);
        // A limit that was set and lifted leaves nothing owed.
        bucket.reserve(10, 1 << 20, Some(RATE));
        assert_eq!(bucket.reserve(11, 1 << 20, None), 11);
        assert_eq!(bucket.reserve(12, 100, Some(RATE)), 12);
    }

    #[test]
    fn a_changed_limit_applies_from_the_next_chunk() {
        let mut bucket = Bucket::default();
        assert_eq!(bucket.reserve(0, 125_000, Some(RATE)), 0);
        // The first second is owed at the old rate; the next chunk waits for
        // it, and the one after for what the new rate makes of the second.
        assert_eq!(bucket.reserve(0, 125_000, Some(RATE * 10)), 1_000_000);
        assert_eq!(bucket.reserve(0, 125_000, Some(RATE * 10)), 1_100_000);
        assert_eq!(bucket.reserve(0, 125_000, Some(RATE)), 1_200_000);
        assert_eq!(bucket.reserve(0, 125_000, Some(RATE)), 2_200_000);
    }

    #[test]
    fn nothing_overflows_at_the_extremes() {
        let mut bucket = Bucket::default();
        // The largest limit: 1 Gbit/s, in 64 KiB chunks.
        let fast = bytes_per_s(1_000_000);
        let a = bucket.reserve(0, CHUNK as u64, Some(fast));
        let b = bucket.reserve(0, CHUNK as u64, Some(fast));
        assert_eq!(a, 0);
        assert!(b > 0 && b < 1_000);
        // One byte a second, which no setting allows, still adds up.
        let mut slow = Bucket::default();
        slow.reserve(0, CHUNK as u64, Some(1));
        assert_eq!(slow.reserve(0, 1, Some(1)), CHUNK as i64 * 1_000_000);
        // A request at the end of time saturates instead of wrapping.
        let mut late = Bucket::default();
        late.reserve(i64::MAX - 1, u64::MAX, Some(1));
        assert_eq!(late.reserve(0, 1, Some(1)), i64::MAX);
        assert_eq!(bytes_per_s(1_000_000), 125_000_000);
    }

    #[test]
    fn the_cap_is_set_read_and_cleared() {
        let pace = Pace::new();
        assert_eq!(pace.cap(), None);
        pace.set_cap(Some(2000));
        assert_eq!(pace.cap(), Some(2000));
        pace.set_cap(None);
        assert_eq!(pace.cap(), None);
    }

    #[tokio::test]
    async fn take_sleeps_until_the_bytes_are_due() {
        let pace = Pace::new();
        pace.set_cap(Some(1000));
        let start = Instant::now();
        // 12 500 bytes at 125 000 a second is a tenth of a second.
        pace.take(12_500, 1000).await;
        pace.take(12_500, 1000).await;
        assert!(start.elapsed() >= Duration::from_millis(90));
    }

    #[tokio::test]
    async fn a_part_keeps_the_rate_it_started_with() {
        let pace = Pace::new();
        pace.set_cap(Some(1000));
        let start = Instant::now();
        pace.take(12_500, 1000).await;
        // The limit is lifted, then raised: the part still goes at 1000, so
        // each chunk is due a tenth of a second after the one before it.
        pace.set_cap(None);
        pace.take(12_500, 1000).await;
        assert!(start.elapsed() >= Duration::from_millis(90));
        pace.set_cap(Some(1_000_000));
        pace.take(12_500, 1000).await;
        assert!(start.elapsed() >= Duration::from_millis(190));
    }

    #[test]
    fn a_capped_part_is_given_time_for_the_cap() {
        let base = Duration::from_secs(1800);
        // No cap: the base.
        assert_eq!(part_timeout(base, None, 4, 16 << 20), base);
        // Four 16 MiB parts at 1 Mbit/s: 2 x 4 x 16 MiB x 8 / 1 Mbit/s is
        // 1074 s, under the base.
        assert_eq!(part_timeout(base, Some(1000), 4, 16 << 20), base);
        // A part the server sizes at 256 MiB, at the same cap: the cap alone
        // needs 4 x 256 MiB x 8 / 1 Mbit/s = 8590 s; twice that is given.
        assert_eq!(
            part_timeout(base, Some(1000), 4, 256 << 20),
            Duration::from_secs(17_180)
        );
        // Rounds up, and a fast cap changes nothing.
        assert_eq!(
            part_timeout(Duration::ZERO, Some(1000), 1, 1),
            Duration::from_secs(1)
        );
        assert_eq!(part_timeout(base, Some(1_000_000), 4, 1 << 30), base);
        // No parts in flight is read as one; the largest part and slowest cap
        // do not overflow.
        assert!(part_timeout(base, Some(1000), 0, 1 << 30) > base);
        assert!(part_timeout(base, Some(1), 4, u64::MAX) > base);
    }
}
