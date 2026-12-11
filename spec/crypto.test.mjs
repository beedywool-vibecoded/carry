// The encryption reference: the fixtures are what it computes, blobs open again, a changed byte fails.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { kek, openBlob, plainOf, sealBlob, subKeys, unwrapKey, vectors } from './crypto.mjs';

const file = JSON.parse(readFileSync(new URL('./fixtures/crypto.json', import.meta.url), 'utf8'));
const hex = (s) => Buffer.from(s, 'hex');

test('the fixtures are what the reference computes', () => assert.deepEqual(file, vectors()));
test('the key unwraps with the passphrase', () => {
    const kk = kek(file.passphrase, hex(file.salt), file.iter);
    assert.equal(unwrapKey(hex(file.wrapped), kk).toString('hex'), file.key);
});
test('a wrong passphrase fails', () => {
    assert.throws(() => unwrapKey(hex(file.wrapped), kek('wrong', hex(file.salt), file.iter)));
});
for (const b of file.blobs) {
    test(`a ${b.len}-byte blob round-trips, a flipped byte fails`, () => {
        const { content } = subKeys(hex(file.key));
        const sealed = sealBlob(content, hex(file.prefix), plainOf(b.len));
        assert.equal(sealed.length, b.size);
        assert.deepEqual(openBlob(content, sealed), plainOf(b.len));
        sealed[sealed.length - 1] ^= 1;
        assert.throws(() => openBlob(content, sealed));
    });
}
test('a blob cut at a chunk boundary fails (the last chunk is flagged)', () => {
    const { content } = subKeys(hex(file.key));
    const sealed = sealBlob(content, hex(file.prefix), plainOf(65537));
    assert.throws(() => openBlob(content, sealed.subarray(0, 12 + 65536 + 16)));
});
