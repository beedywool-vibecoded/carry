//! The Unix socket (docs/bridge.md): one JSON object per line. Requests carry an id and get one
//! answer; events go to every connected client.

use crate::daemon::{Daemon, Events};
use crate::desktop::Note;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
pub struct Clients {
    list: Mutex<Vec<(u64, Arc<Mutex<UnixStream>>)>>,
    next: Mutex<u64>,
}

impl Clients {
    fn add(&self, s: Arc<Mutex<UnixStream>>) -> u64 {
        let mut n = self.next.lock().unwrap();
        *n += 1;
        self.list.lock().unwrap().push((*n, s));
        *n
    }
    fn remove(&self, id: u64) {
        self.list.lock().unwrap().retain(|c| c.0 != id);
    }
}

fn send(s: &Mutex<UnixStream>, v: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(v).expect("serializable");
    line.push(b'\n');
    s.lock().unwrap().write_all(&line)
}

impl Events for Clients {
    fn emit(&self, event: &str, data: Value) {
        let msg = json!({ "event": event, "data": data });
        let clients: Vec<_> = self.list.lock().unwrap().clone();
        for (id, s) in clients {
            if send(&s, &msg).is_err() {
                self.remove(id);
            }
        }
    }
    fn has_clients(&self) -> bool {
        !self.list.lock().unwrap().is_empty()
    }
    fn notify(&self, note: Note) {
        // a D-Bus call can wait up to 3 s for a busy notification server: not on the run's thread
        std::thread::spawn(move || crate::desktop::show(&note));
    }
}

pub fn serve(listener: UnixListener, daemon: Arc<Daemon>, clients: Arc<Clients>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let daemon = daemon.clone();
        let clients = clients.clone();
        std::thread::spawn(move || client(stream, daemon, clients));
    }
}

fn client(stream: UnixStream, daemon: Arc<Daemon>, clients: Arc<Clients>) {
    // a stuck app must not block events to the others for long
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let writer = Arc::new(Mutex::new(writer));
    let id = clients.add(writer.clone());
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let daemon = daemon.clone();
        let writer = writer.clone();
        // each call on its own thread: a long syncNow doesn't hold up status
        std::thread::spawn(move || {
            let method = req["method"].as_str().unwrap_or("");
            let args = if req["args"].is_object() {
                req["args"].clone()
            } else {
                json!({})
            };
            let answer = match daemon.handle(method, &args) {
                Ok(result) => json!({ "id": req["id"], "ok": true, "result": result }),
                Err(e) => json!({ "id": req["id"], "ok": false, "error": e }),
            };
            let _ = send(&writer, &answer);
        });
    }
    clients.remove(id);
}
