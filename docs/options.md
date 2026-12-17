# Folder options, device options and the extras (0.2)

What Carry 0.2 adds on top of [sync.md](sync.md) and [bridge.md](bridge.md). Same rule as there:
change this file first, then the fixtures, then both native sides and the UI. Every visible word is
short, sentence case, ends with a period when it is a sentence.

## 1. What is shared, what is per device

| Where                                | New fields                                                                     |
| ------------------------------------ | ------------------------------------------------------------------------------ |
| carry.json `syncs[]` (every device)  | `skip: string[]` (default `[]`), `crypto: Crypto \| null`, `replaces?`         |
| This device, per sync (never shared) | `mode: "both" \| "send"` (default `both`), `keepDeleted: boolean` (true)       |
| This device's settings               | `chargingOnly`, `pauseWhilePlaying`, `notifyNew` (all false), `speedLimit` (0) |
| state.json (per sync)                | `activity: Activity[]`                                                         |

Unknown fields are kept as they are by both sides (already the rule), so 0.1 devices keep working
with a 0.2 library, except for encrypted syncs, which they can't read (they show the error "Update
Carry to sync this folder." when `crypto` is set: 0.1 devices don't know that, so the first 0.2
release must ship on every device before anyone encrypts a folder; the UI says so in the dialog).

## 2. Send only (per device, per sync)

`mode: "send"` makes this device a one-way source for that sync: it uploads what changes here and
never changes this folder from the storage. Per action of the merge (sync.md), after `plan()`:

| Planned         | In `send` mode                                                                 |
| --------------- | ------------------------------------------------------------------------------ |
| `upload`        | `upload`                                                                       |
| `download`      | nothing                                                                        |
| `deleteLocal`   | nothing                                                                        |
| `keepLocal`     | `upload` (this device wins; the storage's copy becomes a version, as usual)    |
| `deleteRemote`  | `keepDeleted` true: nothing (the file stays on the storage); false: as planned |
| `adopt`, `wait` | as planned                                                                     |

A dropped action leaves that path's base as it was, so the same plan comes back next run and is
dropped again: stable, no loop, nothing to remember. `keepDeleted` only matters in `send` mode (a
photo backup: free space on the phone, the storage keeps everything). The reference is
`direct(actions, { mode, keepDeleted })` in `spec/merge.mjs`, with cases in `fixtures/merge.json`
(field `mode` / `keepDeleted` on a case; absent = `both`).

## 3. Skip (shared, per sync)

`skip` holds the person's patterns, on top of the global ones and the preset's:

- A pattern without `/` matches a **file name** anywhere (`*.tmp`, `Thumbs.db`), as today.
- A pattern ending with `/` skips a **folder** of that name anywhere, with everything in it
  (`cache/`, `.git/`).
- A pattern with `/` inside matches the **path** from the sync's root (`Backups/*.zip`); `*` never
  crosses a `/`, `**` does.

Files already on the storage that a new pattern now skips are left alone there (not deleted, no
longer synced). The cases are in `spec/fixtures/skip.json` (`{ patterns, path, skipped }`), checked by
`spec/skip.mjs` (the reference), Kotlin and Rust.

## 4. Device settings

| Setting             | Values                            | Effect                                                                            |
| ------------------- | --------------------------------- | --------------------------------------------------------------------------------- |
| `chargingOnly`      | bool, default false               | Automatic runs and catch-ups wait until the device charges (Sync now doesn't)     |
| `pauseWhilePlaying` | bool, default false               | A sync whose preset has `apps` waits while one of them is open (Sync now doesn't) |
| `notifyNew`         | bool, default false               | A background run that downloaded files leaves a quiet notification                |
| `speedLimit`        | KB/s: 0 (none), 1024, 5120, 10240 | One limit for all transfers together, up and down (token bucket, 1 s burst)       |

- **Charging:** Android `BatteryManager.isCharging`; `ACTION_POWER_CONNECTED` triggers a catch-up.
  Linux: charging when any `/sys/class/power_supply/*` of type `Mains`/`USB` is `online`, or when
  there is no battery at all (a desktop); checked once a minute only while something waits.
  The waiting sync shows `waiting: "Waiting for the charger."`.
- **Wi-Fi (Android, `wifiOnly`):** an automatic run left for Wi-Fi shows every folder as
  `waiting: "Waiting for Wi-Fi."` until a run goes ahead (Wi-Fi back, Sync now).
- **Playing:** a preset lists its apps: `"apps": { "android": ["org.ppsspp.ppsspp"], "linux":
["PPSSPPSDL", "ppsspp"] }` (Android packages; Linux process names, matched against
  `/proc/*/comm` and the basename of `/proc/*/exe`, Flatpak and AppImage included). Android needs
  Usage access (`Access.usage`): an app counts as open when its last `ACTIVITY_RESUMED` in the last
  12 hours has no later `ACTIVITY_PAUSED`/`STOPPED`. Without the access, the setting does nothing
  and the UI says so. While waiting: `waiting: "Waiting for PPSSPP to close."` (the preset's name);
  checked every 30 s, then a run right away once it closed. Not asked for by default: the switch
  asks for it.
- **Downloading (Android, always on):** a silent notification with a progress bar while a run
  downloads files ("Downloading RetroArch saves", "2 of 5 files"), at least 3 s, gone when it's
  done. Nothing for a check that finds nothing, nor for files sent.
- **New files notification:** titled "New files": "<sync name>: 3 new files from Steam Deck." ("1 new file" for one) (one device) or "…from
  your other devices." Grouped per run, Android channel "New files" (low importance), Linux
  org.freedesktop.Notifications. Never for Sync now (the person is looking).

## 5. Activity (shared, in state.json)

Every run that changed something adds one entry at the front of `state.json.activity`, cut at 50:

```json
{
    "at": 1765400000000,
    "device": "d7f2a1",
    "up": 2,
    "down": 0,
    "removed": 1,
    "conflicts": 0,
    "paths": ["Pokemon Emerald.srm", "old.srm"]
}
```

`paths`: the first 10 paths the run changed (any action), sorted. A device reads it to show "What
happened" on a sync's page; bridge `activity({ id })` → `{ items: ActivityItem[] }` with the device's
name resolved (or "Another device").

## 6. Presets: groups, notes, more emulators

presets.json format 2 adds `group: "files" | "notes" | "games"` (the Add dialog's sections), `apps`
(above) and two finder kinds:

- `kind: "files"`: plain paths, as `paths` today (Documents, Pictures, Camera, Screenshots,
  Downloads, Music; Linux through `$XDG_DOCUMENTS_DIR`… read from `~/.config/user-dirs.dirs`, with
  the English names as fallback).
- `kind: "marker"` with `"marker": ".obsidian"` (or `"logseq/config.edn"`) and `roots`: the folders
  under `roots` (depth ≤ 3) that contain the marker are found; the first is the detected folder.
  `Detected` gains `others: string[]` (the rest, so the UI can offer them).

## 7. Encryption (shared, per sync, off by default)

A sync can be encrypted with its own passphrase. Nobody can read it on the storage, Carry included,
without that passphrase; a forgotten passphrase can't be recovered (the UI says it once, plainly).

- **The key:** a random 32-byte folder key `K`. carry.json `syncs[].crypto`:
  `{ "v": 1, "iter": 600000, "salt": "<b64 16 bytes>", "key": "<b64 nonce(12) ‖ AES-256-GCM(KEK, K)>" }`
  with `KEK = PBKDF2-HMAC-SHA256(passphrase as UTF-8, salt, iter, 32)` and AAD `carry-key-v1`.
  Changing the passphrase re-wraps `K` only (a conditional carry.json write), nothing else moves.
- **Sub-keys:** `Kc = HMAC-SHA256(K, "carry-content")`, `Kn = HMAC-SHA256(K, "carry-name")`.
- **Names:** a file's place on the storage is `files/<h[0:2]>/<h>` with
  `h = hex(HMAC-SHA256(Kn, path))[0:40]`; same name under `versions/<id>/`. The real paths live only
  in state.json, which is itself encrypted. Sync names in carry.json stay readable.
- **Blobs** (every file and state.json): `CRY1` (4 bytes) ‖ prefix (8 random bytes) ‖ chunks. Each
  chunk is up to 65536 plaintext bytes, sealed with AES-256-GCM under `Kc`, nonce = prefix ‖ chunk
  index (4 bytes, big-endian), AAD = `carry-v1` ‖ one byte (1 on the last chunk, else 0). An empty
  file is one empty last chunk. Streams both ways: no whole file in memory.
- **Hashes and sizes** in state.json stay those of the plain file (the merge doesn't change).
- **On a device:** `K` is kept once unlocked (Android: wrapped by the Keystore like the Nextcloud
  password; Linux: `~/.local/share/carry/keys/<sync id>` mode 0600). A sync with `crypto` and no key
  here is `locked`: no run; the UI asks for the passphrase (`unlock`).
- **Turning it on or off** for an existing sync makes a new sync (new id, `replaces: "<old id>"`)
  from this device's folder, then removes the old one everywhere, versions included (the dialog
  says so). Other devices move their folder over to the new id by `replaces` (then ask the
  passphrase when it's on). New syncs can be encrypted from the start (Add dialog).
- **Passphrases** have at least 8 characters ("Use at least 8 characters.", code `locked`); a
  wrong one: "Wrong passphrase."; `activity`, `listFiles`, `saveFile` on a locked sync: "Enter the
  passphrase first." (`locked`); a locked sync waits: `waiting: "Waiting for the passphrase."`.
  `changePassphrase` losing a race: `busy`, "Another device changed the passphrase. Try again."
- **Test vectors:** `spec/fixtures/crypto.json` (KDF with a low `iter`, key wrap, names, blobs of 0,
  1, 65536 and 65537 bytes with fixed prefixes), made and checked by `spec/crypto.mjs` (node:crypto);
  Kotlin (javax.crypto) and Rust (RustCrypto `aes-gcm`, `pbkdf2`, `hmac`, `sha2`) decrypt them and
  round-trip.

## 8. Browse (any sync, even not set up here)

A sync's page has **Files**: what the storage holds now, or in a version. Bridge:

- `listFiles({ id, version? })` → `{ items: { path, size, modified }[] }` (state.json's live entries,
  or the version's), sorted by path.
- `saveFile({ id, path, version? })` → `{ saved: string }`: the file is written to Downloads/Carry/
  <sync name>/<path> (Android: `$SD/Download/Carry/…`; Linux: `$XDG_DOWNLOAD_DIR/Carry/…`) and the
  answer is its full path. Encrypted: decrypted on the way; locked: rejects with `locked`.

## 9. Android: tile and widget

- **Quick Settings tile** "Carry": subtitle the home page's line ("Synced 4 min ago",
  "Syncing", "Waiting for the charger."), tap = Sync now (any network), long press opens the app.
- **Home screen widget** (resizable, 2×1 up to 4×3): the app's name and mark, up to 4 syncs with
  their state line (with a clock time, "Synced at 18:24", true however late it's drawn), a Sync now
  button; tap a sync opens its page. Colors from the system's dynamic
  colors (Material You), updated on every `status` change and at most every 30 minutes otherwise.

## 10. Steam Deck Game Mode

install.sh also adds Carry to Steam as a non-Steam game (shortcuts.vdf of every Steam user, only
when Steam isn't running; otherwise it says how to add it: Steam → Add a Non-Steam Game → Carry),
with the app's icon and the launch option `--window`. Started that way, the app opens its window
full screen and quits when the window closes (no tray in Game Mode); carryd keeps syncing.

## Bridge additions (all three sides)

| Method / field                                                               | What                                                                |
| ---------------------------------------------------------------------------- | ------------------------------------------------------------------- |
| `Settings` + `chargingOnly`, `pauseWhilePlaying`, `notifyNew`, `speedLimit`  | device settings above                                               |
| `Access` + `usage`                                                           | Android Usage access (Linux: true); `requestAccess({kind:'usage'})` |
| `SyncInfo` + `mode`, `keepDeleted`, `skip`, `encrypted`, `locked`, `waiting` | `waiting`: '' or why it waits                                       |
| `setSyncOptions({ id, mode?, keepDeleted?, skip? })`                         | → Status (`skip` is shared: a conditional carry.json write)         |
| `addSync({ …, passphrase? })`                                                | encrypted from the start when given                                 |
| `setEncryption({ id, passphrase \| null })`                                  | on (new sync, progress "Encrypting") / off ("Decrypting")           |
| `changePassphrase({ id, old, passphrase })`                                  | re-wrap only                                                        |
| `unlock({ id, passphrase })`                                                 | wrong passphrase rejects with `locked`: "Wrong passphrase."         |
| `activity({ id })`                                                           | → `{ items: ActivityItem[] }`                                       |
| `listFiles`, `saveFile`                                                      | above                                                               |
| `Detected` + `others`                                                        | marker presets                                                      |
| `ErrorCode` + `locked`                                                       | a passphrase is needed or wrong                                     |
