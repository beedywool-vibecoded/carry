// The one interface between the UI and the native side that does the syncing (docs/bridge.md):
// Android's Capacitor plugin `Carry` (android/…/CarryPlugin.kt), Linux's Tauri app (linux/app, which
// passes each call to carryd), or the browser's stand-in (fake.ts) for development and screenshots.
// Every shape here is a contract with both native sides: change docs/bridge.md, then all three.
// No Vue here: node tests import it.

export type Platform = 'android' | 'linux';
export type StorageKind = 'drive' | 'nextcloud';
export type When = 'change' | 'schedule' | 'manual';

export interface Device {
    id: string;
    name: string;
    platform: Platform;
}

export interface StorageInfo {
    kind: StorageKind;
    /** The account as the storage names it: an e-mail (Drive), user@server (Nextcloud) */
    account: string;
}

export interface Settings {
    when: When;
    /** Minutes between runs when `when` is 'schedule' (15, 30, 60, 360, 1440) */
    every: number;
    /** Android only: no automatic run on mobile data */
    wifiOnly: boolean;
    /** Shared by every device (carry.json): 5, 10, 30, or 0 for all */
    keepVersions: number;
    /** Automatic runs and catch-ups wait for the charger (docs/options.md §4) */
    chargingOnly: boolean;
    /** A sync whose preset has `apps` waits while one of them is open */
    pauseWhilePlaying: boolean;
    /** A quiet notification when a background run brought files from another device */
    notifyNew: boolean;
    /** KB/s for all transfers together: 0 (none), 1024, 5120, 10240 */
    speedLimit: number;
}

export type SyncMode = 'both' | 'send';

/**
 * One sync as this device sees it. `folder` null: the sync is in the library (made on another
 * device) but has no folder here yet ("Set up here").
 */
export interface SyncInfo {
    id: string;
    name: string;
    /** A preset id from presets/presets.json, or '' for a folder picked by hand */
    preset: string;
    folder: string | null;
    state: 'ok' | 'syncing' | 'waiting' | 'error' | 'off';
    /** ms since epoch of the last run that finished, 0 = never */
    lastSync: number;
    /** Written for people, shown as is ("Can't read this folder. Allow file access in Settings.") */
    error: string;
    /** Files and bytes in the sync now (from state.json, tombstones left out) */
    files: number;
    size: number;
    /** Names of the other devices that have this sync set up */
    devices: string[];
    /** This device only: both ways, or send only (docs/options.md §2) */
    mode: SyncMode;
    /** Send only: a file deleted here stays on the storage */
    keepDeleted: boolean;
    /** Shared: the person's skip patterns (§3) */
    skip: string[];
    /** Encrypted with its own passphrase (§7) */
    encrypted: boolean;
    /** Encrypted and the passphrase isn't known here yet: no run until `unlock` */
    locked: boolean;
    /** '' or why it waits, written for people ("Waiting for the charger.") */
    waiting: string;
}

export interface Access {
    /** Android: All files access. Linux: always true */
    files: boolean;
    /** Android: the "Syncing" notification of the watcher (only needed for 'change') */
    notifications: boolean;
    /** Android: not stopped by battery saving (only needed for 'change' and 'schedule') */
    battery: boolean;
    /** Android: Usage access, for "Wait while playing" (Linux: always true) */
    usage: boolean;
}

export interface Status {
    device: Device;
    /** null: no storage connected yet (first run shows the Connect page) */
    storage: StorageInfo | null;
    /** The library was moved to another storage by another device: connect that one */
    moved: StorageKind | null;
    syncs: SyncInfo[];
    settings: Settings;
    access: Access;
    /** A run is going on (any sync) */
    busy: boolean;
}

export interface Version {
    id: string;
    at: number;
    /** The device's name (or 'Another device' when it's no longer in the library) */
    device: string;
    reason: 'replaced' | 'removed' | 'conflict' | 'restored';
    files: number;
    size: number;
}

/** A preset found (or not) on this device */
export interface Detected {
    preset: string;
    /** The first candidate that exists, or null */
    folder: string | null;
    /** The folder exists but Android 11+ won't let Carry read it (under Android/data) */
    blocked: boolean;
    /** Marker presets (Obsidian, Logseq): the other folders found */
    others?: string[];
}

/** One run that changed something, newest first (state.json `activity`) */
export interface ActivityItem {
    at: number;
    /** The device's name, or 'Another device' */
    device: string;
    up: number;
    down: number;
    removed: number;
    conflicts: number;
    /** The first 10 paths the run changed */
    paths: string[];
}

/** A file on the storage (now, or in a version) */
export interface StoredFile {
    path: string;
    size: number;
    modified: number;
}

/** A Steam or PC game from Ludusavi's manifest (Linux only) */
export interface PcGame {
    name: string;
    /** The save folder that exists on this machine, or null */
    folder: string | null;
}

export interface Progress {
    /** What is going on, written for people ("Copying to Nextcloud", "Restoring") */
    label: string;
    done: number;
    total: number;
    /** The sync whose run this is (a sync's run only, not a move or a restore) */
    id?: string;
}

export type ErrorCode =
    | 'auth' // the storage refused: connect again
    | 'offline' // no network, or the storage can't be reached
    | 'space' // the storage is full
    | 'access' // a folder can't be read or written (Android: All files access)
    | 'busy' // a run or a move is already going on
    | 'cancelled' // the person closed the sign-in page or cancelled
    | 'locked' // an encrypted sync needs its passphrase, or it was wrong
    | 'io'; // anything else

export interface CarryBridge {
    status(): Promise<Status>;
    /** Opens Google's sign-in; resolves once connected */
    connectDrive(): Promise<Status>;
    /** Opens Nextcloud's sign-in page (Login Flow v2) for that server; resolves once connected */
    connectNextcloud(o: { server: string }): Promise<Status>;
    /** Forget the storage on this device (nothing is deleted anywhere) */
    disconnect(): Promise<Status>;
    /** Copy the whole library to another storage, then use it (progress events while it runs) */
    moveStorage(o: { to: StorageKind; server?: string }): Promise<Status>;
    detect(): Promise<Detected[]>;
    /** Linux only: search Ludusavi's manifest */
    searchPcGames(o: { query: string }): Promise<PcGame[]>;
    /** The system's folder picker; null when cancelled */
    pickFolder(): Promise<{ folder: string | null }>;
    /** A new sync in the library, with this device's folder */
    addSync(o: { name: string; preset: string; folder: string; passphrase?: string }): Promise<Status>;
    /** Set up (or change) this device's folder for a sync */
    setFolder(o: { id: string; folder: string }): Promise<Status>;
    renameSync(o: { id: string; name: string }): Promise<Status>;
    /** everywhere: remove it from the library and the storage; else only stop syncing here. A run of
     * it going on is paused first. */
    removeSync(o: { id: string; everywhere: boolean }): Promise<Status>;
    /** The UI is open or back in front: a catch-up in the background (sync.md), answers at once */
    opened(): Promise<void>;
    /**
     * Its run going on stops after the file in progress; automatic runs skip it (waiting "Paused.
     * Tap Sync now to go on.") until Sync now, or until Carry starts again. Nothing is lost: the
     * next run goes on from where this one stopped.
     */
    pauseSync(o: { id: string }): Promise<Status>;
    /** A run now (one sync, or all), on any network; resolves when it is done */
    syncNow(o: { id?: string }): Promise<Status>;
    versions(o: { id: string }): Promise<{ versions: Version[] }>;
    /** Direction and skip patterns (skip is shared: carry.json) */
    setSyncOptions(o: { id: string; mode?: SyncMode; keepDeleted?: boolean; skip?: string[] }): Promise<Status>;
    /** On: a new encrypted sync replaces it (progress "Encrypting"); null: back to plain files */
    setEncryption(o: { id: string; passphrase: string | null }): Promise<Status>;
    changePassphrase(o: { id: string; old: string; passphrase: string }): Promise<Status>;
    /** Rejects with `locked` ("Wrong passphrase.") */
    unlock(o: { id: string; passphrase: string }): Promise<Status>;
    activity(o: { id: string }): Promise<{ items: ActivityItem[] }>;
    /** What the storage holds now, or in a version, sorted by path */
    listFiles(o: { id: string; version?: string }): Promise<{ items: StoredFile[] }>;
    /** Saved to Downloads/Carry/<sync name>/<path>; answers the full path */
    saveFile(o: { id: string; path: string; version?: string }): Promise<{ saved: string }>;
    restore(o: { id: string; version: string }): Promise<Status>;
    setSettings(o: Partial<Settings>): Promise<Status>;
    renameDevice(o: { name: string }): Promise<Status>;
    /** Android: open the system screen for that access */
    requestAccess(o: { kind: keyof Access }): Promise<void>;
    /** Android: download the APK and open the installer; Linux: open the release page */
    installUpdate(o: { url: string }): Promise<void>;
    openUrl(o: { url: string }): Promise<void>;
    /** The status changed (a run started or ended, another device's change came in) */
    onStatus(cb: (s: Status) => void): () => void;
    onProgress(cb: (p: Progress | null) => void): () => void;
    /** Android: a notification, the widget or the tile asks for a page ("/sync/<id>") */
    onOpen(cb: (path: string) => void): () => void;
}

/** A failed call, as both native sides reject: a code to act on and a message to show */
export interface BridgeError {
    code: ErrorCode;
    message: string;
}

export function bridgeError(e: unknown): BridgeError {
    const o = (typeof e === 'object' && e !== null ? e : {}) as { code?: unknown; message?: unknown };
    const codes: ErrorCode[] = ['auth', 'offline', 'space', 'access', 'busy', 'cancelled', 'locked', 'io'];
    const code = codes.includes(o.code as ErrorCode) ? (o.code as ErrorCode) : 'io';
    const message = typeof o.message === 'string' && o.message ? o.message : 'Something went wrong.';
    return { code, message };
}
