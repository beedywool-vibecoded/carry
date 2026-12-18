import { test } from 'node:test';
import assert from 'node:assert/strict';
import { folderText, progressText, serverAddress, stateText, timeLeft } from './words.ts';
import type { SyncInfo } from './bridge.ts';

test('a Nextcloud address gets https and loses its trailing slash', () => {
    assert.equal(serverAddress('cloud.example.com'), 'https://cloud.example.com');
    assert.equal(serverAddress(' https://example.org/nc/ '), 'https://example.org/nc');
    assert.equal(serverAddress('http://localhost:8088'), 'http://localhost:8088');
    assert.equal(serverAddress('nope'), null);
    assert.equal(serverAddress(''), null);
});

test('a sync says how it is doing', () => {
    const x: SyncInfo = {
        id: 'a',
        name: 'A',
        preset: '',
        folder: '/x',
        state: 'ok',
        lastSync: 5,
        error: '',
        files: 1,
        size: 1,
        devices: [],
        mode: 'both',
        keepDeleted: true,
        skip: [],
        encrypted: false,
        locked: false,
        waiting: '',
    };
    assert.equal(
        stateText(x, () => '5 min ago'),
        'Synced 5 min ago'
    );
    assert.equal(
        stateText({ ...x, lastSync: 0 }, () => ''),
        'Not synced yet'
    );
    assert.equal(
        stateText({ ...x, state: 'error', error: "Nextcloud can't be reached." }, () => ''),
        "Nextcloud can't be reached."
    );
});

test('folders read as places, not paths', () => {
    assert.equal(folderText('/storage/emulated/0/RetroArch/saves'), 'Phone › RetroArch › saves');
    assert.equal(folderText('/storage/1A2B-3C4D/Saves'), 'SD card › Saves');
    assert.equal(folderText('/home/deck/Emulation/saves'), '~ › Emulation › saves');
    assert.equal(folderText('/mnt/games'), 'mnt › games');
    assert.equal(folderText(null), '');
});

test('a waiting or locked sync says why', () => {
    const base = { id: 'a', name: 'A', preset: '', folder: '/x', lastSync: 5, error: '', files: 1, size: 1 };
    const more = { devices: [], mode: 'both', keepDeleted: true, skip: [], encrypted: true } as const;
    const w: SyncInfo = {
        ...base,
        ...more,
        skip: [],
        devices: [],
        state: 'waiting',
        locked: false,
        waiting: 'Waiting for the charger.',
    };
    assert.equal(
        stateText(w, () => ''),
        'Waiting for the charger'
    );
    const l: SyncInfo = { ...base, ...more, skip: [], devices: [], state: 'off', locked: true, waiting: '' };
    assert.equal(
        stateText(l, () => ''),
        'Locked: needs its passphrase'
    );
});

test('the progress line of a run', () => {
    assert.equal(progressText(42, 289, null), '42 of 289 files · 14%');
    assert.equal(progressText(42, 289, 3 * 60_000), '42 of 289 files · 14% · about 3 min left');
    assert.equal(progressText(280, 289, 20_000), '280 of 289 files · 96% · less than a minute left');
    assert.equal(progressText(1, 5000, 3 * 3600_000), '1 of 5000 files · 0% · about 3 h left');
});

test('the time left waits for a few files, then follows the pace', () => {
    const start = { at: 0, done: 0 };
    assert.equal(timeLeft(start, 2, 100, 60_000), null);
    assert.equal(timeLeft(start, 10, 100, 2000), null);
    // 10 files in 20 s: 90 left take 180 s
    assert.equal(timeLeft(start, 10, 100, 20_000), 180_000);
    // followed from file 40 on: only the files since count
    assert.equal(timeLeft({ at: 0, done: 40 }, 50, 100, 10_000), 50_000);
});
