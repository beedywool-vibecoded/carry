//! The HTTP client both storages share, and the helpers around ureq.

use carry_core::{Code, Error, Result};
use std::time::Duration;
pub use ureq::http::{Method, Request, Response};
pub use ureq::{Agent, Body, SendBody};

pub const USER_AGENT: &str = concat!("Carry/", env!("CARGO_PKG_VERSION"), " (Linux)");

pub fn agent() -> Agent {
    Agent::config_builder()
        // statuses are answers here (404 = absent, 412 = changed meanwhile), not errors
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .timeout_per_read(Some(Duration::from_secs(120)))
        .user_agent(USER_AGENT)
        // few connections kept open: carryd idles most of the time
        .max_idle_connections(2)
        .max_idle_age(Duration::from_secs(30))
        .build()
        .new_agent()
}

/// No answer at all: the network or the server is down. Not logged: a device offline is normal,
/// not a failure (docs/sync.md).
pub fn unreachable(label: &str, _e: &ureq::Error) -> Error {
    Error::new(Code::Offline, format!("{label} can't be reached."))
}

/// A small body whole (JSON, XML, a small file); capped so a broken server can't fill memory.
pub fn read_body(resp: &mut Response<Body>, label: &str) -> Result<Vec<u8>> {
    resp.body_mut()
        .with_config()
        .limit(512 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| unreachable(label, &e))
}

pub fn read_json(resp: &mut Response<Body>, label: &str) -> Result<serde_json::Value> {
    let data = read_body(resp, label)?;
    serde_json::from_slice(&data).map_err(|e| {
        eprintln!("carry: {label}: bad JSON: {e}");
        Error::io(format!(
            "{label} answered something Carry doesn't understand."
        ))
    })
}

pub fn header(resp: &Response<Body>, name: &str) -> Option<String> {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(String::from)
}

/// Percent-encodes one path component or query value (RFC 3986 unreserved characters kept).
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn encode_path(p: &str) -> String {
    p.split('/').map(encode).collect::<Vec<_>>().join("/")
}

pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) =
                u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `application/x-www-form-urlencoded`, for OAuth and Login Flow v2.
pub fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Seconds since the epoch of an HTTP date ("Thu, 10 Dec 2026 20:18:33 GMT").
pub fn parse_http_date(s: &str) -> Option<i64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let [_, day, month, year, time, _] = parts.as_slice() else {
        return None;
    };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let m = MONTHS.iter().position(|x| x == month)? as i64 + 1;
    let d: i64 = day.parse().ok()?;
    let y: i64 = year.parse().ok()?;
    let hms: Vec<i64> = time.split(':').filter_map(|x| x.parse().ok()).collect();
    let [h, mi, se] = hms.as_slice() else {
        return None;
    };
    // days from civil (Howard Hinnant)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + se)
}

pub fn random_token(bytes: usize) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(carry_core::ids::random_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding() {
        assert_eq!(encode("Chrono Trigger.srm"), "Chrono%20Trigger.srm");
        assert_eq!(encode_path("a b/é"), "a%20b/%C3%A9");
        assert_eq!(decode("a%20b/%C3%A9"), "a b/é");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(form(&[("a", "b c"), ("d", "&")]), "a=b%20c&d=%26");
        assert_eq!(
            parse_http_date("Thu, 10 Dec 2026 20:18:33 GMT"),
            Some(1_796_933_913)
        );
        assert_eq!(parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(parse_http_date("nonsense"), None);
    }
}
