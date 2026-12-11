//! A `crash_load` operation as calls of the request handlers on a file
//! system, as a FUSE request would make them (no mount).

use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers::{self as h, CreateResult, EmptyResult, EntryResult, OpenResult, WriteResult};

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

/// Run `op` on `fs`. `Err` is the errno of the first call that failed. Only
/// the kinds of operation that the rounds use now are here.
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
            match h::handle_create(fs, dir, name, 0o100_644, 0o022, UID, GID, libc::O_RDWR) {
                CreateResult::Ok(ino, fh, _) => empty(h::handle_release(fs, ino, fh)),
                CreateResult::Error(e) => Err(e),
            }
        }
        Op::Write { path, off, len, tag } => {
            let ino = ino_of(fs, path)?;
            let fh = open(fs, ino, libc::O_WRONLY)?;
            let mut buf = vec![0u8; *len as usize];
            fill(*tag, *off, &mut buf);
            let wrote = match h::handle_write(fs, fh, *off, &buf) {
                WriteResult::Ok(n) if n as u64 == *len => Ok(()),
                WriteResult::Ok(_) => Err(libc::EIO),
                WriteResult::Error(e) => Err(e),
            };
            let released = empty(h::handle_release(fs, ino, fh));
            wrote.and(released)
        }
        Op::Fsync(p) => {
            let ino = ino_of(fs, p)?;
            let fh = open(fs, ino, libc::O_RDONLY)?;
            let synced = empty(h::handle_fsync(fs, ino, fh));
            let released = empty(h::handle_release(fs, ino, fh));
            synced.and(released)
        }
        other => panic!("exec_fs: the operation {} is not in this suite yet", other.text()),
    }
}
