// Words shared by several pages: what a sync's state says, what a storage and a version are called.
// No Vue here: node tests import it.
import type { StorageKind, SyncInfo, Version } from './bridge';

export const STORAGE_NAMES: Record<StorageKind, string> = { drive: 'Google Drive', nextcloud: 'Nextcloud' };

/** One line on how a sync is doing. `ago` is the kit's (passed in, so tests need no Vue) */
export function stateText(x: SyncInfo, ago: (ms: number) => string): string {
    if (x.locked) return 'Locked: needs its passphrase';
    switch (x.state) {
        case 'syncing':
            return 'Syncing';
        case 'waiting':
            return x.waiting ? x.waiting.replace(/\.$/, '') : 'Waiting for the next sync';
        case 'error':
            return x.error || 'The last sync failed.';
        case 'off':
            return 'Not set up here';
        default:
            return x.lastSync ? `Synced ${ago(x.lastSync)}` : 'Not synced yet';
    }
}

export const REASONS: Record<Version['reason'], string> = {
    replaced: 'Before a newer copy',
    removed: 'Deleted',
    conflict: 'Lost a conflict',
    restored: 'Before a restore',
};

export const filesText = (n: number) => (n === 1 ? '1 file' : `${n} files`);

/** "cloud.example.com" → "https://cloud.example.com"; null when it can't be an address */
export function serverAddress(input: string): string | null {
    let v = input.trim();
    if (!v) return null;
    if (!/^https?:\/\//i.test(v)) v = `https://${v}`;
    try {
        const u = new URL(v);
        if (!u.hostname.includes('.') && u.hostname !== 'localhost') return null;
        return `${u.protocol}//${u.host}${u.pathname.replace(/\/+$/, '')}`;
    } catch {
        return null;
    }
}

/**
 * A folder as people read it: the phone's storage and the home folder named, not spelled out.
 * "/storage/emulated/0/RetroArch/saves" → "Phone › RetroArch › saves", "/home/deck/x" → "~ › x".
 */
export function folderText(path: string | null): string {
    if (!path) return '';
    let rest = path;
    let head = '';
    const phone = /^\/storage\/emulated\/0(\/|$)/;
    const card = /^\/storage\/[0-9A-F]{4}-[0-9A-F]{4}(\/|$)/i;
    const home = /^\/home\/[^/]+(\/|$)/;
    if (phone.test(rest)) [head, rest] = ['Phone', rest.replace(phone, '')];
    else if (card.test(rest)) [head, rest] = ['SD card', rest.replace(card, '')];
    else if (home.test(rest)) [head, rest] = ['~', rest.replace(home, '')];
    const parts = rest.split('/').filter(Boolean);
    return [...(head ? [head] : parts.length ? [] : ['/']), ...parts].join(' › ');
}
