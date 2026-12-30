//! Files, syncs and temporary files.

use lab_facade::{ErrorKind, Meter, StoreError, Version};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

/// The counter of the syncs that really went to the file system. A put or a
/// swap syncs its file, and some removals sync a directory, so it is higher
/// than `syncs`, which counts only the sync calls of the spaces.
pub const FS_SYNCS: &str = "fs_syncs";

/// The bytes of a version.
pub(crate) const VERSION: usize = 24;

/// The size of the buffer of a copy.
pub(crate) const COPY: usize = 256 << 10;

/// An I/O error as an error of the lab.
pub(crate) fn io_err(op: &'static str) -> impl Fn(io::Error) -> StoreError {
    move |e| {
        let kind = match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => ErrorKind::NoSpace,
            _ => ErrorKind::Io,
        };
        StoreError::with(kind, op, e)
    }
}

pub(crate) fn missing(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

/// What all spaces of a directory share.
pub(crate) struct Disk {
    /// The directory of the temporary files.
    tmp: PathBuf,
    /// Random for each open, so no version and no name comes again.
    nonce: [u8; 16],
    next: AtomicU64,
    /// False: no sync at all.
    pub sync: bool,
    /// A sync failed whose changes are visible.
    pub poisoned: AtomicBool,
    /// Tests: let this many syncs work, then fail that many.
    #[cfg(test)]
    pub fail: Mutex<(u32, u32)>,
}

impl Disk {
    /// Empties the directory of the temporary files.
    pub fn new(tmp: PathBuf, sync: bool) -> io::Result<Self> {
        for e in fs::read_dir(&tmp)? {
            fs::remove_file(e?.path())?;
        }
        let mut nonce = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut nonce)?;
        Ok(Disk {
            tmp,
            nonce,
            next: AtomicU64::new(0),
            sync,
            poisoned: AtomicBool::new(false),
            #[cfg(test)]
            fail: Mutex::new(crate::tests::FAIL_OPEN.get()),
        })
    }

    /// A version that was never given before.
    pub fn version(&self) -> [u8; VERSION] {
        let mut v = [0; VERSION];
        v[..16].copy_from_slice(&self.nonce);
        v[16..].copy_from_slice(&self.next.fetch_add(1, Ordering::Relaxed).to_be_bytes());
        v
    }
}

/// The disk and the counters of one handle.
#[derive(Clone, Copy)]
pub(crate) struct Cx<'a> {
    pub disk: &'a Disk,
    pub meter: &'a Meter,
}

impl Cx<'_> {
    /// Syncs a file or a directory. On macOS this also empties the cache of
    /// the drive (`F_FULLFSYNC`).
    pub fn flush(&self, f: &File) -> io::Result<()> {
        self.meter.add(FS_SYNCS, 1);
        #[cfg(test)]
        {
            let mut fail = self.disk.fail.lock().unwrap();
            match &mut *fail {
                (0, 0) => {}
                (0, n) => {
                    *n -= 1;
                    return Err(io::Error::other("the test says no"));
                }
                (skip, _) => *skip -= 1,
            }
        }
        if self.disk.sync { f.sync_all() } else { Ok(()) }
    }

    /// A new temporary file.
    pub fn temp(&self) -> io::Result<Temp> {
        let n = self.disk.next.fetch_add(1, Ordering::Relaxed);
        let path = self.disk.tmp.join(format!("{n}"));
        let file = open_rw(&path, true)?;
        Ok(Temp {
            path,
            file,
            drop_it: true,
        })
    }

    /// Writes a file with a temporary file and a rename. The bytes are synced
    /// before the rename; the name is not.
    pub fn replace(&self, to: &Path, parts: &[&[u8]]) -> io::Result<()> {
        let t = self.temp()?;
        t.write(parts)?;
        self.flush(&t.file)?;
        t.rename(to)
    }
}

/// A temporary file. It goes away when it gets no name.
pub(crate) struct Temp {
    path: PathBuf,
    pub file: File,
    drop_it: bool,
}

impl Temp {
    /// Writes the parts, one after the other, from the start.
    pub fn write(&self, parts: &[&[u8]]) -> io::Result<()> {
        let mut at = 0;
        for p in parts {
            self.file.write_all_at(p, at)?;
            at += p.len() as u64;
        }
        Ok(())
    }

    pub fn rename(mut self, to: &Path) -> io::Result<()> {
        fs::rename(&self.path, to)?;
        self.drop_it = false;
        Ok(())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if self.drop_it {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// An open file or directory whose failed sync is never forgotten.
pub(crate) struct Synced {
    pub file: File,
    /// Writes hold it shared. A cut and a punch hold it alone.
    pub shape: RwLock<()>,
    /// There are writes with no sync after them.
    pub dirty: AtomicBool,
    failed: Mutex<bool>,
}

impl Synced {
    pub fn new(file: File) -> Self {
        Synced {
            file,
            shape: RwLock::new(()),
            dirty: AtomicBool::new(false),
            failed: Mutex::new(false),
        }
    }

    pub fn dir(path: &Path) -> io::Result<Self> {
        File::open(path).map(Self::new)
    }

    /// Syncs. The kernel tells of a failure only once, so one sync runs at a
    /// time, and after a failure each later one fails.
    pub fn sync(&self, cx: Cx<'_>) -> io::Result<()> {
        let mut failed = self.failed.lock().unwrap();
        if *failed {
            return Err(io::Error::other("an earlier sync failed"));
        }
        self.dirty.store(false, Ordering::SeqCst);
        let done = cx.flush(&self.file);
        if done.is_err() {
            *failed = true;
            self.dirty.store(true, Ordering::SeqCst);
            cx.disk.poisoned.store(true, Ordering::SeqCst);
        }
        done
    }
}

pub(crate) fn open_rw(path: &Path, new: bool) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(new)
        .open(path)
}

/// Makes a directory and those above it. Syncs new names only in real-sync mode.
pub(crate) fn make_dir(path: &Path, sync: bool) -> io::Result<()> {
    make_dir_with(path, sync, &mut |above| File::open(above)?.sync_all())
}

fn make_dir_with(
    path: &Path,
    sync: bool,
    flush_parent: &mut impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    let above = match path.parent() {
        Some(p) if p != Path::new("") => p,
        _ => Path::new("."),
    };
    make_dir_with(above, sync, flush_parent)?;
    match fs::create_dir(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => {}
        r => r?,
    }
    if sync { flush_parent(above) } else { Ok(()) }
}

/// Reads until the buffer is full or the file ends.
pub(crate) fn read_full(f: &File, mut off: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read_at(&mut buf[n..], off) {
            Ok(0) => break,
            Ok(k) => {
                n += k;
                off += k as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Copies a range with a small buffer.
pub(crate) fn copy(from: &File, off: u64, to: &File, at: u64, len: u64) -> io::Result<()> {
    let mut buf = vec![0; len.min(COPY as u64) as usize];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(buf.len() as u64) as usize;
        from.read_exact_at(&mut buf[..n], off + done)?;
        to.write_all_at(&buf[..n], at + done)?;
        done += n as u64;
    }
    Ok(())
}

/// Bytes as a version.
pub(crate) fn version(v: &[u8; VERSION]) -> Version {
    Version(v.to_vec())
}

/// The first bytes of a BLAKE3 digest over the parts.
pub(crate) fn check_sum(parts: &[&[u8]]) -> [u8; 8] {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(p);
    }
    let mut out = [0; 8];
    out.copy_from_slice(&h.finalize().as_bytes()[..8]);
    out
}

/// Frees whole blocks of a file.
#[cfg(target_os = "macos")]
pub(crate) fn punch_hole(f: &File, off: u64, len: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let arg = libc::fpunchhole_t {
        fp_flags: 0,
        reserved: 0,
        fp_offset: off as libc::off_t,
        fp_length: len as libc::off_t,
    };
    // SAFETY: the descriptor is open and the argument is a valid struct.
    match unsafe { libc::fcntl(f.as_raw_fd(), libc::F_PUNCHHOLE, &arg) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Frees whole blocks of a file.
#[cfg(target_os = "linux")]
pub(crate) fn punch_hole(f: &File, off: u64, len: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let mode = libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE;
    let (off, len) = (off as libc::off_t, len as libc::off_t);
    // SAFETY: the descriptor is open.
    match unsafe { libc::fallocate(f.as_raw_fd(), mode, off, len) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod directory_tests {
    use super::*;

    #[test]
    fn new_directory_names_are_flushed_in_parent_first_order() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("parent");
        let child = parent.join("child");
        let mut flushed = Vec::new();
        make_dir_with(&child, true, &mut |path| {
            flushed.push(path.to_path_buf());
            Ok(())
        })
        .unwrap();
        assert!(child.is_dir());
        assert_eq!(flushed, [root.path().to_path_buf(), parent]);
        make_dir_with(&child, true, &mut |_| panic!("existing directories need no creation flush"))
            .unwrap();
    }

    #[test]
    fn no_sync_directory_creation_never_flushes_a_parent() {
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("parent").join("child");
        make_dir_with(&child, false, &mut |_| panic!("no-sync mode flushed a parent"))
            .unwrap();
        assert!(child.is_dir());
    }
}
