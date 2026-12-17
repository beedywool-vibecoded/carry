//! Nextcloud against a small WebDAV + Login Flow v2 server in memory.

mod common;

use base64::Engine;
use carry_core::Code;
use carry_core::storage::Storage;
use carry_storage::nextcloud::{self, Nextcloud, NextcloudAccount};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Response, Server};

const ROOT: &str = "/remote.php/dav/files/bob";
const LOGIN: &str = "bob@example.org";
const PASSWORD: &str = "app-password";

#[derive(Default)]
struct Dav {
    files: BTreeMap<String, (Vec<u8>, u64)>,
    dirs: BTreeSet<String>,
    /// OC-Checksum per file, as Nextcloud keeps it
    marks: BTreeMap<String, String>,
    etag: u64,
    polls: u32,
    full: bool,
    /// PUTs to refuse, as when another device sends the same file
    refuse: u32,
}

fn decode(s: &str) -> String {
    carry_storage::http::decode(s)
}

fn parent(p: &str) -> String {
    p.rsplit_once('/')
        .map(|x| x.0.to_string())
        .unwrap_or_default()
}

fn start() -> (String, Arc<Mutex<Dav>>) {
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let dav = Arc::new(Mutex::new(Dav::default()));
    dav.lock().unwrap().dirs.insert(String::new());
    let d = dav.clone();
    let b = base.clone();
    std::thread::spawn(move || {
        for mut rq in server.incoming_requests() {
            let mut body = Vec::new();
            rq.as_reader().read_to_end(&mut body).unwrap();
            let (status, data, headers) = handle(&b, &mut d.lock().unwrap(), &rq, body);
            let mut resp = Response::from_data(data).with_status_code(status);
            for (k, v) in headers {
                resp.add_header(Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap());
            }
            let _ = rq.respond(resp);
        }
    });
    (base, dav)
}

fn head(rq: &tiny_http::Request, name: &str) -> Option<String> {
    rq.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.to_string())
}

type Answer = (u16, Vec<u8>, Vec<(String, String)>);

fn handle(base: &str, d: &mut Dav, rq: &tiny_http::Request, body: Vec<u8>) -> Answer {
    let url = rq.url().to_string();
    let method = rq.method().to_string();
    let ok = |s: u16| (s, Vec::new(), Vec::new());
    let json = |v: serde_json::Value| (200, v.to_string().into_bytes(), Vec::new());
    match (method.as_str(), url.as_str()) {
        ("POST", "/index.php/login/v2") => {
            return json(serde_json::json!({
                "poll": { "token": "tok", "endpoint": format!("{base}/login/v2/poll") },
                "login": format!("{base}/login/v2/flow/abc")
            }));
        }
        ("POST", "/login/v2/poll") => {
            assert_eq!(String::from_utf8_lossy(&body), "token=tok");
            d.polls += 1;
            if d.polls < 2 {
                return ok(404);
            }
            return json(serde_json::json!({
                "server": base, "loginName": LOGIN, "appPassword": PASSWORD
            }));
        }
        _ => {}
    }
    let want = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{LOGIN}:{PASSWORD}"))
    );
    if head(rq, "Authorization").as_deref() != Some(want.as_str()) {
        return ok(401);
    }
    if url.starts_with("/ocs/v2.php/cloud/user") {
        assert_eq!(head(rq, "OCS-APIRequest").as_deref(), Some("true"));
        return json(serde_json::json!({ "ocs": { "data": { "id": "bob" } } }));
    }
    let Some(rel) = url.strip_prefix(ROOT) else {
        return ok(404);
    };
    let p = decode(rel).trim_matches('/').to_string();
    let tag = |n: u64| format!("\"e{n}\"");
    match method.as_str() {
        "GET" => match d.files.get(&p) {
            Some((data, t)) => (200, data.clone(), vec![("ETag".into(), tag(*t))]),
            None => ok(404),
        },
        "PUT" => {
            if d.full {
                return ok(507);
            }
            if d.refuse > 0 {
                d.refuse -= 1;
                return ok(403);
            }
            if !d.dirs.contains(&parent(&p)) {
                return ok(409);
            }
            let cur = d.files.get(&p).map(|f| tag(f.1));
            if let Some(m) = head(rq, "If-Match")
                && cur.as_deref() != Some(m.as_str())
            {
                return ok(412);
            }
            if head(rq, "If-None-Match").as_deref() == Some("*") && cur.is_some() {
                return ok(412);
            }
            d.etag += 1;
            let t = d.etag;
            match head(rq, "OC-Checksum") {
                Some(m) => d.marks.insert(p.clone(), m),
                None => d.marks.remove(&p),
            };
            let existed = d.files.insert(p, (body, t)).is_some();
            (
                if existed { 204 } else { 201 },
                Vec::new(),
                vec![("ETag".into(), tag(t))],
            )
        }
        "MKCOL" => {
            if d.dirs.contains(&p) || d.files.contains_key(&p) {
                ok(405)
            } else if !d.dirs.contains(&parent(&p)) {
                ok(409)
            } else {
                d.dirs.insert(p);
                ok(201)
            }
        }
        "MOVE" | "COPY" => {
            let dest = head(rq, "Destination").unwrap();
            let dest = decode(dest.split(ROOT).nth(1).unwrap())
                .trim_matches('/')
                .to_string();
            assert_eq!(head(rq, "Overwrite").as_deref(), Some("T"));
            let Some(f) = d.files.get(&p).cloned() else {
                return ok(404);
            };
            if !d.dirs.contains(&parent(&dest)) {
                return ok(409);
            }
            let mark = if method == "MOVE" {
                d.files.remove(&p);
                d.marks.remove(&p)
            } else {
                d.marks.get(&p).cloned()
            };
            match mark {
                Some(m) => d.marks.insert(dest.clone(), m),
                None => d.marks.remove(&dest),
            };
            d.etag += 1;
            let t = d.etag;
            d.files.insert(dest, (f.0, t));
            ok(201)
        }
        "DELETE" => {
            let prefix = format!("{p}/");
            let before = d.files.len() + d.dirs.len();
            d.files.retain(|k, _| k != &p && !k.starts_with(&prefix));
            d.marks.retain(|k, _| k != &p && !k.starts_with(&prefix));
            d.dirs.retain(|k| k != &p && !k.starts_with(&prefix));
            if before == d.files.len() + d.dirs.len() {
                ok(404)
            } else {
                ok(204)
            }
        }
        "PROPFIND" => {
            let depth = head(rq, "Depth").unwrap_or_default();
            let mut out = String::from(
                r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns">"#,
            );
            let marks = d.marks.clone();
            let entry = |out: &mut String, path: &str, dir: bool, size: u64, etag: &str| {
                let sums = marks.get(path).map_or(String::new(), |m| {
                    format!("<oc:checksums><oc:checksum>{m}</oc:checksum></oc:checksums>")
                });
                let href = format!("{ROOT}/{}", carry_storage::http::encode_path(path));
                let rt = if dir { "<d:collection/>" } else { "" };
                let len = if dir {
                    String::new()
                } else {
                    format!("<d:getcontentlength>{size}</d:getcontentlength>")
                };
                out.push_str(&format!(
                    "<d:response><d:href>{href}{}</d:href><d:propstat><d:prop><d:resourcetype>{rt}</d:resourcetype>{len}<d:getetag>&quot;{etag}&quot;</d:getetag>{sums}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>",
                    if dir { "/" } else { "" },
                ));
            };
            if let Some((data, t)) = d.files.get(&p) {
                entry(&mut out, &p, false, data.len() as u64, &format!("e{t}"));
            } else if d.dirs.contains(&p) {
                entry(&mut out, &p, true, 0, "dir");
                if depth == "1" {
                    let prefix = if p.is_empty() {
                        String::new()
                    } else {
                        format!("{p}/")
                    };
                    let direct = |k: &str| {
                        k.starts_with(&prefix) && !k[prefix.len()..].contains('/') && k != p
                    };
                    for k in d.dirs.iter().filter(|k| direct(k)) {
                        entry(&mut out, k, true, 0, "dir");
                    }
                    for (k, (data, t)) in d.files.iter().filter(|(k, _)| direct(k)) {
                        entry(&mut out, k, false, data.len() as u64, &format!("e{t}"));
                    }
                }
            } else {
                return ok(404);
            }
            out.push_str("</d:multistatus>");
            (207, out.into_bytes(), Vec::new())
        }
        _ => ok(405),
    }
}

fn allow_local() {
    // SAFETY: tests set the same values in every thread; nothing reads them concurrently in a
    // way that a torn write could matter
    unsafe {
        std::env::set_var("CARRY_ALLOW_LOCAL", "1");
        std::env::set_var("CARRY_POLL_MS", "20");
    }
}

fn account(base: &str) -> NextcloudAccount {
    NextcloudAccount {
        server: base.to_string(),
        login_name: LOGIN.into(),
        app_password: PASSWORD.into(),
        user: "bob".into(),
    }
}

#[test]
fn login_flow_v2() {
    allow_local();
    let (base, dav) = start();
    let opened = Mutex::new(String::new());
    let a = nextcloud::sign_in(
        &base,
        &|url| {
            *opened.lock().unwrap() = url.to_string();
            Ok(())
        },
        &|| false,
    )
    .unwrap();
    assert_eq!(*opened.lock().unwrap(), format!("{base}/login/v2/flow/abc"));
    assert_eq!(a, account(&base));
    assert_eq!(
        a.label(),
        format!("{LOGIN}@{}", base.trim_start_matches("http://"))
    );
    assert!(dav.lock().unwrap().polls >= 2);

    // cancelled by the caller
    let e = nextcloud::sign_in(&base, &|_| Ok(()), &|| true).unwrap_err();
    assert_eq!(e.code, Code::Cancelled);
}

#[test]
fn two_devices_through_webdav() {
    allow_local();
    let (base, _dav) = start();
    let a = Nextcloud::new(&account(&base));
    let b = Nextcloud::new(&account(&base));
    common::two_devices(&a, &b);
}

#[test]
fn encrypted_through_webdav() {
    allow_local();
    let (base, _dav) = start();
    let a = Nextcloud::new(&account(&base));
    let b = Nextcloud::new(&account(&base));
    common::encrypted(&a, &b, true);
}

#[test]
fn errors_are_worded_for_people() {
    allow_local();
    let (base, dav) = start();
    let mut bad = account(&base);
    bad.app_password = "revoked".into();
    let e = Nextcloud::new(&bad).get("carry.json").unwrap_err();
    assert_eq!(
        (e.code, e.message.as_str()),
        (Code::Auth, "Nextcloud refused the sign-in. Connect again.")
    );

    let nc = Nextcloud::new(&account(&base));
    // refused beside another device's upload of the same file: tried again, twice at most
    dav.lock().unwrap().refuse = 2;
    assert!(nc.put_if("busy.json", b"{}", None).unwrap());
    // a write over what was read isn't: the file may have just changed, the run reads it again
    let (_, tag) = nc.get("busy.json").unwrap().unwrap();
    dav.lock().unwrap().refuse = 1;
    assert!(!nc.put_if("busy.json", b"{ }", Some(&tag)).unwrap());
    assert_eq!(nc.get("busy.json").unwrap().unwrap().0, b"{}");
    dav.lock().unwrap().refuse = 3;
    let e = nc.put_if("busy2.json", b"{}", None).unwrap_err();
    assert_eq!(e.code, Code::Io);
    dav.lock().unwrap().full = true;
    let e = nc.put_if("carry.json", b"{}", None).unwrap_err();
    assert_eq!(e.code, Code::Space);

    let gone = Nextcloud::new(&account("http://127.0.0.1:9"));
    let e = gone.get("carry.json").unwrap_err();
    assert_eq!(
        (e.code, e.message.as_str()),
        (Code::Offline, "Nextcloud can't be reached.")
    );
}
