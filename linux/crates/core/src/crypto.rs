//! Encrypted syncs (docs/options.md §7), byte for byte as spec/crypto.mjs: a random folder key `K`
//! wrapped by a passphrase key (PBKDF2), names hidden behind an HMAC, every file and state.json
//! sealed in 64 KiB AES-256-GCM chunks. Files stream both ways: never a whole file in memory.

use crate::error::{Error, Result};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::Sha256;
use std::io::{self, Write};

/// Plain bytes per chunk.
pub const CHUNK: usize = 65536;
const TAG: usize = 16;
const STEP: usize = CHUNK + TAG;
const MAGIC: &[u8; 4] = b"CRY1";
const HEADER: usize = 12;
/// PBKDF2 rounds for a new passphrase (docs/options.md).
pub const ITER: u32 = 600_000;
const KEY_AAD: &[u8] = b"carry-key-v1";

/// carry.json `syncs[].crypto`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CryptoInfo {
    pub v: u32,
    pub iter: u32,
    pub salt: String,
    pub key: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The passphrase's key (KEK).
pub fn kek(passphrase: &str, salt: &[u8], iter: u32) -> [u8; 32] {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), salt, iter, &mut out);
    out
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(data);
    m.finalize().into_bytes().into()
}

fn cipher(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new_from_slice(key).expect("32-byte key")
}

/// nonce ‖ AES-256-GCM(KEK, K), AAD "carry-key-v1".
pub fn wrap_key(k: &[u8; 32], kek: &[u8; 32], nonce: &[u8; 12]) -> Vec<u8> {
    let sealed = cipher(kek)
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: k,
                aad: KEY_AAD,
            },
        )
        .expect("AES-GCM seals any length");
    [nonce.as_slice(), &sealed].concat()
}

/// `None`: wrong passphrase (or a damaged `key`).
pub fn unwrap_key(wrapped: &[u8], kek: &[u8; 32]) -> Option<[u8; 32]> {
    if wrapped.len() < 12 + TAG {
        return None;
    }
    let plain = cipher(kek)
        .decrypt(
            Nonce::from_slice(&wrapped[..12]),
            Payload {
                msg: &wrapped[12..],
                aad: KEY_AAD,
            },
        )
        .ok()?;
    plain.try_into().ok()
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("no system randomness");
    b
}

fn wrong() -> Error {
    Error::locked("Wrong passphrase.")
}

/// The folder key and its two sub-keys.
#[derive(Clone)]
pub struct FolderKey {
    k: [u8; 32],
    content: [u8; 32],
    name: [u8; 32],
}

impl std::fmt::Debug for FolderKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FolderKey(…)")
    }
}

impl FolderKey {
    pub fn from_bytes(k: [u8; 32]) -> FolderKey {
        FolderKey {
            k,
            content: hmac(&k, b"carry-content"),
            name: hmac(&k, b"carry-name"),
        }
    }

    pub fn generate() -> FolderKey {
        FolderKey::from_bytes(random())
    }

    pub fn bytes(&self) -> &[u8; 32] {
        &self.k
    }
    pub fn content_key(&self) -> &[u8; 32] {
        &self.content
    }
    pub fn name_key(&self) -> &[u8; 32] {
        &self.name
    }

    /// `crypto` for carry.json: `K` wrapped by a new passphrase (fresh salt and nonce).
    pub fn protect(&self, passphrase: &str) -> CryptoInfo {
        self.protect_with(passphrase, ITER)
    }

    pub fn protect_with(&self, passphrase: &str, iter: u32) -> CryptoInfo {
        let salt: [u8; 16] = random();
        let kk = kek(passphrase, &salt, iter);
        CryptoInfo {
            v: 1,
            iter,
            salt: B64.encode(salt),
            key: B64.encode(wrap_key(&self.k, &kk, &random())),
            extra: Map::new(),
        }
    }

    /// The folder key from carry.json's `crypto` and the passphrase. Slow on purpose (PBKDF2):
    /// never on a thread something waits on.
    pub fn unlock(info: &CryptoInfo, passphrase: &str) -> Result<FolderKey> {
        if info.v != 1 {
            return Err(Error::io("Update Carry to sync this folder."));
        }
        let salt = B64.decode(&info.salt).map_err(|_| wrong())?;
        let wrapped = B64.decode(&info.key).map_err(|_| wrong())?;
        let kk = kek(passphrase, &salt, info.iter);
        unwrap_key(&wrapped, &kk)
            .map(FolderKey::from_bytes)
            .ok_or_else(wrong)
    }

    /// Where a path lives under `files/` (and `versions/<id>/`): `h[0:2]/h`.
    pub fn stored_name(&self, path: &str) -> String {
        let h = crate::hash::hex(&hmac(&self.name, path.as_bytes()));
        format!("{}/{}", &h[..2], &h[..40])
    }

    /// A whole small blob (state.json), with a random prefix.
    pub fn seal(&self, plain: &[u8]) -> Vec<u8> {
        self.seal_with(&random(), plain)
    }

    pub fn seal_with(&self, prefix: &[u8; 8], plain: &[u8]) -> Vec<u8> {
        let mut s = Sealer::with_prefix(self, prefix, Vec::new()).expect("a Vec takes any write");
        s.write_all(plain).expect("a Vec takes any write");
        s.finish().expect("a Vec takes any write")
    }

    /// `None`: not a Carry blob, or not sealed with this key, or cut short.
    pub fn open(&self, blob: &[u8]) -> Option<Vec<u8>> {
        let mut o = Opener::new(self, Vec::new());
        o.write_all(blob).ok()?;
        o.finish().ok()?
    }
}

fn chunk_nonce(prefix: &[u8; 8], i: u32) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[..8].copy_from_slice(prefix);
    n[8..].copy_from_slice(&i.to_be_bytes());
    n
}

fn chunk_aad(last: bool) -> [u8; 9] {
    let mut a = *b"carry-v1\0";
    a[8] = u8::from(last);
    a
}

/// Seals what is written into `inner`, one chunk at a time. A full chunk is only sealed once more
/// bytes come (it may be the last one); [`Sealer::finish`] seals the rest as the last chunk.
pub struct Sealer<W: Write> {
    cipher: Aes256Gcm,
    prefix: [u8; 8],
    index: u32,
    buf: Vec<u8>,
    inner: W,
}

impl<W: Write> Sealer<W> {
    pub fn new(key: &FolderKey, inner: W) -> io::Result<Self> {
        Self::with_prefix(key, &random(), inner)
    }

    pub fn with_prefix(key: &FolderKey, prefix: &[u8; 8], mut inner: W) -> io::Result<Self> {
        inner.write_all(MAGIC)?;
        inner.write_all(prefix)?;
        Ok(Sealer {
            cipher: cipher(&key.content),
            prefix: *prefix,
            index: 0,
            buf: Vec::with_capacity(CHUNK),
            inner,
        })
    }

    fn seal_buf(&mut self, last: bool) -> io::Result<()> {
        let sealed = self
            .cipher
            .encrypt(
                Nonce::from_slice(&chunk_nonce(&self.prefix, self.index)),
                Payload {
                    msg: &self.buf,
                    aad: &chunk_aad(last),
                },
            )
            .map_err(|_| io::Error::other("can't seal"))?;
        self.inner.write_all(&sealed)?;
        self.index += 1;
        self.buf.clear();
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        self.seal_buf(true)?;
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: Write> Write for Sealer<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        if self.buf.len() == CHUNK {
            self.seal_buf(false)?;
        }
        let n = data.len().min(CHUNK - self.buf.len());
        self.buf.extend_from_slice(&data[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Opens a sealed stream into `inner`. A bad chunk never reaches `inner`: the opener stops writing
/// and [`Opener::finish`] says `None` (writes still succeed, so the storage's download doesn't
/// read a wrong key as a network failure).
pub struct Opener<W: Write> {
    cipher: Aes256Gcm,
    prefix: Option<[u8; 8]>,
    index: u32,
    buf: Vec<u8>,
    bad: bool,
    inner: W,
}

impl<W: Write> Opener<W> {
    pub fn new(key: &FolderKey, inner: W) -> Self {
        Opener {
            cipher: cipher(&key.content),
            prefix: None,
            index: 0,
            buf: Vec::with_capacity(STEP + 1),
            bad: false,
            inner,
        }
    }

    fn open_chunk(&mut self, len: usize, last: bool) -> io::Result<()> {
        let Some(prefix) = self.prefix else {
            self.bad = true;
            return Ok(());
        };
        match self.cipher.decrypt(
            Nonce::from_slice(&chunk_nonce(&prefix, self.index)),
            Payload {
                msg: &self.buf[..len],
                aad: &chunk_aad(last),
            },
        ) {
            Ok(plain) => {
                self.inner.write_all(&plain)?;
                self.index += 1;
                self.buf.drain(..len);
            }
            Err(_) => self.bad = true,
        }
        Ok(())
    }

    /// The inner writer, or `None` when the stream wasn't whole and sealed with this key.
    pub fn finish(mut self) -> io::Result<Option<W>> {
        if !self.bad {
            if self.prefix.is_none() || self.buf.len() < TAG {
                self.bad = true;
            } else {
                let len = self.buf.len();
                self.open_chunk(len, true)?;
            }
        }
        self.inner.flush()?;
        Ok(if self.bad { None } else { Some(self.inner) })
    }
}

impl<W: Write> Write for Opener<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.bad {
            return Ok(data.len());
        }
        let all = data.len();
        let mut data = data;
        if self.prefix.is_none() {
            let need = HEADER - self.buf.len();
            let n = need.min(data.len());
            self.buf.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.buf.len() < HEADER {
                return Ok(n);
            }
            if &self.buf[..4] != MAGIC {
                self.bad = true;
                return Ok(all);
            }
            let mut p = [0u8; 8];
            p.copy_from_slice(&self.buf[4..12]);
            self.prefix = Some(p);
            self.buf.clear();
        }
        while !data.is_empty() && !self.bad {
            // a full chunk is opened once more bytes follow it: only then is it known not last
            let n = data.len().min(STEP + 1 - self.buf.len());
            self.buf.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.buf.len() > STEP {
                self.open_chunk(STEP, false)?;
            }
        }
        Ok(all)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Size on the storage of a sealed file of `len` plain bytes.
pub fn sealed_len(len: u64) -> u64 {
    let chunks = len.div_ceil(CHUNK as u64).max(1);
    HEADER as u64 + len + chunks * TAG as u64
}

/// Size of the plain file inside a sealed one of `sealed` bytes (listing an encrypted version).
pub fn plain_len(sealed: u64) -> u64 {
    let body = sealed.saturating_sub(HEADER as u64);
    let chunks = body.div_ceil(STEP as u64).max(1);
    body.saturating_sub(chunks * TAG as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash;
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        passphrase: String,
        salt: String,
        iter: u32,
        kek: String,
        key: String,
        wrap_nonce: String,
        wrapped: String,
        content_key: String,
        name_key: String,
        names: Vec<Name>,
        prefix: String,
        blobs: Vec<Blob>,
    }
    #[derive(Deserialize)]
    struct Name {
        path: String,
        stored: String,
    }
    #[derive(Deserialize)]
    struct Blob {
        len: usize,
        size: u64,
        sha256: String,
        blob: Option<String>,
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn plain(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    /// Writes in uneven pieces, so chunk edges fall inside a write.
    fn pieces(w: &mut impl Write, data: &[u8]) {
        for c in data.chunks(7919) {
            w.write_all(c).unwrap();
        }
    }

    #[test]
    fn shared_vectors() {
        let v: Vectors =
            serde_json::from_str(include_str!("../../../../spec/fixtures/crypto.json")).unwrap();
        let salt = unhex(&v.salt);
        let kk = kek(&v.passphrase, &salt, v.iter);
        assert_eq!(hash::hex(&kk), v.kek);
        let k: [u8; 32] = unhex(&v.key).try_into().unwrap();
        let nonce: [u8; 12] = unhex(&v.wrap_nonce).try_into().unwrap();
        assert_eq!(hash::hex(&wrap_key(&k, &kk, &nonce)), v.wrapped);
        assert_eq!(unwrap_key(&unhex(&v.wrapped), &kk), Some(k));
        assert_eq!(
            unwrap_key(&unhex(&v.wrapped), &kek("wrong", &salt, v.iter)),
            None
        );

        let fk = FolderKey::from_bytes(k);
        assert_eq!(hash::hex(fk.content_key()), v.content_key);
        assert_eq!(hash::hex(fk.name_key()), v.name_key);
        for n in &v.names {
            assert_eq!(fk.stored_name(&n.path), n.stored, "{}", n.path);
        }

        // carry.json's base64 form unlocks with the passphrase, not with another
        let info = CryptoInfo {
            v: 1,
            iter: v.iter,
            salt: B64.encode(&salt),
            key: B64.encode(unhex(&v.wrapped)),
            extra: Map::new(),
        };
        assert_eq!(FolderKey::unlock(&info, &v.passphrase).unwrap().bytes(), &k);
        let e = FolderKey::unlock(&info, "nope").unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (crate::Code::Locked, "Wrong passphrase.")
        );

        let prefix: [u8; 8] = unhex(&v.prefix).try_into().unwrap();
        assert_eq!(v.blobs.len(), 4);
        for b in &v.blobs {
            let p = plain(b.len);
            let mut s = Sealer::with_prefix(&fk, &prefix, Vec::new()).unwrap();
            pieces(&mut s, &p);
            let sealed = s.finish().unwrap();
            assert_eq!(sealed.len() as u64, b.size, "len {}", b.len);
            assert_eq!(sealed_len(b.len as u64), b.size);
            assert_eq!(plain_len(b.size), b.len as u64);
            assert_eq!(hash::bytes(&sealed), b.sha256, "len {}", b.len);
            if let Some(hex) = &b.blob {
                assert_eq!(hash::hex(&sealed), *hex);
            }
            assert_eq!(fk.seal_with(&prefix, &p), sealed);
            // streamed back in uneven pieces
            let mut o = Opener::new(&fk, Vec::new());
            pieces(&mut o, &sealed);
            assert_eq!(o.finish().unwrap().unwrap(), p, "len {}", b.len);
            // cut short at a chunk's edge: refused (the last flag is missing)
            if b.len > CHUNK {
                assert_eq!(fk.open(&sealed[..HEADER + STEP]), None);
            }
            // one flipped bit: refused
            let mut bad = sealed.clone();
            let i = bad.len() - 1;
            bad[i] ^= 1;
            assert_eq!(fk.open(&bad), None);
        }
    }

    #[test]
    fn round_trips() {
        let fk = FolderKey::generate();
        for len in [0, 5, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK + 17] {
            let p = plain(len);
            let sealed = fk.seal(&p);
            assert_eq!(sealed.len() as u64, sealed_len(len as u64));
            assert_eq!(fk.open(&sealed).unwrap(), p);
            assert_eq!(FolderKey::generate().open(&sealed), None);
        }
        assert_eq!(fk.open(b"CRY"), None);
        assert_eq!(fk.open(b"nope, not a blob"), None);
        let info = fk.protect_with("pass", 10);
        assert_eq!(
            FolderKey::unlock(&info, "pass").unwrap().bytes(),
            fk.bytes()
        );
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["v"], 1);
        assert_eq!(
            B64.decode(json["salt"].as_str().unwrap()).unwrap().len(),
            16
        );
        assert_eq!(
            B64.decode(json["key"].as_str().unwrap()).unwrap().len(),
            12 + 32 + 16
        );
    }
}
