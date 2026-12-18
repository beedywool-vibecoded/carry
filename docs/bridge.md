# The bridge: UI ↔ native

The UI (`web/`) calls the native side through one interface, `CarryBridge` in
[web/src/lib/bridge.ts](../web/src/lib/bridge.ts). That file holds every shape (`Status`, `SyncInfo`,
`Version`, `Detected`, `Progress`, `ErrorCode`…): it is the contract. This page says how each
platform carries it. The sync rules themselves are in [sync.md](sync.md).

## Common rules

- Every method takes one JSON object (maybe empty) and answers one JSON object.
- Methods that answer a list wrap it: `detect` → `{ "items": Detected[] }`, `searchPcGames` →
  `{ "items": PcGame[] }`, `versions` → `{ "versions": Version[] }`, `pickFolder` →
  `{ "folder": string | null }`. Methods typed `Promise<Status>` answer the `Status` object itself.
  `requestAccess`, `installUpdate`, `openUrl`, `opened` answer `{}`.
- A failure carries a `code` (`ErrorCode`: `auth`, `offline`, `space`, `access`, `busy`,
  `cancelled`, `io`) and a `message` written for people, ending with a period, shown as is.
- Two events: `status` (a whole `Status`, after anything changed: a run started or ended, a setting,
  a sync added on another device and seen at the last run) and `progress` (`Progress`, or `null` when
  the long task is over). Labels: "Copying to Google Drive" / "Copying to Nextcloud" (`moveStorage`),
  "Restoring" (`restore`), "Syncing <name>" (a run of 10 files or more: a first event `0 of N`
  before any file, then one per file, with `id`, the sync's, so its card and page show the bar,
  the percentage, the time left and Pause).
- `pauseSync` answers at once: the sync's run going on stops after the file in progress (its run
  fails inside with `cancelled`, never shown), and automatic runs leave it, waiting "Paused. Tap
  Sync now to go on.", until Sync now or the native side starts again. `removeSync` pauses the
  sync's run first, so it doesn't wait for a whole folder.
- `Status.moved` is set whenever the connected library's carry.json has `moved`. `versions` answers
  newest first. `searchPcGames` on Android rejects with `io`: "PC games are on Linux only."
- Times are ms since epoch, sizes in bytes. Paths are the platform's absolute paths.
- `opened` is called when the UI starts and each time it comes back to the front (Android's
  `resume`, the Linux window's focus). It answers at once; the native side starts a catch-up in the
  background when `when` is `change` or `schedule` (sync.md, "When a device syncs": at most once a
  minute, Wi-Fi only respected), nothing in `manual`.
- `syncNow` resolves when the run is done (the UI shows a loader in the button meanwhile).
  `connectDrive` / `connectNextcloud` resolve when the sign-in is finished, or reject with
  `cancelled` (the sign-in page closed, or 10 minutes passed).

## Android (Capacitor)

The plugin also emits `open` with `{ "path": "/sync/<id>" }` (retained until the UI listens) when a
notification, the widget or the tile opens Carry on a page; the UI goes there.

- Plugin `Carry` (`@CapacitorPlugin(name = "Carry")`, `CarryPlugin.kt`), registered in
  `MainActivity` before `super.onCreate`. Each method is a `@PluginMethod` with the same name.
- Errors: `call.reject(message, code)`.
- Events: `notifyListeners("status", status)` and `notifyListeners("progress", progress)`;
  `progress` with `{ "done": -1 }` means `null` (Capacitor can't send null).
- `pickFolder` opens the system folder picker (`ACTION_OPEN_DOCUMENT_TREE`) and turns the tree URI
  into a path under `/storage/emulated/0/…` (primary storage) or `/storage/<id>/…` (SD card). Carry
  reads and writes with plain `java.io.File` under **All files access**
  (`MANAGE_EXTERNAL_STORAGE`): sideloaded, no Play Store rules, and `FileObserver` works.
- `requestAccess`: `files` → `ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION`; `notifications` → the
  runtime permission (Android 13+); `battery` → `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`.

## Linux (Tauri app + carryd)

Two programs:

- **carryd**: the background service (systemd user unit `carryd.service`, starts at login, also in
  Steam Deck's Game Mode). It owns the storage connection, the watchers, the runs, the settings.
- **carry**: the Tauri app (tray icon + the window with this UI). The window is created when opened
  and **destroyed when closed** (no hidden WebView in memory); the tray icon stays.

The window calls one Tauri command, `carry(method, args)`, which the app passes to carryd over a
Unix socket, `$XDG_RUNTIME_DIR/carry/carryd.sock`, one JSON object per line:

```
→ {"id": 7, "method": "syncNow", "args": {"id": "k3m9x2"}}
← {"id": 7, "ok": true, "result": { …Status… }}
← {"id": 8, "ok": false, "error": {"code": "offline", "message": "Nextcloud can't be reached."}}
← {"event": "status", "data": { …Status… }}
← {"event": "progress", "data": { …Progress… } | null}
← {"event": "open", "data": {"url": "https://…"}}
```

- Events go to every connected client; the app re-emits `status` and `progress` to the window as Tauri
  events `carry://status` and `carry://progress`.
- `open`: carryd asks the app to open a page in the browser (Google's or Nextcloud's sign-in).
  carryd can't open a browser itself (no display in a service). If no app is connected, the
  connect call fails with `cancelled` and "Open Carry to sign in."
- `pickFolder`, `openUrl`, `installUpdate` are answered by the app itself (the dialog and opener
  plugins), never sent to carryd. `requestAccess` is a no-op. `searchPcGames` is carryd's.
- The app starts carryd if the socket isn't there (`systemctl --user start carryd`), and shows
  "Carry's service isn't running." if that fails.

## Browser (development, screenshots)

`web/src/lib/fake.ts` implements the same interface in memory, with a few syncs, versions and a
slow `syncNow`, driven from the console by `window.carryFake` (`.reset()`, `.state(…)`,
`.fail(code)`). `vite dev` and `vite preview` use it when neither Capacitor nor Tauri is there.
