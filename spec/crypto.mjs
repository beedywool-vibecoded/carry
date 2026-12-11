// Encrypted syncs (docs/options.md §7) in plain JavaScript with node:crypto: the reference that makes
// fixtures/crypto.json and that the Kotlin and Rust versions must match byte for byte. Not shipped.
import { createCipheriv, createDecipheriv, createHash, createHmac, pbkdf2Sync } from 'node:crypto';

export const CHUNK = 65536;
const MAGIC = Buffer.from('CRY1');

/** The passphrase's key (KEK) */
export const kek = (passphrase, salt, iter) => pbkdf2Sync(Buffer.from(passphrase, 'utf8'), salt, iter, 32, 'sha256');

function seal(key, nonce, plain, aad) {
    const c = createCipheriv('aes-256-gcm', key, nonce);
    c.setAAD(aad);
    return Buffer.concat([c.update(plain), c.final(), c.getAuthTag()]);
}
function open(key, nonce, sealed, aad) {
    const d = createDecipheriv('aes-256-gcm', key, nonce);
    d.setAAD(aad);
    d.setAuthTag(sealed.subarray(sealed.length - 16));
    return Buffer.concat([d.update(sealed.subarray(0, sealed.length - 16)), d.final()]);
}

/** carry.json's `key`: nonce ‖ AES-256-GCM(KEK, K) with AAD "carry-key-v1" */
export const wrapKey = (k, kekBytes, nonce) =>
    Buffer.concat([nonce, seal(kekBytes, nonce, k, Buffer.from('carry-key-v1'))]);
export const unwrapKey = (wrapped, kekBytes) =>
    open(kekBytes, wrapped.subarray(0, 12), wrapped.subarray(12), Buffer.from('carry-key-v1'));

export const subKeys = (k) => ({
    content: createHmac('sha256', k).update('carry-content').digest(),
    name: createHmac('sha256', k).update('carry-name').digest(),
});

/** Where a path lives under files/ (and versions/<id>/) */
export function storedName(kn, path) {
    const h = createHmac('sha256', kn).update(Buffer.from(path, 'utf8')).digest('hex').slice(0, 40);
    return `${h.slice(0, 2)}/${h}`;
}

const chunkNonce = (prefix, i) => {
    const n = Buffer.alloc(12);
    prefix.copy(n, 0);
    n.writeUInt32BE(i, 8);
    return n;
};
const chunkAad = (last) => Buffer.concat([Buffer.from('carry-v1'), Buffer.from([last ? 1 : 0])]);

/** A file or state.json as stored: "CRY1" ‖ prefix(8) ‖ sealed chunks (at least one, the last flagged) */
export function sealBlob(kc, prefix, plain) {
    const n = Math.max(1, Math.ceil(plain.length / CHUNK));
    const parts = [MAGIC, prefix];
    for (let i = 0; i < n; i++) {
        const piece = plain.subarray(i * CHUNK, Math.min(plain.length, (i + 1) * CHUNK));
        parts.push(seal(kc, chunkNonce(prefix, i), piece, chunkAad(i === n - 1)));
    }
    return Buffer.concat(parts);
}

export function openBlob(kc, blob) {
    if (!blob.subarray(0, 4).equals(MAGIC)) throw new Error('not a Carry blob');
    const prefix = blob.subarray(4, 12);
    const body = blob.subarray(12);
    const step = CHUNK + 16;
    const n = Math.max(1, Math.ceil(body.length / step));
    const out = [];
    for (let i = 0; i < n; i++) {
        out.push(
            open(
                kc,
                chunkNonce(prefix, i),
                body.subarray(i * step, Math.min(body.length, (i + 1) * step)),
                chunkAad(i === n - 1)
            )
        );
    }
    return Buffer.concat(out);
}

/** The vectors' plain bytes: byte i is i % 251 */
export const plainOf = (len) => Buffer.from(Array.from({ length: len }, (_, i) => i % 251));
export const sha256 = (b) => createHash('sha256').update(b).digest('hex');

/** The fixtures, computed (crypto.test.mjs checks the file matches; `node spec/crypto.mjs` prints them) */
export function vectors() {
    const passphrase = 'correct horse battery stäple';
    const salt = Buffer.from('000102030405060708090a0b0c0d0e0f', 'hex');
    const iter = 1000;
    const k = Buffer.from('a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebf', 'hex');
    const nonce = Buffer.from('c0c1c2c3c4c5c6c7c8c9cacb', 'hex');
    const prefix = Buffer.from('d0d1d2d3d4d5d6d7', 'hex');
    const kk = kek(passphrase, salt, iter);
    const { content, name } = subKeys(k);
    return {
        '//': [
            'docs/options.md §7. All binary values are hex. blobs: the plain file is `len` bytes where byte i = i % 251;',
            'sealed with `prefix`; `blob` is the whole sealed file in hex when short, `sha256` always (of the sealed file).',
        ],
        passphrase,
        salt: salt.toString('hex'),
        iter,
        kek: kk.toString('hex'),
        key: k.toString('hex'),
        wrapNonce: nonce.toString('hex'),
        wrapped: wrapKey(k, kk, nonce).toString('hex'),
        contentKey: content.toString('hex'),
        nameKey: name.toString('hex'),
        names: ['Pokemon Emerald.srm', 'deep/in/a folder/Ünïcode ✓.sav', 'state.json'].map((path) => ({
            path,
            stored: storedName(name, path),
        })),
        prefix: prefix.toString('hex'),
        blobs: [0, 1, 65536, 65537].map((len) => {
            const blob = sealBlob(content, prefix, plainOf(len));
            return {
                len,
                size: blob.length,
                sha256: sha256(blob),
                ...(len <= 1 ? { blob: blob.toString('hex') } : {}),
            };
        }),
    };
}

if (import.meta.url === `file://${process.argv[1]}`) console.log(JSON.stringify(vectors(), null, 4));
