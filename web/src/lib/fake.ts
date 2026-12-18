// The browser's stand-in for the native side (docs/bridge.md, "Browser"): the same interface, in
// memory, so every page and dialog can be shown and screenshotted without a phone or carryd. Driven
// from the console by `window.carryFake`: reset(), state('empty' | 'connected' | 'moved' | 'noaccess' | 'error'),
// fail(code) (the next call rejects), platform('android' | 'linux'); `window.carryFakeInit` sets the start.
// No Vue here: node tests import it.
import type {
    ActivityItem,
    BridgeError,
    CarryBridge,
    Detected,
    ErrorCode,
    PcGame,
    Platform,
    Progress,
    Settings,
    Status,
    StoredFile,
    SyncInfo,
    Version,
} from './bridge';

const PAUSED = 'Paused. Tap Sync now to go on.';

const MIN = 60_000;
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** A sync's 0.2 fields at their defaults */
const PLAIN = (): Pick<SyncInfo, 'mode' | 'keepDeleted' | 'skip' | 'encrypted' | 'locked' | 'waiting'> => ({
    mode: 'both',
    keepDeleted: true,
    skip: [],
    encrypted: false,
    locked: false,
    waiting: '',
});

function sample(now: number, platform: Platform): Status {
    const phone = platform === 'android';
    const syncs: SyncInfo[] = [
        {
            ...PLAIN(),
            skip: ['*.tmp', '.git/'],
            encrypted: true,
            id: 'doc4k2',
            name: 'Documents',
            preset: 'documents',
            folder: phone ? '/storage/emulated/0/Documents' : '/home/deck/Documents',
            state: 'ok',
            lastSync: now - 2 * MIN,
            error: '',
            files: 214,
            size: 96_400_000,
            devices: [phone ? 'Steam Deck' : 'Pixel 9'],
        },
        {
            ...PLAIN(),
            id: 'k3m9x2',
            name: 'RetroArch saves',
            preset: 'retroarch-saves',
            folder:
                platform === 'android'
                    ? '/storage/emulated/0/RetroArch/saves'
                    : '/home/deck/Emulation/saves/retroarch/saves',
            state: 'ok',
            lastSync: now - 4 * MIN,
            error: '',
            files: 37,
            size: 2_310_000,
            devices: ['Steam Deck', 'Retroid Pocket 5'],
        },
        {
            ...PLAIN(),
            id: 'p8s2a1',
            name: 'PPSSPP',
            preset: 'ppsspp',
            folder:
                platform === 'android' ? '/storage/emulated/0/PSP/SAVEDATA' : '/home/deck/.config/ppsspp/PSP/SAVEDATA',
            state: 'ok',
            lastSync: now - 26 * MIN,
            error: '',
            files: 112,
            size: 14_800_000,
            devices: ['Steam Deck'],
        },
        {
            ...PLAIN(),
            id: 'cam9q1',
            name: 'Camera',
            preset: 'camera',
            mode: 'send',
            folder: phone ? '/storage/emulated/0/DCIM/Camera' : null,
            state: phone ? 'ok' : 'off',
            lastSync: phone ? now - 40 * MIN : 0,
            error: '',
            files: 1840,
            size: 5_210_000_000,
            devices: phone ? [] : ['Pixel 9'],
        },
        {
            ...PLAIN(),
            id: 'd0lph1',
            name: 'Dolphin (GameCube)',
            preset: 'dolphin-gc',
            folder: null,
            state: 'off',
            lastSync: 0,
            error: '',
            files: 4,
            size: 33_600_000,
            devices: ['Steam Deck'],
        },
    ];
    return {
        device:
            platform === 'android'
                ? { id: 'd7f2a1', name: 'Pixel 9', platform }
                : { id: 'e1c4b9', name: 'Steam Deck', platform },
        storage: { kind: 'drive', account: 'you@gmail.com' },
        moved: null,
        syncs,
        settings: {
            when: 'change',
            every: 60,
            wifiOnly: true,
            keepVersions: 10,
            chargingOnly: false,
            pauseWhilePlaying: false,
            notifyNew: false,
            speedLimit: 0,
        },
        access: { files: true, notifications: true, battery: true, usage: platform === 'linux' },
        busy: false,
    };
}

function versionsOf(now: number): Version[] {
    return [
        { id: 'v5', at: now - 4 * MIN, device: 'Steam Deck', reason: 'replaced', files: 1, size: 8192 },
        { id: 'v4', at: now - 3 * 60 * MIN, device: 'Pixel 9', reason: 'conflict', files: 1, size: 8192 },
        { id: 'v3', at: now - 26 * 60 * MIN, device: 'Retroid Pocket 5', reason: 'replaced', files: 3, size: 24_576 },
        { id: 'v2', at: now - 3 * 24 * 60 * MIN, device: 'Steam Deck', reason: 'removed', files: 1, size: 2048 },
        { id: 'v1', at: now - 9 * 24 * 60 * MIN, device: 'Pixel 9', reason: 'restored', files: 2, size: 16_384 },
    ];
}

function activityOf(now: number): ActivityItem[] {
    return [
        {
            at: now - 4 * MIN,
            device: 'Steam Deck',
            up: 2,
            down: 0,
            removed: 0,
            conflicts: 0,
            paths: ['Pokemon Emerald.srm', 'Zelda - Minish Cap.srm'],
        },
        {
            at: now - 3 * 60 * MIN,
            device: 'Pixel 9',
            up: 1,
            down: 1,
            removed: 0,
            conflicts: 1,
            paths: ['Pokemon Emerald.srm'],
        },
        {
            at: now - 26 * 60 * MIN,
            device: 'Retroid Pocket 5',
            up: 3,
            down: 0,
            removed: 1,
            conflicts: 0,
            paths: ['Metroid Fusion.srm', 'old.srm', 'Wario Land 4.srm'],
        },
    ];
}

function filesOf(now: number): StoredFile[] {
    const f = (path: string, size: number, h: number) => ({ path, size, modified: now - h * 60 * MIN });
    return [
        f('Metroid Fusion.srm', 32_768, 26),
        f('Pokemon Emerald.srm', 131_072, 0.1),
        f('Wario Land 4.srm', 8192, 26),
        f('Zelda - Minish Cap.srm', 8192, 0.1),
        f('extras/cheats/emerald.cht', 412, 300),
        f('extras/notes.txt', 96, 900),
    ];
}

const DETECTED: Record<Platform, Detected[]> = {
    android: [
        { preset: 'documents', folder: '/storage/emulated/0/Documents', blocked: false },
        { preset: 'camera', folder: '/storage/emulated/0/DCIM/Camera', blocked: false },
        {
            preset: 'obsidian',
            folder: '/storage/emulated/0/Documents/Notes',
            blocked: false,
            others: ['/storage/emulated/0/Documents/Work notes'],
        },
        { preset: 'retroarch-saves', folder: '/storage/emulated/0/RetroArch/saves', blocked: false },
        { preset: 'retroarch-states', folder: '/storage/emulated/0/RetroArch/states', blocked: false },
        { preset: 'ppsspp', folder: '/storage/emulated/0/PSP/SAVEDATA', blocked: false },
        {
            preset: 'dolphin-gc',
            folder: '/storage/emulated/0/Android/data/org.dolphinemu.dolphinemu/files/GC',
            blocked: true,
        },
        {
            preset: 'switch',
            folder: '/storage/emulated/0/Android/data/dev.eden.eden_emulator/files/nand/user/save',
            blocked: true,
        },
    ],
    linux: [
        { preset: 'documents', folder: '/home/deck/Documents', blocked: false },
        { preset: 'retroarch-saves', folder: '/home/deck/Emulation/saves/retroarch/saves', blocked: false },
        { preset: 'retroarch-states', folder: '/home/deck/Emulation/saves/retroarch/states', blocked: false },
        { preset: 'dolphin-gc', folder: '/home/deck/Emulation/saves/dolphin/GC', blocked: false },
        { preset: 'duckstation', folder: '/home/deck/Emulation/saves/duckstation/saves', blocked: false },
    ],
};

const PC_GAMES: PcGame[] = [
    { name: 'Hollow Knight', folder: '/home/deck/.config/unity3d/Team Cherry/Hollow Knight' },
    {
        name: 'Hades',
        folder: '/home/deck/.local/share/Steam/steamapps/compatdata/1145360/pfx/drive_c/users/steamuser/Documents/Saved Games/Hades',
    },
    { name: 'Hades II', folder: null },
    { name: 'Celeste', folder: '/home/deck/.local/share/Celeste/Saves' },
    { name: 'Stardew Valley', folder: '/home/deck/.config/StardewValley/Saves' },
    { name: 'Hollow Knight: Silksong', folder: null },
];

export type FakeState = 'empty' | 'connected' | 'moved' | 'noaccess' | 'error' | 'locked' | 'waiting';
export interface FakeInit {
    platform?: Platform;
    state?: FakeState;
    delay?: number;
}

export interface FakeControl {
    reset(): void;
    state(s: FakeState): void;
    fail(code: ErrorCode, message?: string): void;
    platform(p: Platform): void;
    /** Milliseconds a sync, a connect or a move takes */
    delay: number;
}

export function fakeBridge(): CarryBridge {
    let platform: Platform = 'android';
    let st = sample(Date.now(), platform);
    let failNext: BridgeError | null = null;
    const statusCbs = new Set<(s: Status) => void>();
    const progressCbs = new Set<(p: Progress | null) => void>();
    const control: FakeControl = {
        delay: 1600,
        reset() {
            st = sample(Date.now(), platform);
            emit();
        },
        state(s) {
            st = sample(Date.now(), platform);
            if (s === 'empty') st.storage = null;
            if (s === 'moved') st.moved = 'nextcloud';
            if (s === 'noaccess') st.access = { files: false, notifications: false, battery: false, usage: false };
            if (s === 'locked') {
                const doc = st.syncs[0]!;
                Object.assign(doc, { folder: null, state: 'off', locked: true, lastSync: 0 });
            }
            if (s === 'waiting') {
                const ra = st.syncs.find((x) => x.id === 'k3m9x2')!;
                Object.assign(ra, { state: 'waiting', waiting: 'Waiting for RetroArch to close.' });
            }
            if (s === 'error') {
                const first = st.syncs[0]!;
                first.state = 'error';
                first.error = 'Google Drive refused the sign-in. Connect again.';
            }
            emit();
        },
        fail(code, message = 'Something went wrong.') {
            failNext = { code, message };
        },
        platform(p) {
            platform = p;
            control.reset();
        },
    };

    const copy = (): Status => structuredClone(st);
    function emit() {
        const s = copy();
        statusCbs.forEach((cb) => cb(s));
    }
    async function step<T>(fn: () => T | Promise<T>, ms = 120): Promise<T> {
        await wait(ms);
        if (failNext) {
            const e = failNext;
            failNext = null;
            throw e;
        }
        return fn();
    }
    const done = async (fn: () => void, ms?: number) =>
        step(() => {
            fn();
            emit();
            return copy();
        }, ms);
    const find = (id: string) => {
        const s = st.syncs.find((x) => x.id === id);
        if (!s) throw { code: 'io', message: 'This folder is no longer in Carry.' } satisfies BridgeError;
        return s;
    };
    async function long(label: string, total: number) {
        for (let i = 0; i <= total; i++) {
            progressCbs.forEach((cb) => cb({ label, done: i, total }));
            await wait(control.delay / total);
        }
        progressCbs.forEach((cb) => cb(null));
    }

    if (typeof window !== 'undefined') {
        const w = window as unknown as { carryFake: FakeControl; carryFakeInit?: FakeInit };
        w.carryFake = control;
        // Set before the page loads (tools/screenshots.mjs): where it starts
        const init = w.carryFakeInit;
        if (init?.platform) platform = init.platform;
        if (init?.delay !== undefined) control.delay = init.delay;
        st = sample(Date.now(), platform);
        if (init?.state) control.state(init.state);
    }

    return {
        status: () => step(copy, 60),
        connectDrive: () => done(() => (st.storage = { kind: 'drive', account: 'you@gmail.com' }), control.delay),
        connectNextcloud: ({ server }) =>
            done(() => {
                const host = server.replace(/^https?:\/\//, '').replace(/\/.*$/, '');
                st.storage = { kind: 'nextcloud', account: `you@${host}` };
                st.moved = null;
            }, control.delay),
        disconnect: () => done(() => (st.storage = null)),
        async moveStorage({ to, server }) {
            await long(to === 'drive' ? 'Copying to Google Drive' : 'Copying to Nextcloud', 40);
            return done(() => {
                const host = (server ?? '').replace(/^https?:\/\//, '').replace(/\/.*$/, '');
                st.storage =
                    to === 'drive'
                        ? { kind: 'drive', account: 'you@gmail.com' }
                        : { kind: 'nextcloud', account: `you@${host}` };
            });
        },
        detect: () => step(() => structuredClone(DETECTED[platform]), 200),
        searchPcGames: ({ query }) =>
            step(() => {
                if (platform !== 'linux') return [];
                const q = query.trim().toLowerCase();
                return PC_GAMES.filter((g) => !q || g.name.toLowerCase().includes(q)).slice(0, 30);
            }, 250),
        pickFolder: () =>
            step(() => ({
                folder: platform === 'android' ? '/storage/emulated/0/Games/Saves' : '/home/deck/Games/Saves',
            })),
        addSync: ({ name, preset, folder, passphrase }) =>
            done(() => {
                st.syncs.push({
                    ...PLAIN(),
                    skip: [],
                    encrypted: Boolean(passphrase),
                    id: Math.random().toString(36).slice(2, 8),
                    name,
                    preset,
                    folder,
                    state: 'ok',
                    lastSync: Date.now(),
                    error: '',
                    files: 12,
                    size: 480_000,
                    devices: [],
                });
            }, 500),
        setFolder: ({ id, folder }) =>
            done(() => {
                const s = find(id);
                s.folder = folder;
                s.state = 'ok';
                s.lastSync = Date.now();
            }, 500),
        renameSync: ({ id, name }) => done(() => (find(id).name = name)),
        removeSync: ({ id, everywhere }) =>
            done(() => {
                if (everywhere) st.syncs = st.syncs.filter((s) => s.id !== id);
                else {
                    const s = find(id);
                    s.folder = null;
                    s.state = 'off';
                }
            }),
        pauseSync: ({ id }) =>
            done(() => {
                const s = find(id);
                s.state = 'waiting';
                s.waiting = PAUSED;
            }),
        async opened() {},
        async syncNow({ id }) {
            const targets = st.syncs.filter((s) => s.folder && (!id || s.id === id));
            st.busy = true;
            targets.forEach((s) => (s.state = 'syncing'));
            emit();
            await wait(control.delay);
            st.busy = false;
            return done(() =>
                targets.forEach((s) => {
                    s.state = 'ok';
                    s.error = '';
                    s.lastSync = Date.now();
                })
            );
        },
        versions: ({ id }) => step(() => ({ versions: find(id) && versionsOf(Date.now()) }), 400),
        async restore({ id }) {
            find(id);
            await long('Restoring', 10);
            return done(() => (find(id).lastSync = Date.now()));
        },
        setSyncOptions: ({ id, ...o }) => done(() => Object.assign(find(id), o)),
        async setEncryption({ id, passphrase }) {
            find(id);
            await long(passphrase ? 'Encrypting' : 'Decrypting', 30);
            return done(() => Object.assign(find(id), { encrypted: Boolean(passphrase), locked: false }));
        },
        changePassphrase: ({ id, old }) =>
            done(() => {
                if (old !== 'secret') throw { code: 'locked', message: 'Wrong passphrase.' } satisfies BridgeError;
                find(id);
            }, 900),
        unlock: ({ id, passphrase }) =>
            done(() => {
                if (passphrase !== 'secret')
                    throw { code: 'locked', message: 'Wrong passphrase.' } satisfies BridgeError;
                find(id).locked = false;
            }, 900),
        activity: ({ id }) => step(() => ({ items: find(id) && activityOf(Date.now()) }), 300),
        listFiles: ({ id }) => step(() => ({ items: find(id) && filesOf(Date.now()) }), 400),
        saveFile: ({ id, path }) =>
            step(() => {
                const s = find(id);
                const root =
                    platform === 'android' ? '/storage/emulated/0/Download/Carry' : '/home/deck/Downloads/Carry';
                return { saved: `${root}/${s.name}/${path}` };
            }, 500),
        setSettings: (o: Partial<Settings>) => done(() => (st.settings = { ...st.settings, ...o })),
        renameDevice: ({ name }) => done(() => (st.device.name = name)),
        requestAccess: ({ kind }) => step(() => void (st.access[kind] = true), 300).then(emit),
        installUpdate: async () => {},
        openUrl: async ({ url }) => void window.open(url, '_blank', 'noopener'),
        onStatus(cb) {
            statusCbs.add(cb);
            return () => statusCbs.delete(cb);
        },
        onOpen: () => () => {},
        onProgress(cb) {
            progressCbs.add(cb);
            return () => progressCbs.delete(cb);
        },
    };
}
