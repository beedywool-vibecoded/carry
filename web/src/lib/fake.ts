// The browser's stand-in for the native side (docs/bridge.md, "Browser"): the same interface, in
// memory, so every page and dialog can be shown and screenshotted without a phone or carryd. Driven
// from the console by `window.carryFake`: reset(), state('empty' | 'connected' | 'moved' | 'noaccess' | 'error'),
// fail(code) (the next call rejects), platform('android' | 'linux'); `window.carryFakeInit` sets the start.
// No Vue here: node tests import it.
import type {
    BridgeError,
    CarryBridge,
    Detected,
    ErrorCode,
    PcGame,
    Platform,
    Progress,
    Settings,
    Status,
    SyncInfo,
    Version,
} from './bridge';

const MIN = 60_000;
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

function sample(now: number, platform: Platform): Status {
    const syncs: SyncInfo[] = [
        {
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
        settings: { when: 'change', every: 60, wifiOnly: true, keepVersions: 10 },
        access: { files: true, notifications: true, battery: true },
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

const DETECTED: Record<Platform, Detected[]> = {
    android: [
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

export type FakeState = 'empty' | 'connected' | 'moved' | 'noaccess' | 'error';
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
            if (s === 'noaccess') st.access = { files: false, notifications: false, battery: false };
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
        if (!s) throw { code: 'io', message: 'This game is no longer in your library.' } satisfies BridgeError;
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
        addSync: ({ name, preset, folder }) =>
            done(() => {
                st.syncs.push({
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
        setSettings: (o: Partial<Settings>) => done(() => (st.settings = { ...st.settings, ...o })),
        renameDevice: ({ name }) => done(() => (st.device.name = name)),
        requestAccess: ({ kind }) => step(() => void (st.access[kind] = true), 300).then(emit),
        installUpdate: async () => {},
        openUrl: async ({ url }) => void window.open(url, '_blank', 'noopener'),
        onStatus(cb) {
            statusCbs.add(cb);
            return () => statusCbs.delete(cb);
        },
        onProgress(cb) {
            progressCbs.add(cb);
            return () => progressCbs.delete(cb);
        },
    };
}
