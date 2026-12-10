# Carry for Android

The Android shell of Carry: Capacitor around `web/dist`, and Kotlin that does the syncing (plugin
`Carry`, docs/bridge.md). The rules it follows are docs/sync.md; the shapes it answers are
`web/src/lib/bridge.ts`. Built like Shield (`../shield/android`): same Gradle settings, JDK 21
toolchain, version from `web/package.json`, release signing from `BEACONSHIELD_*`, R8.

## Layout

| Path (under `app/src/main/java/casa/mignon/carry/`) | What                                                                                                                                       |
| --------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| `core/`                                             | Pure Kotlin (JVM tests), no Android: everything docs/sync.md decides                                                                       |
| `core/Merge.kt`                                     | `Merge.plan(base, local, remote, now)` → steps, the same as `spec/merge.mjs` (checked against `spec/fixtures/merge.json`)                  |
| `core/FileEntry.kt`, `Library.kt`, `SyncState.kt`   | state.json entries, carry.json, state.json (org.json; unknown keys kept as read); `ByteOrder` (paths sorted by UTF-8 bytes)                |
| `core/SyncRunner.kt`                                | One run of one sync: read state → plan → file work → conditional write with rev + 1 (3 tries) → new base                                   |
| `core/Restore.kt`, `MoveLibrary.kt`, `Prune.kt`     | Restoring a version; moving the library to another storage (carry.json last, then `moved`); keepVersions and 90-day tombstones            |
| `core/StateStore.kt`                                | Reading state.json / carry.json and the read-change-conditional-write loop for carry.json                                                  |
| `core/Skip.kt`, `Ids.kt`, `Presets.kt`, `TreePath.kt` | Global + preset skip globs, safe paths; ids and version ids; preset detection (`Detector`); folder picker ids → paths                    |
| `core/Folder.kt`, `Errors.kt`                       | The `Folder` interface a run works on, `Layout` (paths under `Carry/`); `CarryException` with an `ErrorCode` and a message for people     |
| `storage/Storage.kt`                                | The `Storage` interface (paths under `Carry/`, conditional text write with a token), `walk`                                                |
| `storage/NextcloudStorage.kt`, `NextcloudLogin.kt`  | WebDAV (PROPFIND, MKCOL one level at a time, PUT, GET, MOVE, COPY, DELETE, If-Match / If-None-Match); Login Flow v2                        |
| `storage/DriveStorage.kt`                           | Drive REST v3, scope `drive.file`: path → id one name at a time (folder ids cached), resumable uploads, `version` for the conditional write |
| `storage/Http.kt`                                   | OkHttp, retries (dropped connection, 429, 502 to 504), status → `ErrorCode` + message                                                      |
| `sync/FileFolder.kt`                                | A folder with java.io.File: scan (hash only when size or mtime differ from base), `.carry-<random>.tmp` + rename + mtime, no links inside  |
| `sync/Engine.kt`                                    | The one entry point: status, runs (one at a time), library changes, connect, move, restore; events to the plugin                           |
| `sync/Local.kt`, `Secrets.kt`                       | What stays on the phone (SharedPreferences `carry`, bases in `files/bases/<id>.json`); the app password wrapped by an Android Keystore key |
| `sync/DriveAuth.kt`                                 | Play services' AuthorizationClient: the interactive grant (the plugin launches its PendingIntent) and silent tokens for background runs   |
| `sync/WatchService.kt`, `SyncWorker.kt`             | `change`: foreground service with FileObservers, 10 s debounce, at start and every 6 h; `schedule`: WorkManager periodic job              |
| `sync/Triggers.kt`, `BootReceiver.kt`, `Notifier.kt` | Starts the watcher or the job for `when`; again at boot; the silent watcher notification and the one failure notification                |
| `CarryPlugin.kt`, `MainActivity.kt`                 | The bridge (every `CarryBridge` method, events `status` and `progress`); the WebView activity                                              |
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
- **Notifications**: the watcher's (minimum importance, silent) and one "Carry couldn't sync" (low
  importance) when a background run fails, except when offline. A run that works clears it.
- **Google Drive**: `DriveAuth.authorize` → if Google needs the person, the plugin launches the
  PendingIntent (`StartIntentSenderForResult`) and finishes the connect when it returns. Background
  runs call authorize again; it is silent once granted, else the run fails with `auth`.
- **A run's retries** (state.json changed meanwhile, or a download that doesn't match state.json's
  hash, 3 tries) keep a memo of what the run already uploaded and moved: nothing is done twice, and
  the files already versioned stay listed. A download is checked before it replaces the file.
- **Nextcloud's conditional writes** send `X-OC-MTime` (one second past the last one read or written,
  or now) so the ETag always changes, and GETs send `Accept-Encoding: identity` (mod_deflate's
  `-gzip` ETags wouldn't match on If-Match).
- **Nextcloud**: Login Flow v2 opens the login page in the browser and polls every 2 s for 10 min
  (`cancelled` after that, or when another connect starts). The app password goes to `Secrets`.

## Google Cloud setup (Drive)

No client id in the code: Play services matches the app by package name and signing key.

1. A Google Cloud project with the **Google Drive API** enabled.
2. OAuth consent screen (External), scopes `.../auth/drive.file`, `email`, `openid`. `drive.file`
   isn't a restricted scope, so no security review. While the app is in "Testing", add the test
   accounts.
3. Two **Android** OAuth clients, package `casa.mignon.carry`, one per SHA-1:
   - debug: `keytool -list -v -keystore ~/.android/debug.keystore -storepass android -alias androiddebugkey`
   - release (the BEACONSHIELD key): `keytool -list -v -keystore "$BEACONSHIELD_KEYSTORE" -alias "$BEACONSHIELD_KEY_ALIAS"`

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

- Not run on a device or emulator yet: only JVM tests and the build. The Drive sign-in needs the
  Cloud setup above before it can be tried.
- The watcher walks the folders on the main thread when it (re)starts watching; fine for save
  folders, slow for a huge tree (capped at 4000 folders).
- A run cut half-way by an error (not a rev change: those retries remember what was done) redoes
  its uploads next time; an upload of a file already on the storage then also makes a version of it
  (an identical copy). Nothing is lost, but it uses space.
- Drive's conditional write reads `version` right before writing (as docs/sync.md says): a short
  race window remains where two devices could both write.
