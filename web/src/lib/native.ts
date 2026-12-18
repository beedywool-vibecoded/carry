// Picks the bridge for where the UI runs (docs/bridge.md): Android's Capacitor plugin `Carry`, the
// Linux app's Tauri command `carry`, or the in-memory stand-in (fake.ts) in a plain browser. The
// native sides wrap lists in an object (`{ items }`): unwrapped here, so pages see bridge.ts's shapes.
import { Capacitor, registerPlugin, type PluginListenerHandle } from '@capacitor/core';
import type { CarryBridge, Detected, PcGame, Progress, Status } from './bridge';
import { fakeBridge } from './fake';

/** Where the UI runs: decides the bridge, and what Settings and About show */
export type Shell = 'android' | 'linux' | 'browser';

const tauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
export const shell: Shell = Capacitor.isNativePlatform() ? 'android' : tauri ? 'linux' : 'browser';

type Wire = Record<string, unknown>;

/** The calls both native sides answer, as they answer them (lists wrapped) */
interface WireBridge {
    call(method: string, args: Wire): Promise<unknown>;
    on(event: 'status' | 'progress' | 'open', cb: (data: unknown) => void): () => void;
}

function capacitorWire(): WireBridge {
    const plugin = registerPlugin<
        Record<string, (args: Wire) => Promise<unknown>> & {
            addListener(event: string, cb: (data: unknown) => void): Promise<PluginListenerHandle>;
        }
    >('Carry');
    return {
        call: (method, args) => {
            const fn = plugin[method];
            if (!fn) return Promise.reject({ code: 'io', message: 'Not available on Android.' });
            return fn.call(plugin, args);
        },
        on: (event, cb) => {
            const handle = plugin.addListener(event, (data) =>
                // Capacitor can't send null: the end of a long task is { done: -1 }
                cb(event === 'progress' && (data as Progress).done === -1 ? null : data)
            );
            return () => void handle.then((h) => h.remove());
        },
    };
}

function tauriWire(): WireBridge {
    // Loaded only inside the Linux app: a plain browser or Android never fetches Tauri's code
    const api = Promise.all([import('@tauri-apps/api/core'), import('@tauri-apps/api/event')]);
    return {
        call: async (method, args) => {
            const [core] = await api;
            return core.invoke('carry', { method, args });
        },
        on: (event, cb) => {
            let stop: (() => void) | null = null;
            let gone = false;
            void api.then(([, ev]) =>
                ev
                    .listen(`carry://${event}`, (e) => cb(e.payload))
                    .then((un) => {
                        if (gone) un();
                        else stop = un;
                    })
            );
            return () => {
                gone = true;
                stop?.();
            };
        },
    };
}

function fromWire(w: WireBridge): CarryBridge {
    const status =
        (method: string) =>
        (args: Wire = {}) =>
            w.call(method, args) as Promise<Status>;
    const none = (method: string) => async (args: Wire) => {
        await w.call(method, args);
    };
    return {
        status: status('status'),
        connectDrive: status('connectDrive'),
        connectNextcloud: status('connectNextcloud'),
        disconnect: status('disconnect'),
        moveStorage: status('moveStorage'),
        detect: async () => ((await w.call('detect', {})) as { items: Detected[] }).items,
        searchPcGames: async (o) => ((await w.call('searchPcGames', o)) as { items: PcGame[] }).items,
        pickFolder: (o = {}) => w.call('pickFolder', o) as Promise<{ folder: string | null }>,
        addSync: status('addSync'),
        setFolder: status('setFolder'),
        renameSync: status('renameSync'),
        removeSync: status('removeSync'),
        opened: () => none('opened')({}),
        pauseSync: status('pauseSync'),
        syncNow: status('syncNow'),
        versions: (o) => w.call('versions', o) as ReturnType<CarryBridge['versions']>,
        setSyncOptions: status('setSyncOptions'),
        setEncryption: status('setEncryption'),
        changePassphrase: status('changePassphrase'),
        unlock: status('unlock'),
        activity: (o) => w.call('activity', o) as ReturnType<CarryBridge['activity']>,
        listFiles: (o) => w.call('listFiles', o) as ReturnType<CarryBridge['listFiles']>,
        saveFile: (o) => w.call('saveFile', o) as ReturnType<CarryBridge['saveFile']>,
        restore: status('restore'),
        setSettings: status('setSettings'),
        renameDevice: status('renameDevice'),
        requestAccess: none('requestAccess'),
        installUpdate: none('installUpdate'),
        openUrl: none('openUrl'),
        onStatus: (cb) => w.on('status', (d) => cb(d as Status)),
        onProgress: (cb) => w.on('progress', (d) => cb(d as Progress | null)),
        // Linux's `open` event is carryd's (a URL for the app to open), never a page: Android only
        onOpen: (cb) =>
            shell === 'android'
                ? w.on('open', (d) => {
                      const path = (d as { path?: unknown } | null)?.path;
                      if (typeof path === 'string' && path.startsWith('/')) cb(path);
                  })
                : () => {},
    };
}

export const carry: CarryBridge =
    shell === 'android' ? fromWire(capacitorWire()) : shell === 'linux' ? fromWire(tauriWire()) : fakeBridge();
