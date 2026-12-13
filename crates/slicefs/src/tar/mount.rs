//! The stored tar view as a mount (OBJ-07, plan 49-19): `slicefs mount --root
//! REF --tar` shows one read-only file, `<name>.tar`, whose bytes are the
//! tar view that the commit of REF links (D-1 of Phase 49).
//!
//! [`TarViewFs`] is the file system of that mount: a root directory (inode 1)
//! with one regular file (inode [`FILE_INO`]). A read at any offset reads the
//! chunks of the view through one [`FileReader`]; nothing reads the whole
//! view, and nothing builds a view at read time (a commit with no view is
//! refused at mount). The commit is fixed (a tag or a pin, plan 49-09), so
//! every reply has [`FIXED_TTL`] and an open keeps the page cache
//! (`FOPEN_KEEP_CACHE`): the kernel reads each page of the view once.
//!
//! The fuser callbacks are thin wrappers of plain methods ([`TarViewFs::attr`],
//! [`TarViewFs::lookup_name`], [`TarViewFs::entries`], [`TarViewFs::open_file`],
//! [`TarViewFs::read_at`]), so a test reads the file with no kernel.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chunk_store::file::FileReader;
use chunk_store::ChunkStore;
use fuser::{
    Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags, Generation, INodeNo, LockOwner, OpenFlags, ReplyAttr, ReplyData,
    ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs, Request,
};
use metadata::commit::{Commit, VIEW_TAR_V1};
use metadata::store_io::{get_object, to_id};
use slicefs_traits::key::ObjectKey;

use crate::filesystem::FIXED_TTL;

/// The inode of the root directory.
const ROOT_INO: u64 = 1;

/// The inode of the `.tar` file.
pub const FILE_INO: u64 = 2;

/// The most bytes of one read reply: the largest FUSE message of the vendored
/// fuser (16 MiB). The kernel asks for less (its `max_read`, 128 KiB to
/// 1 MiB on Linux), so this cut never makes a short read before the end of
/// the file; it only bounds the RAM of a request whose size is not real.
pub const READ_MAX: u32 = 16 << 20;

/// The longest file name (bytes) that a mount shows: `NAME_MAX` of Linux and
/// macOS.
const NAME_MAX: usize = 255;

/// The block size that `stat` and `statfs` report.
const BLOCK: u32 = 4096;

/// The name of the `.tar` file of a ref: the name of the tag (or pin) with
/// `.tar`, else the ID text of the ref with `.tar`. A name that is not a good
/// file name (a `/` in it, or more than 255 bytes with `.tar`) gives the ID
/// text too.
pub fn file_name(name: Option<&str>, id: &str) -> String {
    match name {
        Some(n) if !n.contains('/') && n.len() + 4 <= NAME_MAX => format!("{n}.tar"),
        _ => format!("{id}.tar"),
    }
}

/// One entry of a directory listing: the inode, the kind and the name.
pub type DirEntry<'a> = (u64, FileType, &'a [u8]);

/// A file system with one read-only file: the stored tar view of one commit.
pub struct TarViewFs {
    /// The file name, `<name>.tar`.
    name: Vec<u8>,
    /// The root node of the view (an SFM1 manifest).
    view_root: ObjectKey,
    /// The bytes of the view.
    size: u64,
    /// The front of the mount: the reader of the commit, with its hold.
    front: Arc<ChunkStore>,
    /// The reader of the view: it keeps a few nodes and the last chunk, so
    /// reads in order do not load them again. One at a time.
    reader: Mutex<FileReader>,
    /// The commit time: the times of the file and of the root.
    time: SystemTime,
    /// The owner and the group of the file and of the root.
    owner: (u32, u32),
    /// What the session end runs (the shutdown of the mount), once.
    on_destroy: Option<Box<dyn FnOnce() + Send + Sync>>,
}

impl std::fmt::Debug for TarViewFs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TarViewFs").field("name", &String::from_utf8_lossy(&self.name)).field("view_root", &self.view_root).field("size", &self.size).finish_non_exhaustive()
    }
}

impl TarViewFs {
    /// The file system of the tar view of the commit object `commit`, read
    /// through `front`, with the file name `name` and the owner `owner`
    /// (uid, gid). `Ok(None)` when the commit has no tar view (version 1
    /// of the view kinds); an error when the commit object or the view root
    /// does not read.
    pub fn of_commit(front: Arc<ChunkStore>, commit: &ObjectKey, name: &str, owner: (u32, u32)) -> Result<Option<TarViewFs>, String> {
        let bytes = get_object(&front, commit).map_err(|e| format!("the commit object cannot be read: {e}"))?;
        let c = Commit::decode(&bytes).map_err(|e| format!("the commit object does not decode: {e}"))?;
        let Some(view) = c.view.filter(|v| v.kind == VIEW_TAR_V1) else {
            return Ok(None);
        };
        let reader = FileReader::open(&front, to_id(&view.root)).map_err(|e| format!("the tar view of the commit cannot be read: {e}"))?;
        Ok(Some(TarViewFs {
            name: name.as_bytes().to_vec(),
            view_root: view.root,
            size: reader.len(),
            front,
            reader: Mutex::new(reader),
            time: UNIX_EPOCH + Duration::from_secs(c.time),
            owner,
            on_destroy: None,
        }))
    }

    /// Runs `f` when the FUSE session ends (`destroy`), once.
    pub fn set_on_destroy(&mut self, f: Box<dyn FnOnce() + Send + Sync>) {
        self.on_destroy = Some(f);
    }

    /// The file name, `<name>.tar`.
    pub fn file_name(&self) -> &OsStr {
        OsStr::from_bytes(&self.name)
    }

    /// The bytes of the view: the size of the file.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The root node of the view.
    pub fn view_root(&self) -> &ObjectKey {
        &self.view_root
    }

    /// The entry and attribute TTL of every reply: the commit is fixed.
    pub fn ttl(&self) -> Duration {
        FIXED_TTL
    }

    /// The attributes of the inode `ino`: the root directory (0555) or the
    /// file (0444). ENOENT for any other inode.
    pub fn attr(&self, ino: u64) -> Result<FileAttr, i32> {
        let (kind, perm, size, nlink) = match ino {
            ROOT_INO => (FileType::Directory, 0o555, 0, 2),
            FILE_INO => (FileType::RegularFile, 0o444, self.size, 1),
            _ => return Err(libc::ENOENT),
        };
        Ok(FileAttr {
            ino: INodeNo(ino),
            size,
            blocks: size.div_ceil(512),
            atime: self.time,
            mtime: self.time,
            ctime: self.time,
            crtime: self.time,
            kind,
            perm,
            nlink,
            uid: self.owner.0,
            gid: self.owner.1,
            rdev: 0,
            blksize: BLOCK,
            flags: 0,
        })
    }

    /// The entry `name` of the directory `parent`: the file, when `parent` is
    /// the root and `name` is the file name.
    pub fn lookup_name(&self, parent: u64, name: &[u8]) -> Result<FileAttr, i32> {
        match parent {
            ROOT_INO if name == self.name.as_slice() => self.attr(FILE_INO),
            ROOT_INO => Err(libc::ENOENT),
            FILE_INO => Err(libc::ENOTDIR),
            _ => Err(libc::ENOENT),
        }
    }

    /// The entries of the directory `ino`, in order: `.`, `..` and the file.
    pub fn entries(&self, ino: u64) -> Result<[DirEntry<'_>; 3], i32> {
        match ino {
            ROOT_INO => Ok([(ROOT_INO, FileType::Directory, b"."), (ROOT_INO, FileType::Directory, b".."), (FILE_INO, FileType::RegularFile, &self.name)]),
            FILE_INO => Err(libc::ENOTDIR),
            _ => Err(libc::ENOENT),
        }
    }

    /// The open of the inode `ino` with the open flags `flags`: the file, for
    /// reading only (a write access mode or `O_TRUNC` is EROFS). The kernel
    /// keeps the pages of the file over opens (`FOPEN_KEEP_CACHE`).
    pub fn open_file(&self, ino: u64, flags: i32) -> Result<FopenFlags, i32> {
        match ino {
            FILE_INO if flags & libc::O_ACCMODE != libc::O_RDONLY || flags & libc::O_TRUNC != 0 => Err(libc::EROFS),
            FILE_INO => Ok(FopenFlags::FOPEN_KEEP_CACHE),
            ROOT_INO => Err(libc::EISDIR),
            _ => Err(libc::ENOENT),
        }
    }

    /// The open of the directory `ino`: the kernel keeps its listing.
    pub fn open_dir(&self, ino: u64) -> Result<FopenFlags, i32> {
        match ino {
            ROOT_INO => Ok(FopenFlags::FOPEN_KEEP_CACHE | FopenFlags::FOPEN_CACHE_DIR),
            FILE_INO => Err(libc::ENOTDIR),
            _ => Err(libc::ENOENT),
        }
    }

    /// Up to `size` bytes of the file from `offset`: fewer only at the end of
    /// the view, none past it. `size` is cut to [`READ_MAX`]. EIO when the
    /// view does not read (its error goes to stderr).
    pub fn read_at(&self, ino: u64, offset: u64, size: u32) -> Result<Vec<u8>, i32> {
        match ino {
            FILE_INO => {}
            ROOT_INO => return Err(libc::EISDIR),
            _ => return Err(libc::ENOENT),
        }
        if offset >= self.size {
            return Ok(Vec::new());
        }
        let want = usize::try_from(u64::from(size.min(READ_MAX)).min(self.size - offset)).map_err(|_| libc::EINVAL)?;
        let mut reader = self.reader.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        reader.read(&self.front, offset, want).map_err(|e| {
            eprintln!("[{}][tar] read at {offset}, {want} bytes: {e}", crate::util::ts());
            libc::EIO
        })
    }
}

impl Filesystem for TarViewFs {
    fn destroy(&mut self) {
        if let Some(f) = self.on_destroy.take() {
            f();
        }
    }

    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        match self.lookup_name(parent.0, name.as_bytes()) {
            Ok(attr) => reply.entry(&FIXED_TTL, &attr, Generation(0)),
            Err(e) => reply.error(Errno::from_i32(e)),
        }
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        match self.attr(ino.0) {
            Ok(attr) => reply.attr(&FIXED_TTL, &attr),
            Err(e) => reply.error(Errno::from_i32(e)),
        }
    }

    fn open(&self, _req: &Request, ino: INodeNo, flags: OpenFlags, _kill_suid_gid: bool, reply: ReplyOpen) {
        match self.open_file(ino.0, flags.0) {
            Ok(fl) => reply.opened(FileHandle(0), fl),
            Err(e) => reply.error(Errno::from_i32(e)),
        }
    }

    fn read(&self, _req: &Request, ino: INodeNo, _fh: FileHandle, offset: u64, size: u32, _flags: OpenFlags, _lock_owner: Option<LockOwner>, reply: ReplyData) {
        match self.read_at(ino.0, offset, size) {
            Ok(data) => reply.data(&data),
            Err(e) => reply.error(Errno::from_i32(e)),
        }
    }

    fn release(&self, _req: &Request, _ino: INodeNo, _fh: FileHandle, _flags: OpenFlags, _lock_owner: Option<LockOwner>, _flush: bool, reply: ReplyEmpty) {
        reply.ok();
    }

    fn opendir(&self, _req: &Request, ino: INodeNo, _flags: OpenFlags, reply: ReplyOpen) {
        match self.open_dir(ino.0) {
            Ok(fl) => reply.opened(FileHandle(0), fl),
            Err(e) => reply.error(Errno::from_i32(e)),
        }
    }

    fn readdir(&self, _req: &Request, ino: INodeNo, _fh: FileHandle, offset: u64, mut reply: ReplyDirectory) {
        let entries = match self.entries(ino.0) {
            Ok(entries) => entries,
            Err(e) => return reply.error(Errno::from_i32(e)),
        };
        // The offset of an entry is its index + 1: the next readdir starts
        // after it.
        for (i, (child, kind, name)) in entries.iter().enumerate().skip(usize::try_from(offset).unwrap_or(usize::MAX)) {
            if reply.add(INodeNo(*child), i as u64 + 1, *kind, OsStr::from_bytes(name)) {
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(&self, _req: &Request, _ino: INodeNo, _fh: FileHandle, _flags: OpenFlags, reply: ReplyEmpty) {
        reply.ok();
    }

    fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
        let blocks = self.size.div_ceil(u64::from(BLOCK));
        reply.statfs(blocks, 0, 0, 2, 0, BLOCK, NAME_MAX as u32, BLOCK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_name_is_the_ref_name_else_the_id() {
        assert_eq!(file_name(Some("rel"), "ID"), "rel.tar");
        assert_eq!(file_name(Some("."), "ID"), "..tar");
        assert_eq!(file_name(None, "0190-x"), "0190-x.tar");
        assert_eq!(file_name(Some("a/b"), "ID"), "ID.tar");
        assert_eq!(file_name(Some(&"n".repeat(251)), "ID"), format!("{}.tar", "n".repeat(251)));
        assert_eq!(file_name(Some(&"n".repeat(252)), "ID"), "ID.tar");
    }
}
