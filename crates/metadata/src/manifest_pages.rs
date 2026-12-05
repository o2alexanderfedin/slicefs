//! The manifest list of an inode as a paged tree of `K_MANIFEST_PAGE` objects.
//!
//! The list holds the content keys of a file (33 bytes each). Each page is one
//! engine object of its own kind, so the engine reads its links from its bytes
//! and a key never lies in two objects (a key inside a FastCDC chunk could).
//!
//! Page format (integers little endian):
//!
//! | field | bytes |
//! |---|---|
//! | level | 1 |
//! | count | 4 |
//! | keys | `count` x 33 |
//!
//! A page has at most [`MAX_PAGE_BYTES`] bytes, so at most [`MAX_PAGE_KEYS`]
//! keys. Level 0 holds content keys (SFM1 roots). A page of level `n > 0` holds
//! the keys of pages of level `n - 1`. The root of the list is one page. The
//! empty list is one level 0 page with count 0. A list of one level 0 page that
//! is full has no parent page: the root is the top page that exists.
//!
//! Memory: [`PageWriter`] keeps one open page for each level, and
//! [`for_each_page_key`] keeps one page for each level of the path. The memory
//! does not grow with the number of keys, only with the number of levels (at
//! most [`MAX_LEVEL`] + 1, 4 for 10^13 keys).

use chunk_store::ChunkStore;
use slicefs_traits::key::{ObjectKey, KEY_BYTES};
use slicefs_traits::metadata::MetaError;

use crate::kinds::K_MANIFEST_PAGE;
use crate::store_io::{get_object, node_err, put_object};

/// The largest page, in bytes.
pub const MAX_PAGE_BYTES: usize = 64 * 1024;

/// Bytes of the level and the count.
const HEADER: usize = 5;

/// The most keys in one page.
pub const MAX_PAGE_KEYS: usize = (MAX_PAGE_BYTES - HEADER) / KEY_BYTES;

/// The highest level of a page. A page above it is damaged. The limit bounds
/// the depth of a read of bytes that another machine wrote.
pub const MAX_LEVEL: u8 = 8;

/// The canonical bytes of a page of `level` that holds `keys` (at most
/// [`MAX_PAGE_KEYS`]).
pub fn encode_page(level: u8, keys: &[ObjectKey]) -> Vec<u8> {
    debug_assert!(keys.len() <= MAX_PAGE_KEYS);
    let mut out = Vec::with_capacity(HEADER + keys.len() * KEY_BYTES);
    out.push(level);
    out.extend_from_slice(&(keys.len() as u32).to_le_bytes());
    for k in keys {
        out.extend_from_slice(&k.0);
    }
    out
}

/// The level and the keys of a page (the bytes after the header), or the
/// reason it is damaged. Total: the count is checked against the length before
/// any key is read, and nothing is sized by the count.
pub fn decode(bytes: &[u8]) -> Result<(u8, &[u8]), String> {
    if bytes.len() > MAX_PAGE_BYTES {
        return Err(format!("a page of {} bytes, over the limit of {MAX_PAGE_BYTES}", bytes.len()));
    }
    if bytes.len() < HEADER {
        return Err(format!("a page of {} bytes, shorter than its header", bytes.len()));
    }
    let level = bytes[0];
    if level > MAX_LEVEL {
        return Err(format!("a page of level {level}, over the limit of {MAX_LEVEL}"));
    }
    let count = u32::from_le_bytes(bytes[1..HEADER].try_into().expect("4 bytes")) as usize;
    let body = &bytes[HEADER..];
    if body.len() != count.saturating_mul(KEY_BYTES) {
        return Err(format!("a page that says {count} keys and has {} bytes of keys", body.len()));
    }
    Ok((level, body))
}

/// The keys of the body of a page.
pub fn keys_of(body: &[u8]) -> impl Iterator<Item = ObjectKey> + '_ {
    body.as_chunks::<KEY_BYTES>().0.iter().map(|c| ObjectKey(*c))
}

/// Writes a manifest list key by key, one page for each level in RAM.
pub struct PageWriter<'a> {
    cs: &'a ChunkStore,
    /// The open page of each level, lowest first. A page is written when it
    /// has [`MAX_PAGE_KEYS`] keys, so an open page never has more.
    open: Vec<Vec<ObjectKey>>,
    /// Keys in a full page: [`MAX_PAGE_KEYS`] (a test makes it small).
    cap: usize,
}

impl<'a> PageWriter<'a> {
    pub fn new(cs: &'a ChunkStore) -> Self {
        Self { cs, open: vec![Vec::new()], cap: MAX_PAGE_KEYS }
    }

    /// Add `key` at the end of the list.
    pub fn push(&mut self, key: ObjectKey) -> chunk_store::Result<()> {
        let mut key = key;
        let mut level = 0;
        loop {
            let page = &mut self.open[level];
            page.push(key);
            if page.len() < self.cap {
                return Ok(());
            }
            key = put_object(self.cs, K_MANIFEST_PAGE, &encode_page(level as u8, page))?;
            page.clear();
            level += 1;
            if level == self.open.len() {
                self.open.push(Vec::new());
            }
        }
    }

    /// End the list and give the key of its root page.
    pub fn finish(mut self) -> chunk_store::Result<ObjectKey> {
        let top = self.open.len() - 1;
        for level in 0..top {
            if !self.open[level].is_empty() {
                let key = put_object(self.cs, K_MANIFEST_PAGE, &encode_page(level as u8, &self.open[level]))?;
                self.open[level + 1].push(key);
            }
        }
        let keys = &self.open[top];
        if top > 0 && keys.len() == 1 {
            // Every key below went into full pages: the top page is that one.
            return Ok(keys[0]);
        }
        put_object(self.cs, K_MANIFEST_PAGE, &encode_page(top as u8, keys))
    }
}

/// Write `keys` as a manifest list and give the key of its root page.
pub fn write_pages(cs: &ChunkStore, keys: &[ObjectKey]) -> chunk_store::Result<ObjectKey> {
    let mut w = PageWriter::new(cs);
    for k in keys {
        w.push(*k)?;
    }
    w.finish()
}

/// Call `on_page` with the key of each page of the list `root` (before the
/// page is read) and `f` with each content key, in list order (depth first). One page for each level is
/// in RAM. A page that is not in the store, is damaged, or does not fit the
/// level of its parent is an error.
pub fn walk_pages(
    cs: &ChunkStore,
    root: &ObjectKey,
    on_page: &mut dyn FnMut(&ObjectKey) -> Result<(), MetaError>,
    f: &mut dyn FnMut(ObjectKey) -> Result<(), MetaError>,
) -> Result<(), MetaError> {
    walk(cs, root, None, on_page, f)
}

fn walk(
    cs: &ChunkStore,
    key: &ObjectKey,
    want: Option<u8>,
    on_page: &mut dyn FnMut(&ObjectKey) -> Result<(), MetaError>,
    f: &mut dyn FnMut(ObjectKey) -> Result<(), MetaError>,
) -> Result<(), MetaError> {
    // Before the read, so that a caller learns of a page that is missing or
    // damaged (a scrub reads each page that it is told of).
    on_page(key)?;
    let bytes = get_object(cs, key).map_err(|e| node_err("manifest page", key, e))?;
    let bad = |m: String| MetaError::Corrupted(format!("manifest page {key:?}: {m}"));
    let (level, body) = decode(&bytes).map_err(bad)?;
    if let Some(w) = want
        && w != level
    {
        return Err(bad(format!("level {level} where its parent wants {w}")));
    }
    for k in keys_of(body) {
        if level == 0 {
            f(k)?;
        } else {
            walk(cs, &k, Some(level - 1), on_page, f)?;
        }
    }
    Ok(())
}

/// [`walk_pages`] with no `on_page`.
pub fn for_each_page_key(
    cs: &ChunkStore,
    root: &ObjectKey,
    f: &mut dyn FnMut(ObjectKey) -> Result<(), MetaError>,
) -> Result<(), MetaError> {
    walk_pages(cs, root, &mut |_| Ok(()), f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u32) -> ObjectKey {
        let mut b = [1u8; KEY_BYTES];
        b[1..5].copy_from_slice(&n.to_le_bytes());
        ObjectKey(b)
    }

    /// A page holds at most 64 KiB: the fullest page fits, and one key more
    /// does not.
    #[test]
    fn a_page_holds_at_most_64_kib() {
        let (keys, size) = (MAX_PAGE_KEYS, MAX_PAGE_BYTES);
        assert_eq!(keys, 1985);
        assert!(HEADER + keys * KEY_BYTES <= size);
        assert!(HEADER + (keys + 1) * KEY_BYTES > size);
    }

    #[test]
    fn a_page_decodes_to_the_keys_it_was_made_from() {
        let keys: Vec<_> = (0..5).map(key).collect();
        let bytes = encode_page(0, &keys);
        let (level, body) = decode(&bytes).unwrap();
        assert_eq!(level, 0);
        assert_eq!(keys_of(body).collect::<Vec<_>>(), keys);
        let empty = encode_page(0, &[]);
        assert_eq!(decode(&empty).unwrap().1.len(), 0);
    }

    #[test]
    fn a_damaged_page_is_refused() {
        let ok = encode_page(0, &[key(1), key(2)]);
        // A cut key, a count that is too high or too low, an extra byte.
        assert!(decode(&ok[..ok.len() - 1]).is_err());
        let mut high = ok.clone();
        high[1] = 3;
        assert!(decode(&high).is_err());
        let mut low = ok.clone();
        low[1] = 1;
        assert!(decode(&low).is_err());
        let mut long = ok.clone();
        long.push(0);
        assert!(decode(&long).is_err());
        // A count that would overflow a multiplication.
        let mut huge = vec![0u8];
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&huge).is_err());
        // Shorter than the header, a level over the limit, over 64 KiB.
        assert!(decode(&[0, 0]).is_err());
        let mut level = ok.clone();
        level[0] = MAX_LEVEL + 1;
        assert!(decode(&level).is_err());
        assert!(decode(&vec![0u8; MAX_PAGE_BYTES + 1]).is_err());
    }

    fn front() -> ChunkStore {
        ChunkStore::on_mem(std::sync::Arc::new(storage::mem_shared::MemShared::new()), crate::refs::options()).unwrap()
    }

    fn read_all(cs: &ChunkStore, root: &ObjectKey) -> Vec<ObjectKey> {
        let mut got = Vec::new();
        for_each_page_key(cs, root, &mut |k| {
            got.push(k);
            Ok(())
        })
        .unwrap();
        got
    }

    /// Content keys are SFM1 roots for `SliceRefs`: real small values.
    fn roots(cs: &ChunkStore, n: usize) -> Vec<ObjectKey> {
        (0..n as u32).map(|i| crate::store_io::put_value(cs, &i.to_le_bytes()).unwrap()).collect()
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn a_list_reads_back_in_order_at_the_edges_of_a_page() {
        let cs = front();
        for n in [0usize, 1, 2, MAX_PAGE_KEYS - 1, MAX_PAGE_KEYS, MAX_PAGE_KEYS + 1, 2 * MAX_PAGE_KEYS + 1] {
            let keys = roots(&cs, n);
            let root = write_pages(&cs, &keys).unwrap();
            assert_eq!(read_all(&cs, &root), keys, "{n} keys");
        }
    }

    /// With pages of 3 keys the list has up to 4 levels in 100 keys.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn a_list_of_many_levels_reads_back_in_order() {
        let cs = front();
        let keys = roots(&cs, 100);
        for n in 0..=100 {
            let mut w = PageWriter { cs: &cs, open: vec![Vec::new()], cap: 3 };
            for k in &keys[..n] {
                w.push(*k).unwrap();
            }
            let root = w.finish().unwrap();
            assert_eq!(read_all(&cs, &root), keys[..n].to_vec(), "{n} keys");
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn the_same_keys_make_the_same_root() {
        let cs = front();
        let keys = roots(&cs, 2 * MAX_PAGE_KEYS + 5);
        assert_eq!(write_pages(&cs, &keys).unwrap(), write_pages(&cs, &keys).unwrap());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn a_page_of_the_wrong_level_or_a_missing_page_is_an_error() {
        let cs = front();
        let keys = roots(&cs, 3);
        let leaf = write_pages(&cs, &keys).unwrap();
        // A level 1 page whose child is a level 0 page: right.
        let up = put_object(&cs, K_MANIFEST_PAGE, &encode_page(1, &[leaf])).unwrap();
        assert_eq!(read_all(&cs, &up), keys);
        // A level 2 page whose child is a level 0 page: wrong.
        let wrong = put_object(&cs, K_MANIFEST_PAGE, &encode_page(2, &[leaf])).unwrap();
        assert!(for_each_page_key(&cs, &wrong, &mut |_| Ok(())).is_err());
        // A value that is not a page.
        let value = crate::store_io::put_value(&cs, b"not a page").unwrap();
        assert!(for_each_page_key(&cs, &value, &mut |_| Ok(())).is_err());
        // A key that is not in the store.
        let absent = ObjectKey::new(cs.hasher().tag(), [9; 32]);
        assert!(for_each_page_key(&cs, &absent, &mut |_| Ok(())).is_err());
    }
}
