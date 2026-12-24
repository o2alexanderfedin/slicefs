//! A `crash_load` operation as calls of the request handlers on a file
//! system, as a FUSE request would make them (no mount).

use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers::{self as h, AttrResult, CreateResult, EmptyResult, EntryResult, OpenResult, WriteResult};

use crate::content::fill;
use crate::model::{parent, Op};

const UID: u32 = 501;
const GID: u32 = 20;

/// The inode of `path` (relative to the root; "" is the root).
fn ino_of(fs: &SliceFsFilesystem, path: &str) -> Result<u64, i32> {
    let mut ino = 1;
    for part in path.split('/').filter(|p| !p.is_empty()) {
        ino = fs.test_lookup(ino, part)?.0;
    }
    Ok(ino)
}

/// The parent inode and the last part of `path`.
fn parent_of<'a>(fs: &SliceFsFilesystem, path: &'a str) -> Result<(u64, &'a str), i32> {
    let name = path.rsplit('/').next().unwrap_or(path);
    Ok((ino_of(fs, parent(path))?, name))
}

fn empty(r: EmptyResult) -> Result<(), i32> {
    match r {
        EmptyResult::Ok => Ok(()),
        EmptyResult::Error(e) => Err(e),
    }
}

fn open(fs: &SliceFsFilesystem, ino: u64, flags: i32) -> Result<u64, i32> {
    match h::handle_open(fs, ino, flags) {
        OpenResult::Ok(fh, _) => Ok(fh),
        OpenResult::Error(e) => Err(e),
    }
}

/// Write `len` bytes of `tag` at `off` of `path` on a handle opened with
/// `flags`, then release the handle.
fn write(fs: &SliceFsFilesystem, path: &str, off: u64, len: u64, tag: u64, flags: i32) -> Result<(), i32> {
    let ino = ino_of(fs, path)?;
    let fh = open(fs, ino, flags)?;
    let mut buf = vec![0u8; len as usize];
    fill(tag, off, &mut buf);
    let wrote = match h::handle_write_flags(fs, fh, off, &buf, flags & libc::O_APPEND) {
        WriteResult::Ok(n) if u64::from(n) == len => Ok(()),
        WriteResult::Ok(_) => Err(libc::EIO),
        WriteResult::Error(e) => Err(e),
    };
    let released = empty(h::handle_release(fs, ino, fh));
    wrote.and(released)
}

/// Run `op` on `fs`. `Err` is the errno of the first call that failed.
pub fn exec_fs(fs: &SliceFsFilesystem, op: &Op) -> Result<(), i32> {
    match op {
        Op::Mkdir(p) => {
            let (dir, name) = parent_of(fs, p)?;
            match h::handle_mkdir(fs, dir, name, 0o040_755, 0o022, UID, GID) {
                EntryResult::Ok(..) => Ok(()),
                EntryResult::Error(e) => Err(e),
            }
        }
        Op::Create(p) => {
            let (dir, name) = parent_of(fs, p)?;
            match h::handle_create(fs, dir, name, 0o100_644, 0o022, (UID, GID), libc::O_RDWR) {
                CreateResult::Ok(ino, fh, _) => empty(h::handle_release(fs, ino, fh)),
                CreateResult::Error(e) => Err(e),
            }
        }
        Op::Write { path, off, len, tag } => write(fs, path, *off, *len, *tag, libc::O_WRONLY),
        // An append goes to the end of the file; the model has that end in `off`.
        Op::Append { path, off, len, tag } => write(fs, path, *off, *len, *tag, libc::O_WRONLY | libc::O_APPEND),
        Op::Truncate { path, size } => match h::handle_setattr(fs, ino_of(fs, path)?, None, (None, None), Some(*size), None, (None, None)) {
            AttrResult::Ok(_) => Ok(()),
            AttrResult::Error(e) => Err(e),
        },
        // A rename onto a file that exists replaces it (flags 0).
        Op::Rename { from, to } => {
            let (dir, name) = parent_of(fs, from)?;
            let (new_dir, new_name) = parent_of(fs, to)?;
            empty(h::handle_rename(fs, dir, name, new_dir, new_name, 0))
        }
        Op::Unlink(p) => {
            let (dir, name) = parent_of(fs, p)?;
            empty(h::handle_unlink(fs, dir, name))
        }
        Op::Rmdir(p) => {
            let (dir, name) = parent_of(fs, p)?;
            empty(h::handle_rmdir(fs, dir, name))
        }
        Op::Fsync(p) => {
            let ino = ino_of(fs, p)?;
            let fh = open(fs, ino, libc::O_RDONLY)?;
            let synced = empty(h::handle_fsync(fs, ino, fh));
            let released = empty(h::handle_release(fs, ino, fh));
            synced.and(released)
        }
        // The sync of a folder makes the whole write log durable: the path
        // ("." is the root) does not change the call.
        Op::Fsyncdir(_) => empty(h::handle_fsyncdir(fs)),
    }
}
