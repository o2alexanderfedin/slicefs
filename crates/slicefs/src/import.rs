//! `import` subcommand: a tar archive becomes a new root (OBJ-07, plan 49-18;
//! D-5 of Phase 49).
//!
//! [`run_import`] reads the archive in one streaming pass with the scanner of
//! [`crate::tar::scan`] (no seek, so stdin works) and builds the tree of its
//! members in a lean writer. Then it publishes one tag with a snapshot object,
//! as a seed does ([`crate::seed::new_root`]: the renew thread, the #623
//! rules of `--name`, `--dedup-from`). The store must be a store that
//! `slicefs store create` made: a path with no store is refused before
//! anything is made, and an import never makes a store or a branch.
//!
//! The #623 rules of `--name` (the same as for a seed): when the tag of the
//! name exists, the archive is read on hash-only fronts, which write nothing
//! to the store. The same tree (and with `--tar-view` the same view) makes
//! nothing and exits 0; another tree is refused before any write. The input
//! is read once: by that pass, or by the writer when the name is free. A new
//! name of a tree that a tag has already makes the tag, with a note that
//! names the oldest such tag.
//!
//! The tree rules (D-5):
//!
//! - A path is normalized ([`normalize_path`]): `.` parts, repeated `/` and a
//!   `/` at the end go. An absolute path or a `..` part fails the import.
//! - A later member at the same path wins: file over file, file over
//!   directory (the subtree goes), directory over file. A directory member
//!   over a directory sets its mode, owner and mtime, and keeps its entries.
//! - A parent directory that no member names is made with mode 0755, uid 0,
//!   gid 0 and mtime 0; so is the root, unless a `./` member sets it. A
//!   parent that is not a directory (a file, a symlink) is replaced by such a
//!   directory: the later member wins, and a symlink is never followed.
//! - A hard link names a path that is in the tree when the member comes; a
//!   hard link to a path that is not in the tree, or to a directory, fails
//!   the import.
//! - A directory keeps the mtime of its last member. The metadata store
//!   changes no directory mtime when a name is added or removed, so the time
//!   is set when the member comes; there is no state for each directory.
//! - A char or block device is stored with its numbers in the stored form
//!   (Q-49-2).
//!
//! A failed import publishes nothing: no tag, no ref. The error names the
//! byte offset of the member and its path.
//!
//! With `--tar-view`, the import also stores the input bytes as the view of
//! the commit (D-5: the view keeps every byte, the trailer too). The scanner
//! reads through a tee ([`Tee`]): each byte that it reads (headers, padding,
//! end blocks, trailer) goes to a [`ViewSink`] as literal bytes, as it comes,
//! so no span is held in RAM. The data of a file goes through the chunker
//! once; the view gets the chunks of the file by ID
//! ([`chunk_store::file::FileWriter::push_chunk`]), so no file data is stored
//! twice.
//!
//! RAM does not grow with the archive: the scanner holds at most 1 MiB of
//! member metadata, a file streams through the chunker with a fixed buffer,
//! and the tee holds nothing.

use std::io::{self, Read};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chunk_store::ChunkStore;
use metadata::store::{DictMetadataStore, RefsInit};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeId, InodeMeta, MetaError, MetadataStore};

use crate::content::{self, Content};
use crate::seed::{SeedHooks, SeedOptions, SeedResult};
use crate::tar::canon::{EntryKind, TarEntry};
use crate::tar::scan::{normalize_path, ScanEvent, Scanner};
use crate::tar::tree::TarSink;
use crate::tar::view::{ViewSink, ViewStats};
use crate::{Hashers, HostPlaces, StoreOpener};

/// The root directory of a tree.
const ROOT: InodeId = 1;

const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;
const S_IFIFO: u32 = 0o010_000;
const S_IFCHR: u32 = 0o020_000;
const S_IFBLK: u32 = 0o060_000;

/// The mode of a directory that no member names (D-5).
const IMPLIED_DIR_MODE: u32 = S_IFDIR | 0o755;

/// The options of an import (the flags of `slicefs import`).
#[derive(Clone, Debug, Default)]
pub struct ImportOptions {
    /// `--name`: the name of the tag that the import makes (the #623 rules,
    /// see the module text). Required: an empty name is refused.
    pub name: String,
    /// `--tar-view`: store the input bytes as the view of the commit (D-5).
    pub tar_view: bool,
    /// `--dedup-from`: the refs whose snapshot objects the writer reads for
    /// dedup, newest first (as for a seed).
    pub dedup_from: Vec<String>,
    /// Test seams (the renew thread).
    pub hooks: SeedHooks,
}

/// The counts of an import.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportStats {
    /// Members of the archive.
    pub members: u64,
    /// Regular file members.
    pub files: u64,
    /// Directory members (the root too).
    pub dirs: u64,
    /// Parent directories that no member named.
    pub implied_dirs: u64,
    /// Symlink members.
    pub symlinks: u64,
    /// Hard link members.
    pub hard_links: u64,
    /// FIFO members.
    pub fifos: u64,
    /// Char and block device members.
    pub devices: u64,
    /// Names that a later member replaced (a directory counts once, with
    /// its subtree).
    pub replaced: u64,
    /// The bytes of the input.
    pub bytes: u64,
    /// The counts of the view (`--tar-view`), or `None`.
    pub view: Option<ViewStats>,
}

/// Imports the tar archive that `input` gives into `store` as a new root (see
/// the module text). It prints the ID of the tag (and its name) on stdout.
/// The caller opens the input before the call, so a bad input path writes
/// nothing; give a buffered reader.
pub fn run_import(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, input: impl Read, opts: &ImportOptions) -> SeedResult<ImportStats> {
    let seed_opts = SeedOptions {
        name: opts.name.clone(),
        dedup_from: opts.dedup_from.clone(),
        tar_view: opts.tar_view,
        hooks: opts.hooks.clone(),
        ..SeedOptions::default()
    };
    let prepared = crate::seed::prepare_store(app, store, &seed_opts)?;
    let node_id = prepared.node_id;
    crate::seed::new_root(app, store, &seed_opts, &prepared.snaps, |io, cs, note| build_tree(io, cs, note, node_id, input, opts.tar_view))
}

/// The tree of the archive `input` into the node store `io` (front `cs`) and
/// its commit object (note `note`), with the view when `view`.
fn build_tree(io: &Arc<Mutex<metadata::store_io::StoreIo>>, cs: &Content, note: &[u8], node_id: [u8; 16], input: impl Read, view: bool) -> SeedResult<(ObjectKey, ImportStats)> {
    let meta = DictMetadataStore::new(io.clone());
    meta.attach_refs(RefsInit { node_id, head: None, note: note.to_vec() });
    let sync = Arc::clone(cs);
    meta.set_pre_root_sync(Arc::new(move || sync.sync().map_err(std::io::Error::other)));
    // The root has no member unless the archive has `./`: fixed metadata,
    // not the owner and the time of this process, so one archive gives one
    // tree (D-6).
    meta.modify_inode(ROOT, |m| {
        (m.mode, m.uid, m.gid) = (IMPLIED_DIR_MODE, 0, 0);
        (m.mtime_sec, m.mtime_nsec, m.ctime_sec, m.ctime_nsec) = (0, 0, 0, 0);
    })?;

    let mut tree = Tree { meta: &meta, cs, stats: ImportStats::default() };
    let mut scan = Scanner::new(Tee { r: input, view: view.then(|| ViewSink::new(cs)), on: true });
    let end = loop {
        let event = scan.next_event().map_err(|e| crate::roots::caused(format!("import: {e}"), e))?;
        match event {
            Some(ScanEvent::Member { entry, header_span, .. }) => {
                tree.stats.members += 1;
                tree.member(&mut scan, entry, header_span.0)?;
            }
            Some(ScanEvent::End { trailer_span, .. }) => break trailer_span.1,
            None => return Err("import: the scan ended with no end event".into()),
        }
    };
    let mut stats = tree.stats;
    stats.bytes = end;
    if let Some(sink) = scan.get_mut().view.take() {
        let (root, counts) = sink.finish().map_err(|e| crate::roots::caused(format!("import: the tar view: {e}"), e))?;
        // The view is the input: each byte went in once (T-49-38).
        if counts.bytes != end {
            return Err(format!("import: the tar view has {} bytes, the input {end}", counts.bytes).into());
        }
        meta.set_next_view(Some(metadata::commit::View { kind: metadata::commit::VIEW_TAR_V1, root }));
        stats.view = Some(counts);
    }
    meta.commit()?;
    Ok((meta.head_commit().ok_or("import: the commit wrote no commit object")?, stats))
}

/// The input of the scanner. While `on`, each byte read goes to the view as
/// a literal byte, as it comes (no buffer); the data of a file is read with
/// `on` false, and the view gets its chunks by ID.
struct Tee<'a, R> {
    r: R,
    view: Option<ViewSink<'a>>,
    on: bool,
}

impl<R: Read> Read for Tee<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.r.read(buf)?;
        if self.on
            && let Some(v) = self.view.as_mut()
        {
            v.literal(&buf[..n]).map_err(io::Error::other)?;
        }
        Ok(n)
    }
}

/// The tree side of an import.
struct Tree<'a> {
    meta: &'a DictMetadataStore,
    cs: &'a ChunkStore,
    stats: ImportStats,
}

impl Tree<'_> {
    /// One member of the archive (its header starts at byte `at`). An error
    /// names the offset and the path.
    fn member<R: Read>(&mut self, scan: &mut Scanner<Tee<'_, R>>, entry: TarEntry, at: u64) -> SeedResult<()> {
        let fail = |why: &dyn std::fmt::Display| -> Box<dyn std::error::Error> {
            format!("import: the member at byte {at} ({}): {why}", shown(&entry.path)).into()
        };
        // The error `e` of a store step keeps it as the source (review WR-02):
        // a busy store stays busy for the exit code.
        let failed = |why: String, e: Box<dyn std::error::Error>| crate::roots::caused(format!("import: the member at byte {at} ({}): {why}", shown(&entry.path)), e);
        let path = normalize_path(&entry.path).map_err(|e| fail(&e))?;
        let uid = u32::try_from(entry.uid).map_err(|_| fail(&format_args!("the uid {} is too large (at most {})", entry.uid, u32::MAX)))?;
        let gid = u32::try_from(entry.gid).map_err(|_| fail(&format_args!("the gid {} is too large (at most {})", entry.gid, u32::MAX)))?;
        let mode = entry.mode & 0o7777;
        let mtime = entry.mtime;
        if path.is_empty() && entry.kind != EntryKind::Dir {
            return Err(fail(&"the root of the archive must be a directory"));
        }
        match &entry.kind {
            EntryKind::File { size } => {
                // The data first: the scanner reads it now. It goes through
                // the chunker once; the view gets its chunks by ID.
                scan.get_mut().on = false;
                let stored = content::put_reader(self.cs, &mut scan.data_reader());
                scan.get_mut().on = true;
                let (key, n) = stored.map_err(|e| failed(format!("the data: {e}"), e.into()))?;
                if n != *size {
                    return Err(fail(&format_args!("the data has {n} bytes, the header says {size}")));
                }
                if *size > 0
                    && let Some(v) = scan.get_mut().view.as_mut()
                {
                    v.file_data(&key, *size).map_err(|e| failed(format!("the tar view: {e}"), e.into()))?;
                }
                let mut m = InodeMeta::new_file(0, uid, gid, S_IFREG | mode);
                (m.size, m.mtime_sec) = (*size, mtime);
                self.put(&path, &m, Some(key)).map_err(|e| failed(e.to_string(), e))?;
                self.stats.files += 1;
            }
            EntryKind::Dir => {
                self.dir(&path, uid, gid, mode, mtime).map_err(|e| failed(e.to_string(), e))?;
                self.stats.dirs += 1;
            }
            EntryKind::Symlink { target } => {
                let key = content::put_all(self.cs, target).map_err(|e| failed(e.to_string(), e.into()))?;
                let mut m = InodeMeta::new_file(0, uid, gid, S_IFLNK | mode);
                (m.size, m.mtime_sec) = (target.len() as u64, mtime);
                self.put(&path, &m, Some(key)).map_err(|e| failed(e.to_string(), e))?;
                self.stats.symlinks += 1;
            }
            EntryKind::HardLink { target } => {
                let target = normalize_path(target).map_err(|e| fail(&format_args!("the link target: {e}")))?;
                self.hard_link(&path, &target).map_err(|e| failed(e.to_string(), e))?;
                self.stats.hard_links += 1;
            }
            EntryKind::Fifo => {
                let mut m = InodeMeta::new_file(0, uid, gid, S_IFIFO | mode);
                m.mtime_sec = mtime;
                self.put(&path, &m, None).map_err(|e| failed(e.to_string(), e))?;
                self.stats.fifos += 1;
            }
            EntryKind::Char { major, minor } | EntryKind::Block { major, minor } => {
                let ty = if matches!(entry.kind, EntryKind::Char { .. }) { S_IFCHR } else { S_IFBLK };
                let mut m = InodeMeta::new_file(0, uid, gid, ty | mode);
                m.rdev = stored_rdev(*major, *minor).ok_or_else(|| {
                    fail(&format_args!("the device numbers ({major}, {minor}) do not fit the stored form (major up to 4095, minor up to 1048575)"))
                })?;
                m.mtime_sec = mtime;
                self.put(&path, &m, None).map_err(|e| failed(e.to_string(), e))?;
                self.stats.devices += 1;
            }
        }
        Ok(())
    }

    /// A new inode `m` at `path` (not the root), with the content `content`;
    /// what was at `path` goes first.
    fn put(&mut self, path: &[u8], m: &InodeMeta, content: Option<ObjectKey>) -> Result<(), TreeError> {
        let (parent, name) = self.parent_of(path)?;
        // The manifest page first: a failed put (#830) changes nothing.
        let digest = content.map(|key| self.meta.prepare_manifest(&[key])).transpose().map_err(text)?;
        self.clear(parent, name)?;
        let ino = self.meta.create_inode(m).map_err(text)?;
        self.meta.link_name(parent, name, ino).map_err(text)?;
        if let Some(digest) = digest {
            self.meta.set_manifest_digest(ino, digest).map_err(text)?;
        }
        Ok(())
    }

    /// A directory member: a directory at `path` gets the metadata and keeps
    /// its entries; anything else at `path` goes first.
    fn dir(&mut self, path: &[u8], uid: u32, gid: u32, mode: u32, mtime: i64) -> Result<(), TreeError> {
        let set = |m: &mut InodeMeta| {
            (m.mode, m.uid, m.gid) = (S_IFDIR | mode, uid, gid);
            (m.mtime_sec, m.mtime_nsec, m.ctime_sec, m.ctime_nsec) = (mtime, 0, mtime, 0);
        };
        if path.is_empty() {
            return self.meta.modify_inode(ROOT, set).map_err(text);
        }
        let (parent, name) = self.parent_of(path)?;
        if let Some(ino) = self.lookup(parent, name)? {
            if self.is_dir(ino)? {
                return self.meta.modify_inode(ino, set).map_err(text);
            }
            self.remove(parent, name, ino)?;
        }
        let mut m = InodeMeta::new_directory(0, 0, 0, 0);
        set(&mut m);
        self.meta.create_directory_name(parent, name, &m).map_err(text)?;
        Ok(())
    }

    /// A hard link at `path` to the inode at `target`, which must be in the
    /// tree and not a directory.
    fn hard_link(&mut self, path: &[u8], target: &[u8]) -> Result<(), TreeError> {
        let missing = || format!("a hard link to {}, a path that is not in the tree", shown(target));
        let first = self.resolve(target)?.ok_or_else(|| TreeError::from(missing()))?;
        if self.is_dir(first)? {
            return Err(format!("a hard link to {}, a directory", shown(target)).into());
        }
        let (parent, name) = self.parent_of(path)?;
        match self.lookup(parent, name)? {
            // The same inode: nothing to do.
            Some(ino) if ino == first => return Ok(()),
            Some(ino) => self.remove(parent, name, ino)?,
            None => {}
        }
        // Again: making the parents or clearing the name can remove the target.
        let ino = self.resolve(target)?.filter(|&i| i == first).ok_or_else(|| TreeError::from(missing()))?;
        self.meta.link_name(parent, name, ino).map_err(text)?;
        self.meta.modify_inode(ino, |m| m.nlinks += 1).map_err(text)?;
        Ok(())
    }

    /// The parent directory of `path` and the last name of it. Each parent
    /// that is not there is made (D-5: mode 0755, uid 0, gid 0, mtime 0); a
    /// parent that is not a directory is replaced by such a directory (no
    /// symlink is followed).
    fn parent_of<'p>(&mut self, path: &'p [u8]) -> Result<(InodeId, &'p [u8]), TreeError> {
        let (dirs, name) = match path.iter().rposition(|&b| b == b'/') {
            Some(i) => (&path[..i], &path[i + 1..]),
            None => (&path[..0], path),
        };
        let mut at = ROOT;
        for part in dirs.split(|&b| b == b'/').filter(|p| !p.is_empty()) {
            at = match self.lookup(at, part)? {
                Some(ino) if self.is_dir(ino)? => ino,
                Some(ino) => {
                    self.remove(at, part, ino)?;
                    self.implied_dir(at, part)?
                }
                None => self.implied_dir(at, part)?,
            };
        }
        Ok((at, name))
    }

    /// A directory `name` in `parent` that no member names (D-5).
    fn implied_dir(&mut self, parent: InodeId, name: &[u8]) -> Result<InodeId, TreeError> {
        let ino = self.meta.create_directory_name(parent, name, &InodeMeta::new_directory(0, 0, 0, IMPLIED_DIR_MODE)).map_err(text)?;
        self.stats.implied_dirs += 1;
        Ok(ino)
    }

    /// The inode at `path` (empty: the root), or `None`. A part that is not
    /// a directory ends the walk with `None` (no symlink is followed).
    fn resolve(&self, path: &[u8]) -> Result<Option<InodeId>, TreeError> {
        let mut at = ROOT;
        for part in path.split(|&b| b == b'/').filter(|p| !p.is_empty()) {
            if !self.is_dir(at)? {
                return Ok(None);
            }
            match self.lookup(at, part)? {
                Some(ino) => at = ino,
                None => return Ok(None),
            }
        }
        Ok(Some(at))
    }

    /// The inode of `name` in the directory `parent`, or `None`.
    fn lookup(&self, parent: InodeId, name: &[u8]) -> Result<Option<InodeId>, TreeError> {
        match self.meta.lookup_name(parent, name) {
            Ok(ino) => Ok(Some(ino)),
            Err(MetaError::NotFound(_)) => Ok(None),
            Err(e) => Err(text(e)),
        }
    }

    fn is_dir(&self, ino: InodeId) -> Result<bool, TreeError> {
        Ok(self.meta.get_inode(ino).map_err(text)?.mode & S_IFMT == S_IFDIR)
    }

    /// Removes the name `name` of `parent`, if it is there.
    fn clear(&mut self, parent: InodeId, name: &[u8]) -> Result<(), TreeError> {
        match self.lookup(parent, name)? {
            Some(ino) => self.remove(parent, name, ino),
            None => Ok(()),
        }
    }

    /// Removes the name `name` (inode `ino`) of `parent`: a directory with
    /// its whole subtree, else one link of the inode.
    fn remove(&mut self, parent: InodeId, name: &[u8], ino: InodeId) -> Result<(), TreeError> {
        self.meta.unlink_name(parent, name).map_err(text)?;
        if self.is_dir(ino)? {
            // The `..` of the directory was a link of the parent.
            self.meta.modify_inode(parent, |m| m.nlinks = m.nlinks.saturating_sub(1)).map_err(text)?;
            self.remove_subtree(ino)?;
        } else {
            self.drop_link(ino)?;
        }
        self.stats.replaced += 1;
        Ok(())
    }

    /// Deletes the directory `top`, whose name is gone, and all below it. An
    /// explicit stack of open directories, each with the last name it
    /// removed: no listing is held, only one path of names.
    fn remove_subtree(&mut self, top: InodeId) -> Result<(), TreeError> {
        let mut stack: Vec<(InodeId, Option<Vec<u8>>)> = vec![(top, None)];
        while let Some((dir, after)) = stack.last_mut() {
            let mut next = None;
            self.meta
                .for_each_dir_entry_after_name(*dir, after.as_deref(), &mut |name, child, _| {
                    if name == b"." || name == b".." {
                        return ControlFlow::Continue(());
                    }
                    next = Some((name.to_vec(), child));
                    ControlFlow::Break(())
                })
                .map_err(text)?;
            let dir = *dir;
            match next {
                None => {
                    stack.pop();
                    // The `.` and `..` entries go with the inode.
                    self.meta.delete_inode(dir).map_err(text)?;
                }
                Some((name, child)) => {
                    self.meta.unlink_name(dir, &name).map_err(text)?;
                    if let Some(top) = stack.last_mut() {
                        top.1 = Some(name);
                    }
                    if self.is_dir(child)? {
                        stack.push((child, None));
                    } else {
                        self.drop_link(child)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// One link less of the inode `ino`; at no link, the inode goes.
    fn drop_link(&mut self, ino: InodeId) -> Result<(), TreeError> {
        let left = self
            .meta
            .modify_inode(ino, |m| {
                m.nlinks = m.nlinks.saturating_sub(1);
                m.nlinks
            })
            .map_err(text)?;
        if left == 0 {
            self.meta.delete_inode(ino).map_err(text)?;
        }
        Ok(())
    }
}

/// The stored form of the device numbers `major` and `minor` (Q-49-2: the
/// Linux kernel `new_encode_dev` form, as [`crate::seed::stored_rdev`]), or
/// `None` when a number does not fit.
fn stored_rdev(major: u32, minor: u32) -> Option<u32> {
    if major > 0xfff || minor > 0xf_ffff {
        return None;
    }
    Some((minor & 0xff) | (major << 8) | ((minor & !0xff) << 12))
}

/// The error of a step of the tree side of an import. A metadata error
/// stays the error itself (not its text), so a busy store stays visible to
/// the exit code of the CLI (owner answer Q2 of Phase 71: 75).
type TreeError = Box<dyn std::error::Error>;

fn text(e: MetaError) -> TreeError {
    Box::new(e)
}

/// A path of the archive as text for a message: bytes that are not UTF-8
/// and control characters are escaped.
fn shown(path: &[u8]) -> String {
    crate::roots::printable(&String::from_utf8_lossy(path))
}

#[cfg(test)]
mod tests {
    use super::stored_rdev;

    /// The stored form at the edges of each field (as `tar::tree::rdev_numbers`
    /// reads it back).
    #[test]
    fn stored_rdev_round_trips() {
        for (major, minor) in [(0, 0), (1, 3), (8, 0), (0xfff, 0), (0, 0xff), (0, 0x100), (0xfff, 0xf_ffff)] {
            let rdev = stored_rdev(major, minor).unwrap();
            assert_eq!(crate::tar::tree::rdev_numbers(rdev), (major, minor));
        }
        assert_eq!(stored_rdev(0x1000, 0), None);
        assert_eq!(stored_rdev(0, 0x10_0000), None);
    }
}
