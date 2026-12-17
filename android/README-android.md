# Carry for Android

The Android shell of Carry: Capacitor around `web/dist`, and Kotlin that does the syncing (plugin
`Carry`, docs/bridge.md). The rules it follows are docs/sync.md; the shapes it answers are
`web/src/lib/bridge.ts`. Built like Shield (`../shield/android`): same Gradle settings, JDK 21
toolchain, version from `web/package.json`, release signing from `BEACONSHIELD_*`, R8.

## Layout

| Path (under `app/src/main/java/casa/mignon/carry/`) | What                                                                                                                                       |
| --------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| `core/`                                             | Pure Kotlin (JVM tests), no Android: everything docs/sync.md decides                                                                       |
| `core/Merge.kt`                                     | `Merge.plan(base, local, remote, now)` → steps and `Merge.direct` (send only), the same as `spec/merge.mjs` (checked against `spec/fixtures/merge.json`) |
| `core/FileEntry.kt`, `Library.kt`, `SyncState.kt`   | state.json entries, carry.json, state.json (org.json; unknown keys kept as read); `ByteOrder` (paths sorted by UTF-8 bytes)                |
| `core/SyncRunner.kt`, `Journal.kt`                  | One run of one sync: read state → plan → direct (send only) → file work → activity → conditional write with rev + 1 (3 tries) → new base; the run journal |
| `core/Crypto.kt`, `SealedStorage.kt`                | Encrypted syncs (docs/options.md §7, checked against `spec/fixtures/crypto.json`): PBKDF2, key wrap, names, streamed 64 KiB chunks; the storage seen through a folder key |
| `core/Browse.kt`, `Playing.kt`                      | Files of a sync now or in a version; which preset app is open (usage events), the home page's line (tile, widget)                         |
| `core/Restore.kt`, `MoveLibrary.kt`, `Prune.kt`     | Restoring a version; moving the library to another storage (carry.json last, then `moved`); keepVersions and 90-day tombstones            |
| `core/StateStore.kt`                                | Reading state.json / carry.json and the read-change-conditional-write loop for carry.json                                                  |
| `core/CatchUps.kt`                                  | `CatchUpGate` (a catch-up at most once a minute, queued behind a run); `LightCheck` (which syncs' state.json changed)                    |
| `core/Skip.kt`, `Ids.kt`, `Presets.kt`, `TreePath.kt` | Global + preset + the person's skip patterns (`spec/fixtures/skip.json`), safe paths; ids; presets format 1 and 2, `Detector` (paths and markers); folder picker ids → paths |
| `core/Folder.kt`, `Errors.kt`                       | The `Folder` interface a run works on, `Layout` (paths under `Carry/`); `CarryException` with an `ErrorCode` and a message for people     |
| `storage/Storage.kt`                                | The `Storage` interface (paths under `Carry/`, conditional text write with a token), `walk`                                                |
| `storage/NextcloudStorage.kt`, `NextcloudLogin.kt`  | WebDAV (PROPFIND, MKCOL one level at a time, PUT, GET, MOVE, COPY, DELETE, If-Match / If-None-Match); Login Flow v2                        |
| `storage/DriveStorage.kt`                           | Drive REST v3, scope `drive.file`: path → id one name at a time (folder ids cached), resumable uploads, `version` for the conditional write |
| `storage/Limit.kt`                                  | The speed limit: one token bucket for every transfer, a `Storage` that meters up and down                                                  |
| `storage/Http.kt`                                   | OkHttp, retries (dropped connection, 429, 502 to 504), status → `ErrorCode` + message                                                      |
| `sync/FileFolder.kt`                                | A folder with java.io.File: scan (hash only when size or mtime differ from base), `.carry-<random>.tmp` + rename + mtime, no links inside  |
| `sync/Engine.kt`, `EngineOptions.kt`                | The one entry point: status, runs (one at a time), library changes, connect, move, restore; sync options, encryption, activity, files; events to the plugin |
| `sync/Conditions.kt`, `Surfaces.kt`                 | Charging, Usage access, open apps; the Quick Settings tile and the home screen widget                                                       |
| `sync/Local.kt`, `Secrets.kt`                       | What stays on the phone (SharedPreferences `carry`, bases in `files/bases/<id>.json`, journals in `files/journals/<id>.jsonl`); the app password and folder keys wrapped by an Android Keystore key |
| `sync/DriveAuth.kt`                                 | Play services' AuthorizationClient: the interactive grant (the plugin launches its PendingIntent) and silent tokens for background runs   |
| `sync/WatchService.kt`, `SyncWorker.kt`             | `change`: foreground service with FileObservers (10 s debounce) and the catch-ups; `schedule`: WorkManager periodic job                   |
| `sync/Triggers.kt`, `BootReceiver.kt`, `Notifier.kt` | Starts the watcher or the job for `when`; again at boot; the watcher's, failure, new files and conflict notifications; `Downloads.kt`: the one shown while files download                     |
| `CarryPlugin.kt`, `MainActivity.kt`                 | The bridge (every `CarryBridge` method, events `status`, `progress` and `open`); the WebView activity                                      |
| `app/src/test/`                                     | JVM tests: merge fixtures, models, globs, presets, FileFolder, runs on an in-memory storage, Nextcloud and Drive against MockWebServer     |
| `app/build.gradle`                                  | Version from `web/package.json`, `BEACONSHIELD_*` signing, R8; copies `../../presets/presets.json` into the APK's assets at build time     |
| `src/debug/res/xml/network_security_config.xml`     | Debug builds only: http to `localhost` and `10.0.2.2` (a Nextcloud in Docker)                                                              |

## How the pieces talk

- **The plugin** answers from the engine on its own threads (Capacitor calls every plugin method on
  one thread, and a run must not hold up `status`). Errors reject with `(message, code)`.
- **The engine** holds one lock: a run, a move, a restore or a library change at a time. The person's
  own actions wait up to 2 min for a run, then reject `busy`. Background runs skip when busy.
- **Status** is answered from what's on the phone (the last carry.json seen, each sync's last
  result), so it is instant and works offline. Each run refreshes carry.json.
- **carry.json** writes are read-change-write with the conditional write, retried 3 times. This
  device writes itself into `devices` when its name or set-up syncs change, else at most hourly
  (`seen`), so devices don't keep clashing on carry.json.
- **Bases**: kept per sync in `files/bases/<id>.json`, written beside then renamed. A new folder for
  a sync, or Disconnect, drops the base: merging against an empty base only copies and keeps
  versions, never deletes.
- **Triggers** (`Triggers.apply`, on start, boot, update and any settings / folder / storage change):
  `change` → `WatchService` (type `specialUse`: Android 15 stops `dataSync` services after 6 h a
  day and refuses them from BOOT_COMPLETED); `schedule` → WorkManager every `every` min with
  UNMETERED (wifiOnly) or CONNECTED; `manual` → nothing. The watcher checks `wifiOnly` itself and
  runs once Wi-Fi comes back. Changes Carry itself made (downloads, deletions) are ignored for 30 s.
- **Catch-ups** (docs/sync.md, "When a device syncs") bring other devices' changes without a local
  change: the plugin's `opened` (the UI starting or coming to the front; `change` and `schedule`),
  and in `change` the watcher's start, `ACTION_USER_PRESENT` and, without a lock screen, `ACTION_SCREEN_ON` (registered at runtime: not delivered to
  manifest receivers), the default network coming back (after a loss, or another network taking
  over) and a light check every 5 minutes. A catch-up is a normal run of every sync, at most once a
  minute (`CatchUpGate`), queued behind a run going on, skipped on mobile data with `wifiOnly`. The
  light check reads only state.json's version per sync (`Storage.version`: Nextcloud a depth-0
  PROPFIND for the ETag, Drive the file's `version`) and runs only the syncs whose version isn't
  the one this device read right after its last run (`LocalSync.seen`). Handler-based, no wake
  lock: doze may delay a check; the unlock that ends doze brings a catch-up anyway.
- **Notifications**: the watcher's (minimum importance, silent) and one "Carry couldn't sync" (low
  importance) when a background run fails, except when offline. A run that works clears it.
  Background runs only, low importance, one per sync: "New files" ("Notes: 3 new files from Steam
  Deck.", with `notifyNew`) and "Conflicts" ("Carry kept both copies", when this device's copy
  became a conflict version).
- **Google Drive**: `DriveAuth.authorize` → if Google needs the person, the plugin launches the
  PendingIntent (`StartIntentSenderForResult`) and finishes the connect when it returns. Background
  runs call authorize again; it is silent once granted, else the run fails with `auth`.
- **A run's retries** (state.json changed meanwhile, or a download that doesn't match state.json's
  hash, 3 tries) keep a memo of what the run already uploaded and moved: nothing is done twice, and
  the files already versioned stay listed. A download is checked before it replaces the file.
- **Nextcloud's conditional writes** send `X-OC-MTime` (one second past the last one read or written,
  or now) so the ETag always changes, and GETs send `Accept-Encoding: identity` (mod_deflate's
  `-gzip` ETags wouldn't match on If-Match).
- **The run journal** (`files/journals/<id>.jsonl`): each upload and each file moved into a version
  is noted before state.json lists it. A run cut half-way (app killed, network gone, any error)
  leaves its lines; the next run reads them back, so it doesn't upload the same file again or move
  it into a second identical version, and the versions the cut run made are still listed. Cleared
  once state.json is written, on a new folder and on Disconnect.
- **Send only** (per device per sync, `LocalSync.mode`): `Merge.direct` drops downloads and local
  deletions (and remote deletions with keepDeleted); a dropped path keeps its base, so the next run
  drops it again instead of seeing something new.
- **Skip patterns**: global + preset + carry.json `syncs[].skip` (written with the conditional
  carry.json write). Folder patterns (`cache/`) are not even walked, by the scan or the watcher.
- **Device settings** (docs/options.md §4) hold back automatic runs only (watcher, schedule,
  catch-ups); Sync now, the tile and the widget always run. `chargingOnly`: BatteryManager; the
  watcher listens to `ACTION_POWER_CONNECTED` (runtime receiver) and the WorkManager job requires
  charging. `pauseWhilePlaying`: the preset's `apps.android`, open per UsageStatsManager (Usage
  access, `PACKAGE_USAGE_STATS`); checked every 30 s while a sync waits, then run. `notifyNew`:
  channel "New files". `speedLimit`: one token bucket for all transfers, up and down.
  `SyncInfo.waiting` says why a sync waits.
- **Activity**: every run that changed something (down included) adds an entry to state.json.
- **Encryption**: the folder key is kept in `Secrets` as `key.<sync id>`; a sync with `crypto` and
  no key here is locked (no run, `waiting` "Waiting for the passphrase."). `SealedStorage` places
  `files/` and `versions/` under HMAC names and seals state.json and every file as it streams; the
  runner, restores and Files see plain paths. PBKDF2 runs on the engine's threads. Turning it on or
  off runs the old sync, adds the new one (`replaces`), uploads this folder into it ("Encrypting" /
  "Decrypting"), then removes the old one everywhere. Other devices see the old id gone and a sync
  that replaces it: the folder moves over with an empty base (a first run: nothing is deleted).
- **Tile and widget**: both redraw on every status change (debounced 1.5 s) and the widget every 30
  min. Tapping a sync in the widget, or a new files / conflict notification, opens MainActivity with
  the extra `casa.mignon.carry.OPEN` = `/sync/<id>`; the plugin emits `open` `{ path }` (retained,
  so a UI still loading gets it). Dynamic colors from Android 12 (`values-v31`).
- **Nextcloud**: Login Flow v2 opens the login page in the browser and polls every 2 s for 10 min
  (`cancelled` after that, or when another connect starts). The app password goes to `Secrets`.

## Google Cloud setup (Drive)

No client id in the code: Play services matches the app by package name and signing key.

1. A Google Cloud project with the **Google Drive API** enabled.
2. OAuth consent screen (External), scopes `.../auth/drive.file`, `email`, `openid`. `drive.file`
   isn't a restricted scope, so no security review. While the app is in "Testing", add the test
   accounts.
3. Two **Android** OAuth clients, one per build:
   - debug, package `casa.mignon.carry.debug`: `keytool -list -v -keystore ~/.android/debug.keystore -storepass android -alias androiddebugkey`
   - release, package `casa.mignon.carry` (the BEACONSHIELD key): `keytool -list -v -keystore "$BEACONSHIELD_KEYSTORE" -alias "$BEACONSHIELD_KEY_ALIAS"`

## Build and test

```sh
cd web && npm run build && npx cap sync android     # the UI into the APK (and the Capacitor glue)
cd android                                          # local.properties: sdk.dir=…/Android/Sdk
systemd-run --user --scope -p MemoryMax=3G ./gradlew --no-daemon testDebugUnitTest assembleDebug
```

Release (CI): the same as Shield's APK job, with `ORG_GRADLE_PROJECT_BEACONSHIELD_*` set:
`./gradlew --no-daemon testDebugUnitTest assembleRelease` →
`android/app/build/outputs/apk/release/app-release.apk`. The JVM tests read `../../spec` and
`../../presets` (the whole repo must be checked out).

### Against a local Nextcloud

```sh
docker run -d --name carry-nc -p 8088:80 \
  -e SQLITE_DATABASE=nc -e NEXTCLOUD_ADMIN_USER=admin -e NEXTCLOUD_ADMIN_PASSWORD=admin-pass-123 \
  -e NEXTCLOUD_TRUSTED_DOMAINS="localhost 10.0.2.2" nextcloud
```

In the emulator, connect to `http://10.0.2.2:8088` (debug builds only allow http there and to
`localhost`; with a phone on USB, `adb reverse tcp:8088 tcp:8088` and `http://localhost:8088`).
Login Flow v2 opens the browser; log in as admin, grant access, come back to Carry. The files appear
under the admin's `Carry/` folder in Nextcloud's web UI.

## Not done yet, or to check on a device

- Not run on a device or emulator yet: only JVM tests and the build. In particular the catch-up
  triggers (unlock, network back, the 5-minute check under doze) need checking on a phone. The Drive sign-in needs the
  Cloud setup above before it can be tried.
- The watcher walks the folders on a thread of its own, breadth first, skipped folders left out.
  Past 6000 folders (under the oldest kernels' inotify limit) the rest isn't watched; a run every
  30 minutes covers it.
- The tile, the widget, Usage access and the charger receiver need checking on a phone.
- The light check costs one request per sync every 5 minutes while on the right network (Drive: one
  files.list query once the folder ids are known). Each run also reads state.json's version once
  more at its end, to know what the next check compares with.
- Drive's conditional write reads `version` right before writing (as docs/sync.md says): a short
  race window remains where two devices could both write.
