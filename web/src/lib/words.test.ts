import { test } from 'node:test';
import assert from 'node:assert/strict';
import { folderText, serverAddress, stateText } from './words.ts';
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
