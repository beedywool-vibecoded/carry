//! Ids of syncs and devices (`[a-z0-9]`, random) and of versions (`<UTC time>-<deviceId>`).

/// Random bytes from the system; ids must not collide between devices that never talk.
pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    // getrandom only fails when the kernel has no entropy source at all: nothing to recover
    getrandom::fill(&mut b).expect("no system randomness");
    b
}

/// A random id of `len` characters from `[a-z0-9]` (docs/sync.md: 6 to 12).
pub fn random_id(len: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    // 252 is the largest multiple of 36 under 256: rejecting the rest keeps the draw even
    let mut out = String::with_capacity(len);
    while out.len() < len {
        for b in random_bytes(len * 2) {
            if b < 252 && out.len() < len {
                out.push(CHARS[(b % 36) as usize] as char);
            }
        }
    }
    out
}

/// `yyyymmddTHHMMSSZ` for a time in ms since the epoch (UTC).
pub fn utc_stamp(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// A version id that isn't taken yet: two runs in the same second get the next free second.
pub fn version_id(ms: i64, device: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut t = ms;
    loop {
        let id = format!("{}-{device}", utc_stamp(t));
        if !taken(&id) {
            return id;
        }
        t += 1000;
    }
}

/// Howard Hinnant's days-to-date algorithm: no date crate for one function.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp() {
        // docs/sync.md's example: 1765395000000 is 2025-12-10 19:30:00 UTC
        assert_eq!(utc_stamp(1_765_395_000_000), "20251210T193000Z");
        assert_eq!(utc_stamp(0), "19700101T000000Z");
        assert_eq!(utc_stamp(951_782_400_000), "20000229T000000Z");
    }

    #[test]
    fn ids() {
        let id = random_id(8);
        assert_eq!(id.len(), 8);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );
        assert_ne!(random_id(12), random_id(12));
    }

    #[test]
    fn version_ids_are_unique() {
        let first = version_id(1_765_395_000_000, "d1", |_| false);
        assert_eq!(first, "20251210T193000Z-d1");
        let next = version_id(1_765_395_000_000, "d1", |id| id == first);
        assert_eq!(next, "20251210T193001Z-d1");
    }
}
