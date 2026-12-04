//! Scratch files of this host. A file has no name in the directory after it is
//! open, so nothing stays when the process ends.

use crate::error::io_err;
use crate::{ErrorKind, Result, Scratch, StoreError};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Makes file names that differ inside a process.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A new file with no name.
pub(crate) fn unnamed(dir: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".scratch-{}-{n}", std::process::id()));
        let mut how = File::options();
        match how.read(true).write(true).create_new(true).open(&path) {
            // A killed process with the same number left it.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
            Ok(file) => {
                fs::remove_file(path)?;
                return Ok(file);
            }
        }
    }
}

/// Scratch files with no name.
pub struct TempScratch {
    dir: PathBuf,
    files: Mutex<HashMap<String, Arc<File>>>,
}

impl TempScratch {
    /// Files on the disk of a directory.
    pub fn new(dir: &Path) -> Self {
        TempScratch {
            dir: dir.to_path_buf(),
            files: Mutex::default(),
        }
    }

    fn file(&self, op: &'static str, name: &str) -> Result<Arc<File>> {
        let files = self.files.lock().unwrap();
        let f = files.get(name).cloned();
        f.ok_or_else(|| StoreError::new(ErrorKind::NotFound, op))
    }
}

impl Scratch for TempScratch {
    fn create(&self, name: &str) -> Result<()> {
        let op = "scratch.create";
        let mut files = self.files.lock().unwrap();
        if files.contains_key(name) {
            return Err(StoreError::new(ErrorKind::AlreadyExists, op));
        }
        let file = unnamed(&self.dir).map_err(io_err(op))?;
        files.insert(name.to_string(), Arc::new(file));
        Ok(())
    }

    fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        let op = "scratch.write";
        let file = self.file(op, name)?;
        file.write_all_at(data, off).map_err(io_err(op))
    }

    fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()> {
        let op = "scratch.read";
        let file = self.file(op, name)?;
        file.read_exact_at(buf, off).map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => StoreError::with(ErrorKind::Corrupt, op, e),
            _ => io_err(op)(e),
        })
    }

    fn remove(&self, name: &str) -> Result<()> {
        self.files.lock().unwrap().remove(name);
        Ok(())
    }
}
