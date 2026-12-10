// The browser's stand-in keeps to the bridge: what pages do with it works the same with native.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { fakeBridge } from './fake.ts';

test('adding, syncing and removing a game', async () => {
    const b = fakeBridge();
    let s = await b.status();
    const n = s.syncs.length;
    s = await b.addSync({ name: 'Test', preset: '', folder: '/x' });
    assert.equal(s.syncs.length, n + 1);
    const id = s.syncs.at(-1)!.id;
    s = await b.removeSync({ id, everywhere: false });
    assert.equal(s.syncs.find((x) => x.id === id)?.folder, null);
    s = await b.removeSync({ id, everywhere: true });
    assert.equal(s.syncs.length, n);
});

test('a failure comes back with a code and a message', async () => {
    const b = fakeBridge();
    await assert.rejects(
        b.versions({ id: 'nope' }),
        (e: { code: string; message: string }) => e.code === 'io' && e.message.endsWith('.')
    );
});
