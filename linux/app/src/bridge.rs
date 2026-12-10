//! The socket to carryd (docs/bridge.md): requests with an id, answers matched back to them,
//! events re-emitted to the window (`carry://status`, `carry://progress`) or handled (`open`).

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

type Pending = Arc<Mutex<HashMap<u64, Sender<Value>>>>;

pub struct Bridge {
    app: AppHandle,
    writer: Mutex<Option<UnixStream>>,
    pending: Pending,
    next: AtomicU64,
}

/// Same rule as carryd's (crates/carryd/src/paths.rs).
fn socket_path() -> PathBuf {
    if let Some(s) = std::env::var_os("CARRY_SOCKET") {
        return PathBuf::from(s);
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("carry-runtime"));
    runtime.join("carry").join("carryd.sock")
}

fn not_running() -> Value {
    json!({ "code": "io", "message": "Carry's service isn't running." })
}

impl Bridge {
    pub fn new(app: AppHandle) -> Self {
        Bridge {
            app,
            writer: Mutex::new(None),
            pending: Arc::new(Mutex::new(HashMap::new())),
            next: AtomicU64::new(1),
        }
    }

    /// Connected to carryd, starting it through systemd when its socket isn't there.
    pub fn ensure(&self) -> Result<(), Value> {
        let mut w = self.writer.lock().unwrap();
        if w.is_some() {
            return Ok(());
        }
        let path = socket_path();
        let stream = match UnixStream::connect(&path) {
            Ok(s) => s,
            Err(_) => {
                let _ = std::process::Command::new("systemctl")
                    .args(["--user", "start", "carryd"])
                    .status();
                let start = Instant::now();
                loop {
                    if let Ok(s) = UnixStream::connect(&path) {
                        break s;
                    }
                    if start.elapsed() > Duration::from_secs(5) {
                        return Err(not_running());
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        };
        let reader = stream.try_clone().map_err(|_| not_running())?;
        *w = Some(stream);
        let app = self.app.clone();
        let pending = self.pending.clone();
        std::thread::spawn(move || read_loop(reader, app, pending));
        Ok(())
    }

    /// One call to carryd; blocks until it answers (a sign-in can take minutes).
    pub fn call(&self, method: &str, args: Value) -> Result<Value, Value> {
        for attempt in 0..2 {
            self.ensure()?;
            let id = self.next.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = channel();
            self.pending.lock().unwrap().insert(id, tx);
            let mut line = serde_json::to_vec(&json!({ "id": id, "method": method, "args": args }))
                .expect("serializable");
            line.push(b'\n');
            let sent = {
                let mut w = self.writer.lock().unwrap();
                match w.as_mut() {
                    Some(s) => s.write_all(&line).is_ok(),
                    None => false,
                }
            };
            if !sent {
                // carryd restarted: connect again once
                self.pending.lock().unwrap().remove(&id);
                *self.writer.lock().unwrap() = None;
                if attempt == 0 {
                    continue;
                }
                return Err(not_running());
            }
            let answer = rx.recv().map_err(|_| {
                *self.writer.lock().unwrap() = None;
                not_running()
            })?;
            return if answer["ok"] == true {
                Ok(answer["result"].clone())
            } else {
                Err(answer["error"].clone())
            };
        }
        Err(not_running())
    }
}

fn read_loop(stream: UnixStream, app: AppHandle, pending: Pending) {
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(event) = msg["event"].as_str() {
            match event {
                "status" | "progress" => {
                    let _ = app.emit(&format!("carry://{event}"), msg["data"].clone());
                }
                "open" => {
                    if let Some(url) = msg["data"]["url"].as_str() {
                        let _ = app.opener().open_url(url, None::<&str>);
                    }
                }
                _ => {}
            }
        } else if let Some(id) = msg["id"].as_u64()
            && let Some(tx) = pending.lock().unwrap().remove(&id)
        {
            let _ = tx.send(msg);
        }
    }
    // carryd went away: every waiting call fails (their senders drop), the next one reconnects
    pending.lock().unwrap().clear();
    let bridge = app.state::<Arc<Bridge>>();
    *bridge.writer.lock().unwrap() = None;
}
