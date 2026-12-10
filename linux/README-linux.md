# Carry on Linux and Steam Deck

The Linux side of Carry: a background service, **carryd**, that does all the syncing, and a small
Tauri app, **carry**, that shows the tray icon and the window with the web UI. The rules they
follow are in [docs/sync.md](../docs/sync.md) and [docs/bridge.md](../docs/bridge.md).

## Layout

| Path                          | What it is                                                                                     |
| ----------------------------- | ---------------------------------------------------------------------------------------------- |
| `Cargo.toml`                  | The workspace: `crates/core`, `crates/storage`, `crates/carryd` (the app is its own workspace) |
| `crates/core`                 | The sync rules, no network: merge `plan()`, carry.json / state.json models, scan, runs, restore, pruning, moving storage, presets. Tested with an in-memory storage |
| `crates/storage`              | Google Drive (REST v3, `drive.file`, loopback OAuth + PKCE) and Nextcloud (WebDAV, Login Flow v2), blocking HTTP with `ureq` + rustls |
| `crates/carryd`               | The service: settings, bases, the Unix socket, watchers and timers, Ludusavi search             |
| `app/`                        | The Tauri 2 app `carry` (tray + window). `npx tauri …` from here                               |
| `app/icons/`                  | Placeholder icons (to be replaced)                                                              |
| `app/binaries/`               | carryd copied here before `tauri build` (sidecar, not in git)                                   |
| `carryd.service`              | The systemd user unit install.sh puts in `~/.config/systemd/user/`                              |
| `packaging/carryd-deb.service`| The same unit for the .deb (`/usr/bin/carryd`)                                                  |
| `carry-tray.desktop`          | Autostart entry: `carry --tray` at login                                                        |
| `install.sh`                  | Per-user install (works on Steam Deck: everything under `$HOME`)                                |

## How the pieces talk

```
 web UI (web/dist) ──invoke('carry', {method, args})──▶ carry (Tauri) ──JSON lines──▶ carryd ──HTTPS──▶ Drive / Nextcloud
                   ◀── carry://status, carry://progress ──            ◀── events ──
```

- carryd listens on `$XDG_RUNTIME_DIR/carry/carryd.sock` (folder 0700, socket 0600). One JSON object
  per line: `{"id", "method", "args"}` → `{"id", "ok", "result" | "error"}`; events
  `{"event": "status" | "progress" | "open", "data"}` go to every client.
- The app answers `pickFolder` (dialog plugin), `openUrl` / `installUpdate` (opener plugin) and
  `requestAccess` (nothing to do on Linux) itself; everything else goes to carryd. An `open` event
  (a sign-in page) is opened in the browser by the app: carryd has no display. If the socket isn't
  there, the app runs `systemctl --user start carryd`, and else answers
  `{code: "io", message: "Carry's service isn't running."}`.
- The window is created when opened and destroyed when closed. Closing it also makes the app start
  itself again in place with `--tray` (same process): WebKit keeps a network process and the heap
  stays large after a window is gone, and this is the only way back to a fresh tray app's memory.
  `CARRY_KEEP_PROCESS=1` turns that off (debugging).
- carryd keeps its own files in `~/.local/share/carry/`: `carryd.json` (device, settings, folders,
  last library seen), `bases/<syncId>.json`, and the sign-in token in `drive.json` or
  `nextcloud.json` (mode 0600; no keyring, Steam Deck's Game Mode has none). Ludusavi's index is in
  `~/.cache/carry/`.
- Runs: one at a time. `change`: inotify watches (via `notify`), a run 10 s after the last change
  (60 s at most after the first), plus at start and every 6 h. `schedule`: a timer. `manual`:
  nothing. The scheduler thread sleeps on a channel until the next deadline: no polling.
- Environment for tests and two instances on one machine: `CARRY_DATA_DIR`, `CARRY_CACHE_DIR`,
  `CARRY_SOCKET`; `CARRY_ALLOW_LOCAL=1` allows `http://localhost` Nextcloud.

## Building

```sh
cd linux
cargo test --workspace                       # all unit and mock tests
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p carryd              # target/release/carryd

# the app: carryd goes in as a sidecar, the web UI must be built first (web/dist)
mkdir -p app/binaries
cp target/release/carryd "app/binaries/carryd-$(rustc -vV | sed -n 's/host: //p')"
cd app && npm ci && npx tauri build --bundles appimage,deb
```

Artifacts: `target/release/bundle/appimage/Carry_<v>_amd64.AppImage`,
`target/release/bundle/deb/Carry_<v>_amd64.deb` (with `/usr/bin/carry`, `/usr/bin/carryd`, the user
unit in `/usr/lib/systemd/user/` and the tray autostart in `/etc/xdg/autostart/`), and
`target/release/carryd` (ship it as `carryd-x86_64` for install.sh). A plain `cargo build` of the
app gives a development binary that loads `http://localhost:5173`: build the app with the Tauri CLI.

The end-to-end test against a real Nextcloud runs only when asked:

```sh
docker run -d --name carry-nc-test -p 8088:80 -e SQLITE_DATABASE=nc \
  -e NEXTCLOUD_ADMIN_USER=admin -e NEXTCLOUD_ADMIN_PASSWORD=carrytest123 nextcloud
CARRY_NC_E2E=http://localhost:8088 cargo test -p carry-storage --test nextcloud_e2e
docker rm -f carry-nc-test
```

## Google Drive: the Google Cloud setup

1. In Google Cloud Console, create a project, enable the **Google Drive API**.
2. OAuth consent screen: External, scopes `.../auth/drive.file`, `openid`, `email` (all
   non-sensitive: no verification needed for `drive.file`). Publish it to production so tokens don't
   expire after 7 days.
3. Credentials → Create OAuth client ID → **Desktop app**. Google allows loopback redirects
   (`http://127.0.0.1:<any port>`) for this type; Carry uses PKCE on top.
4. Build with the client:
   `CARRY_GOOGLE_CLIENT_ID=… CARRY_GOOGLE_CLIENT_SECRET=… cargo build --release -p carryd`
   (a Desktop client's secret isn't secret, Google says so; it still stays out of git).
5. Or, without rebuilding, put `~/.config/carry/google.json` on a machine: `{"clientId": "…",
   "clientSecret": "…"}` or the JSON Google lets you download. It wins over the build's.

Without either, `connectDrive` fails with `io` and "Google Drive isn't set up in this build.".

## Installing on Steam Deck

In Desktop Mode, download the release's `Carry_<v>_amd64.AppImage`, `carryd-x86_64` and
`install.sh` into one folder, then in Konsole:

```sh
sh install.sh
```

It puts carryd in `~/.local/bin`, enables `carryd.service` (a `default.target` user service, so it
also runs in Game Mode), puts the AppImage at `~/.local/bin/carry`, the tray icon in autostart, and
Carry in the app menu. Nothing outside `$HOME`, nothing that a SteamOS update removes.
`sh install.sh --uninstall` removes it (settings stay in `~/.local/share/carry`). In Game Mode
there's no tray (gamescope); carryd syncs anyway. To use the UI in Game Mode, add
`~/.local/bin/carry` as a non-Steam game.

On other distributions: the same script, or the .deb (then `systemctl --user enable --now carryd`
once per user).

## Measured

On the dev PC (CachyOS, KDE Wayland, the app under XWayland), release builds:

| Process                                  | RSS      | Notes                                       |
| ---------------------------------------- | -------- | ------------------------------------------- |
| carryd idle, after runs and a search     | 6.3–7.4 MB | 3 threads (4 with the app connected), 0 CPU ticks in 30 s |
| carry, tray only                         | 59 MB    | PSS 28.5 MB: mostly GTK / WebKit libraries   |
| carry with the window open               | ~500 MB  | app 174 MB + WebKitWebProcess 261 MB + network 69 MB |
| carry after the window closed            | 59 MB    | PSS 28.5 MB, no WebKit process, 0 CPU ticks in 30 s |

## Not done, or to know

- Real Google sign-in is untested (no client id here); the Drive client is tested against a local
  mock of Drive v3 and Google's OAuth endpoints, including the loopback redirect and PKCE.
- Nextcloud's Login Flow v2 is tested against a mock end to end, and against the real Docker
  Nextcloud up to the login page (no browser here to approve it).
- `wifiOnly` is kept and returned but ignored (docs/sync.md: Android only).
- No desktop notifications.
- Two devices that create `state.json` of a new sync on Drive at the same moment: Drive allows
  duplicate names; the older file wins and the newer writer retries (checked after each create).
- The AppImage bundles WebKit (about 110 MB); the .deb uses the system's.
- carryd is x86_64 only in the scripts (Steam Deck and PCs); nothing in the code is x86-specific.
