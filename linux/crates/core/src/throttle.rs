//! The speed limit (docs/options.md §4): one token bucket for every transfer together, up and
//! down, holding at most one second of bytes. Off (0) it costs one atomic load per read.

use std::io::{self, Read, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static LIMIT: AtomicU64 = AtomicU64::new(0);
static BUCKET: Mutex<Option<(f64, Instant)>> = Mutex::new(None);

/// Bytes per second for all transfers, 0 = no limit.
pub fn set_limit(bytes_per_second: u64) {
    LIMIT.store(bytes_per_second, Ordering::SeqCst);
    *BUCKET.lock().unwrap() = None;
}

pub fn limit() -> u64 {
    LIMIT.load(Ordering::Relaxed)
}

/// How long to wait before `n` more bytes may go, taking them from the bucket.
fn take_at(n: usize, now: Instant) -> Duration {
    let rate = limit();
    if rate == 0 {
        return Duration::ZERO;
    }
    let rate = rate as f64;
    let mut b = BUCKET.lock().unwrap();
    let (tokens, last) = b.get_or_insert((rate, now));
    let elapsed = now.saturating_duration_since(*last).as_secs_f64();
    *tokens = (*tokens + elapsed * rate).min(rate) - n as f64;
    *last = now;
    if *tokens >= 0.0 {
        Duration::ZERO
    } else {
        Duration::from_secs_f64(-*tokens / rate)
    }
}

/// Waits until `n` bytes may go.
pub fn take(n: usize) {
    let wait = take_at(n, Instant::now());
    if !wait.is_zero() {
        std::thread::sleep(wait);
    }
}

/// A reader or writer that keeps to the limit.
pub struct Limited<T>(pub T);

/// Small pieces, so a limit of 1 MB/s still moves smoothly.
const PIECE: usize = 16 * 1024;

impl<R: Read> Read for Limited<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let cap = if limit() == 0 {
            buf.len()
        } else {
            buf.len().min(PIECE)
        };
        let n = self.0.read(&mut buf[..cap])?;
        take(n);
        Ok(n)
    }
}

impl<W: Write> Write for Limited<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let cap = if limit() == 0 {
            buf.len()
        } else {
            buf.len().min(PIECE)
        };
        let n = self.0.write(&buf[..cap])?;
        take(n);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bucket_of_one_second() {
        set_limit(1000);
        let t = Instant::now();
        // a full bucket: one second of bytes goes at once
        assert_eq!(take_at(1000, t), Duration::ZERO);
        // then each byte waits its turn
        assert_eq!(take_at(500, t), Duration::from_millis(500));
        // after a long pause the bucket holds one second, never more
        let later = t + Duration::from_secs(60);
        assert_eq!(take_at(1000, later), Duration::ZERO);
        assert!(take_at(1, later) > Duration::ZERO);
        set_limit(0);
        assert_eq!(take_at(1 << 30, later), Duration::ZERO);
    }
}
