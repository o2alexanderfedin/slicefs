//! The model of one process subtree: folders, files, and for each file its
//! size and the extents of its writes. Bytes below the size that no extent
//! covers are zero. The model holds no file bytes.

use crate::content::{fill, BLOCK};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One file of the model. Extents are `[start, end, tag]`, sorted, with no
/// overlap, and all below `size`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct FileM {
    pub size: u64,
    pub extents: Vec<(u64, u64, u64)>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub version: u32,
    pub next_id: u64,
    pub dirs: BTreeSet<String>,
    pub files: BTreeMap<String, FileM>,
}

/// One operation of the load. Paths are relative to the process subtree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Create(String),
    Write { path: String, off: u64, len: u64, tag: u64 },
    Append { path: String, off: u64, len: u64, tag: u64 },
    Truncate { path: String, size: u64 },
    Rename { from: String, to: String },
    Unlink(String),
    Mkdir(String),
    Rmdir(String),
    Fsync(String),
    Fsyncdir(String),
}

impl Op {
    /// The journal text of the operation (after `S <k> `).
    pub fn text(&self) -> String {
        match self {
            Op::Create(p) => format!("create {p}"),
            Op::Write { path, off, len, tag } => format!("write {path} {off} {len} {tag:016x}"),
            Op::Append { path, off, len, tag } => format!("append {path} {off} {len} {tag:016x}"),
            Op::Truncate { path, size } => format!("truncate {path} {size}"),
            Op::Rename { from, to } => format!("rename {from} {to}"),
            Op::Unlink(p) => format!("unlink {p}"),
            Op::Mkdir(p) => format!("mkdir {p}"),
            Op::Rmdir(p) => format!("rmdir {p}"),
            Op::Fsync(p) => format!("fsync {p}"),
            Op::Fsyncdir(p) => format!("fsyncdir {p}"),
        }
    }

    pub fn parse(s: &str) -> Result<Op, String> {
        let w: Vec<&str> = s.split(' ').collect();
        let num = |i: usize| -> Result<u64, String> {
            w.get(i).ok_or_else(|| format!("short operation: {s}"))?.parse::<u64>().map_err(|e| format!("bad number in {s}: {e}"))
        };
        let path = |i: usize| -> Result<String, String> {
            let p = w.get(i).ok_or_else(|| format!("short operation: {s}"))?;
            if p.is_empty() { Err(format!("empty path in {s}")) } else { Ok((*p).to_string()) }
        };
        let tag = |i: usize| -> Result<u64, String> {
            u64::from_str_radix(w.get(i).ok_or_else(|| format!("short operation: {s}"))?, 16).map_err(|e| format!("bad tag in {s}: {e}"))
        };
        let want = |n: usize| -> Result<(), String> {
            if w.len() == n { Ok(()) } else { Err(format!("wrong field count in {s}")) }
        };
        let op = match w[0] {
            "create" => { want(2)?; Op::Create(path(1)?) }
            "write" => { want(5)?; Op::Write { path: path(1)?, off: num(2)?, len: num(3)?, tag: tag(4)? } }
            "append" => { want(5)?; Op::Append { path: path(1)?, off: num(2)?, len: num(3)?, tag: tag(4)? } }
            "truncate" => { want(3)?; Op::Truncate { path: path(1)?, size: num(2)? } }
            "rename" => { want(3)?; Op::Rename { from: path(1)?, to: path(2)? } }
            "unlink" => { want(2)?; Op::Unlink(path(1)?) }
            "mkdir" => { want(2)?; Op::Mkdir(path(1)?) }
            "rmdir" => { want(2)?; Op::Rmdir(path(1)?) }
            "fsync" => { want(2)?; Op::Fsync(path(1)?) }
            "fsyncdir" => { want(2)?; Op::Fsyncdir(path(1)?) }
            other => return Err(format!("unknown operation {other}")),
        };
        Ok(op)
    }

    /// An `fsync` or an `fsyncdir`.
    pub fn is_sync(&self) -> bool {
        matches!(self, Op::Fsync(_) | Op::Fsyncdir(_))
    }
}

/// The most parts of a folder path (so a file below it has at most 3).
pub const MAX_DIR_DEPTH: usize = 2;

/// The parent folder of a path ("" for the subtree root).
pub fn parent(p: &str) -> &str {
    p.rfind('/').map_or("", |i| &p[..i])
}

/// The number of parts of a path.
pub fn depth(p: &str) -> usize {
    p.split('/').count()
}

/// The id of the last part of a path (`f12` and `d12` give 12).
fn name_id(p: &str) -> Option<u64> {
    let last = p.rsplit('/').next()?;
    last.get(1..)?.parse().ok()
}

impl Model {
    pub fn empty() -> Self {
        Model { version: 1, next_id: 1, dirs: BTreeSet::new(), files: BTreeMap::new() }
    }

    fn has_dir(&self, p: &str) -> bool {
        p.is_empty() || self.dirs.contains(p)
    }

    fn exists(&self, p: &str) -> bool {
        self.dirs.contains(p) || self.files.contains_key(p)
    }

    fn note_name(&mut self, p: &str) {
        if let Some(id) = name_id(p) {
            self.next_id = self.next_id.max(id + 1);
        }
    }

    /// Applies one operation, or refuses it when it is not valid in the model.
    pub fn apply(&mut self, op: &Op) -> Result<(), String> {
        match op {
            Op::Create(p) => {
                if self.exists(p) || !self.has_dir(parent(p)) || depth(p) > 3 {
                    return Err(format!("create {p}: exists, or no parent folder, or too deep"));
                }
                self.files.insert(p.clone(), FileM::default());
                self.note_name(p);
            }
            Op::Write { path, off, len, tag } | Op::Append { path, off, len, tag } => {
                let f = self.files.get_mut(path).ok_or_else(|| format!("write {path}: no such file"))?;
                if matches!(op, Op::Append { .. }) && *off != f.size {
                    return Err(format!("append {path}: offset {off} is not the size {}", f.size));
                }
                if *len > 0 {
                    put_extent(&mut f.extents, *off, off + len, *tag);
                    f.size = f.size.max(off + len);
                }
            }
            Op::Fsync(p) => {
                if !self.files.contains_key(p) {
                    return Err(format!("fsync {p}: no such file"));
                }
            }
            Op::Fsyncdir(p) => {
                if p != "." && !self.dirs.contains(p) {
                    return Err(format!("fsyncdir {p}: no such folder"));
                }
            }
            Op::Truncate { path, size } => {
                let f = self.files.get_mut(path).ok_or_else(|| format!("truncate {path}: no such file"))?;
                f.extents.retain(|e| e.0 < *size);
                for e in &mut f.extents {
                    e.1 = e.1.min(*size);
                }
                f.size = *size;
            }
            Op::Rename { from, to } => self.rename(from, to)?,
            Op::Unlink(p) => {
                self.files.remove(p).ok_or_else(|| format!("unlink {p}: no such file"))?;
            }
            Op::Mkdir(p) => {
                if self.exists(p) || !self.has_dir(parent(p)) || depth(p) > MAX_DIR_DEPTH {
                    return Err(format!("mkdir {p}: exists, or no parent folder, or too deep"));
                }
                self.dirs.insert(p.clone());
                self.note_name(p);
            }
            Op::Rmdir(p) => {
                if !self.dirs.contains(p) || self.has_children(p) {
                    return Err(format!("rmdir {p}: no such folder, or not empty"));
                }
                self.dirs.remove(p);
            }
        }
        Ok(())
    }

    /// The folder `p` holds a file or a folder.
    pub fn has_children(&self, p: &str) -> bool {
        let pre = format!("{p}/");
        self.dirs.range(pre.clone()..).next().is_some_and(|d| d.starts_with(&pre))
            || self.files.range(pre.clone()..).next().is_some_and(|f| f.0.starts_with(&pre))
    }

    /// A rename: a file to a new name or over a file, or a folder to a new
    /// name (not into itself). All paths keep at most 3 parts, folders 2.
    fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        let bad = |why: &str| Err(format!("rename {from} {to}: {why}"));
        if from == to {
            return bad("the same path");
        }
        if !self.has_dir(parent(to)) {
            return bad("no parent folder");
        }
        if self.files.contains_key(from) {
            if self.dirs.contains(to) || depth(to) > 3 {
                return bad("over a folder, or too deep");
            }
            let f = self.files.remove(from).expect("checked above");
            self.files.insert(to.to_string(), f);
        } else if self.dirs.contains(from) {
            let pre = format!("{from}/");
            if self.exists(to) || to.starts_with(&pre) {
                return bad("onto a path that exists, or into itself");
            }
            let dirs: Vec<String> = self.dirs.iter().filter(|d| *d == from || d.starts_with(&pre)).cloned().collect();
            let files: Vec<String> = self.files.keys().filter(|f| f.starts_with(&pre)).cloned().collect();
            let moved = |p: &str| format!("{to}{}", &p[from.len()..]);
            if dirs.iter().any(|d| depth(&moved(d)) > MAX_DIR_DEPTH) || files.iter().any(|f| depth(&moved(f)) > 3) {
                return bad("too deep");
            }
            for d in dirs {
                self.dirs.remove(&d);
                self.dirs.insert(moved(&d));
            }
            for f in files {
                let e = self.files.remove(&f).expect("a key of the map");
                self.files.insert(moved(&f), e);
            }
        } else {
            return bad("no such path");
        }
        self.note_name(to);
        Ok(())
    }

    /// Puts bytes [off, off + buf.len()) of file `p` into `buf`.
    pub fn fill_file(f: &FileM, off: u64, buf: &mut [u8]) {
        buf.fill(0);
        let end = off + buf.len() as u64;
        for &(a, b, t) in &f.extents {
            if b <= off || a >= end {
                continue;
            }
            let s = a.max(off);
            let e = b.min(end);
            fill(t, s, &mut buf[(s - off) as usize..(e - off) as usize]);
        }
    }

    /// BLAKE3 of the bytes of a model file, made in blocks of `BLOCK`.
    pub fn file_hash(f: &FileM) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        let mut buf = vec![0u8; BLOCK];
        let mut off = 0;
        while off < f.size {
            let n = (f.size - off).min(BLOCK as u64) as usize;
            Self::fill_file(f, off, &mut buf[..n]);
            h.update(&buf[..n]);
            off += n as u64;
        }
        *h.finalize().as_bytes()
    }

    /// The digest of the whole subtree.
    pub fn digest(&self) -> Digest {
        let mut d = Digest::new();
        for p in &self.dirs {
            d.insert(p.clone(), Entry::Dir);
        }
        for (p, f) in &self.files {
            d.insert(p.clone(), Entry::File { size: f.size, hash: Self::file_hash(f) });
        }
        d
    }

    /// Brings a digest of the model before `op` to the model after `op`
    /// (call it after `apply`). Only the paths that `op` touched change.
    pub fn update_digest(&self, d: &mut Digest, op: &Op) {
        match op {
            Op::Create(p) | Op::Write { path: p, .. } | Op::Append { path: p, .. } | Op::Truncate { path: p, .. } => {
                if let Some(f) = self.files.get(p) {
                    d.insert(p.clone(), Entry::File { size: f.size, hash: Self::file_hash(f) });
                }
            }
            Op::Unlink(p) | Op::Rmdir(p) => {
                d.remove(p);
            }
            Op::Mkdir(p) => {
                d.insert(p.clone(), Entry::Dir);
            }
            Op::Rename { from, to } => {
                let pre = format!("{from}/");
                let moved: Vec<String> = d.keys().filter(|k| *k == from || k.starts_with(&pre)).cloned().collect();
                d.remove(to);
                for k in moved {
                    let e = d.remove(&k).expect("key from the map");
                    d.insert(format!("{to}{}", &k[from.len()..]), e);
                }
            }
            Op::Fsync(_) | Op::Fsyncdir(_) => {}
        }
    }
}

/// Writes extent [s, e) with tag t over the extents (cuts the old ones).
fn put_extent(ext: &mut Vec<(u64, u64, u64)>, s: u64, e: u64, t: u64) {
    let mut out = Vec::with_capacity(ext.len() + 2);
    for &(a, b, u) in ext.iter() {
        if b <= s || a >= e {
            out.push((a, b, u));
            continue;
        }
        if a < s {
            out.push((a, s, u));
        }
        if b > e {
            out.push((e, b, u));
        }
    }
    out.push((s, e, t));
    out.sort_unstable();
    *ext = out;
}

/// One entry of a tree: a folder, a file (size and BLAKE3 of its bytes), or
/// anything else (found only in a real tree).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Dir,
    File { size: u64, hash: [u8; 32] },
    Other,
}

/// Each path of a tree with its entry, sorted by path bytes.
pub type Digest = BTreeMap<String, Entry>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::Rng;

    /// The bytes of a model file, all of them (tests only: small files).
    fn bytes(f: &FileM) -> Vec<u8> {
        let mut v = vec![0u8; f.size as usize];
        Model::fill_file(f, 0, &mut v);
        v
    }

    /// Random write, append and truncate operations on one file give the
    /// same size and bytes as a plain byte vector.
    #[test]
    fn file_ops_match_a_byte_vector() {
        for seed in 1..=5u64 {
            let mut r = Rng::new(seed);
            let mut m = Model::empty();
            m.apply(&Op::Create("f1".into())).unwrap();
            let mut v: Vec<u8> = Vec::new();
            for i in 0..2000 {
                let size = v.len() as u64;
                let op = match r.below(4) {
                    0 | 1 => {
                        let off = r.below(size + 100);
                        Op::Write { path: "f1".into(), off, len: r.range(1, 3000), tag: r.next() }
                    }
                    2 => Op::Append { path: "f1".into(), off: size, len: r.range(1, 3000), tag: r.next() },
                    _ => Op::Truncate { path: "f1".into(), size: r.below(size + 2000) },
                };
                match &op {
                    Op::Write { off, len, tag, .. } | Op::Append { off, len, tag, .. } => {
                        let end = (off + len) as usize;
                        if v.len() < end {
                            v.resize(end, 0);
                        }
                        fill(*tag, *off, &mut v[*off as usize..end]);
                    }
                    Op::Truncate { size, .. } => v.resize(*size as usize, 0),
                    _ => unreachable!(),
                }
                m.apply(&op).unwrap_or_else(|e| panic!("seed {seed} op {i}: {e}"));
                let f = &m.files["f1"];
                assert_eq!(f.size, v.len() as u64, "seed {seed} op {i}");
                assert!(f.extents.windows(2).all(|w| w[0].1 <= w[1].0), "sorted, no overlap");
                assert!(f.extents.iter().all(|e| e.0 < e.1 && e.1 <= f.size), "extents below the size");
            }
            assert_eq!(bytes(&m.files["f1"]), v, "seed {seed}");
        }
    }

    fn tree() -> Model {
        let mut m = Model::empty();
        for op in [
            Op::Mkdir("d1".into()),
            Op::Mkdir("d1/d2".into()),
            Op::Create("d1/f3".into()),
            Op::Create("d1/d2/f4".into()),
            Op::Create("f5".into()),
            Op::Write { path: "f5".into(), off: 0, len: 10, tag: 5 },
            Op::Write { path: "d1/f3".into(), off: 0, len: 20, tag: 3 },
        ] {
            m.apply(&op).unwrap();
        }
        m
    }

    #[test]
    fn rename_of_a_folder_moves_every_path_below_it() {
        let mut m = tree();
        let f3 = m.files["d1/f3"].clone();
        let mut d = m.digest();
        let op = Op::Rename { from: "d1".into(), to: "d9".into() };
        m.apply(&op).unwrap();
        m.update_digest(&mut d, &op);
        assert_eq!(m.dirs.iter().cloned().collect::<Vec<_>>(), ["d9", "d9/d2"]);
        assert_eq!(m.files.keys().cloned().collect::<Vec<_>>(), ["d9/d2/f4", "d9/f3", "f5"]);
        assert_eq!(m.files["d9/f3"], f3);
        assert_eq!(d, m.digest(), "the updated digest is the digest of the new model");
        assert_eq!(m.next_id, 10);
    }

    #[test]
    fn rename_of_a_file_over_a_file_replaces_it() {
        let mut m = tree();
        let f5 = m.files["f5"].clone();
        let mut d = m.digest();
        let op = Op::Rename { from: "f5".into(), to: "d1/f3".into() };
        m.apply(&op).unwrap();
        m.update_digest(&mut d, &op);
        assert!(!m.files.contains_key("f5"));
        assert_eq!(m.files["d1/f3"], f5);
        assert_eq!(m.files.len(), 2);
        assert_eq!(d, m.digest());
    }

    #[test]
    fn invalid_operations_are_refused() {
        let m0 = tree();
        for op in [
            Op::Rmdir("d1".into()),                                         // not empty
            Op::Rename { from: "d1".into(), to: "d1/d2/d7".into() },        // into itself
            Op::Rename { from: "d1".into(), to: "d1".into() },              // onto itself
            Op::Rename { from: "f5".into(), to: "d1".into() },              // a file over a folder
            Op::Rename { from: "d1/d2".into(), to: "d1/f3".into() },        // a folder over a file
            Op::Rename { from: "f8".into(), to: "f9".into() },              // no source
            Op::Rename { from: "d1".into(), to: "d1/d2/d7".into() },
            Op::Create("f5".into()),                                        // exists
            Op::Create("d7/f8".into()),                                     // no parent
            Op::Mkdir("d1/d2/d7".into()),                                   // too deep
            Op::Unlink("d1".into()),                                        // a folder
            Op::Write { path: "d1".into(), off: 0, len: 1, tag: 1 },
            Op::Append { path: "f5".into(), off: 3, len: 1, tag: 1 },       // not at the size
            Op::Truncate { path: "f8".into(), size: 1 },
            Op::Fsync("d1".into()),
            Op::Fsyncdir("f5".into()),
        ] {
            let mut m = m0.clone();
            assert!(m.apply(&op).is_err(), "{} must be refused", op.text());
            assert_eq!(m, m0, "a refused {} changes nothing", op.text());
        }
    }

    #[test]
    fn op_text_round_trips() {
        for op in [
            Op::Create("d1/f2".into()),
            Op::Write { path: "f1".into(), off: 7, len: 9, tag: 0xABCD },
            Op::Append { path: "f1".into(), off: 16, len: 1, tag: u64::MAX },
            Op::Truncate { path: "f1".into(), size: 3 },
            Op::Rename { from: "d1".into(), to: "d3".into() },
            Op::Unlink("f1".into()),
            Op::Mkdir("d1".into()),
            Op::Rmdir("d1".into()),
            Op::Fsync("f1".into()),
            Op::Fsyncdir(".".into()),
        ] {
            assert_eq!(Op::parse(&op.text()).unwrap(), op);
        }
        assert!(Op::parse("write f1 1 2").is_err());
        assert!(Op::parse("chmod f1").is_err());
    }
}
