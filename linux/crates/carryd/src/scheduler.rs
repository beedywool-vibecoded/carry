//! When runs happen (docs/sync.md, "When a device syncs"). One thread, blocked on a channel until
//! the next deadline: no polling.
//! - `change`: inotify watches, a run 10 s after the last change; catch-ups at start, when Carry
//!   is opened, after sleep and when the network comes back; a light check every 5 minutes.
//! - `schedule`: a run every `every` minutes, and a catch-up when Carry is opened.
//! - `manual`: only Sync now.
//!
//! A catch-up runs at most once a minute and never during a run: runs go through this thread one
//! after the other (and carryd's run lock queues them behind a Sync now).

use crate::config::When;
use crate::daemon::{Daemon, Msg, Why};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

const DEBOUNCE: Duration = Duration::from_secs(10);
/// A folder that never stops changing still gets a run this long after its first change.
const DEBOUNCE_MAX: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(5 * 60);
const CATCH_UP_GAP: Duration = Duration::from_secs(60);
/// After a wake-up the network often needs a few seconds: one more try then.
const OFFLINE_RETRY: Duration = Duration::from_secs(10);
/// Opening Carry again and again (focus) reads the folders list at most this often.
const LOOK_GAP: Duration = Duration::from_secs(15);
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

/// Whether a catch-up asked for this reason happens in this mode.
pub fn catches_up(when: When, why: Why) -> bool {
    match when {
        When::Change => true,
        When::Schedule => why == Why::Opened,
        When::Manual => false,
    }
}

/// When an asked-for catch-up runs: now, or a minute after the last one; never later than one
/// already planned.
pub fn catch_up_at(now: Instant, last: Option<Instant>, planned: Option<Instant>) -> Instant {
    let at = last.map_or(now, |l| (l + CATCH_UP_GAP).max(now));
    planned.map_or(at, |p| p.min(at))
}

#[derive(Default)]
struct Plan {
    /// a setup run (new sync, new folder, new storage): soon, whatever the mode
    kick: Option<(Instant, Option<String>)>,
    /// the debounced run after changes in the folders
    changed: Option<Instant>,
    first_change: Option<Instant>,
    catch_up: Option<Instant>,
    last_catch_up: Option<Instant>,
    last_look: Option<Instant>,
    retried: bool,
    /// `change`: the next light check; `schedule`: the next run
    timer: Option<Instant>,
    /// syncs wait for the charger or an app: look again then (docs/options.md §4)
    gate: Option<Instant>,
}

impl Plan {
    fn next(&self) -> Option<Instant> {
        [
            self.kick.as_ref().map(|k| k.0),
            self.changed,
            self.catch_up,
            self.timer,
            self.gate,
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

fn period(when: When, every: u32) -> Option<Duration> {
    match when {
        When::Change => Some(CHECK_EVERY),
        When::Schedule => Some(Duration::from_secs(u64::from(every.max(1)) * 60)),
        When::Manual => None,
    }
}

pub fn run(daemon: Arc<Daemon>, tx: Sender<Msg>, rx: Receiver<Msg>) {
    let mut watcher: Option<RecommendedWatcher> = None;
    let mut when;
    let mut plan = Plan::default();

    let configure = |watcher: &mut Option<RecommendedWatcher>, plan: &mut Plan| -> When {
        let s = daemon.settings();
        let folders = daemon.folders();
        *watcher = None;
        plan.timer = None;
        if folders.is_empty() {
            return s.when;
        }
        if s.when == When::Change {
            *watcher = watch(&folders, tx.clone());
        }
        plan.timer = period(s.when, s.every).map(|p| Instant::now() + p);
        s.when
    };
    when = configure(&mut watcher, &mut plan);
    if when == When::Change && plan.timer.is_some() {
        plan.catch_up = Some(Instant::now() + AT_START);
    }

    loop {
        let msg = match plan.next() {
            Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let now = Instant::now();
        match msg {
            Ok(Msg::Changed) => {
                if when == When::Change {
                    let first = *plan.first_change.get_or_insert(now);
                    plan.changed = Some((now + DEBOUNCE).min(first + DEBOUNCE_MAX));
                }
            }
            Ok(Msg::Reconfigure) => {
                when = configure(&mut watcher, &mut plan);
                // a setting turned off may free a waiting sync: look now
                if plan.gate.is_some() {
                    plan.gate = Some(now);
                }
            }
            Ok(Msg::Run(id)) => {
                let id = match plan.kick.take() {
                    Some((_, a)) if a == id => id,
                    Some(_) => None,
                    None => id,
                };
                plan.kick = Some((now + Duration::from_millis(300), id));
            }
            Ok(Msg::CatchUp(why)) => {
                if catches_up(when, why) && !daemon.folders().is_empty() {
                    let at = catch_up_at(now, plan.last_catch_up, plan.catch_up);
                    plan.catch_up = Some(at);
                    // too soon for a full run: the light check goes now, so what another device
                    // just sent doesn't wait
                    if at > now && when == When::Change {
                        plan.timer = Some(now);
                    }
                }
            }
            Ok(Msg::Look) => {
                if plan
                    .last_look
                    .is_none_or(|l| now.duration_since(l) >= LOOK_GAP)
                {
                    plan.last_look = Some(now);
                    let _ = daemon.look();
                }
            }
            Err(RecvTimeoutError::Timeout) => due(&daemon, &mut plan, when, now),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// After an automatic run: when to look again at the syncs that wait (never later than planned).
fn regate(plan: &mut Plan, result: &carry_core::Result<Option<Duration>>) {
    if let Ok(Some(d)) = result {
        let at = Instant::now() + *d;
        plan.gate = Some(plan.gate.map_or(at, |g| g.min(at)));
    }
}

/// Runs what is due, one thing per wake-up (the loop comes back at once for the next).
fn due(daemon: &Daemon, plan: &mut Plan, when: When, now: Instant) {
    let is_due = |t: Option<Instant>| t.is_some_and(|t| t <= now);
    if plan.kick.as_ref().is_some_and(|k| k.0 <= now) {
        let (_, id) = plan.kick.take().expect("checked");
        let _ = daemon.run_all(id.as_deref());
    } else if is_due(plan.gate) {
        // only /sys and /proc: the held syncs that may go now run right away
        plan.gate = None;
        let (free, again) = daemon.released();
        if !free.is_empty() {
            let r = daemon.background(Some(&free));
            regate(plan, &r);
        }
        regate(plan, &Ok(again));
    } else if is_due(plan.changed) {
        plan.changed = None;
        plan.first_change = None;
        let r = daemon.background(None);
        regate(plan, &r);
    } else if is_due(plan.catch_up) {
        plan.catch_up = None;
        plan.last_catch_up = Some(now);
        let result = daemon.background(None);
        regate(plan, &result);
        if result
            .as_ref()
            .is_err_and(|e| e.code == carry_core::Code::Offline)
            && !plan.retried
        {
            plan.retried = true;
            plan.catch_up = Some(Instant::now() + OFFLINE_RETRY);
        } else {
            plan.retried = false;
        }
        // a catch-up is a full run: the light check can wait its 5 minutes again
        if when == When::Change && plan.timer.is_some() {
            plan.timer = Some(Instant::now() + CHECK_EVERY);
        }
    } else if is_due(plan.timer) {
        let s = daemon.settings();
        if s.when == When::Change {
            // the light check: a full run only for the syncs another device changed
            if let Ok(ids) = daemon.changed_elsewhere() {
                let r = daemon.background(Some(&ids));
                regate(plan, &r);
            }
        } else {
            let r = daemon.background(None);
            regate(plan, &r);
        }
        plan.timer = period(s.when, s.every).map(|p| Instant::now() + p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catch_ups_are_throttled() {
        let t = Instant::now();
        assert_eq!(catch_up_at(t, None, None), t);
        // one a minute at most: the next waits
        assert_eq!(catch_up_at(t, Some(t), None), t + CATCH_UP_GAP);
        let later = t + Duration::from_secs(90);
        assert_eq!(catch_up_at(later, Some(t), None), later);
        // asked again while one is planned: still one
        assert_eq!(catch_up_at(t, None, Some(t + Duration::from_secs(5))), t);
        assert_eq!(
            catch_up_at(t, Some(t), Some(t + Duration::from_secs(5))),
            t + Duration::from_secs(5)
        );
    }

    #[test]
    fn which_modes_catch_up() {
        assert!(catches_up(When::Change, Why::Wake));
        assert!(catches_up(When::Change, Why::Network));
        assert!(catches_up(When::Schedule, Why::Opened));
        assert!(!catches_up(When::Schedule, Why::Wake));
        assert!(!catches_up(When::Manual, Why::Opened));
    }
}
