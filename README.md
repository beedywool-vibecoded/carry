# Carry

Your files, on every device. Carry keeps any folder the same on Android phones, Android handhelds
(Retroid, Odin…) and Linux PCs or the Steam Deck, through your **Google Drive** or your
**Nextcloud**: documents, photos, notes, game saves.

- **Add a folder**: pick any folder. For game saves, Carry finds the folder of RetroArch, Dolphin, PPSSPP, DuckStation, PCSX2 /
  NetherSX2, melonDS, Azahar / Lime3DS / Citra and the Switch emulators. On Linux, search any Steam
  or PC game (Ludusavi's list).
- **On your other devices**, the folder shows up with **Set up here**.
- **Nothing is lost**: when the same file changed on two devices, the newest wins and the other is
  kept as a version. Every folder has its versions, each one restorable in one tap. Keep 5, 10, 30 or
  all of them.
- **When to sync**, per device: when a file changes, on a schedule, or only when you tap Sync now.
  Wi-Fi only on Android (Sync now always works).
- **One storage at a time**: Google Drive (Carry only sees its own folder) or Nextcloud (signed in on
  its own page). **Move to another storage** copies everything there; the old copy stays.

No account and no server of its own: each device talks to your storage itself, and the files there
stay plain (`Carry/syncs/<id>/files/…`).

Carry's UI is Vue 3 on the shared kit (`@beedywool/kit`), the same on both platforms. Android is a
Capacitor app with the syncing in Kotlin; Linux is a small Rust service (`carryd`) and a Tauri tray
app. [CLAUDE.md](CLAUDE.md) explains the structure, [docs/sync.md](docs/sync.md) how syncing works.

## Install

Every release on GitHub ([Releases](https://github.com/beedywool-vibecoded/carry/releases)) has:

- `carry-<version>.apk`: Android. Open it on the phone; the first time, Android asks you to allow
  installs from the browser. Then **Settings → Phone access**: allow **Files** (Android's All files
  access, needed to read and write save folders), and for automatic syncing **Notifications** and
  **Background**.
- The Linux build and `install.sh`: see [linux/README-linux.md](linux/README-linux.md). On the Steam
  Deck everything installs in your home folder (SteamOS updates keep it), and syncing also runs in
  Game Mode.

Use the same storage on every device: the first one connects it, the others connect the same
account and see your games under **On your other devices**.

### Android 11+ and `Android/data`

Android doesn't let other apps read `Android/data/<app>/`. Emulators that keep their saves there
(NetherSX2, the Switch emulators, Dolphin's default) need their user folder moved out of it, in the
emulator's own settings. Carry says how when it finds one.

## Build

Android: [android/README-android.md](android/README-android.md). Linux:
[linux/README-linux.md](linux/README-linux.md). The UI alone, in a browser, with a fake device
(`window.carryFake` in the console):

```sh
npm install && cd web && npm install && npm run dev
```
