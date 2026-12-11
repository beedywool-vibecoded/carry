//! Google Drive, REST v3, scope `drive.file`: Carry only sees the `Carry` folder it created.
//! Sign-in is the desktop "installed app" flow: a loopback redirect to 127.0.0.1 on a random port,
//! with PKCE. The refresh token is kept on the device (carryd writes it 0600).

use crate::http::{
    Agent, Body, Response, SendBody, agent, encode, form, header, random_token, read_body,
    read_json, unreachable,
};
use base64::Engine;
use carry_core::model::StorageKind;
use carry_core::storage::Storage;
use carry_core::throttle::Limited;
use carry_core::{Code, Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const LABEL: &str = "Google Drive";
const FOLDER: &str = "application/vnd.google-apps.folder";
const SCOPES: &str = "https://www.googleapis.com/auth/drive.file openid email";
/// Bigger files go through a resumable upload session instead of one multipart request.
const SIMPLE_MAX: u64 = 5 * 1024 * 1024;
const SIGN_IN_MAX: Duration = Duration::from_secs(600);

/// The Google Cloud "Desktop app" OAuth client this build uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthClient {
    pub client_id: String,
    pub client_secret: String,
}

/// Google's addresses; tests point them at a local server.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub auth: String,
    pub token: String,
    pub userinfo: String,
    pub api: String,
    pub upload: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            auth: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            userinfo: "https://openidconnect.googleapis.com/v1/userinfo".into(),
            api: "https://www.googleapis.com/drive/v3".into(),
            upload: "https://www.googleapis.com/upload/drive/v3".into(),
        }
    }
}

/// What Carry keeps to talk to Drive (in a 0600 file on the device).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveAccount {
    pub refresh_token: String,
    pub email: String,
}

fn refused() -> Error {
    Error::new(
        Code::Auth,
        "Google Drive refused the sign-in. Connect again.",
    )
}

fn confused() -> Error {
    Error::io("Google Drive answered something Carry doesn't understand.")
}

/// The sign-in: opens Google's page (`open`), waits for the redirect on 127.0.0.1, then trades
/// the code for tokens. `cancelled` after 10 minutes, a refusal, or when `cancelled()` says so.
pub fn sign_in(
    client: &OAuthClient,
    ep: &Endpoints,
    open: &dyn Fn(&str) -> Result<()>,
    cancelled: &dyn Fn() -> bool,
) -> Result<DriveAccount> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| Error::io(format!("Can't start the sign-in: {e}.")))?;
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let redirect = format!("http://127.0.0.1:{port}");
    let verifier = random_token(48);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let state = random_token(16);
    let url = format!(
        "{}?{}",
        ep.auth,
        form(&[
            ("client_id", &client.client_id),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &state),
            ("access_type", "offline"),
            // a refresh token every time, also when this account allowed Carry before
            ("prompt", "consent"),
        ])
    );
    open(&url)?;
    let code = wait_for_code(&listener, &state, cancelled)?;
    let ag = agent();
    let mut resp = ag
        .post(&ep.token)
        .content_type("application/x-www-form-urlencoded")
        .send(form(&[
            ("code", &code),
            ("client_id", &client.client_id),
            ("client_secret", &client.client_secret),
            ("redirect_uri", &redirect),
            ("grant_type", "authorization_code"),
            ("code_verifier", &verifier),
        ]))
        .map_err(|e| unreachable(LABEL, &e))?;
    if !resp.status().is_success() {
        eprintln!("carry: Google token exchange answered {}", resp.status());
        return Err(refused());
    }
    let v = read_json(&mut resp, LABEL)?;
    let (Some(refresh), Some(access)) = (v["refresh_token"].as_str(), v["access_token"].as_str())
    else {
        return Err(confused());
    };
    let mut resp = ag
        .get(&ep.userinfo)
        .header("Authorization", format!("Bearer {access}"))
        .call()
        .map_err(|e| unreachable(LABEL, &e))?;
    let email = if resp.status().is_success() {
        read_json(&mut resp, LABEL)?["email"]
            .as_str()
            .unwrap_or("")
            .to_string()
    } else {
        String::new()
    };
    Ok(DriveAccount {
        refresh_token: refresh.to_string(),
        email,
    })
}

/// Waits for the browser's redirect; answers it with a page the person can close.
fn wait_for_code(
    listener: &TcpListener,
    state: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<String> {
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::io(format!("Can't start the sign-in: {e}.")))?;
    let start = Instant::now();
    loop {
        if start.elapsed() > SIGN_IN_MAX || cancelled() {
            return Err(Error::cancelled("The sign-in was cancelled."));
        }
        let mut stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                // only while a sign-in page is open: a short sleep, not an idle cost
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            Err(e) => return Err(Error::io(format!("The sign-in failed: {e}."))),
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut line = String::new();
        if BufReader::new(&stream).read_line(&mut line).is_err() {
            continue;
        }
        let target = line.split_whitespace().nth(1).unwrap_or("");
        let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params: HashMap<String, String> = query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (k.to_string(), crate::http::decode(&v.replace('+', " "))))
            .collect();
        let (title, outcome) = if let Some(code) = params.get("code") {
            if params.get("state").map(String::as_str) != Some(state) {
                ("Carry couldn't connect. Try again.", Some(Err(refused())))
            } else {
                (
                    "Carry is connected to Google Drive. You can close this page.",
                    Some(Ok(code.clone())),
                )
            }
        } else if params.contains_key("error") {
            (
                "The sign-in was cancelled. You can close this page.",
                Some(Err(Error::cancelled("The sign-in was cancelled."))),
            )
        } else {
            // the browser asking for /favicon.ico or the like
            ("", None)
        };
        let page = format!(
            "<!doctype html><meta charset=utf-8><title>Carry</title><body style=\"font:18px sans-serif;margin:3em\"><p>{title}</p>"
        );
        let status = if outcome.is_some() {
            "200 OK"
        } else {
            "404 Not Found"
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        if let Some(o) = outcome {
            return o;
        }
    }
}

/// A Drive file as Carry needs it.
#[derive(Debug, Clone)]
struct Meta {
    id: String,
    folder: bool,
}

pub struct Drive {
    agent: Agent,
    client: OAuthClient,
    ep: Endpoints,
    refresh: String,
    access: Mutex<Option<(String, Instant)>>,
    /// path (from `Carry/`, "" = the Carry folder) → id
    ids: Mutex<HashMap<String, Meta>>,
}

fn esc(name: &str) -> String {
    name.replace('\\', "\\\\").replace('\'', "\\'")
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Builds one try of a request, given the agent and the `Authorization` header.
type MakeRequest<'a> =
    dyn Fn(&Agent, &str) -> std::result::Result<Response<Body>, ureq::Error> + 'a;

enum Up<'a> {
    Bytes(&'a [u8]),
    /// a file from the disk, with its mark (kept in appProperties)
    File(&'a Path, Option<&'a str>),
}

/// The appProperties key of a file's mark (`Storage::mark`).
const MARK: &str = "carryMark";

impl Drive {
    pub fn new(client: OAuthClient, ep: Endpoints, account: &DriveAccount) -> Self {
        Drive {
            agent: agent(),
            client,
            ep,
            refresh: account.refresh_token.clone(),
            access: Mutex::new(None),
            ids: Mutex::new(HashMap::new()),
        }
    }

    fn token(&self, fresh: bool) -> Result<String> {
        let mut access = self.access.lock().unwrap();
        if !fresh
            && let Some((t, until)) = access.as_ref()
            && Instant::now() < *until
        {
            return Ok(t.clone());
        }
        let mut resp = self
            .agent
            .post(&self.ep.token)
            .content_type("application/x-www-form-urlencoded")
            .send(form(&[
                ("client_id", &self.client.client_id),
                ("client_secret", &self.client.client_secret),
                ("refresh_token", &self.refresh),
                ("grant_type", "refresh_token"),
            ]))
            .map_err(|e| unreachable(LABEL, &e))?;
        if matches!(resp.status().as_u16(), 400 | 401) {
            return Err(refused());
        }
        check(&mut resp)?;
        let v = read_json(&mut resp, LABEL)?;
        let t = v["access_token"].as_str().ok_or_else(confused)?.to_string();
        let life = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60);
        *access = Some((t.clone(), Instant::now() + Duration::from_secs(life)));
        Ok(t)
    }

    /// Sends a request built by `make` (called again for each try) with a fresh token after a 401,
    /// and waits a little after a 429 or a 5xx.
    fn call(&self, make: &MakeRequest<'_>) -> Result<Response<Body>> {
        let mut fresh = false;
        let mut wait = Duration::from_millis(500);
        for _ in 0..5 {
            let token = self.token(fresh)?;
            let auth = format!("Bearer {token}");
            let mut resp = make(&self.agent, &auth).map_err(|e| unreachable(LABEL, &e))?;
            let code = resp.status().as_u16();
            if code == 401 && !fresh {
                fresh = true;
                continue;
            }
            let limited = code == 429
                || code >= 500
                || (code == 403 && {
                    let body = String::from_utf8_lossy(&read_body(&mut resp, LABEL)?).into_owned();
                    if body.contains("storageQuotaExceeded") {
                        return Err(Error::new(Code::Space, "No space left on Google Drive."));
                    }
                    body.contains("ateLimitExceeded")
                });
            if limited {
                std::thread::sleep(wait);
                wait *= 2;
                continue;
            }
            return Ok(resp);
        }
        Err(Error::io("Google Drive is busy. Try again later."))
    }

    fn get_json(&self, url: &str) -> Result<Option<Value>> {
        let mut resp = self.call(&|a, auth| a.get(url).header("Authorization", auth).call())?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        check(&mut resp)?;
        read_json(&mut resp, LABEL).map(Some)
    }

    /// Children of a folder, with an optional exact name, oldest first (two devices may create the
    /// same folder at once: everyone then uses the oldest).
    fn children(&self, parent: &str, name: Option<&str>) -> Result<Vec<(String, Meta, u64)>> {
        let mut q = format!("'{}' in parents and trashed=false", esc(parent));
        if let Some(n) = name {
            q.push_str(&format!(" and name='{}'", esc(n)));
        }
        let mut out = Vec::new();
        let mut page = String::new();
        loop {
            let mut url = format!(
                "{}/files?q={}&fields={}&orderBy=createdTime&pageSize=1000&spaces=drive",
                self.ep.api,
                encode(&q),
                encode("nextPageToken,files(id,name,mimeType,size)")
            );
            if !page.is_empty() {
                url.push_str(&format!("&pageToken={}", encode(&page)));
            }
            let v = self.get_json(&url)?.ok_or_else(confused)?;
            for f in v["files"].as_array().into_iter().flatten() {
                let (Some(id), Some(n)) = (f["id"].as_str(), f["name"].as_str()) else {
                    continue;
                };
                let size = f["size"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
                out.push((
                    n.to_string(),
                    Meta {
                        id: id.to_string(),
                        folder: f["mimeType"] == FOLDER,
                    },
                    size,
                ));
            }
            match v["nextPageToken"].as_str() {
                Some(t) => page = t.to_string(),
                None => return Ok(out),
            }
        }
    }

    fn create_folder(&self, parent: &str, name: &str) -> Result<Meta> {
        let body = json!({ "name": name, "mimeType": FOLDER, "parents": [parent] }).to_string();
        let url = format!("{}/files?fields=id", self.ep.api);
        let mut resp = self.call(&|a, auth| {
            a.post(&url)
                .header("Authorization", auth)
                .content_type("application/json")
                .send(&body)
        })?;
        check(&mut resp)?;
        let v = read_json(&mut resp, LABEL)?;
        Ok(Meta {
            id: v["id"].as_str().ok_or_else(confused)?.to_string(),
            folder: true,
        })
    }

    /// The `Carry` folder at the root of the Drive, created the first time.
    fn root(&self, create: bool) -> Result<Option<Meta>> {
        if let Some(m) = self.ids.lock().unwrap().get("") {
            return Ok(Some(m.clone()));
        }
        let found = self
            .children("root", Some("Carry"))?
            .into_iter()
            .find(|c| c.1.folder)
            .map(|c| c.1);
        let m = match found {
            Some(m) => m,
            None if create => self.create_folder("root", "Carry")?,
            None => return Ok(None),
        };
        self.ids.lock().unwrap().insert(String::new(), m.clone());
        Ok(Some(m))
    }

    /// The file or folder at `path`, walking from the Carry folder; folders created on the way
    /// when `create` (the last part is a folder too then). Only folders' ids are cached: a file's
    /// id follows it when another device moves it into a version.
    fn resolve(&self, path: &str, create: bool) -> Result<Option<Meta>> {
        if let Some(m) = self.ids.lock().unwrap().get(path) {
            return Ok(Some(m.clone()));
        }
        let Some(mut cur) = self.root(create)? else {
            return Ok(None);
        };
        let mut prefix = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            if let Some(m) = self.ids.lock().unwrap().get(&prefix) {
                cur = m.clone();
                continue;
            }
            let found = self.children(&cur.id, Some(part))?.into_iter().next();
            cur = match found {
                Some((_, m, _)) => m,
                None if create => self.create_folder(&cur.id, part)?,
                None => return Ok(None),
            };
            if cur.folder {
                self.ids.lock().unwrap().insert(prefix.clone(), cur.clone());
            }
        }
        Ok(Some(cur))
    }

    fn forget(&self, path: &str) {
        let prefix = format!("{path}/");
        self.ids
            .lock()
            .unwrap()
            .retain(|k, _| k != path && !k.starts_with(&prefix));
    }

    /// Runs `f` on the file's id; once more with no cached folder if something was gone (another
    /// device deleted a folder Carry knew).
    fn with_file<T>(&self, path: &str, f: impl Fn(&str) -> Result<Option<T>>) -> Result<Option<T>> {
        for _ in 0..2 {
            if let Some(m) = self.resolve(path, false)?
                && let Some(v) = f(&m.id)?
            {
                return Ok(Some(v));
            }
            self.ids.lock().unwrap().clear();
        }
        Ok(None)
    }

    fn version(&self, id: &str) -> Result<Option<String>> {
        let url = format!("{}/files/{id}?fields=version,trashed", self.ep.api);
        Ok(self.get_json(&url)?.and_then(|v| {
            if v["trashed"] == true {
                None
            } else {
                v["version"].as_str().map(String::from)
            }
        }))
    }

    /// Writes content: a new file under `path`'s folder, or over the file `id`; once more with no
    /// cached folder if the folder was gone.
    fn write(&self, path: &str, id: Option<&str>, body: Up) -> Result<String> {
        match self.write_once(path, id, &body)? {
            Some(id) => Ok(id),
            None => {
                self.ids.lock().unwrap().clear();
                self.write_once(path, None, &body)?
                    .ok_or_else(|| Error::io("A folder is missing on Google Drive."))
            }
        }
    }

    fn write_once(&self, path: &str, id: Option<&str>, body: &Up) -> Result<Option<String>> {
        let size = match &body {
            Up::Bytes(b) => b.len() as u64,
            Up::File(p, _) => std::fs::metadata(p).map_err(|e| Error::local(p, &e))?.len(),
        };
        let (dir, name) = split(path);
        let parent = match id {
            Some(_) => None,
            None => Some(self.resolve(dir, true)?.ok_or_else(confused)?.id),
        };
        let mut meta = match &parent {
            Some(p) => json!({ "name": name, "parents": [p] }),
            None => json!({}),
        };
        if let Up::File(_, mark) = body {
            // null removes an older mark: the content changed
            meta["appProperties"] = json!({ MARK: mark });
        }
        let meta = meta.to_string();
        let target = match id {
            Some(id) => format!("{}/files/{id}", self.ep.upload),
            None => format!("{}/files", self.ep.upload),
        };
        let read_all = |b: &Up| -> Result<Vec<u8>> {
            match b {
                Up::Bytes(b) => Ok(b.to_vec()),
                Up::File(p, _) => std::fs::read(p).map_err(|e| Error::local(p, &e)),
            }
        };
        let mut resp = if size <= SIMPLE_MAX {
            let data = read_all(body)?;
            let boundary = format!("carry{}", carry_core::ids::random_id(16));
            let mut multipart = format!(
                "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .into_bytes();
            multipart.extend_from_slice(&data);
            multipart.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            let url = format!("{target}?uploadType=multipart&fields=id");
            let ctype = format!("multipart/related; boundary={boundary}");
            let throttled = matches!(body, Up::File(..));
            self.call(&|a, auth| {
                let r = a.request_builder(if id.is_some() { "PATCH" } else { "POST" }, &url);
                let r = r.header("Authorization", auth).content_type(&ctype);
                if throttled {
                    let mut reader = Limited(&multipart[..]);
                    r.header("Content-Length", multipart.len().to_string())
                        .send(SendBody::from_reader(&mut reader))
                } else {
                    r.send(&multipart[..])
                }
            })?
        } else {
            // a resumable session, sent in one piece: the file streams from the disk
            let url = format!("{target}?uploadType=resumable&fields=id");
            let mut start = self.call(&|a, auth| {
                a.request_builder(if id.is_some() { "PATCH" } else { "POST" }, &url)
                    .header("Authorization", auth)
                    .header("X-Upload-Content-Length", size.to_string())
                    .content_type("application/json; charset=UTF-8")
                    .send(&meta)
            })?;
            if start.status().as_u16() == 404 {
                return Ok(None);
            }
            check(&mut start)?;
            let session = header(&start, "location").ok_or_else(confused)?;
            let Up::File(src, _) = *body else {
                unreachable!("big writes are files")
            };
            self.call(&|a, _| {
                let file = std::fs::File::open(src).map_err(ureq::Error::Io)?;
                a.put(&session)
                    .header("Content-Length", size.to_string())
                    .send(SendBody::from_owned_reader(Limited(file)))
            })?
        };
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        check(&mut resp)?;
        let v = read_json(&mut resp, LABEL)?;
        Ok(Some(v["id"].as_str().ok_or_else(confused)?.to_string()))
    }

    fn delete_id(&self, id: &str) -> Result<()> {
        let url = format!("{}/files/{id}", self.ep.api);
        let mut resp = self.call(&|a, auth| a.delete(&url).header("Authorization", auth).call())?;
        if resp.status().as_u16() == 404 {
            return Ok(());
        }
        check(&mut resp)
    }

    /// Makes room for a target: Drive allows two files with the same name, Carry doesn't.
    fn clear(&self, path: &str) -> Result<()> {
        let (dir, name) = split(path);
        if let Some(parent) = self.resolve(dir, false)? {
            for (_, m, _) in self.children(&parent.id, Some(name))? {
                self.delete_id(&m.id)?;
            }
        }
        self.forget(path);
        Ok(())
    }
}

trait RequestBuilderExt {
    fn request_builder(
        &self,
        method: &str,
        url: &str,
    ) -> ureq::RequestBuilder<ureq::typestate::WithBody>;
}

impl RequestBuilderExt for Agent {
    fn request_builder(
        &self,
        method: &str,
        url: &str,
    ) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
        match method {
            "PATCH" => self.patch(url),
            "PUT" => self.put(url),
            _ => self.post(url),
        }
    }
}

fn check(resp: &mut Response<Body>) -> Result<()> {
    let code = resp.status().as_u16();
    match code {
        200..=299 => Ok(()),
        401 => Err(refused()),
        _ => {
            let body = read_body(resp, LABEL).unwrap_or_default();
            let body = String::from_utf8_lossy(&body);
            eprintln!("carry: Google Drive answered {code}: {body}");
            if body.contains("storageQuotaExceeded") {
                Err(Error::new(Code::Space, "No space left on Google Drive."))
            } else {
                Err(Error::io("Google Drive had a problem. Try again later."))
            }
        }
    }
}

impl Storage for Drive {
    fn kind(&self) -> StorageKind {
        StorageKind::Drive
    }

    fn get(&self, path: &str) -> Result<Option<(Vec<u8>, String)>> {
        self.with_file(path, |id| {
            // the version first: if the content changes in between, the older tag makes the
            // conditional write fail rather than overwrite
            let Some(version) = self.version(id)? else {
                return Ok(None);
            };
            let url = format!("{}/files/{id}?alt=media", self.ep.api);
            let mut resp =
                self.call(&|a, auth| a.get(&url).header("Authorization", auth).call())?;
            if resp.status().as_u16() == 404 {
                return Ok(None);
            }
            check(&mut resp)?;
            Ok(Some((read_body(&mut resp, LABEL)?, version)))
        })
    }

    fn version(&self, path: &str) -> Result<Option<String>> {
        self.with_file(path, |id| self.version(id))
    }

    fn put_if(&self, path: &str, data: &[u8], expected: Option<&str>) -> Result<bool> {
        let current = self.resolve(path, false)?;
        match (current, expected) {
            (None, None) => {
                let id = self.write(path, None, Up::Bytes(data))?;
                // another device may have created the same file at the same moment: the oldest wins
                let (dir, name) = split(path);
                let parent = self.resolve(dir, false)?.ok_or_else(confused)?;
                let same = self.children(&parent.id, Some(name))?;
                if same.first().is_some_and(|f| f.1.id != id) {
                    self.delete_id(&id)?;
                    return Ok(false);
                }
                Ok(true)
            }
            (Some(m), Some(tag)) => {
                // Drive has no conditional write: read the version right before (docs/sync.md)
                if self.version(&m.id)?.as_deref() != Some(tag) {
                    return Ok(false);
                }
                self.write(path, Some(&m.id), Up::Bytes(data))?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn upload(&self, path: &str, src: &Path, mark: Option<&str>) -> Result<()> {
        let id = self.resolve(path, false)?.map(|m| m.id);
        self.write(path, id.as_deref(), Up::File(src, mark))
            .map(|_| ())
    }

    fn mark(&self, path: &str) -> Result<Option<String>> {
        Ok(self
            .with_file(path, |id| {
                let url = format!("{}/files/{id}?fields=appProperties,trashed", self.ep.api);
                Ok(self.get_json(&url)?.map(|v| {
                    if v["trashed"] == true {
                        None
                    } else {
                        v["appProperties"][MARK].as_str().map(String::from)
                    }
                }))
            })?
            .flatten())
    }

    fn download(&self, path: &str, dst: &mut dyn Write) -> Result<bool> {
        let dst = Mutex::new(dst);
        let done = self.with_file(path, |id| {
            let url = format!("{}/files/{id}?alt=media", self.ep.api);
            let mut resp =
                self.call(&|a, auth| a.get(&url).header("Authorization", auth).call())?;
            if resp.status().as_u16() == 404 {
                return Ok(None);
            }
            check(&mut resp)?;
            let mut reader = resp.body_mut().as_reader();
            let mut dst = dst.lock().unwrap();
            std::io::copy(&mut reader, &mut Limited(&mut *dst)).map_err(|e| {
                eprintln!("carry: Google Drive download {path}: {e}");
                Error::new(Code::Offline, "Google Drive can't be reached.")
            })?;
            Ok(Some(()))
        })?;
        Ok(done.is_some())
    }

    fn rename(&self, from: &str, to: &str) -> Result<bool> {
        let (to_dir, to_name) = split(to);
        let (from_dir, _) = split(from);
        let done = self.with_file(from, |id| {
            let old_parent = self.resolve(from_dir, false)?.ok_or_else(confused)?.id;
            self.clear(to)?;
            let new_parent = self.resolve(to_dir, true)?.ok_or_else(confused)?.id;
            let url = format!(
                "{}/files/{id}?addParents={}&removeParents={}&fields=id",
                self.ep.api,
                encode(&new_parent),
                encode(&old_parent)
            );
            let body = json!({ "name": to_name }).to_string();
            let mut resp = self.call(&|a, auth| {
                a.patch(&url)
                    .header("Authorization", auth)
                    .content_type("application/json")
                    .send(&body)
            })?;
            if resp.status().as_u16() == 404 {
                return Ok(None);
            }
            check(&mut resp)?;
            Ok(Some(()))
        })?;
        Ok(done.is_some())
    }

    fn copy(&self, from: &str, to: &str) -> Result<bool> {
        let (to_dir, to_name) = split(to);
        let done = self.with_file(from, |id| {
            self.clear(to)?;
            let parent = self.resolve(to_dir, true)?.ok_or_else(confused)?.id;
            let url = format!("{}/files/{id}/copy?fields=id", self.ep.api);
            let body = json!({ "name": to_name, "parents": [parent] }).to_string();
            let mut resp = self.call(&|a, auth| {
                a.post(&url)
                    .header("Authorization", auth)
                    .content_type("application/json")
                    .send(&body)
            })?;
            if resp.status().as_u16() == 404 {
                return Ok(None);
            }
            check(&mut resp)?;
            Ok(Some(()))
        })?;
        Ok(done.is_some())
    }

    fn delete(&self, path: &str) -> Result<()> {
        self.forget(path);
        if let Some(m) = self.resolve(path, false)? {
            // deleting a folder deletes what's in it (all Carry's own files)
            self.delete_id(&m.id)?;
        }
        self.forget(path);
        Ok(())
    }

    fn list(&self, dir: &str) -> Result<Vec<(String, u64)>> {
        let Some(start) = self.resolve(dir, false)? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        let mut todo = vec![(dir.to_string(), start.id)];
        while let Some((path, id)) = todo.pop() {
            for (name, m, size) in self.children(&id, None)? {
                let p = if path.is_empty() {
                    name
                } else {
                    format!("{path}/{name}")
                };
                if m.folder {
                    todo.push((p, m.id));
                } else {
                    out.push((p, size));
                }
            }
        }
        out.sort();
        Ok(out)
    }
}
