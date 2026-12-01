//! Keys of the SliceFS metadata.

/// Bytes of the hash tag at the start of a key.
pub const TAG_BYTES: usize = 1;

/// Bytes of a digest (every hash gives this many).
pub const DIGEST_BYTES: usize = 32;

/// Size in bytes of an [`ObjectKey`]: the tag, then the digest.
pub const KEY_BYTES: usize = TAG_BYTES + DIGEST_BYTES;

/// Content-addressed key of a metadata node or of file content: the same
/// bytes as an `ObjectId` of the chunk store, so it names its hash (a tag
/// byte) and holds the full digest. A peer can verify the content that a key
/// refers to with the hash that the tag names.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct ObjectKey(pub [u8; KEY_BYTES]);

impl ObjectKey {
    /// All zero bytes: no object (tag 0 is no hash).
    pub const ZERO: ObjectKey = ObjectKey([0; KEY_BYTES]);

    /// The key with this tag and digest.
    pub const fn new(tag: u8, digest: [u8; DIGEST_BYTES]) -> Self {
        let mut b = [0u8; KEY_BYTES];
        b[0] = tag;
        let mut i = 0;
        while i < DIGEST_BYTES {
            b[TAG_BYTES + i] = digest[i];
            i += 1;
        }
        ObjectKey(b)
    }

    /// A key made from a number, with tag 0 (no hash): for tests and
    /// examples only; no object has it. `example(0)` is `ZERO`.
    pub fn example(n: u32) -> Self {
        let mut b = [0u8; KEY_BYTES];
        b[TAG_BYTES..TAG_BYTES + 4].copy_from_slice(&n.to_le_bytes());
        ObjectKey(b)
    }

    /// The key in `bytes[at..at + KEY_BYTES]`. Panics if the slice is short.
    pub fn read(bytes: &[u8], at: usize) -> Self {
        ObjectKey(bytes[at..at + KEY_BYTES].try_into().unwrap())
    }

    /// The tag of the hash.
    pub fn tag(&self) -> u8 {
        self.0[0]
    }

    /// The digest (without the tag).
    pub fn digest(&self) -> &[u8; DIGEST_BYTES] {
        self.0[TAG_BYTES..].try_into().unwrap()
    }

    /// Lowercase hex of all bytes (tag first).
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The key of its full hex text: exactly `2 * KEY_BYTES` (66) hex
    /// digits, either case; the tag comes first, as in [`ObjectKey::to_hex`].
    /// A full key only: object hashes never take prefixes. Anything else is
    /// `None`.
    pub fn from_hex(text: &str) -> Option<ObjectKey> {
        let b = text.as_bytes();
        if b.len() != 2 * KEY_BYTES {
            return None;
        }
        let mut key = [0u8; KEY_BYTES];
        for (i, byte) in key.iter_mut().enumerate() {
            *byte = hex_digit(b[2 * i])? << 4 | hex_digit(b[2 * i + 1])?;
        }
        Some(ObjectKey(key))
    }
}

/// The value of one ASCII hex digit, either case.
fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

impl Default for ObjectKey {
    fn default() -> Self {
        ObjectKey::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default key is the zero key; the digest is the bytes after the tag.
    #[test]
    fn default_is_zero_and_digest_drops_the_tag() {
        assert_eq!(ObjectKey::default(), ObjectKey::ZERO);
        let mut d = [0u8; DIGEST_BYTES];
        d[0] = 0xab;
        d[DIGEST_BYTES - 1] = 0xcd;
        let k = ObjectKey::new(0x1e, d);
        assert_eq!(k.tag(), 0x1e);
        assert_eq!(k.digest(), &d);
    }

    #[test]
    fn from_hex_round_trips_to_hex() {
        let mut digest = [0u8; DIGEST_BYTES];
        for (i, b) in digest.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(37).wrapping_add(11);
        }
        for k in [ObjectKey::example(0), ObjectKey::example(7), ObjectKey::example(u32::MAX), ObjectKey::new(1, digest), ObjectKey::new(255, [0xff; DIGEST_BYTES])] {
            let text = k.to_hex();
            assert_eq!(text.len(), 66);
            assert_eq!(ObjectKey::from_hex(&text), Some(k), "{text}");
            assert_eq!(ObjectKey::from_hex(&text.to_uppercase()), Some(k), "{text}");
            // The result prints back as the same lower-case text.
            assert_eq!(ObjectKey::from_hex(&text.to_uppercase()).unwrap().to_hex(), text);
        }
        // The tag is the first byte.
        assert_eq!(ObjectKey::from_hex(&format!("01{}", "ab".repeat(32))), Some(ObjectKey::new(1, [0xab; DIGEST_BYTES])));
    }

    #[test]
    fn from_hex_refuses_other_lengths_and_chars() {
        let good = ObjectKey::new(1, [0xab; DIGEST_BYTES]).to_hex();
        assert!(ObjectKey::from_hex(&good).is_some());
        assert_eq!(ObjectKey::from_hex(""), None);
        assert_eq!(ObjectKey::from_hex(&good[..65]), None);
        assert_eq!(ObjectKey::from_hex(&good[..2]), None);
        assert_eq!(ObjectKey::from_hex(&format!("{good}0")), None);
        assert_eq!(ObjectKey::from_hex(&format!("{good}00")), None);
        // A non-hex char at the start, in the middle and at the end.
        for at in [0, 33, 65] {
            let mut bad = good.clone().into_bytes();
            bad[at] = b'g';
            assert_eq!(ObjectKey::from_hex(std::str::from_utf8(&bad).unwrap()), None, "at {at}");
        }
        // Signs, spaces and a 0x prefix are not hex digits.
        assert_eq!(ObjectKey::from_hex(&format!(" {}", &good[1..])), None);
        assert_eq!(ObjectKey::from_hex(&format!("+{}", &good[1..])), None);
        assert_eq!(ObjectKey::from_hex(&format!("0x{}", &good[2..])), None);
        // 66 bytes that are not 66 ASCII digits (multi-byte chars) are refused, with no panic.
        assert_eq!(ObjectKey::from_hex(&"é".repeat(33)), None);
    }
}
