# How Carry syncs

This file is the contract between the three parts of Carry: the web UI (`web/`), the Android side
(`android/`, Kotlin) and the Linux side (`linux/`, Rust). Both native sides implement the same rules
and pass the same test cases (`spec/fixtures/*.json`). Change the rules here first, then the fixtures,
then both sides.

No server: each device talks to the storage (Google Drive or Nextcloud) itself. Files stay plain:
a save on the storage is the same file as on the device.

## Words

| Word        | Meaning                                                                                       |
| ----------- | --------------------------------------------------------------------------------------------- |
| **Storage** | The one place all devices meet: Google Drive (`drive`) or Nextcloud (`nextcloud`)             |
| **Sync**    | One folder kept the same everywhere ("RetroArch saves"). Has an id, a name, a preset          |
| **Folder**  | Where a sync lives on one device. Each device picks its own (or the preset finds it)          |
| **Version** | An older copy of some files of a sync, kept on the storage so it can be restored              |
| **Base**    | What a device last saw in agreement with the storage, per file: the starting point of a merge |

## On the storage

Everything is under one folder named `Carry` at the root of the storage (Google Drive: a folder
the app created, scope `drive.file`, so Carry sees nothing else; Nextcloud: `/Carry` in the
user's files over WebDAV, `remote.php/dav/files/<user>/Carry/`).

```
Carry/
  carry.json                      the library: syncs, devices, shared settings
  syncs/<syncId>/state.json       the sync's files and versions (the manifest)
  syncs/<syncId>/files/<path>     the current files, plain
  syncs/<syncId>/versions/<versionId>/<path>   older copies
```

`<path>` is the file's path inside the sync's folder, `/`-separated, never starting with `/`, never
holding `..`. Names are kept as they are (case-sensitive). Empty folders are not synced. Symbolic
links are followed for the folder itself (EmuDeck's `~/Emulation/saves/*` are links), never inside it.

Never synced, on top of a preset's `skip`: `.carry-*` (Carry's own temporary files: a download is
written to `.carry-<random>.tmp` beside its target, then renamed), `*.tmp`, `*.part`, `.DS_Store`,
`Thumbs.db`, `desktop.ini`, `.nomedia`. Globs match the path inside the folder; `*` doesn't cross `/`,
`**` does; a glob without `/` matches a file's name anywhere (never a folder's name).

### carry.json

```json
{
    "format": 1,
    "syncs": [{ "id": "k3m9x2", "name": "RetroArch saves", "preset": "retroarch-saves", "created": 1765400000000 }],
    "devices": [
        { "id": "d7f2a1", "name": "Pixel 9", "platform": "android", "seen": 1765400000000, "syncs": ["k3m9x2"] }
    ],
    "keepVersions": 10,
    "moved": null
}
```

- `id`s: 6 to 12 characters `[a-z0-9]`, random.
- `keepVersions`: how many versions each sync keeps (5, 10, 30; `0` = all). Shared by every device:
  versions are on the storage, so one number for all.
- `moved`: `null`, or `{ "to": "drive" | "nextcloud", "at": <ms>, "by": "<deviceId>" }` once the
  library was moved to another storage (see "Moving to another storage"). A device that reads a
  `moved` library stops syncing and shows "Carry moved to <Google Drive|Nextcloud>. Connect it to
  keep syncing."
- A device adds or updates itself in `devices`: `syncs` lists the syncs set up on it (the UI's "also
  on" comes from there), `seen` is written at most once an hour, or at once when the name or `syncs`
  change, so devices don't keep clashing on carry.json. carry.json is written like state.json:
  read, change, write only if unchanged since the read, else start again. Unknown keys are kept as
  read (a newer Carry may add some).

### state.json (one per sync)

```json
{
    "format": 1,
    "rev": 42,
    "files": {
        "SNES/Chrono Trigger.srm": {
            "hash": "9f86d0…",
            "size": 8192,
            "modified": 1765400000000,
            "by": "d7f2a1",
            "deleted": false
        }
    },
    "versions": [
        {
            "id": "20251210T193000Z-d7f2a1",
            "at": 1765395000000,
            "by": "d7f2a1",
            "reason": "replaced",
            "files": ["SNES/Chrono Trigger.srm"],
            "size": 8192
        }
    ]
}
```

- `hash`: SHA-256 of the content, lowercase hex. `size` in bytes. `modified`: the file's
  modification time on the device that sent it (ms since epoch). `by`: that device's id.
- `deleted: true` is a **tombstone**: the file was removed on some device; its last content is in a
  version. A tombstone keeps `hash`, `size` of the removed file and `modified` = when the removal was
  seen.
- `rev` goes up by one at every write. A device reads `state.json`, plans, does the file work, then
  writes `state.json` with `rev + 1` **only if** the storage still has `rev` (Nextcloud: `If-Match`
  with the ETag read; Drive: read the file's `version` field again right before the write and
  compare). If it changed, start the sync again from the new state (at most 3 times, then error).
  Nextcloud's ETag comes from the file's mtime in seconds, inode and size: two writes in one second
  can keep the same ETag. So every conditional write also sends `X-OC-MTime` =
  `max(now, Last-Modified read + 1)` (seconds), and every GET sends `Accept-Encoding: identity`
  (Apache's mod_deflate adds `-gzip` to ETags). A run that starts again never moves or uploads the
  same file twice (it remembers what it already did).
- **Two runs on the same file at the same moment**: the file a run moved into its version may be the
  one the other device had just sent, not the one `state.json` described when it was read. So before
  it starts again, a run looks at what it moved for every path whose entry changed meanwhile: if it
  holds the entry's content, it goes back to `files/<path>` and the merge starts over from there.
  Whoever wins, the other copy is in the versions, once.
- Nextcloud refuses one of two uploads of the same file in the same instant (403, or 423 with file
  locking): that upload is tried again, twice at most, after a random wait (0.4 s to 1.2 s). A refused
  `If-Match` write is never sent again as it is: the run starts again from what is there now.
- `versions`: newest last. `id` = `<UTC yyyymmddTHHMMSSZ>-<deviceId>`; one version per sync run that
  replaced or removed something. `reason`: `replaced` (newer files overwrote these), `removed`
  (deleted on a device), `conflict` (this device's copy lost a conflict: kept here instead of being
  thrown away), `restored` (a restore put another version back; these are the files it replaced).
  `size`: the version's bytes (an older version without it: add up its files on the storage). The
  UI lists versions newest first.

## The merge (per sync, per run)

Inputs, each a map `path → { hash, size, modified, deleted? }`:

- **base**: what this device last saw agree with the storage (kept on the device, per sync);
- **local**: the folder now (hash only computed when `size` or `modified` differ from base: cheap);
- **remote**: `state.json`'s `files`.

For every path in any of the three (sorted, byte order), decide with these rules. "Changed" means
different `hash` (or presence) from base; a tombstone counts as absent.

| Local vs base | Remote vs base | Action                                                         |
| ------------- | -------------- | -------------------------------------------------------------- |
| same          | same           | `none`                                                         |
| changed       | same           | `upload` (or `deleteRemote` if the local file is gone)         |
| same          | changed        | `download` (or `deleteLocal` if the remote one is a tombstone) |
| changed       | changed        | **conflict**, below                                            |

**Conflict** (both changed since base, including "new on both sides" when there is no base):

1. Same content on both sides (same `hash`), or both gone: `adopt` (nothing moves; base takes it).
2. One side deleted, the other changed: the change wins (a deletion never beats an edit).
   Local exists → `upload`. Remote exists → `download`.
3. Both exist, different content: **newest wins** by `modified`. Local newer → `upload`. Remote
   newer or equal (a tie goes to the storage, so every device agrees) → `keepLocal` then
   `download`: this device's copy goes into the run's version with reason `conflict` before it
   is overwritten.

What each action does on the storage:

- `upload`: if a current file exists at `files/<path>`, move it to `versions/<runVersion>/<path>`
  first (reason `replaced`); then write the local file to `files/<path>`; `state.files[path]` =
  the local entry with `by` = this device.
- `deleteRemote`: move `files/<path>` to `versions/<runVersion>/<path>` (reason `removed`); the entry
  becomes a tombstone.
- `download`: write `files/<path>` into the folder (to a temporary name in the same folder, then
  rename over the old one, so a game never reads half a file); set the file's modification time to
  the entry's `modified`.
- `deleteLocal`: remove the file from the folder (its content is already in a version).
- `keepLocal`: upload the local file to `versions/<runVersion>/<path>` (reason `conflict`), then the
  `download` runs.
- `adopt`: nothing.

After a run, base = the new remote state for this sync (non-deleted entries). A run whose file work
failed half-way writes nothing to `state.json` and keeps the old base: the next run picks up.

The version's reason comes from the actions that put files in it: only `keepLocal` → `conflict`,
only `deleteRemote` → `removed`, otherwise `replaced`. A run with no versioned files adds no version.
A file to move into a version that is already gone from the storage is skipped (the run goes on). A
download whose SHA-256 doesn't match its entry starts the run again; after 3 tries it fails with "A
file on <storage> doesn't match its record. Sync again in a moment." Every run ends with a
`progress` null event.

**Never sync while a file is still being written**: a file whose `modified` is less than 3 s old is
left for the next run (the run says `waiting`).

### Keeping versions

After each run that added a version, drop the oldest versions (their `versions/<id>/` folders and
entries) until at most `keepVersions` remain (`0` = keep all). Tombstones older than 90 days whose
content is in no kept version are removed from `files`.

### Restoring a version

Restore version V of a sync: for each file in V, the current file (if any) goes into a new version
with reason `restored`, then `versions/V/<path>` is copied to `files/<path>` with `modified` = now
and `by` = this device. Then a normal run downloads it. Restoring never deletes the version restored.

## When a device syncs

Chosen on each device (Settings → Sync), not shared:

| `when`     | What it does                                                                    |
| ---------- | ------------------------------------------------------------------------------- |
| `change`   | Watches the folders: a run 10 s after the last change, plus the catch-ups below |
| `schedule` | A run every `every` minutes (15, 30, 60, 360, 1440), and when Carry is opened   |
| `manual`   | Only when you tap **Sync now**                                                  |

**Catch-ups** (`change` only) bring what other devices changed before you start playing or
working, so nobody has to tap Sync now:

- At start (boot, login, the service starting).
- When Carry is opened or comes back to the front (the UI calls `opened`, bridge.md). A device with
  no folder of its own, or in `manual`, only reads `carry.json` then (at most every 15 s), so the
  folders the other devices added show up under "On your other devices".
- Android: when the phone is unlocked (`ACTION_USER_PRESENT`), or when its screen turns on if it has
  no lock screen, and when the network comes back.
- Linux: when the machine wakes from sleep (logind's `PrepareForSleep(false)`: the Steam Deck's
  usual way back) and when the network comes back.
- A light check every 5 minutes: per sync, only `state.json`'s version is read (Drive: the
  file's `version`; Nextcloud: a depth-0 PROPFIND for its ETag). A full run only for the syncs
  whose `state.json` changed since this device's last run. Nothing is downloaded otherwise.

A catch-up runs at most once a minute (the triggers often come together: unlock, network, open) and
never while a run is going (one is queued instead). Asked again within that minute, a device does the
light check right away, so a save another device just sent still comes before the game starts. One
that couldn't reach the storage doesn't count: the network coming back tries at once (Android; Linux
tries again a little later). A catch-up is a normal run: it also uploads what
changed here. The 6-hourly run of earlier versions is replaced by these.

Defaults: `when: change`, `every: 60`, `wifiOnly: true`, `keepVersions: 10`. `wifiOnly` is Android
only (Linux ignores it); catch-ups respect it, **Sync now** doesn't (it always works, also on mobile
data). A background run that fails only because there is no network says nothing (no
notification); other failures leave one.

## Changing a folder, disconnecting

Picking another folder for a sync, or disconnecting the storage, forgets the base of that sync (or of
all): merged against the old base, the new folder's missing files would read as deletions and be
removed from the storage. The next run is a first run (below).

## Adding a sync on a second device

The library lists the sync with its preset. On a device where it has no folder yet, the UI shows it
under "On your other devices" with **Set up here**: the preset's folder is found if it exists, or you
pick one. The first run merges with an empty base: files only on one side are copied over, files on
both sides follow the conflict rules (newest wins, the loser kept as a version). Nothing is ever lost.

## Moving to another storage

From Settings → Storage → **Move to another storage**: connect the new one, then the device copies
`Carry/` as it is (carry.json last), checks every file's size, sets `moved` in the old `carry.json`,
and uses the new storage from then on. The old files stay where they were (the UI says so). Other
devices see `moved` and ask to connect the new storage; they keep their folders and bases.

## Presets

`presets/presets.json` is the one list of known games and emulators, read by all three parts. Each
preset says where its saves usually are on each platform (the first path that exists wins) and what
to skip. See the file's own `"//"` notes.

## Errors written for people

Native sides return messages ready to show, ending with a period: "Google Drive refused the sign-in.
Connect again.", "Nextcloud can't be reached.", "No space left on Google Drive.", "Can't read this
folder. Allow file access in Settings.". Codes (for the UI to act on) are in [bridge.md](bridge.md).

## A run cut half-way

A run that stops before its state.json write (no network, the app killed) must not upload the same
file again or make a version of a file over an identical copy. Each side remembers what it already
did, its own way: Android keeps a run journal per sync on the phone (`files/journals/<id>.jsonl`,
cleared once state.json is written); Linux tags every upload with its content (Nextcloud's
`OC-Checksum` header, Drive's `appProperties`; a keyed tag for encrypted syncs, so no plain hash
reaches the storage) and checks the tag before replacing a file. Pause (`pauseSync`) is such a cut:
the next run goes on from where it stopped.

Nextcloud: a PUT or MOVE whose folder is missing (409, or 404) makes only the missing folders, from
the deepest up (MKCOL; 409 means its parent is missing too), never the whole path from `Carry/`
again: a 3DS save sits 10 folders deep.
