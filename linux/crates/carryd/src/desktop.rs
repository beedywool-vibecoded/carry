//! carryd and the desktop, over D-Bus (libdbus, blocking: no async runtime, no extra process).
//! - Catch-up triggers (docs/sync.md): logind's `PrepareForSleep(false)` (back from sleep, the
//!   Steam Deck's usual way back), NetworkManager's `StateChanged` to connected and a change of
//!   its `PrimaryConnection` (another network, not only coming back), on the system bus, from one thread blocked in libdbus. Without a system bus or NetworkManager: no trigger,
//!   the 5-minute check still catches up.
//! - Notifications: `org.freedesktop.Notifications` on the session bus, one short connection per
//!   notification. No notification server (Game Mode): silently nothing.

use crate::daemon::{Msg, Why};
use dbus::arg::PropMap;
use dbus::blocking::Connection;
use dbus::message::MatchRule;
use std::sync::Mutex;
use std::sync::mpsc::Sender;
use std::time::Duration;

/// NetworkManager's NM_STATE_CONNECTED_GLOBAL: the internet is reachable.
const NM_CONNECTED_GLOBAL: u32 = 70;

pub fn watch_system(tx: Sender<Msg>) {
    let spawned = std::thread::Builder::new()
        .name("dbus".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let Ok(conn) = Connection::new_system() else {
                return;
            };
            let wake = tx.clone();
            let sleep_rule =
                MatchRule::new_signal("org.freedesktop.login1.Manager", "PrepareForSleep");
            let ok_sleep = conn
                .add_match(sleep_rule, move |(going,): (bool,), _, _| {
                    if !going {
                        let _ = wake.send(Msg::CatchUp(Why::Wake));
                    }
                    true
                })
                .is_ok();
            let net = tx.clone();
            let mut nm_rule =
                MatchRule::new_signal("org.freedesktop.NetworkManager", "StateChanged");
            nm_rule.path = Some("/org/freedesktop/NetworkManager".into());
            let ok_net = conn
                .add_match(nm_rule, move |(state,): (u32,), _, _| {
                    if state == NM_CONNECTED_GLOBAL {
                        let _ = net.send(Msg::CatchUp(Why::Network));
                    }
                    true
                })
                .is_ok();
            let switched = tx;
            let mut props_rule =
                MatchRule::new_signal("org.freedesktop.DBus.Properties", "PropertiesChanged");
            props_rule.path = Some("/org/freedesktop/NetworkManager".into());
            let ok_switch = conn
                .add_match(
                    props_rule,
                    move |(iface, changed): (String, PropMap), _, _| {
                        if iface == "org.freedesktop.NetworkManager"
                            && primary_connection(&changed).is_some_and(|p| p != "/")
                        {
                            let _ = switched.send(Msg::CatchUp(Why::Network));
                        }
                        true
                    },
                )
                .is_ok();
            if !(ok_sleep || ok_net || ok_switch) {
                return;
            }
            // blocked in libdbus's poll until a signal comes: no wake-ups while idle
            while conn.process(Duration::from_secs(24 * 3600)).is_ok() {}
        });
    if let Err(e) = spawned {
        eprintln!("carryd: can't listen for wake-ups: {e}");
    }
}

/// The new primary connection's object path, when this change has one ("/" = none).
fn primary_connection(changed: &PropMap) -> Option<String> {
    use dbus::arg::RefArg;
    let v = changed.get("PrimaryConnection")?;
    v.0.as_str().map(String::from)
}

/// What carryd tells the person outside the app (the same texts as Android's).
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    /// A background run failed for another reason than no network.
    Failed(String),
    /// This device's copy lost a conflict and is kept as a version (sync name).
    Conflict(String),
    /// A background run brought files in and the person asked to know (docs/options.md §4):
    /// the whole line, "Saves: 3 new files from Steam Deck."
    New(String),
    /// A background run worked: the failure notification goes away.
    Clear,
}

/// "<name>: 3 new files from Steam Deck." (one sender) or "…from your other devices."
pub fn new_files_text(name: &str, count: usize, from: Option<&str>) -> String {
    let files = if count == 1 {
        "1 new file".to_string()
    } else {
        format!("{count} new files")
    };
    match from {
        Some(device) => format!("{name}: {files} from {device}."),
        None => format!("{name}: {files} from your other devices."),
    }
}

/// The id of the shown failure notification, so the next one replaces it.
static FAILED_ID: Mutex<u32> = Mutex::new(0);

fn session() -> Option<Connection> {
    Connection::new_session().ok()
}

fn notify(conn: &Connection, replaces: u32, summary: &str, body: &str) -> Option<u32> {
    notify_with(conn, replaces, summary, body, PropMap::new())
}

fn notify_with(
    conn: &Connection,
    replaces: u32,
    summary: &str,
    body: &str,
    hints: PropMap,
) -> Option<u32> {
    let proxy = conn.with_proxy(
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        Duration::from_secs(3),
    );
    let (id,): (u32,) = proxy
        .method_call(
            "org.freedesktop.Notifications",
            "Notify",
            (
                "Carry",
                replaces,
                "casa.mignon.carry",
                summary,
                body,
                Vec::<String>::new(),
                hints,
                -1i32,
            ),
        )
        .ok()?;
    Some(id)
}

pub fn show(note: &Note) {
    let mut failed = FAILED_ID.lock().unwrap();
    match note {
        Note::Clear => {
            if *failed == 0 {
                return;
            }
            if let Some(conn) = session() {
                let proxy = conn.with_proxy(
                    "org.freedesktop.Notifications",
                    "/org/freedesktop/Notifications",
                    Duration::from_secs(3),
                );
                let _: Result<(), _> = proxy.method_call(
                    "org.freedesktop.Notifications",
                    "CloseNotification",
                    (*failed,),
                );
            }
            *failed = 0;
        }
        Note::Failed(message) => {
            if let Some(id) =
                session().and_then(|c| notify(&c, *failed, "Carry couldn't sync", message))
            {
                *failed = id;
            }
        }
        Note::Conflict(name) => {
            if let Some(c) = session() {
                notify(
                    &c,
                    0,
                    "Carry kept both copies",
                    &format!(
                        "{name}: the newer copy is in the folder. The other is in its versions."
                    ),
                );
            }
        }
        Note::New(text) => {
            if let Some(c) = session() {
                // quiet: low urgency (the spec's 0)
                let mut hints = PropMap::new();
                hints.insert("urgency".into(), dbus::arg::Variant(Box::new(0u8)));
                notify_with(&c, 0, "New files", text, hints);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        assert_eq!(
            new_files_text("Saves", 3, Some("Steam Deck")),
            "Saves: 3 new files from Steam Deck."
        );
        assert_eq!(
            new_files_text("Saves", 1, None),
            "Saves: 1 new file from your other devices."
        );
        let mut m = PropMap::new();
        assert_eq!(primary_connection(&m), None);
        m.insert(
            "PrimaryConnection".into(),
            dbus::arg::Variant(Box::new(dbus::Path::from(
                "/org/freedesktop/NetworkManager/ActiveConnection/3",
            ))),
        );
        assert_eq!(
            primary_connection(&m).as_deref(),
            Some("/org/freedesktop/NetworkManager/ActiveConnection/3")
        );
    }
}
