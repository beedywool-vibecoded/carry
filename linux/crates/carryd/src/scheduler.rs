//! When runs happen (docs/sync.md, "When a device syncs"). One thread, blocked on a channel until
//! the next deadline: no polling. `change` watches the folders with inotify (a run 10 s after the
//! last change, also at start and every 6 hours); `schedule` runs every `every` minutes; `manual`
//! waits for Sync now.

use crate::config::When;
use crate::daemon::{Daemon, Msg};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

const DEBOUNCE: Duration = Duration::from_secs(10);
/// A folder that never stops changing still gets a run this long after its first change.
const DEBOUNCE_MAX: Duration = Duration::from_secs(60);
const CHANGE_PERIOD: Duration = Duration::from_secs(6 * 3600);
const AT_START: Duration = Duration::from_secs(5);

fn watch(folders: &[String], tx: Sender<Msg>) -> Option<RecommendedWatcher> {
    let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        if !matches!(
            ev.kind,
            EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
        ) {
            return;
        }
        // Carry's own temporary files say nothing new
        let ours = ev.paths.iter().all(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".carry-"))
        });
        if !ours {
            let _ = tx.send(Msg::Changed);
        }
    })
    .map_err(|e| eprintln!("carryd: can't watch folders: {e}"))
    .ok()?;
    for f in folders {
        if let Err(e) = w.watch(std::path::Path::new(f), RecursiveMode::Recursive) {
            eprintln!("carryd: can't watch {f}: {e}");
        }
    }
    Some(w)
}

pub fn run(daemon: Arc<Daemon>, tx: Sender<Msg>, rx: Receiver<Msg>) {
    let mut watcher: Option<RecommendedWatcher> = None;
    let mut when = When::Manual;
    let mut periodic: Option<Instant> = None;
    let mut pending: Option<Instant> = None;
    let mut first_change: Option<Instant> = None;
    let mut only: Option<Option<String>> = None;

    let configure = |watcher: &mut Option<RecommendedWatcher>,
                     when: &mut When,
                     periodic: &mut Option<Instant>| {
        let s = daemon.settings();
        let folders = daemon.folders();
        *watcher = None;
        *when = s.when;
        *periodic = match s.when {
            _ if folders.is_empty() => None,
            When::Change => {
                *watcher = watch(&folders, tx.clone());
                Some(Instant::now() + CHANGE_PERIOD)
            }
            When::Schedule => {
                Some(Instant::now() + Duration::from_secs(u64::from(s.every.max(1)) * 60))
            }
            When::Manual => None,
        };
    };
    configure(&mut watcher, &mut when, &mut periodic);
    if when == When::Change && periodic.is_some() {
        pending = Some(Instant::now() + AT_START);
    }

    loop {
        let deadline = [pending, periodic].into_iter().flatten().min();
        let msg = match deadline {
            Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match msg {
            Ok(Msg::Changed) => {
                if when == When::Change {
                    let now = Instant::now();
                    let first = *first_change.get_or_insert(now);
                    pending = Some((now + DEBOUNCE).min(first + DEBOUNCE_MAX));
                    only = Some(None);
                }
            }
            Ok(Msg::Reconfigure) => configure(&mut watcher, &mut when, &mut periodic),
            Ok(Msg::Run(id)) => {
                // a new or moved sync, a new storage: soon, whatever `when` says
                pending = Some(Instant::now() + Duration::from_millis(300));
                only = match (only.take(), id) {
                    (Some(Some(a)), Some(b)) if a == b => Some(Some(a)),
                    (None, id) => Some(id),
                    _ => Some(None),
                };
            }
            Err(RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                let periodic_due = periodic.is_some_and(|p| p <= now);
                let which = if periodic_due {
                    None
                } else {
                    only.take().flatten()
                };
                pending = None;
                first_change = None;
                only = None;
                let _ = daemon.run_all(which.as_deref());
                if periodic_due || periodic.is_some() {
                    let s = daemon.settings();
                    periodic = match s.when {
                        When::Change => Some(Instant::now() + CHANGE_PERIOD),
                        When::Schedule => Some(
                            Instant::now() + Duration::from_secs(u64::from(s.every.max(1)) * 60),
                        ),
                        When::Manual => None,
                    };
                    if daemon.folders().is_empty() {
                        periodic = None;
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}
