//! Google Drive against a small Drive v3 + OAuth server in memory.

mod common;

use carry_core::Code;
use carry_core::storage::Storage;
use carry_storage::drive::{self, Drive, DriveAccount, Endpoints, OAuthClient};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Response, Server};

#[derive(Clone)]
struct Obj {
    name: String,
    parent: String,
    folder: bool,
    data: Vec<u8>,
    version: u64,
    created: u64,
    /// appProperties
    props: Value,
}

/// Drive's rule: keys in `meta.appProperties` are set, null ones removed.
fn set_props(o: &mut Obj, meta: &Value) {
    if let Some(p) = meta["appProperties"].as_object() {
        if !o.props.is_object() {
            o.props = json!({});
        }
        for (k, v) in p {
            if v.is_null() {
                o.props.as_object_mut().unwrap().remove(k);
            } else {
                o.props[k] = v.clone();
            }
        }
    }
}

#[derive(Default)]
struct Mock {
    objs: HashMap<String, Obj>,
    next: u64,
    /// access tokens below this number are refused (expired)
    min_token: u64,
    tokens: u64,
    sessions: HashMap<String, (Option<String>, Value)>,
    full: bool,
    resumable: u32,
}

impl Mock {
    fn id(&mut self) -> String {
        self.next += 1;
        format!("id{}", self.next)
    }
    fn create(&mut self, meta: &Value, data: Vec<u8>, folder: bool) -> String {
        let id = self.id();
        let n = self.next;
        self.objs.insert(
            id.clone(),
            Obj {
                name: meta["name"].as_str().unwrap().into(),
                parent: meta["parents"][0].as_str().unwrap().into(),
                folder,
                data,
                version: 1,
                created: n,
                props: json!({}),
            },
        );
        set_props(self.objs.get_mut(&id).unwrap(), meta);
        id
    }
    fn remove(&mut self, id: &str) {
        let kids: Vec<String> = self
            .objs
            .iter()
            .filter(|(_, o)| o.parent == id)
            .map(|(k, _)| k.clone())
            .collect();
        for k in kids {
            self.remove(&k);
        }
        self.objs.remove(id);
    }
}

fn query(url: &str) -> HashMap<String, String> {
    url.split_once('?')
        .map(|(_, q)| q)
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), carry_storage::http::decode(v)))
        .collect()
}

/// `multipart/related`: (metadata JSON, content)
fn multipart(ctype: &str, body: &[u8]) -> (Value, Vec<u8>) {
    let boundary = ctype.split("boundary=").nth(1).unwrap();
    let sep = format!("--{boundary}\r\n");
    let text = body;
    let find = |hay: &[u8], needle: &[u8], from: usize| {
        hay[from..]
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|p| p + from)
    };
    let p1 = find(text, sep.as_bytes(), 0).unwrap() + sep.len();
    let h1 = find(text, b"\r\n\r\n", p1).unwrap() + 4;
    let e1 = find(text, format!("\r\n--{boundary}").as_bytes(), h1).unwrap();
    let meta: Value = serde_json::from_slice(&text[h1..e1]).unwrap();
    let h2 = find(text, b"\r\n\r\n", e1 + 2).unwrap() + 4;
    let e2 = find(text, format!("\r\n--{boundary}--").as_bytes(), h2).unwrap();
    (meta, text[h2..e2].to_vec())
}

fn start() -> (Endpoints, Arc<Mutex<Mock>>) {
    let server = Server::http("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}",
        server.server_addr().to_ip().unwrap().port()
    );
    let mock = Arc::new(Mutex::new(Mock {
        min_token: 2,
        ..Default::default()
    }));
    let m = mock.clone();
    let b = base.clone();
    std::thread::spawn(move || {
        for mut rq in server.incoming_requests() {
            let mut body = Vec::new();
            rq.as_reader().read_to_end(&mut body).unwrap();
            let (status, data, headers) = handle(&b, &mut m.lock().unwrap(), &rq, body);
            let mut resp = Response::from_data(data).with_status_code(status);
            for (k, v) in headers {
                resp.add_header(Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap());
            }
            let _ = rq.respond(resp);
        }
    });
    let ep = Endpoints {
        auth: format!("{base}/auth"),
        token: format!("{base}/token"),
        userinfo: format!("{base}/userinfo"),
        api: format!("{base}/drive/v3"),
        upload: format!("{base}/upload/drive/v3"),
    };
    (ep, mock)
}

fn head(rq: &tiny_http::Request, name: &str) -> Option<String> {
    rq.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.to_string())
}

type Answer = (u16, Vec<u8>, Vec<(String, String)>);

fn handle(base: &str, m: &mut Mock, rq: &tiny_http::Request, body: Vec<u8>) -> Answer {
    let url = rq.url().to_string();
    let path = url.split('?').next().unwrap().to_string();
    let q = query(&url);
    let method = rq.method().to_string();
    let json_ok = |v: Value| (200, v.to_string().into_bytes(), Vec::new());
    let status = |s: u16| (s, Vec::new(), Vec::new());

    if path == "/token" {
        let form = query(&format!("?{}", String::from_utf8_lossy(&body)));
        assert_eq!(form["client_id"], "cid");
        assert_eq!(form["client_secret"], "secret");
        return match form["grant_type"].as_str() {
            "authorization_code" => {
                assert_eq!(form["code"], "the-code");
                assert!(form["code_verifier"].len() >= 43);
                json_ok(
                    json!({ "access_token": "at-1", "refresh_token": "rt", "expires_in": 3600 }),
                )
            }
            "refresh_token" if form["refresh_token"] == "rt" => {
                m.tokens += 1;
                json_ok(json!({ "access_token": format!("at-{}", m.tokens), "expires_in": 3600 }))
            }
            _ => (400, br#"{"error":"invalid_grant"}"#.to_vec(), Vec::new()),
        };
    }
    let auth = head(rq, "Authorization").unwrap_or_default();
    if path == "/userinfo" {
        assert_eq!(auth, "Bearer at-1");
        return json_ok(json!({ "email": "me@example.com" }));
    }
    if let Some(sid) = path.strip_prefix("/session/") {
        // a resumable session's upload: no token needed, the session is the secret
        let (id, meta) = m.sessions.remove(sid).unwrap();
        m.resumable += 1;
        let id = match id {
            Some(id) => {
                let o = m.objs.get_mut(&id).unwrap();
                o.data = body;
                o.version += 1;
                set_props(o, &meta);
                id
            }
            None => m.create(&meta, body, false),
        };
        return json_ok(json!({ "id": id }));
    }
    let n: u64 = auth
        .strip_prefix("Bearer at-")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    if n < m.min_token {
        return status(401);
    }
    if let Some(rest) = path.strip_prefix("/upload/drive/v3/files") {
        if m.full {
            return (
                403,
                br#"{"error":{"errors":[{"reason":"storageQuotaExceeded"}]}}"#.to_vec(),
                Vec::new(),
            );
        }
        let id = rest.strip_prefix('/').map(String::from);
        if q["uploadType"] == "resumable" {
            let sid = format!("s{}", m.next + 1000 + m.sessions.len() as u64);
            m.sessions
                .insert(sid.clone(), (id, serde_json::from_slice(&body).unwrap()));
            return (
                200,
                Vec::new(),
                vec![("Location".into(), format!("{base}/session/{sid}"))],
            );
        }
        let (meta, data) = multipart(&head(rq, "Content-Type").unwrap(), &body);
        let id = match id {
            Some(id) => {
                let Some(o) = m.objs.get_mut(&id) else {
                    return status(404);
                };
                o.data = data;
                o.version += 1;
                set_props(o, &meta);
                id
            }
            None => m.create(&meta, data, false),
        };
        return json_ok(json!({ "id": id }));
    }
    let Some(rest) = path.strip_prefix("/drive/v3/files") else {
        return status(404);
    };
    let parts: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    match (method.as_str(), parts.as_slice()) {
        ("GET", []) => {
            // only the forms carry-storage sends: '<id>' in parents and trashed=false [and name='<n>']
            let qq = &q["q"];
            let parent = qq.split('\'').nth(1).unwrap().to_string();
            let name = qq.split(" and name='").nth(1).map(|n| {
                n.strip_suffix('\'')
                    .unwrap()
                    .replace("\\'", "'")
                    .replace("\\\\", "\\")
            });
            let mut files: Vec<(&String, &Obj)> = m
                .objs
                .iter()
                .filter(|(_, o)| o.parent == parent && name.as_ref().is_none_or(|n| *n == o.name))
                .collect();
            files.sort_by_key(|(_, o)| o.created);
            let files: Vec<Value> = files
                .into_iter()
                .map(|(id, o)| {
                    json!({
                        "id": id, "name": o.name,
                        "mimeType": if o.folder { "application/vnd.google-apps.folder" } else { "application/octet-stream" },
                        "size": if o.folder { Value::Null } else { Value::String(o.data.len().to_string()) }
                    })
                })
                .collect();
            json_ok(json!({ "files": files }))
        }
        ("POST", []) => {
            let meta: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(meta["mimeType"], "application/vnd.google-apps.folder");
            let id = m.create(&meta, Vec::new(), true);
            json_ok(json!({ "id": id }))
        }
        ("GET", [id]) => {
            let Some(o) = m.objs.get(*id) else {
                return status(404);
            };
            if q.get("alt").map(String::as_str) == Some("media") {
                (200, o.data.clone(), Vec::new())
            } else {
                json_ok(
                    json!({ "version": o.version.to_string(), "trashed": false, "appProperties": o.props }),
                )
            }
        }
        ("PATCH", [id]) => {
            let meta: Value = serde_json::from_slice(&body).unwrap();
            let Some(o) = m.objs.get_mut(*id) else {
                return status(404);
            };
            assert_eq!(q["removeParents"], o.parent);
            o.parent = q["addParents"].clone();
            o.name = meta["name"].as_str().unwrap().into();
            json_ok(json!({ "id": id }))
        }
        ("POST", [id, "copy"]) => {
            let meta: Value = serde_json::from_slice(&body).unwrap();
            let Some(o) = m.objs.get(*id).cloned() else {
                return status(404);
            };
            let new = m.create(&meta, o.data, false);
            m.objs.get_mut(&new).unwrap().props = o.props;
            json_ok(json!({ "id": new }))
        }
        ("DELETE", [id]) => {
            if !m.objs.contains_key(*id) {
                return status(404);
            }
            m.remove(id);
            status(204)
        }
        _ => status(405),
    }
}

fn client() -> OAuthClient {
    OAuthClient {
        client_id: "cid".into(),
        client_secret: "secret".into(),
    }
}

fn account() -> DriveAccount {
    DriveAccount {
        refresh_token: "rt".into(),
        email: "me@example.com".into(),
    }
}

#[test]
fn sign_in_with_loopback_and_pkce() {
    let (ep, _m) = start();
    let a = drive::sign_in(
        &client(),
        &ep,
        &|url| {
            let q = query(url);
            assert_eq!(q["code_challenge_method"], "S256");
            assert!(q["scope"].contains("drive.file"));
            let redirect = q["redirect_uri"].clone();
            assert!(redirect.starts_with("http://127.0.0.1:"));
            let state = q["state"].clone();
            std::thread::spawn(move || {
                // the browser first asks for something else, then comes back with the code
                let _ = ureq::get(format!("{redirect}/favicon.ico")).call();
                let page = ureq::get(format!("{redirect}/?state={state}&code=the-code&scope=x"))
                    .call()
                    .unwrap()
                    .into_body()
                    .read_to_string()
                    .unwrap();
                assert!(page.contains("You can close this page."));
            });
            Ok(())
        },
        &|| false,
    )
    .unwrap();
    assert_eq!(a, account());
}

#[test]
fn a_refused_sign_in_is_cancelled() {
    let (ep, _m) = start();
    let e = drive::sign_in(
        &client(),
        &ep,
        &|url| {
            let q = query(url);
            let redirect = q["redirect_uri"].clone();
            std::thread::spawn(move || {
                let _ = ureq::get(format!("{redirect}/?error=access_denied")).call();
            });
            Ok(())
        },
        &|| false,
    )
    .unwrap_err();
    assert_eq!(e.code, Code::Cancelled);
}

#[test]
fn two_devices_through_drive() {
    let (ep, m) = start();
    let a = Drive::new(client(), ep.clone(), &account());
    let b = Drive::new(client(), ep, &account());
    common::two_devices(&a, &b);
    common::encrypted(&a, &b, true);
    // one Carry folder at the root, made by the app
    let mock = m.lock().unwrap();
    let roots: Vec<_> = mock.objs.values().filter(|o| o.parent == "root").collect();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].name, "Carry");
    assert!(roots[0].folder);
    // the first token was refused (expired): the client refreshed and went on
    assert!(mock.tokens >= 2);
}

#[test]
fn big_files_go_through_a_resumable_session() {
    let (ep, m) = start();
    let d = Drive::new(client(), ep, &account());
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("big.bin");
    let data: Vec<u8> = (0..6 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    d.upload("syncs/x/files/big.bin", &src, Some("SHA256:aa"))
        .unwrap();
    assert_eq!(
        d.mark("syncs/x/files/big.bin").unwrap().as_deref(),
        Some("SHA256:aa")
    );
    // limited to 4 MB/s: 6 MB takes more than a second (one second's burst, then the rest)
    carry_core::throttle::set_limit(4 << 20);
    let t = std::time::Instant::now();
    d.upload("syncs/x/files/big.bin", &src, None).unwrap();
    assert!(t.elapsed() >= std::time::Duration::from_millis(400));
    carry_core::throttle::set_limit(0);
    assert_eq!(
        d.mark("syncs/x/files/big.bin").unwrap(),
        None,
        "a new upload drops the old mark"
    );
    assert_eq!(m.lock().unwrap().resumable, 2);
    let mut back = Vec::new();
    assert!(d.download("syncs/x/files/big.bin", &mut back).unwrap());
    assert_eq!(back.len(), data.len());
    assert!(back == data);
    assert_eq!(
        d.list("syncs").unwrap(),
        vec![("syncs/x/files/big.bin".to_string(), data.len() as u64)]
    );
}

#[test]
fn drive_errors_are_worded_for_people() {
    let (ep, m) = start();
    let mut gone = account();
    gone.refresh_token = "revoked".into();
    let e = Drive::new(client(), ep.clone(), &gone)
        .get("carry.json")
        .unwrap_err();
    assert_eq!(
        (e.code, e.message.as_str()),
        (
            Code::Auth,
            "Google Drive refused the sign-in. Connect again."
        )
    );

    let d = Drive::new(client(), ep, &account());
    m.lock().unwrap().full = true;
    let e = d.put_if("carry.json", b"{}", None).unwrap_err();
    assert_eq!(
        (e.code, e.message.as_str()),
        (Code::Space, "No space left on Google Drive.")
    );
}
