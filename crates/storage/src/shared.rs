//! A store that many writers on many hosts share: packs and small values.
//!
//! The rules that a backend keeps are in `docs/design/storage-many-writers.md`,
//! part "What the backend gives".

use crate::{ErrorKind, Result, StoreError, Version};
use std::fmt;
use std::fs::File;
use std::os::unix::fs::FileExt;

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

/// The bytes of a pack key: the tag byte of the store hash and its digest.
pub const PACK_KEY: usize = 33;

/// The key of a pack: the store hash of all bytes of the pack. The text is
/// 66 lowercase hex characters. The `storage` crate does not hash: the engine
/// makes the key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct PackKey(pub [u8; PACK_KEY]);

impl PackKey {
    /// The key of a text that [`fmt::Display`] gave. Other text gives `None`.
    pub fn parse(text: &str) -> Option<PackKey> {
        let b = text.as_bytes();
        if b.len() != 2 * PACK_KEY {
            return None;
        }
        let digit = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        };
        let mut key = [0; PACK_KEY];
        for (i, k) in key.iter_mut().enumerate() {
            *k = digit(b[2 * i])? << 4 | digit(b[2 * i + 1])?;
        }
        Some(PackKey(key))
    }

    /// `<h2>/<hex>`: `<h2>` is characters 3 and 4 of `<hex>`, the first byte
    /// after the tag byte.
    pub fn path(&self) -> String {
        let hex = self.to_string();
        format!("{}/{hex}", &hex[2..4])
    }

    /// The key of a text that [`PackKey::path`] gave. Other text gives `None`.
    pub fn of_path(text: &str) -> Option<PackKey> {
        let (_, hex) = text.split_once('/')?;
        let key = PackKey::parse(hex)?;
        (key.path() == text).then_some(key)
    }
}

impl fmt::Display for PackKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// A pack: its key and its length. The key does not hold the length; the
/// records that name a pack hold both.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct PackName {
    pub key: PackKey,
    /// The bytes of the pack.
    pub len: u64,
}

/// The text of the key (`<hex>`); the length is not in it.
impl fmt::Display for PackName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.key.fmt(f)
    }
}

/// A pack of a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Listed {
    /// The key, and the length that is there.
    pub name: PackName,
    /// The bytes that are there: the same as `name.len`.
    pub len: u64,
    /// It is durable for sure.
    pub sure: bool,
}

/// The bytes of one read of the default [`SharedPacks::snap_copy`].
pub const SNAP_COPY_BUF: u64 = 1 << 20;

/// The most bytes of a snapshot object: the limit of one S3 object (5 TiB).
pub const MAX_SNAP: u64 = 5 << 40;

/// A snapshot metadata object: its key and its length. The key is the store
/// hash of all its bytes, which the engine makes while it spools the object.
/// The object has the writer and a number in its tail, so no two writers make
/// one key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct SnapName {
    pub key: PackKey,
    /// The bytes of the object.
    pub len: u64,
}

/// The text of the key (`<hex>`); the length is not in it.
impl fmt::Display for SnapName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.key.fmt(f)
    }
}

/// Packs of many writers, and the snapshot objects. A pack is durable when its
/// write gives Ok.
///
/// A snapshot object is at `snap/<h2>/<hex>` ([`PackKey::path`]) under the
/// root of the store. It can be much larger than a pack, so a backend writes it
/// as a stream from a file, with a fixed buffer, and a reader reads it by
/// ranges. The `snap_` methods are required, so each wrapper must pass them on.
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
    /// Writes a snapshot object once from the bytes `0..name.len` of `from`.
    /// Readers see it as a whole or not at all. The RAM of the call does not
    /// grow with the object. A key that is there already gives
    /// `AlreadyExists` and changes nothing. After an unclear answer the
    /// backend looks for its own mark: its own write is Ok, another one is
    /// `AlreadyExists`, and no object is `Ambiguous`. A file that is not
    /// `name.len` bytes long, a length of 0 or one above [`MAX_SNAP`] gives
    /// `Unsupported` before anything is sent.
    fn snap_write(&self, name: SnapName, from: &File) -> Result<()>;
    /// Fills the buffer from `off`, or gives fewer bytes at the end. NotFound
    /// is certain.
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> Result<usize>;
    /// Gives all `name.len` bytes of a snapshot object to `to`, in pieces,
    /// each with its offset. The RAM of the call does not grow with the
    /// object. A backend sends one request when it can (S3: one GET). After a
    /// failed try it can start again at offset 0, so `to` writes each piece
    /// at its offset. An object that is shorter than `name.len` gives
    /// `Corrupt`; NotFound is certain. The default reads ranges of
    /// [`SNAP_COPY_BUF`] bytes with [`SharedPacks::snap_read`], so a wrapper
    /// that passes `snap_read` on sees each read.
    fn snap_copy(&self, name: SnapName, to: &mut dyn FnMut(u64, &[u8]) -> Result<()>) -> Result<()> {
        let mut buf = vec![0; name.len.min(SNAP_COPY_BUF) as usize];
        let mut off = 0;
        while off < name.len {
            let n = (name.len - off).min(buf.len() as u64) as usize;
            if self.snap_read(name, off, &mut buf[..n])? != n {
                return Err(StoreError::new(ErrorKind::Corrupt, "snap_copy"));
            }
            to(off, &buf[..n])?;
            off += n as u64;
        }
        Ok(())
    }
    /// Gives all snapshot objects, with one page in memory at a time. Names of
    /// another form are skipped. An object that comes or goes during the call
    /// can be in it or not.
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> Result<()>) -> Result<()>;
    /// Removes snapshot objects. One that is not there is no error.
    fn snap_remove(&self, names: &[SnapName]) -> Result<()>;
}

/// For a backend: a snapshot object whose file has the length of its name, not
/// 0 and not above [`MAX_SNAP`].
pub fn check_snap(name: SnapName, from: &File) -> Result<()> {
    let op = "snap_write";
    let len = from.metadata().map_err(crate::error::io_err(op))?.len();
    if name.len == 0 || name.len > MAX_SNAP || len != name.len {
        let why = "the length is 0, over the limit or not the one of the file";
        return Err(StoreError::unsupported(op, why));
    }
    Ok(())
}

/// For a backend: fills `buf` from the bytes at `off` of a snapshot file. A
/// file that ends before gives an error.
pub fn read_snap(from: &File, off: u64, buf: &mut [u8]) -> Result<()> {
    from.read_exact_at(buf, off).map_err(crate::error::io_err("snap_write"))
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
    /// The names of the store index objects: one create-once key for each
    /// commit delta, and one create-once round manifest that only the
    /// collector writes. The folder is not made when a store opens: the
    /// first key write makes it, and a read of a store without it gives
    /// nothing and makes nothing.
    Index,
    /// The records of bad copies (#719): one key for each copy of an object
    /// that scrub found bad, `<pack key>-<object id>` in hex, with an empty
    /// value. The folder is not made when a store opens: the first key write
    /// makes it, and a read of a store without it gives nothing and makes
    /// nothing. Release v2.6.0 and v2.7.0 do not read it.
    BadCopy,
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
            Space::Index => "sindex",
            Space::BadCopy => "badcopy",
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

    /// Collect all keys matching the prefix with a value longer than
    /// `min_len`, in encoded-key order. Only for callers that need the entire
    /// result in memory. This is a listing, not a GC root snapshot or a lease:
    /// callers must still check the current value/version before acting.
    fn list_longer_than(&self, space: Space, prefix: &str, min_len: u64) -> Result<Vec<String>> {
        const PAGE: usize = 256;
        let mut out = Vec::new();
        let mut after = None;
        loop {
            let page = self.list(space, prefix, after.as_deref(), PAGE)?;
            let end = page.len() < PAGE;
            after = page.last().map(|(key, _)| key.clone());
            out.extend(page.into_iter().filter_map(|(key, len)| (len > min_len).then_some(key)));
            if end {
                return Ok(out);
            }
        }
    }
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
        let mut b = [0; PACK_KEY];
        b[0] = 0x01;
        b[1] = 0xab;
        b[PACK_KEY - 1] = 0x7f;
        let key = PackKey(b);
        let text = key.to_string();
        assert_eq!(text.len(), 66);
        assert_eq!(text, format!("01ab{}7f", "0".repeat(60)));
        assert_eq!(PackKey::parse(&text), Some(key));
        assert_eq!(key.path(), format!("ab/{text}"));
        assert_eq!(PackKey::of_path(&key.path()), Some(key));
        let upper = text.replace("ab", "AB");
        let slash = format!("{}/{}", &text[..32], &text[33..]);
        let non_hex = format!("{}g", &text[..65]);
        for wrong in [
            String::new(),
            upper,
            text[..64].to_string(),
            format!("{text}0"),
            format!("{text}0")[1..].to_string() + "/",
            slash,
            non_hex,
            format!("+{}", &text[1..]),
        ] {
            assert_eq!(PackKey::parse(&wrong), None, "{wrong}");
        }
        for wrong in [
            text.clone(),
            format!("ac/{text}"),
            format!("AB/{text}"),
            format!("ab/{text}/"),
            format!("/ab/{text}"),
            format!("ab//{text}"),
            format!("ab/{}", text.replace("ab", "AB")),
        ] {
            assert_eq!(PackKey::of_path(&wrong), None, "{wrong}");
        }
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
            key: PackKey([1; PACK_KEY]),
            len,
        };
        assert!(check_pack(4, name(4), b"abcd").is_ok());
        for (max, len, data) in [(4, 0, &b""[..]), (4, 3, b"ab"), (3, 4, b"abcd")] {
            assert!(check_pack(max, name(len), data).is_err());
        }
        assert!(check_value("t", &vec![0; crate::MAX_ROOT + 1]).is_err());
    }
}
