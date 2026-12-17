//! Nextcloud over WebDAV (`remote.php/dav/files/<user>/Carry/`), signed in with Login Flow v2
//! (an app password the person grants in the browser; never their own password).

use crate::http::{
    Agent, Body, Method, Request, Response, SendBody, agent, decode, encode, encode_path, form,
    header, parse_http_date, read_body, read_json, unreachable,
};
use base64::Engine;
use carry_core::model::StorageKind;
use carry_core::storage::Storage;
use carry_core::throttle::Limited;
use carry_core::{Code, Error, Result};
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const LABEL: &str = "Nextcloud";
const SIGN_IN_MAX: Duration = Duration::from_secs(600);

/// What Carry keeps to talk to a Nextcloud (in a 0600 file on the device).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextcloudAccount {
    pub server: String,
    pub login_name: String,
    pub app_password: String,
    /// The WebDAV user id (can differ from the login name, e.g. a login by e-mail).
    pub user: String,
}

impl NextcloudAccount {
    /// "user@server", as `StorageInfo.account` shows it.
    pub fn label(&self) -> String {
        let host = self
            .server
            .split("://")
            .nth(1)
            .unwrap_or(&self.server)
            .trim_end_matches('/');
        format!("{}@{host}", self.login_name)
    }
}

/// https only; http only for localhost when `CARRY_ALLOW_LOCAL=1` (tests, a local server).
pub fn normalize_server(input: &str) -> Result<String> {
    let bad = || Error::io("That doesn't look like a Nextcloud address.");
    let s = input.trim().trim_end_matches('/');
    if s.is_empty() || s.contains(char::is_whitespace) {
        return Err(bad());
    }
    let s = if s.contains("://") {
        s.to_string()
    } else {
        format!("https://{s}")
    };
    let s = s.trim_end_matches("/index.php").to_string();
    if let Some(rest) = s.strip_prefix("http://") {
        let host = rest.split(['/', ':']).next().unwrap_or("");
        let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
        if !(local && std::env::var("CARRY_ALLOW_LOCAL").as_deref() == Ok("1")) {
            return Err(Error::io("Carry only connects to Nextcloud over https."));
        }
    } else if !s.starts_with("https://") {
        return Err(bad());
    }
    Ok(s)
}

fn check(resp: &Response<Body>) -> Result<()> {
    let code = resp.status().as_u16();
    match code {
        200..=299 => Ok(()),
        401 => Err(Error::new(
            Code::Auth,
            "Nextcloud refused the sign-in. Connect again.",
        )),
        507 => Err(Error::new(Code::Space, "No space left on Nextcloud.")),
        _ => {
            eprintln!("carry: Nextcloud answered {code}");
            Err(Error::io("Nextcloud had a problem. Try again later."))
        }
    }
}

/// Login Flow v2: asks the server for a login page, has it opened (`open`), then waits for the
/// app password, at most 10 minutes (`cancelled` after that, or when `cancelled()` says so).
pub fn sign_in(
    server: &str,
    open: &dyn Fn(&str) -> Result<()>,
    cancelled: &dyn Fn() -> bool,
) -> Result<NextcloudAccount> {
    let server = normalize_server(server)?;
    let ag = agent();
    let mut resp = ag
        .post(format!("{server}/index.php/login/v2"))
        .send_empty()
        .map_err(|e| unreachable(LABEL, &e))?;
    if resp.status().as_u16() == 404 {
        return Err(Error::io("There's no Nextcloud at that address."));
    }
    check(&resp)?;
    let v = read_json(&mut resp, LABEL)?;
    let (Some(login), Some(token), Some(endpoint)) = (
        v["login"].as_str(),
        v["poll"]["token"].as_str(),
        v["poll"]["endpoint"].as_str(),
    ) else {
        return Err(Error::io("There's no Nextcloud at that address."));
    };
    open(login)?;
    let start = Instant::now();
    let body = form(&[("token", token)]);
    loop {
        if start.elapsed() > SIGN_IN_MAX || cancelled() {
            return Err(Error::cancelled("The sign-in was cancelled."));
        }
        std::thread::sleep(poll_interval());
        let mut resp = match ag
            .post(endpoint)
            .content_type("application/x-www-form-urlencoded")
            .send(&body)
        {
            Ok(r) => r,
            // a short network hiccup while the person types their password: keep waiting
            Err(_) => continue,
        };
        match resp.status().as_u16() {
            200 => {
                let v = read_json(&mut resp, LABEL)?;
                let (Some(login_name), Some(app_password)) =
                    (v["loginName"].as_str(), v["appPassword"].as_str())
                else {
                    return Err(Error::io(
                        "Nextcloud answered something Carry doesn't understand.",
                    ));
                };
                let mut account = NextcloudAccount {
                    server: server.clone(),
                    login_name: login_name.to_string(),
                    app_password: app_password.to_string(),
                    user: login_name.to_string(),
                };
                account.user = user_id(&ag, &account)?;
                return Ok(account);
            }
            404 => continue,
            _ => check(&resp)?,
        }
    }
}

fn poll_interval() -> Duration {
    // tests poll fast; people don't notice 2 s
    match std::env::var("CARRY_POLL_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        Some(ms) => Duration::from_millis(ms),
        None => Duration::from_secs(2),
    }
}

fn basic(login: &str, password: &str) -> String {
    let raw = format!("{login}:{password}");
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw)
    )
}

/// An account from an app password made elsewhere (Nextcloud's Settings → Security), with its
/// WebDAV user id looked up.
pub fn account(server: &str, login_name: &str, app_password: &str) -> Result<NextcloudAccount> {
    let mut a = NextcloudAccount {
        server: normalize_server(server)?,
        login_name: login_name.to_string(),
        app_password: app_password.to_string(),
        user: login_name.to_string(),
    };
    a.user = user_id(&agent(), &a)?;
    Ok(a)
}

/// The WebDAV user id, from OCS (a login by e-mail has a different id).
fn user_id(ag: &Agent, a: &NextcloudAccount) -> Result<String> {
    let mut resp = ag
        .get(format!("{}/ocs/v2.php/cloud/user?format=json", a.server))
        .header("OCS-APIRequest", "true")
        .header("Authorization", basic(&a.login_name, &a.app_password))
        .call()
        .map_err(|e| unreachable(LABEL, &e))?;
    check(&resp)?;
    let v = read_json(&mut resp, LABEL)?;
    Ok(v["ocs"]["data"]["id"]
        .as_str()
        .unwrap_or(&a.login_name)
        .to_string())
}

pub struct Nextcloud {
    agent: Agent,
    auth: String,
    /// `…/remote.php/dav/files/<user>/Carry`, no trailing slash.
    root: String,
    /// The same, as the path part of the URL, for reading PROPFIND hrefs.
    root_path: String,
    dirs: Mutex<HashSet<String>>,
}

impl Nextcloud {
    pub fn new(a: &NextcloudAccount) -> Self {
        let root = format!(
            "{}/remote.php/dav/files/{}/Carry",
            a.server.trim_end_matches('/'),
            encode(&a.user)
        );
        let after_scheme = root.split("://").nth(1).unwrap_or(&root);
        let root_path = decode(&after_scheme[after_scheme.find('/').unwrap_or(0)..]);
        Nextcloud {
            agent: agent(),
            auth: basic(&a.login_name, &a.app_password),
            root,
            root_path,
            dirs: Mutex::new(HashSet::new()),
        }
    }

    fn url(&self, path: &str) -> String {
        if path.is_empty() {
            format!("{}/", self.root)
        } else {
            format!("{}/{}", self.root, encode_path(path))
        }
    }

    fn send(&self, req: ureq::http::request::Builder, body: &[u8]) -> Result<Response<Body>> {
        let req = req
            .header("Authorization", &self.auth)
            .body(body.to_vec())
            .map_err(|e| Error::io(format!("Bad request: {e}.")))?;
        self.agent.run(req).map_err(|e| unreachable(LABEL, &e))
    }

    fn request(&self, method: &str, path: &str) -> ureq::http::request::Builder {
        Request::builder()
            .method(Method::from_bytes(method.as_bytes()).expect("valid method"))
            .uri(self.url(path))
    }

    /// Creates `dir` and the folders above it, one level at a time (WebDAV has no "mkdir -p").
    fn mkdirs(&self, dir: &str) -> Result<()> {
        let mut prefix = String::new();
        let parts: Vec<&str> = if dir.is_empty() {
            vec![]
        } else {
            dir.split('/').collect()
        };
        for level in std::iter::once("").chain(parts) {
            if !level.is_empty() {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(level);
            }
            if self.dirs.lock().unwrap().contains(&prefix) {
                continue;
            }
            let resp = self.send(self.request("MKCOL", &prefix), b"")?;
            // 405: it exists already
            if resp.status().as_u16() != 405 {
                check(&resp)?;
            }
            self.dirs.lock().unwrap().insert(prefix.clone());
        }
        Ok(())
    }

    fn parent(path: &str) -> &str {
        path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
    }

    /// MOVE or COPY, creating the target's folders when the server says they're missing.
    fn transfer(&self, method: &str, from: &str, to: &str) -> Result<bool> {
        for first in [true, false] {
            let req = self
                .request(method, from)
                .header("Destination", self.url(to))
                .header("Overwrite", "T");
            let resp = self.send(req, b"")?;
            match resp.status().as_u16() {
                // Nextcloud says 404 (not 409) when the target's folder is missing: make it once,
                // then 404 means the file itself isn't there
                404 if !first => return Ok(false),
                404 | 409 if first => {
                    // another device may have removed any folder above it: all cached folders go
                    self.forget_dirs("");
                    self.mkdirs(Self::parent(to))?
                }
                _ => return check(&resp).map(|_| true),
            }
        }
        Ok(false)
    }

    fn forget_dirs(&self, dir: &str) {
        self.dirs
            .lock()
            .unwrap()
            .retain(|d| !(d == dir || d.starts_with(&format!("{dir}/")) || dir.is_empty()));
    }

    fn put(
        &self,
        path: &str,
        body: PutBody,
        cond: Option<(&str, &str)>,
        mtime: Option<i64>,
    ) -> Result<u16> {
        let mut made_parents = false;
        let mut refused = 0;
        loop {
            let mut req = self.request("PUT", path);
            if let Some((k, v)) = cond {
                req = req.header(k, v);
            }
            if let Some(t) = mtime {
                req = req.header("X-OC-MTime", t.to_string());
            }
            let resp = match &body {
                PutBody::Bytes(b) => self.send(req, b)?,
                PutBody::File(src, mark) => {
                    if let Some(m) = mark {
                        // kept with the file (and through MOVE), never checked by Nextcloud
                        req = req.header("OC-Checksum", *m);
                    }
                    let file = std::fs::File::open(src).map_err(|e| Error::local(src, &e))?;
                    let size = file.metadata().map_err(|e| Error::local(src, &e))?.len();
                    let req = req
                        .header("Authorization", &self.auth)
                        .header("Content-Length", size.to_string())
                        .body(SendBody::from_owned_reader(Limited(file)))
                        .map_err(|e| Error::io(format!("Bad request: {e}.")))?;
                    self.agent.run(req).map_err(|e| unreachable(LABEL, &e))?
                }
            };
            let code = resp.status().as_u16();
            if (code == 403 || code == 423) && refused < 2 {
                // two devices sent this file in the same instant: Nextcloud refuses one of them, or
                // both. The waits are random, or two devices refused together would meet again
                refused += 1;
                std::thread::sleep(refused_wait(refused));
                if cond.is_some_and(|(k, _)| k == "If-Match") {
                    // the other device may have just changed the file: it must be read again first
                    return Ok(412);
                }
                continue;
            }
            if (code == 409 || code == 404) && !made_parents {
                made_parents = true;
                // a missing folder above the file (Nextcloud says 404, the RFC says 409)
                // another device may have removed any folder above it: all cached folders go
                self.forget_dirs("");
                self.mkdirs(Self::parent(path))?;
                continue;
            }
            if code == 412 {
                return Ok(code);
            }
            check(&resp)?;
            return Ok(code);
        }
    }

    /// PROPFIND, depth 1: (path from `Carry/`, is a folder, size, etag), the folder itself left out.
    fn propfind(&self, dir: &str, depth: &str) -> Result<Option<Vec<DavEntry>>> {
        const BODY: &[u8] = br#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns"><d:prop><d:resourcetype/><d:getcontentlength/><d:getetag/><oc:checksums/></d:prop></d:propfind>"#;
        let req = self
            .request("PROPFIND", dir)
            .header("Depth", depth)
            .header("Content-Type", "application/xml");
        let mut resp = self.send(req, BODY)?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        check(&resp)?;
        let xml = read_body(&mut resp, LABEL)?;
        Ok(Some(parse_multistatus(&xml, &self.root_path)?))
    }
}

/// 0.4 to 0.8 s, then 0.8 to 1.2 s (std's hasher seeds are random: no crate for one wait).
fn refused_wait(times: u64) -> std::time::Duration {
    use std::hash::{BuildHasher, Hasher};
    let random = std::hash::RandomState::new().build_hasher().finish() % 400;
    std::time::Duration::from_millis(400 * times + random)
}

enum PutBody<'a> {
    Bytes(&'a [u8]),
    /// a file from the disk, and its mark
    File(&'a Path, Option<&'a str>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DavEntry {
    pub path: String,
    pub dir: bool,
    pub size: u64,
    pub etag: String,
    /// `oc:checksums`, space-separated `TYPE:value`
    pub checksums: String,
}

/// Reads a WebDAV multistatus, keeping each response's path relative to `root_path`.
pub fn parse_multistatus(xml: &[u8], root_path: &str) -> Result<Vec<DavEntry>> {
    let bad = |e: String| {
        eprintln!("carry: Nextcloud PROPFIND: {e}");
        Error::io("Nextcloud answered something Carry doesn't understand.")
    };
    let root = root_path.trim_end_matches('/');
    let mut reader = quick_xml::Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    let mut cur: Option<DavEntry> = None;
    let mut field = String::new();
    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| bad(e.to_string()))?
        {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"response" => {
                cur = Some(DavEntry {
                    path: String::new(),
                    dir: false,
                    size: 0,
                    etag: String::new(),
                    checksums: String::new(),
                });
            }
            Event::Start(e) => field = String::from_utf8_lossy(e.local_name().as_ref()).into(),
            Event::Empty(e) => {
                if e.local_name().as_ref() == b"collection"
                    && let Some(c) = cur.as_mut()
                {
                    c.dir = true;
                }
            }
            Event::Text(t) => {
                let text = String::from_utf8_lossy(t.as_ref()).into_owned();
                push_field(cur.as_mut(), &field, &text);
            }
            Event::GeneralRef(r) => {
                // an entity like &amp; or &quot; inside a value
                let name = String::from_utf8_lossy(r.as_ref()).into_owned();
                let text = quick_xml::escape::unescape(&format!("&{name};"))
                    .map(|c| c.into_owned())
                    .unwrap_or_default();
                push_field(cur.as_mut(), &field, &text);
            }
            Event::End(e) => {
                if e.local_name().as_ref() == b"response"
                    && let Some(mut c) = cur.take()
                {
                    let href = c.path.split("://").nth(1).map_or(c.path.clone(), |rest| {
                        rest[rest.find('/').unwrap_or(rest.len())..].to_string()
                    });
                    let href = decode(&href);
                    let rel = href
                        .strip_prefix(root)
                        .unwrap_or(&href)
                        .trim_matches('/')
                        .to_string();
                    c.path = rel;
                    out.push(c);
                }
                field.clear();
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

fn push_field(cur: Option<&mut DavEntry>, field: &str, text: &str) {
    if let Some(c) = cur {
        match field {
            "href" => c.path.push_str(text),
            "getcontentlength" => c.size = text.trim().parse().unwrap_or(c.size),
            "getetag" => c.etag.push_str(text),
            "checksum" => {
                if !c.checksums.is_empty() {
                    c.checksums.push(' ');
                }
                c.checksums.push_str(text.trim());
            }
            _ => {}
        }
    }
}

impl Storage for Nextcloud {
    fn kind(&self) -> StorageKind {
        StorageKind::Nextcloud
    }

    fn get(&self, path: &str) -> Result<Option<(Vec<u8>, String)>> {
        // Apache's mod_deflate adds "-gzip" to the ETag of a compressed answer, and that ETag then
        // never matches in If-Match: ask for the plain bytes
        let req = self
            .request("GET", path)
            .header("Accept-Encoding", "identity");
        let mut resp = self.send(req, b"")?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        check(&resp)?;
        let etag = header(&resp, "etag").map(|t| t.replace("-gzip\"", "\""));
        let modified = header(&resp, "last-modified")
            .and_then(|d| parse_http_date(&d))
            .unwrap_or(0);
        let data = read_body(&mut resp, LABEL)?;
        let etag = match etag {
            Some(t) => t,
            None => match self.propfind(path, "0")? {
                Some(e) if !e.is_empty() => e[0].etag.clone(),
                _ => return Ok(None),
            },
        };
        Ok(Some((data, format!("{etag}\n{modified}"))))
    }

    /// Nextcloud's ETag on its usual storage comes from the file's mtime (in seconds), inode and
    /// size, so two writes in the same second can keep the same ETag and If-Match would let a
    /// stale write through. Every conditional write therefore sets the mtime (`X-OC-MTime`) past
    /// the one read with the tag: the ETag always changes.
    fn version(&self, path: &str) -> Result<Option<String>> {
        // a depth-0 PROPFIND: the ETag without the content (docs/sync.md, "Catch-ups")
        Ok(self
            .propfind(path, "0")?
            .and_then(|e| e.into_iter().next())
            .filter(|e| !e.dir && !e.etag.is_empty())
            .map(|e| e.etag.replace("-gzip\"", "\"")))
    }

    fn put_if(&self, path: &str, data: &[u8], expected: Option<&str>) -> Result<bool> {
        let now = carry_core::now_ms() / 1000;
        let (cond, mtime) = match expected {
            Some(tag) => {
                let (etag, modified) = tag.split_once('\n').unwrap_or((tag, "0"));
                let modified: i64 = modified.parse().unwrap_or(0);
                (("If-Match", etag), now.max(modified + 1))
            }
            None => (("If-None-Match", "*"), now),
        };
        Ok(self.put(path, PutBody::Bytes(data), Some(cond), Some(mtime))? != 412)
    }

    fn upload(&self, path: &str, src: &Path, mark: Option<&str>) -> Result<()> {
        self.put(path, PutBody::File(src, mark), None, None)
            .map(|_| ())
    }

    fn mark(&self, path: &str) -> Result<Option<String>> {
        Ok(self
            .propfind(path, "0")?
            .and_then(|e| e.into_iter().next())
            .filter(|e| !e.dir)
            .and_then(|e| {
                // the server may add its own (SHA1:… MD5:…): only Carry's kinds are marks
                e.checksums
                    .split_whitespace()
                    .find(|c| c.starts_with("SHA256:") || c.starts_with("CARRY:"))
                    .map(String::from)
            }))
    }

    fn download(&self, path: &str, dst: &mut dyn Write) -> Result<bool> {
        let mut resp = self.send(self.request("GET", path), b"")?;
        if resp.status().as_u16() == 404 {
            return Ok(false);
        }
        check(&resp)?;
        let mut reader = resp.body_mut().as_reader();
        std::io::copy(&mut reader, &mut Limited(dst)).map_err(|e| {
            eprintln!("carry: Nextcloud download {path}: {e}");
            Error::new(Code::Offline, "Nextcloud can't be reached.")
        })?;
        Ok(true)
    }

    fn rename(&self, from: &str, to: &str) -> Result<bool> {
        self.transfer("MOVE", from, to)
    }

    fn copy(&self, from: &str, to: &str) -> Result<bool> {
        self.transfer("COPY", from, to)
    }

    fn delete(&self, path: &str) -> Result<()> {
        let resp = self.send(self.request("DELETE", path), b"")?;
        self.forget_dirs(path);
        if resp.status().as_u16() == 404 {
            return Ok(());
        }
        check(&resp)
    }

    fn list(&self, dir: &str) -> Result<Vec<(String, u64)>> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_string()];
        while let Some(d) = todo.pop() {
            let Some(entries) = self.propfind(&d, "1")? else {
                continue;
            };
            for e in entries {
                if e.path == d.trim_matches('/') {
                    continue;
                }
                if e.dir {
                    todo.push(e.path);
                } else {
                    out.push((e.path, e.size));
                }
            }
        }
        out.sort();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers() {
        assert_eq!(
            normalize_server("cloud.example.org/").unwrap(),
            "https://cloud.example.org"
        );
        assert_eq!(
            normalize_server(" https://x.org/nc/index.php ").unwrap(),
            "https://x.org/nc"
        );
        assert!(normalize_server("http://x.org").is_err());
        assert!(normalize_server("").is_err());
    }

    #[test]
    fn multistatus() {
        let xml = br#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns" xmlns:oc="http://owncloud.org/ns">
<d:response><d:href>/remote.php/dav/files/bob/Carry/syncs/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:getetag>&quot;a1&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/remote.php/dav/files/bob/Carry/syncs/Chrono%20Trigger.srm</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>8192</d:getcontentlength><d:getetag>&quot;b2&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><d:nothing/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let e = parse_multistatus(xml, "/remote.php/dav/files/bob/Carry").unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!((e[0].path.as_str(), e[0].dir), ("syncs", true));
        assert_eq!(e[0].etag, "\"a1\"");
        assert_eq!(e[1].path, "syncs/Chrono Trigger.srm");
        assert_eq!((e[1].dir, e[1].size), (false, 8192));
    }
}
