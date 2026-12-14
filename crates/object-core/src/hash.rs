//! Hash strategies for object IDs.
//!
//! An `ObjectId` is self-describing: a 1-byte tag names the hash, then the
//! 32-byte digest. A store has one hash (BLAKE3-256 or SHA-256), fixed when
//! the store is made. The store writes all objects with that hasher (injected
//! in `Options`) and verifies all objects with it. To get another hash,
//! `slicefs rehash` copies the store to a new store.

use crate::{ObjectId, DIGEST_LEN};
use sha2::{Digest, Sha256 as Sha2};

/// A hash algorithm for object IDs. Every algorithm gives `DIGEST_LEN`
/// (32) bytes; there are no variable-length digests.
pub trait ObjectHasher: Send + Sync {
    /// Stable name, as in the store's format marker and `--hash`.
    fn name(&self) -> &'static str;
    /// The tag byte of the IDs that this hasher makes (first byte of an ID).
    fn tag(&self) -> u8;
    /// The digest of `data`.
    fn digest(&self, data: &[u8]) -> [u8; DIGEST_LEN];

    /// The tagged ID of `data`.
    fn id(&self, data: &[u8]) -> ObjectId {
        ObjectId::new(self.tag(), self.digest(data))
    }

    /// A digest that takes the bytes in parts, for data too long to hold in
    /// RAM at one time (a snapshot metadata object, D-17). Its result is
    /// equal to [`ObjectHasher::id`] of all the parts in order.
    fn stream(&self) -> Box<dyn StreamDigest>;
}

/// The state of a hash over bytes that come in parts (see
/// [`ObjectHasher::stream`]). Its RAM does not grow with the bytes.
pub trait StreamDigest: Send {
    /// Adds the next part.
    fn update(&mut self, data: &[u8]);
    /// The tagged ID of all the parts.
    fn finish(self: Box<Self>) -> ObjectId;
}

/// The stream digest of a BLAKE3 hasher (plain or keyed) with this tag.
pub struct Blake3Stream {
    tag: u8,
    h: blake3::Hasher,
}

impl Blake3Stream {
    /// A plain BLAKE3 stream whose IDs have the tag `tag`.
    pub fn new(tag: u8) -> Self {
        Blake3Stream { tag, h: blake3::Hasher::new() }
    }

    /// A keyed BLAKE3 stream whose IDs have the tag `tag`.
    pub fn keyed(tag: u8, key: &[u8; 32]) -> Self {
        Blake3Stream { tag, h: blake3::Hasher::new_keyed(key) }
    }
}

impl StreamDigest for Blake3Stream {
    fn update(&mut self, data: &[u8]) {
        self.h.update(data);
    }
    fn finish(self: Box<Self>) -> ObjectId {
        ObjectId::new(self.tag, *self.h.finalize().as_bytes())
    }
}

/// The stream digest of SHA-256.
struct Sha256Stream {
    tag: u8,
    h: Sha2,
}

impl StreamDigest for Sha256Stream {
    fn update(&mut self, data: &[u8]) {
        self.h.update(data);
    }
    fn finish(self: Box<Self>) -> ObjectId {
        ObjectId::new(self.tag, self.h.finalize().into())
    }
}

impl std::fmt::Debug for dyn ObjectHasher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name())
    }
}

/// BLAKE3, the full 256-bit output. Tag 0x1e: the multihash code of BLAKE3.
#[derive(Clone, Copy, Debug, Default)]
pub struct Blake3_256;

impl ObjectHasher for Blake3_256 {
    fn name(&self) -> &'static str {
        "blake3-256"
    }
    fn tag(&self) -> u8 {
        0x1e
    }
    fn digest(&self, data: &[u8]) -> [u8; DIGEST_LEN] {
        *blake3::hash(data).as_bytes()
    }
    fn stream(&self) -> Box<dyn StreamDigest> {
        Box::new(Blake3Stream::new(self.tag()))
    }
}

/// SHA-256. Tag 0x12: the multihash code of sha2-256. The `sha2` crate
/// picks SHA-NI (x86_64) or the ARMv8 SHA2 instructions at run time when
/// the CPU has them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sha256;

impl ObjectHasher for Sha256 {
    fn name(&self) -> &'static str {
        "sha256"
    }
    fn tag(&self) -> u8 {
        0x12
    }
    fn digest(&self, data: &[u8]) -> [u8; DIGEST_LEN] {
        Sha2::digest(data).into()
    }
    fn stream(&self) -> Box<dyn StreamDigest> {
        Box::new(Sha256Stream { tag: self.tag(), h: Sha2::new() })
    }
}

/// A second hash for tests of hash changes: keyed BLAKE3, tag 0xf0 (a tag
/// in no real store). Only in test builds (`cfg(test)` or the `test-hasher`
/// feature, which the dev-dependencies of the other crates turn on).
#[cfg(any(test, feature = "test-hasher"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct TestKeyedBlake3;

#[cfg(any(test, feature = "test-hasher"))]
impl ObjectHasher for TestKeyedBlake3 {
    fn name(&self) -> &'static str {
        "test-keyed-blake3"
    }
    fn tag(&self) -> u8 {
        0xf0
    }
    fn digest(&self, data: &[u8]) -> [u8; DIGEST_LEN] {
        *blake3::keyed_hash(TEST_KEY, data).as_bytes()
    }
    fn stream(&self) -> Box<dyn StreamDigest> {
        Box::new(Blake3Stream::keyed(self.tag(), TEST_KEY))
    }
}

/// The key of [`TestKeyedBlake3`].
#[cfg(any(test, feature = "test-hasher"))]
const TEST_KEY: &[u8; 32] = b"slicefs test hasher, not for use";

/// The default write hasher.
pub const DEFAULT_HASHER: &dyn ObjectHasher = &Blake3_256;

static HASHERS: &[&dyn ObjectHasher] = &[
    &Blake3_256,
    &Sha256,
    #[cfg(any(test, feature = "test-hasher"))]
    &TestKeyedBlake3,
];

/// Every hasher this build knows.
pub fn hashers() -> &'static [&'static dyn ObjectHasher] {
    HASHERS
}

/// The known hasher with this name.
pub fn hasher_by_name(name: &str) -> Option<&'static dyn ObjectHasher> {
    hashers().iter().copied().find(|h| h.name() == name)
}

/// The known hasher with this tag.
pub fn hasher_by_tag(tag: u8) -> Option<&'static dyn ObjectHasher> {
    hashers().iter().copied().find(|h| h.tag() == tag)
}

/// The names of the known hashers, comma-separated (for error messages).
pub fn hasher_names() -> String {
    hashers().iter().map(|h| h.name()).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_by_name_and_tag() {
        assert_eq!(hasher_by_name("blake3-256").unwrap().tag(), 0x1e);
        assert_eq!(hasher_by_tag(0x1e).unwrap().name(), "blake3-256");
        assert!(hasher_by_name("sha1").is_none());
        assert!(hasher_by_tag(0x00).is_none());
        let id = Blake3_256.id(b"abc");
        assert_eq!(id.tag(), 0x1e);
        assert_eq!(id.digest(), blake3::hash(b"abc").as_bytes());
        assert_ne!(TestKeyedBlake3.id(b"abc").digest(), id.digest());
        assert_eq!(hasher_by_name("sha256").unwrap().tag(), 0x12);
        assert_eq!(hasher_by_tag(0x12).unwrap().name(), "sha256");
        assert!(hasher_names().split(", ").any(|n| n == "sha256"), "{}", hasher_names());
    }

    fn hex(d: &[u8]) -> String {
        d.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// D-10: the SHA-256 digest equals the known vectors (FIPS 180 examples).
    #[test]
    fn sha256_golden_vectors() {
        let million_a = vec![b'a'; 1_000_000];
        let cases: [(&[u8], &str); 4] = [
            (b"", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
            (b"abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (&million_a, "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"),
        ];
        for (input, want) in cases {
            assert_eq!(hex(&Sha256.digest(input)), want, "input of {} bytes", input.len());
        }
        assert_eq!(Sha256.id(b"abc").tag(), 0x12);
        assert_eq!(Sha256.name(), "sha256");
    }

    /// D-17: a stream of a split input gives the id of the whole input, for
    /// every hasher, with any split points (none, empty parts, one byte).
    #[test]
    fn a_stream_of_parts_gives_the_id_of_the_whole() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8).collect();
        for h in hashers() {
            for cuts in [&[][..], &[0, 0, 1][..], &[1, 2, 3][..], &[4096, 65_536, 99_999][..], &[100_000][..]] {
                let mut s = h.stream();
                let mut at = 0;
                for &c in cuts {
                    s.update(&data[at..c]);
                    at = c;
                }
                s.update(&data[at..]);
                assert_eq!(s.finish(), h.id(&data), "{} cut at {cuts:?}", h.name());
            }
            assert_eq!(h.stream().finish(), h.id(b""), "{} of no bytes", h.name());
        }
    }

    /// A hasher in an error or log line (`{:?}` of `dyn ObjectHasher`) is
    /// its name, as `--hash` takes it.
    #[test]
    fn debug_of_a_hasher_is_its_name() {
        let hashers: [&dyn ObjectHasher; 2] = [&Sha256, &Blake3_256];
        for h in hashers {
            assert_eq!(format!("{h:?}"), h.name());
        }
    }

    /// The speed of SHA-256 on 8 KiB blocks, by hand only (VALIDATION manual
    /// check): over 1,000 MB/s means a hardware path, about 250 MB/s the
    /// soft path. Run it in release mode.
    #[test]
    #[ignore = "by hand: prints the SHA-256 speed of 8 KiB blocks"]
    fn sha256_speed() {
        let block: Vec<u8> = (0..8192u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let start = std::time::Instant::now();
        let (mut n, mut acc) = (0u64, 0u8);
        while start.elapsed() < std::time::Duration::from_secs(1) {
            for _ in 0..1000 {
                acc ^= Sha256.digest(&block)[0];
            }
            n += 1000;
        }
        let mb = (n * 8192) as f64 / 1e6 / start.elapsed().as_secs_f64();
        println!("sha256: {mb:.0} MB/s on 8 KiB blocks (check byte {acc})");
    }
}
