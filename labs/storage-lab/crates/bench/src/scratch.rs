//! What the driver keeps on the local disk of the host, so its RAM does not
//! grow with the tree: the table of the files, and the live set of a GC while
//! it is sorted. The candidate never sees it.

use crate::{Run, io};
use lab_facade::{ErrorKind, ObjId, Result, SeededSource, Source, StoreError, StreamRef};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The bytes of an id.
pub const ID: usize = 33;

/// A directory that goes away with its value.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Run<TempDir> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("lab-bench-{}-{n}", std::process::id()));
        fs::create_dir(&dir).map_err(io("the temporary directory"))?;
        Ok(TempDir(dir))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Where the bytes of a file come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Made from a seed.
    Seeded(u64),
    /// A file of the tree; its name is the path in the tree.
    Tree,
}

/// One file of the workload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRec {
    pub name: Vec<u8>,
    pub origin: Origin,
    pub stream: StreamRef,
}

/// The bytes of a record of the table: root, length, kind, seed, place and
/// length of the name.
const REC: usize = ID + 8 + 1 + 8 + 8 + 4;

/// The list of the files on the disk, in the order in which W1 wrote them.
pub struct Table {
    recs: BufWriter<File>,
    names: BufWriter<File>,
    names_len: u64,
    len: u64,
    _dir: TempDir,
}

impl Table {
    pub fn new() -> Run<Table> {
        let dir = TempDir::new()?;
        let file = |name: &str| {
            File::options()
                .create_new(true)
                .read(true)
                .write(true)
                .open(dir.path().join(name))
                .map(BufWriter::new)
                .map_err(io("the file table"))
        };
        Ok(Table {
            recs: file("recs")?,
            names: file("names")?,
            names_len: 0,
            len: 0,
            _dir: dir,
        })
    }

    /// The number of files.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Adds a file at the end.
    pub fn push(&mut self, f: &FileRec) -> Run<()> {
        let (kind, seed) = match f.origin {
            Origin::Seeded(seed) => (0u8, seed),
            Origin::Tree => (1, 0),
        };
        let mut rec = Vec::with_capacity(REC);
        rec.extend_from_slice(&f.stream.root.0);
        rec.extend_from_slice(&f.stream.len.to_le_bytes());
        rec.push(kind);
        rec.extend_from_slice(&seed.to_le_bytes());
        rec.extend_from_slice(&self.names_len.to_le_bytes());
        rec.extend_from_slice(&(f.name.len() as u32).to_le_bytes());
        self.names_len += f.name.len() as u64;
        self.len += 1;
        self.recs.write_all(&rec).map_err(io("the file table"))?;
        self.names.write_all(&f.name).map_err(io("the file table"))
    }

    /// Makes every record ready for `get`.
    pub fn flush(&mut self) -> Run<()> {
        self.recs.flush().map_err(io("the file table"))?;
        self.names.flush().map_err(io("the file table"))
    }

    /// Reads one record.
    pub fn get(&self, i: u64) -> Run<FileRec> {
        let mut rec = [0; REC];
        let file = self.recs.get_ref();
        file.read_exact_at(&mut rec, i * REC as u64)
            .map_err(io("the file table"))?;
        let word = |at: usize| {
            let mut b = [0; 8];
            b.copy_from_slice(&rec[at..at + 8]);
            u64::from_le_bytes(b)
        };
        let mut root = [0; ID];
        root.copy_from_slice(&rec[..ID]);
        let mut name_len = [0; 4];
        name_len.copy_from_slice(&rec[REC - 4..]);
        let mut name = vec![0; u32::from_le_bytes(name_len) as usize];
        let names = self.names.get_ref();
        names
            .read_exact_at(&mut name, word(ID + 17))
            .map_err(io("the file table"))?;
        Ok(FileRec {
            name,
            origin: match rec[ID + 8] {
                0 => Origin::Seeded(word(ID + 9)),
                _ => Origin::Tree,
            },
            stream: StreamRef {
                root: ObjId(root),
                len: word(ID),
            },
        })
    }
}

/// The buffer of a file of the tree.
const BUFFER: usize = 1 << 20;

/// A file of the tree, read through one buffer.
pub struct FileSource {
    file: File,
    len: u64,
    buf: Vec<u8>,
    /// Where the bytes of the buffer are in the file.
    at: u64,
}

impl FileSource {
    pub fn open(path: &Path) -> Run<FileSource> {
        let file = File::open(path).map_err(io("a file of the tree"))?;
        let len = file.metadata().map_err(io("a file of the tree"))?.len();
        Ok(FileSource {
            file,
            len,
            buf: Vec::new(),
            at: 0,
        })
    }
}

impl Source for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        let fail = |why: String| StoreError::with(ErrorKind::Io, "tree.read_at", why);
        if off
            .checked_add(buf.len() as u64)
            .is_none_or(|e| e > self.len)
        {
            return Err(fail("past the end".into()));
        }
        let (mut off, mut rest) = (off, buf);
        while !rest.is_empty() {
            let held = self.at..self.at + self.buf.len() as u64;
            if !held.contains(&off) {
                let n = (self.len - off).min(BUFFER as u64) as usize;
                self.buf.resize(n, 0);
                self.at = off;
                let got = self.file.read_exact_at(&mut self.buf, off);
                if let Err(e) = got {
                    self.buf.clear();
                    return Err(fail(e.to_string()));
                }
            }
            let from = (off - self.at) as usize;
            let n = rest.len().min(self.buf.len() - from);
            let (now, later) = rest.split_at_mut(n);
            now.copy_from_slice(&self.buf[from..from + n]);
            off += n as u64;
            rest = later;
        }
        Ok(())
    }
}

/// The source of a file of the workload.
pub fn source(f: &FileRec, tree: Option<&Path>) -> Run<Box<dyn Source>> {
    Ok(match (f.origin, tree) {
        (Origin::Seeded(seed), _) => Box::new(SeededSource::new(seed, f.stream.len)),
        (Origin::Tree, Some(dir)) => {
            Box::new(FileSource::open(&dir.join(OsStr::from_bytes(&f.name)))?)
        }
        (Origin::Tree, None) => unreachable!("a file of the tree needs the tree"),
    })
}

/// Gives the path of each regular file below `dir`, sorted by the parts of
/// the paths. It holds the names of the directories on one path only. Other
/// kinds of files (a symbolic link too) are left out.
pub fn walk(dir: &Path, f: &mut dyn FnMut(&Path) -> Run<()>) -> Run<()> {
    fn below(dir: &Path, at: &Path, f: &mut dyn FnMut(&Path) -> Run<()>) -> Run<()> {
        let mut entries = Vec::new();
        for e in fs::read_dir(dir.join(at)).map_err(io("the tree"))? {
            let e = e.map_err(io("the tree"))?;
            entries.push((e.file_name(), e.file_type().map_err(io("the tree"))?));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in entries {
            let path = at.join(name);
            if kind.is_dir() {
                below(dir, &path, f)?;
            } else if kind.is_file() {
                f(&path)?;
            }
        }
        Ok(())
    }
    below(dir, Path::new(""), f)
}

/// The ids of one sorted part (2 MiB).
const PART_IDS: usize = 64 << 10;
/// The parts of one merge.
const PARTS: usize = 64;

/// Sorts ids with a bounded amount of RAM: it writes sorted parts to a
/// temporary directory and merges them.
pub struct Sorter {
    dir: TempDir,
    held: Vec<ObjId>,
    parts: Vec<PathBuf>,
    made: u64,
    part_ids: usize,
    max_parts: usize,
}

impl Sorter {
    pub fn new() -> Run<Sorter> {
        Sorter::with_limits(PART_IDS, PARTS)
    }

    fn with_limits(part_ids: usize, max_parts: usize) -> Run<Sorter> {
        Ok(Sorter {
            dir: TempDir::new()?,
            held: Vec::new(),
            parts: Vec::new(),
            made: 0,
            part_ids,
            max_parts,
        })
    }

    /// Adds an id. The same id can come again.
    pub fn push(&mut self, id: &ObjId) -> Run<()> {
        self.held.push(*id);
        if self.held.len() == self.part_ids {
            self.spill()?;
        }
        Ok(())
    }

    /// The path of a new part.
    fn new_part(&mut self) -> PathBuf {
        self.made += 1;
        self.dir.path().join(self.made.to_string())
    }

    fn spill(&mut self) -> Run<()> {
        self.held.sort_unstable();
        self.held.dedup();
        let path = self.new_part();
        let file = File::create_new(&path).map_err(io("a sorted part"))?;
        let mut out = BufWriter::new(file);
        for id in self.held.drain(..) {
            out.write_all(&id.0).map_err(io("a sorted part"))?;
        }
        out.flush().map_err(io("a sorted part"))?;
        self.parts.push(path);
        if self.parts.len() == self.max_parts {
            let old = std::mem::take(&mut self.parts);
            let path = self.new_part();
            let file = File::create_new(&path).map_err(io("a sorted part"))?;
            let mut out = BufWriter::new(file);
            merge(&old, &mut |id| {
                out.write_all(&id.0).map_err(io("a sorted part"))
            })?;
            out.flush().map_err(io("a sorted part"))?;
            for p in old {
                fs::remove_file(p).map_err(io("a sorted part"))?;
            }
            self.parts.push(path);
        }
        Ok(())
    }

    /// Gives each id once, in order.
    pub fn finish(mut self, f: &mut dyn FnMut(&ObjId) -> Run<()>) -> Run<()> {
        if !self.held.is_empty() {
            self.spill()?;
        }
        merge(&self.parts, f)
    }
}

/// Merges sorted parts and gives each id once.
fn merge(parts: &[PathBuf], f: &mut dyn FnMut(&ObjId) -> Run<()>) -> Run<()> {
    fn next(part: &mut BufReader<File>) -> Run<Option<ObjId>> {
        if part.fill_buf().map_err(io("a sorted part"))?.is_empty() {
            return Ok(None);
        }
        let mut id = [0; ID];
        part.read_exact(&mut id).map_err(io("a sorted part"))?;
        Ok(Some(ObjId(id)))
    }
    let mut files = Vec::new();
    let mut heap = BinaryHeap::new();
    for (k, p) in parts.iter().enumerate() {
        let mut part = BufReader::new(File::open(p).map_err(io("a sorted part"))?);
        heap.extend(next(&mut part)?.map(|id| Reverse((id, k))));
        files.push(part);
    }
    let mut last = None;
    while let Some(Reverse((id, k))) = heap.pop() {
        if last != Some(id) {
            f(&id)?;
            last = Some(id);
        }
        heap.extend(next(&mut files[k])?.map(|id| Reverse((id, k))));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sorter_gives_each_id_once_and_in_order() {
        for count in [0u64, 1, 9, 10, 11, 1000] {
            // Parts of 10 ids, so 1000 ids need more than one merge.
            let mut s = Sorter::with_limits(10, 4).unwrap();
            let id = |i: u64| ObjId::of(&(i / 2).to_le_bytes());
            let mut want: Vec<ObjId> = (0..count).map(id).collect();
            for id in &want {
                s.push(id).unwrap();
            }
            assert!(s.parts.len() < 4 && s.held.len() < 10);
            want.sort();
            want.dedup();
            let mut got = Vec::new();
            s.finish(&mut |id| {
                got.push(*id);
                Ok(())
            })
            .unwrap();
            assert_eq!(got, want);
        }
    }

    #[test]
    fn a_table_gives_back_its_files() {
        let mut t = Table::new().unwrap();
        let file = |i: u64| FileRec {
            name: format!("name/{i}").into_bytes(),
            origin: if i.is_multiple_of(2) {
                Origin::Seeded(i + 7)
            } else {
                Origin::Tree
            },
            stream: StreamRef {
                root: ObjId::of(&i.to_le_bytes()),
                len: i * 3,
            },
        };
        for i in 0..1000 {
            t.push(&file(i)).unwrap();
        }
        t.flush().unwrap();
        assert_eq!(t.len(), 1000);
        for i in [999, 0, 500, 501] {
            assert_eq!(t.get(i).unwrap(), file(i));
        }
    }

    #[test]
    fn a_tree_is_walked_in_the_order_of_the_paths() {
        let t = TempDir::new().unwrap();
        for name in ["a-b", "a/z", "a/b/c", "b"] {
            let path = t.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, name).unwrap();
        }
        std::os::unix::fs::symlink("b", t.path().join("link")).unwrap();
        let mut seen = Vec::new();
        walk(t.path(), &mut |p| {
            seen.push(p.to_path_buf());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, ["a/b/c", "a/z", "a-b", "b"].map(PathBuf::from));
        assert!(seen.is_sorted());
    }

    #[test]
    fn a_file_source_reads_any_range() {
        let t = TempDir::new().unwrap();
        let path = t.path().join("f");
        let mut data = vec![0; 2 * BUFFER + 100];
        SeededSource::new(1, data.len() as u64)
            .read_at(0, &mut data)
            .unwrap();
        fs::write(&path, &data).unwrap();
        let mut s = FileSource::open(&path).unwrap();
        for (off, n) in [(0, 10), (BUFFER - 5, 10), (2 * BUFFER + 99, 1), (3, BUFFER)] {
            let mut buf = vec![0; n];
            s.read_at(off as u64, &mut buf).unwrap();
            assert!(buf == data[off..off + n]);
        }
        assert!(s.read_at(data.len() as u64, &mut [0]).is_err());
    }
}
