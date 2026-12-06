//! A store that many writers on many hosts share: packs and small values.
//!
//! The rules that a backend keeps are in `docs/design/storage-many-writers.md`,
//! part "What the backend gives".

use crate::{ErrorKind, Result, StoreError, Version};
use std::fmt;

/// The id of a writer: random, and never used again.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct WriterId(pub u128);

impl WriterId {
    /// A new random id.
    pub fn random() -> Result<WriterId> {
        let b = crate::local::random().map_err(crate::error::io_err("random"))?;
        let b: [u8; 16] = b[..16].try_into().expect("16 bytes");
        Ok(WriterId(u128::from_le_bytes(b)))
    }

    /// The id of a text that [`fmt::Display`] gave.
    pub fn parse(text: &str) -> Option<WriterId> {
        let id = WriterId(u128::from_str_radix(text, 16).ok()?);
        (id.to_string() == text).then_some(id)
    }
}

impl fmt::Display for WriterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

/// The name of a pack. It is never used again.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct PackName {
    pub writer: WriterId,
    /// The count of the writer.
    pub num: u64,
    /// The bytes of the pack.
    pub len: u64,
}

impl PackName {
    /// The part after the writer.
    pub fn tail(self) -> String {
        format!("{:016x}-{:x}", self.num, self.len)
    }

    /// The pack of a writer and of a text that [`PackName::tail`] gave.
    pub fn of_tail(writer: WriterId, tail: &str) -> Option<PackName> {
        let (num, len) = tail.split_once('-')?;
        let name = PackName {
            writer,
            num: u64::from_str_radix(num, 16).ok()?,
            len: u64::from_str_radix(len, 16).ok()?,
        };
        (name.tail() == tail).then_some(name)
    }

    /// The pack of `<writer>/<tail>`.
    pub fn parse(text: &str) -> Option<PackName> {
        let (writer, tail) = text.split_once('/')?;
        PackName::of_tail(WriterId::parse(writer)?, tail)
    }
}

impl fmt::Display for PackName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.writer, self.tail())
    }
}

/// A pack of a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Listed {
    pub name: PackName,
    /// The bytes that are there. Damage can make it differ from the name.
    pub len: u64,
    /// It is durable for sure.
    pub sure: bool,
}

/// Packs of many writers. A pack is durable when its write gives Ok.
pub trait SharedPacks: Send + Sync {
    /// The most bytes of a pack.
    fn max_pack(&self) -> u64;
    /// Writes a pack, which readers see as a whole or not at all. The request
    /// is sent one time. After Ambiguous the pack can be there or can come
    /// later, and the caller never uses the name again.
    fn write(&self, name: PackName, data: &[u8]) -> Result<()>;
    /// [`SharedPacks::write`] for a pack that the caller holds in an `Arc`. A
    /// backend that sends the bytes later than the call, or that must keep a
    /// copy for a new try (S3), can keep the `Arc` and make no copy of its own:
    /// the memory of a pack is then one buffer, not one for each upload that
    /// runs at the same time. The default writes through `write`.
    fn write_shared(&self, name: PackName, data: std::sync::Arc<Vec<u8>>) -> Result<()> {
        self.write(name, &data)
    }
    /// Fills the buffer from `off`, or gives fewer bytes at the end. NotFound
    /// is certain.
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> Result<usize>;
    /// Removes packs. One that is not there is no error.
    fn remove(&self, names: &[PackName]) -> Result<()>;
    /// Gives all packs, with one page in memory at a time. A pack that comes
    /// or goes during the call can be in it or not.
    fn each(&self, f: &mut dyn FnMut(Listed) -> Result<()>) -> Result<()>;
}

/// The kinds of small values.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Space {
    /// The names.
    Name,
    /// The leases of the writers.
    Lease,
    /// The state of the collector.
    Gc,
    /// The branches.
    Branch,
    /// Where the objects of a deleted pack are now.
    Moved,
}

impl Space {
    /// The name in a backend.
    pub fn dir(self) -> &'static str {
        match self {
            Space::Name => "name",
            Space::Lease => "lease",
            Space::Gc => "gc",
            Space::Branch => "branch",
            Space::Moved => "moved",
        }
    }
}

/// The most bytes of a key. A local file name has 255 at most.
pub const MAX_KEY: usize = 240;

/// Small values with compare and swap. A change is durable when its call gives
/// Ok. A key has the characters that [`encode`] gives.
pub trait Values: Send + Sync {
    /// The value and its version, or `None`.
    fn get(&self, space: Space, key: &str) -> Result<Option<(Vec<u8>, Version)>>;
    /// Writes `new` when the version is `expected` (`None`: there is no value)
    /// and gives the new version. CasConflict when it is another version.
    /// Ambiguous when the write may have happened or can happen later.
    fn swap(
        &self,
        space: Space,
        key: &str,
        expected: Option<&Version>,
        new: &[u8],
    ) -> Result<Version>;
    /// Removes a value. One that is not there is no error.
    fn remove(&self, space: Space, key: &str) -> Result<()>;
    /// Removes a value only when it has this version. CasConflict when it has
    /// another one. One that is not there is no error. Ambiguous when the
    /// removal may have happened. Unsupported when the backend cannot do it;
    /// then nothing changed.
    fn remove_if(&self, space: Space, key: &str, version: &Version) -> Result<()>;
    /// The keys after `after` that start with `prefix`, in order, and the
    /// lengths of their values. At most `limit` (at least 1); fewer only at
    /// the end.
    fn list(
        &self,
        space: Space,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, u64)>>;
}

/// Makes a key of any text. No two texts have one key, also where the case of
/// file names does not count. The key of a prefix is a prefix of the key.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' => out.push(b as char),
            b'.' if i > 0 => out.push('.'),
            _ => out.push_str(&format!("%{b:02x}")),
        }
    }
    out
}

/// The text of a key, or `None` when [`encode`] does not give it.
pub fn decode(key: &str) -> Option<String> {
    let mut out = Vec::with_capacity(key.len());
    let b = key.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let text = String::from_utf8(out).ok()?;
    (encode(&text) == key).then_some(text)
}

/// For a backend: a key that can be a file name.
pub fn check_key(op: &'static str, key: &str) -> Result<()> {
    if key.is_empty() || key.len() > MAX_KEY || decode(key).is_none() {
        return Err(StoreError::unsupported(op, "the key is not a good one"));
    }
    Ok(())
}

/// For a backend: a value that is not too long.
pub fn check_value(op: &'static str, value: &[u8]) -> Result<()> {
    match value.len() > crate::MAX_ROOT {
        true => Err(StoreError::unsupported(op, "the value is too long")),
        false => Ok(()),
    }
}

/// For a backend: a pack with the length of its name.
pub fn check_pack(max: u64, name: PackName, data: &[u8]) -> Result<()> {
    let len = data.len() as u64;
    if len == 0 || len != name.len || len > max {
        let why = "the length is 0, over the limit or not the one of the name";
        return Err(StoreError::unsupported("write", why));
    }
    Ok(())
}

/// A swap whose result is certain: after an unclear answer it reads, and when
/// the old value is still there it swaps again on the same version. Then the
/// first request can never match later. The bytes of `new` are of this call
/// only. Ambiguous only when the backend does not answer.
pub fn swap_sure(
    values: &dyn Values,
    space: Space,
    key: &str,
    expected: Option<&Version>,
    new: &[u8],
) -> Result<Version> {
    const TRIES: usize = 8;
    let mut unsure = false;
    let mut last = None;
    for _ in 0..TRIES {
        match values.swap(space, key, expected, new) {
            Ok(v) => return Ok(v),
            Err(e) if e.kind == ErrorKind::Ambiguous => unsure = true,
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            Err(e) if e.kind == ErrorKind::Transient => {
                last = Some(e);
                continue;
            }
            Err(e) if unsure => return Err(ambiguous(e)),
            Err(e) => return Err(e),
        }
        match values.get(space, key) {
            Ok(Some((v, version))) if v == new => return Ok(version),
            Ok(now) if now.as_ref().map(|(_, v)| v) == expected => {}
            Ok(_) => return Err(StoreError::new(ErrorKind::CasConflict, "swap")),
            Err(e) => last = Some(e),
        }
    }
    let e = last.unwrap_or_else(|| StoreError::new(ErrorKind::Transient, "swap"));
    Err(if unsure { ambiguous(e) } else { e })
}

fn ambiguous(e: StoreError) -> StoreError {
    StoreError::with(ErrorKind::Ambiguous, "swap", e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_packs_and_writers() {
        let a = WriterId::random().unwrap();
        assert_ne!(a, WriterId::random().unwrap());
        assert_eq!(WriterId::parse(&a.to_string()), Some(a));
        assert_eq!(WriterId::parse("7"), None);
        let p = PackName {
            writer: WriterId(0xab),
            num: 9,
            len: 0x1f,
        };
        let text = format!("{}ab/0000000000000009-1f", "0".repeat(30));
        assert_eq!(p.to_string(), text);
        assert_eq!(PackName::parse(&text), Some(p));
        for wrong in ["", "x", "ab/0000000000000009-1f", "/0000000000000009-1f"] {
            assert_eq!(PackName::parse(wrong), None, "{wrong}");
        }
        assert_eq!(PackName::of_tail(p.writer, "9-1f"), None);
    }

    #[test]
    fn keys() {
        for text in ["", "a", "A", "a/b.c", ".", "..", ".a", "%41", "ü ñ", "a\0b"] {
            let key = encode(text);
            assert_eq!(decode(&key).as_deref(), Some(text));
            assert!(!key.starts_with('.') && !key.contains('/') && !key.contains('A'));
        }
        assert_eq!(encode("B/x.1"), "%42%2fx.1");
        assert!(encode("ab/cd").starts_with(&encode("ab/")));
        for wrong in ["A", "%4", "%zz", "a/b", "%61", ".a", "%ff"] {
            assert_eq!(decode(wrong), None, "{wrong}");
        }
        assert!(check_key("t", &"a".repeat(MAX_KEY)).is_ok());
        for wrong in [String::new(), "a".repeat(MAX_KEY + 1), "..".into()] {
            assert!(check_key("t", &wrong).is_err());
        }
    }

    #[test]
    fn lengths() {
        let name = |len| PackName {
            writer: WriterId(1),
            num: 1,
            len,
        };
        assert!(check_pack(4, name(4), b"abcd").is_ok());
        for (max, len, data) in [(4, 0, &b""[..]), (4, 3, b"ab"), (3, 4, b"abcd")] {
            assert!(check_pack(max, name(len), data).is_err());
        }
        assert!(check_value("t", &vec![0; crate::MAX_ROOT + 1]).is_err());
    }
}
