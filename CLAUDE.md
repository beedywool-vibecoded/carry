# Carry

Carry keeps any folder (documents, photos, game saves…) the same on Android phones, Android handhelds and Linux PCs /
Steam Deck, through the person's **Google Drive** or **Nextcloud**: one storage at a time, with
"Move to another storage". **No server**: each device talks to the storage itself. Files stay plain
on the storage; a change on two devices keeps the newest and turns the other into a version (how
many versions: Settings, shared by all devices). Syncing happens when a file changes, on a
schedule, or only on Sync now (Settings, per device). Any folder works; presets find the save folders of RetroArch and
the usual emulators; Steam and PC games come from Ludusavi's list (Linux).

It is built like its siblings **Shield** and **Beacon** (`../shield`, `../beacon`): the UI is the
owner's app template on the kit, **`@beedywool/kit`**, built from `web/`. **Read the kit's
docs/design.md (`web/node_modules/@beedywool/kit/docs/design.md`) before changing anything
visible**, and keep the UI grandpa-simple: one clear path per page, few options. The same `web/dist`
runs in two shells:

- **Android** (`android/`): Capacitor, Kotlin does the syncing (plugin `Carry`).
- **Linux** (`linux/`): `carryd`, a Rust service (systemd user unit, runs in Steam Deck's Game
  Mode), and `carry`, a Tauri tray app that shows this UI and passes calls to carryd.

Native code (Kotlin, Rust) stays in this repo: it never goes into the kit, and Carry never needs a
kit release of its own.

## The contracts

| File                                     | What                                                                                               |
| ---------------------------------------- | -------------------------------------------------------------------------------------------------- |
| [docs/sync.md](docs/sync.md)             | The storage layout (carry.json, state.json, files/, versions/), the merge, versions, moves         |
| [docs/options.md](docs/options.md)       | Per-folder and per-device options, presets format 2, encryption, files, tile and widget, Game Mode |
| [docs/bridge.md](docs/bridge.md)         | How the UI calls each native side (Capacitor plugin, Unix socket + Tauri command)                  |
| `web/src/lib/bridge.ts`                  | Every shape the UI and both native sides exchange (`Status`, `SyncInfo`, `Version`…)               |
| `spec/fixtures/merge.json`               | The merge's cases: Kotlin, Rust and `spec/merge.mjs` (the reference) must all pass them            |
| `spec/fixtures/skip.json`, `crypto.json` | The skip patterns' cases and the encryption's test vectors, same rule                              |
| `presets/presets.json`                   | The known games and emulators, read by all three parts                                             |

Change a rule in docs/ first, then the fixtures, then **both** native sides and the UI.

## Layout

| Path                                                  | What                                                                                         |
| ----------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| `web/src/app.ts`, `main.ts`, `icons.ts`, `styles.css` | Name, mark (`backpack`), sections, theme; the kit's install (`pwa: false`, no sign-in)       |
| `web/src/lib/native.ts`                               | Picks the bridge: Capacitor (Android), Tauri (Linux) or the fake (a plain browser)           |
| `web/src/lib/fake.ts`                                 | The in-memory stand-in (dev, screenshots), `window.carryFake`, `window.carryFakeInit`        |
| `web/src/lib/state.ts`, `words.ts`, `presets.ts`      | The status store and `act()`; shared words (states, storages, folders); presets for UI       |
| `web/src/views/`                                      | Folders (home), a folder (`/sync/:id`: where, versions, restore), Settings                   |
| `web/src/components/`                                 | Connect card, Add a folder dialog, sync card, notes (access, moved), server and move dialogs |
| `android/`                                            | The Android app: see `android/README-android.md`                                             |
| `linux/`                                              | carryd, the Tauri app, install script: see `linux/README-linux.md`                           |
| `tools/screenshots.mjs`                               | Every page and dialog from the built UI with the fake bridge                                 |

## Rules

- The template's rules hold (`../app-template/CLAUDE.md`): never edit a kit file, no hard-coded
  colors, nothing pops, kit components instead of browser controls, sentence case, short texts
  ending with a period, no "please", no "!".
- No Claude or AI credit in git: no `Co-Authored-By: Claude`, "Generated with Claude Code" or
  `Claude-Session` line in commits, tags, pull requests or release notes.
- Messages from the native sides are written for people and shown as is (bridge.md).
- Nothing is ever lost: a file only leaves the storage's `files/` by becoming a version.
- Heavy commands (vue-tsc, vite build, Gradle, cargo) one at a time, under
  `systemd-run --user --scope -p MemoryMax=3G`.
- Screenshots of every feature in `screenshots/<web/package.json version>/<feature>/`:

```sh
cd web && npm run build && npx vite preview --port 4173 &
CHROMIUM=/usr/bin/google-chrome-stable PW_MODULES=<node_modules with playwright-core> \
    node tools/screenshots.mjs http://localhost:4173 screenshots/0.1.0
```

## Commands

```sh
npm install && npm run format:check && npm run lint     # root: format and lint everything
node --test spec/*.test.mjs                             # the shared cases (merge, skip, crypto)
cd web && npm install && npm run build && npm test      # vue-tsc + vite, then node:test
cd web && npm run icons                                 # the icon font, after adding a name to icons.ts
```

Android and Linux builds: their READMEs.
