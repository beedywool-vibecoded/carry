//! What automatic runs may wait for (docs/options.md §4): the charger, and the apps of a preset.
//! Both are a few small reads in /sys and /proc, made only when a run is due or while one waits.

use std::fs;
use std::path::Path;

/// Charging: any power supply of type Mains or USB is online, or there is no battery at all (a
/// desktop).
pub fn charging(power_supply: &Path) -> bool {
    let Ok(rd) = fs::read_dir(power_supply) else {
        return true;
    };
    let read = |p: &Path, f: &str| {
        fs::read_to_string(p.join(f))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let mut battery = false;
    for e in rd.flatten() {
        let p = e.path();
        match read(&p, "type").as_str() {
            "Battery" => battery = true,
            "Mains" | "USB" if read(&p, "online") == "1" => return true,
            _ => {}
        }
    }
    !battery
}

pub fn charging_now() -> bool {
    charging(Path::new("/sys/class/power_supply"))
}

/// The kernel keeps 15 bytes of a process name in `comm`.
const COMM_MAX: usize = 15;

/// Whether one of `names` runs: matched against each process's `comm` (cut like the kernel cuts
/// it) and the file name of its `exe` (Flatpak and AppImage included).
pub fn running(proc_root: &Path, names: &[String]) -> bool {
    if names.is_empty() {
        return false;
    }
    let Ok(rd) = fs::read_dir(proc_root) else {
        return false;
    };
    let cut = |n: &str| -> String {
        let mut end = n.len().min(COMM_MAX);
        while !n.is_char_boundary(end) {
            end -= 1;
        }
        n[..end].to_string()
    };
    for e in rd.flatten() {
        let name = e.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let p = e.path();
        let comm = fs::read_to_string(p.join("comm")).unwrap_or_default();
        let comm = comm.trim_end_matches('\n');
        if !comm.is_empty() && names.iter().any(|n| cut(n) == comm) {
            return true;
        }
        if let Ok(exe) = fs::read_link(p.join("exe")) {
            let base = exe
                .file_name()
                .map(|b| b.to_string_lossy().into_owned())
                .unwrap_or_default();
            // a running binary replaced on disk reads "name (deleted)"
            let base = base.trim_end_matches(" (deleted)");
            if names.iter().any(|n| n == base) {
                return true;
            }
        }
    }
    false
}

pub fn running_now(names: &[String]) -> bool {
    running(Path::new("/proc"), names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supply(root: &Path, name: &str, kind: &str, online: Option<&str>) {
        let d = root.join(name);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("type"), format!("{kind}\n")).unwrap();
        if let Some(o) = online {
            fs::write(d.join("online"), format!("{o}\n")).unwrap();
        }
    }

    #[test]
    fn the_charger() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        assert!(charging(r), "no battery at all: a desktop");
        supply(r, "BAT1", "Battery", None);
        assert!(!charging(r));
        supply(r, "ACAD", "Mains", Some("0"));
        supply(r, "ucsi-source-psy-USBC000:001", "USB", Some("0"));
        assert!(!charging(r));
        supply(r, "ucsi-source-psy-USBC000:001", "USB", Some("1"));
        assert!(charging(r));
        assert!(charging(&r.join("nope")), "no /sys: never wait forever");
    }

    #[test]
    fn apps_by_comm_and_exe() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        let proc_ = |pid: &str, comm: &str, exe: Option<&str>| {
            let d = r.join(pid);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
            if let Some(e) = exe {
                std::os::unix::fs::symlink(e, d.join("exe")).unwrap();
            }
        };
        proc_("1", "systemd", None);
        proc_("self", "nope", None);
        let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!running(r, &names(&["PPSSPPSDL", "ppsspp"])));
        proc_("200", "PPSSPPSDL", Some("/app/bin/PPSSPPSDL"));
        assert!(running(r, &names(&["PPSSPPSDL", "ppsspp"])));
        // a long name: comm is cut at 15 bytes, the exe's name is whole
        proc_(
            "300",
            "Cemu_relwithdeb",
            Some("/tmp/.mount_Cemu/usr/bin/Cemu_relwithdebinfo"),
        );
        assert!(running(r, &names(&["Cemu_relwithdebinfo"])));
        proc_(
            "400",
            "AppRun",
            Some("/tmp/.mount_x/usr/bin/duckstation-qt (deleted)"),
        );
        assert!(running(r, &names(&["duckstation-qt"])));
        assert!(!running(r, &[]));
    }
}
