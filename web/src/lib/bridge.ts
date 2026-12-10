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
}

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
}

export interface Access {
    /** Android: All files access. Linux: always true */
    files: boolean;
    /** Android: the "Syncing" notification of the watcher (only needed for 'change') */
    notifications: boolean;
    /** Android: not stopped by battery saving (only needed for 'change' and 'schedule') */
    battery: boolean;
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
}

export type ErrorCode =
    | 'auth' // the storage refused: connect again
    | 'offline' // no network, or the storage can't be reached
    | 'space' // the storage is full
    | 'access' // a folder can't be read or written (Android: All files access)
    | 'busy' // a run or a move is already going on
    | 'cancelled' // the person closed the sign-in page or cancelled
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
    addSync(o: { name: string; preset: string; folder: string }): Promise<Status>;
    /** Set up (or change) this device's folder for a sync */
    setFolder(o: { id: string; folder: string }): Promise<Status>;
    renameSync(o: { id: string; name: string }): Promise<Status>;
    /** everywhere: remove it from the library and the storage; else only stop syncing here */
    removeSync(o: { id: string; everywhere: boolean }): Promise<Status>;
    /** A run now (one sync, or all), on any network; resolves when it is done */
    syncNow(o: { id?: string }): Promise<Status>;
    versions(o: { id: string }): Promise<{ versions: Version[] }>;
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
}

/** A failed call, as both native sides reject: a code to act on and a message to show */
export interface BridgeError {
    code: ErrorCode;
    message: string;
}

export function bridgeError(e: unknown): BridgeError {
    const o = (typeof e === 'object' && e !== null ? e : {}) as { code?: unknown; message?: unknown };
    const codes: ErrorCode[] = ['auth', 'offline', 'space', 'access', 'busy', 'cancelled', 'io'];
    const code = codes.includes(o.code as ErrorCode) ? (o.code as ErrorCode) : 'io';
    const message = typeof o.message === 'string' && o.message ? o.message : 'Something went wrong.';
    return { code, message };
}
