//! Hash strategies for object IDs.
//!
//! An `ObjectId` is self-describing: a 1-byte tag names the hash, then the
//! 32-byte digest. BLAKE3-256 is the only hash: the store writes new objects
//! with it and verifies each object with the hasher of the object's own tag.

use crate::{ObjectId, DIGEST_LEN};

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
}

/// The default write hasher.
pub const DEFAULT_HASHER: &dyn ObjectHasher = &Blake3_256;

static HASHERS: &[&dyn ObjectHasher] = &[&Blake3_256];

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
        assert!(hasher_by_name("sha256").is_none(), "SHA-256 is removed");
        assert!(hasher_by_tag(0x12).is_none(), "the SHA-256 tag is not known");
        assert!(hasher_by_tag(0xf0).is_none(), "the test hasher is removed");
        assert!(hasher_by_tag(0x00).is_none());
        let id = Blake3_256.id(b"abc");
        assert_eq!(id.tag(), 0x1e);
        assert_eq!(id.digest(), blake3::hash(b"abc").as_bytes());
        assert_eq!(hashers().len(), 1);
        assert_eq!(hasher_names(), "blake3-256");
    }

    /// A hasher in an error or log line (`{:?}` of `dyn ObjectHasher`) is
    /// its name.
    #[test]
    fn debug_of_a_hasher_is_its_name() {
        assert_eq!(format!("{DEFAULT_HASHER:?}"), DEFAULT_HASHER.name());
        assert_eq!(DEFAULT_HASHER.name(), "blake3-256");
    }
}
