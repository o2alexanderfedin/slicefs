//! The load: a seeded generator of operations that are valid in the model,
//! the one syscall of each operation, and the run loop with its journal.

use crate::content::{fill, splitmix, Rng};
use crate::journal::Writer;
use crate::model::{Model, Op};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

/// After this many operations with no fsync or fsyncdir, the next one is an fsync.
pub const SYNC_EVERY: u32 = 20;

pub struct Gen {
    rng: Rng,
    since_sync: u32,
}

impl Gen {
    /// The generator of process `proc` of a round with seed `seed`.
    pub fn new(seed: u64, proc: u32) -> Self {
        Gen { rng: Rng::new(splitmix(seed ^ splitmix(u64::from(proc) + 1))), since_sync: 0 }
    }

    fn pick<'a>(&mut self, v: &[&'a String]) -> Option<&'a String> {
        if v.is_empty() { None } else { Some(v[self.rng.below(v.len() as u64) as usize]) }
    }

    /// The next operation; it is valid in `m`.
    pub fn next_op(&mut self, m: &Model) -> Op {
        let files: Vec<&String> = m.files.keys().collect();
        let op = if self.since_sync >= SYNC_EVERY {
            match self.pick(&files) {
                Some(p) => Op::Fsync(p.clone()),
                None => Op::Fsyncdir(".".into()),
            }
        } else {
            // The tracer draws only create, small writes and fsync.
            match (self.rng.below(3), self.pick(&files)) {
                (0, _) | (_, None) => Op::Create(format!("f{}", m.next_id)),
                (1, Some(p)) => {
                    let size = m.files[p].size;
                    let len = self.rng.range(1, 4096);
                    Op::Write { path: p.clone(), off: self.rng.below(size + 1), len, tag: self.rng.next() }
                }
                (_, Some(p)) => Op::Fsync(p.clone()),
            }
        };
        if op.is_sync() { self.since_sync = 0 } else { self.since_sync += 1 }
        op
    }
}

/// Runs the one syscall that changes the tree (or the one sync) of `op`.
pub fn exec(root: &Path, op: &Op) -> io::Result<()> {
    let at = |p: &str| if p == "." { root.to_path_buf() } else { root.join(p) };
    match op {
        Op::Create(p) => {
            OpenOptions::new().write(true).create_new(true).mode(0o644).open(at(p))?;
        }
        Op::Write { path, off, len, tag } | Op::Append { path, off, len, tag } => {
            let f = OpenOptions::new().write(true).open(at(path))?;
            let mut buf = vec![0u8; *len as usize];
            fill(*tag, *off, &mut buf);
            f.write_all_at(&buf, *off)?;
        }
        Op::Truncate { path, size } => OpenOptions::new().write(true).open(at(path))?.set_len(*size)?,
        Op::Rename { from, to } => std::fs::rename(at(from), at(to))?,
        Op::Unlink(p) => std::fs::remove_file(at(p))?,
        Op::Mkdir(p) => std::fs::create_dir(at(p))?,
        Op::Rmdir(p) => std::fs::remove_dir(at(p))?,
        Op::Fsync(p) | Op::Fsyncdir(p) => File::open(at(p))?.sync_all()?,
    }
    Ok(())
}

/// A token bucket of bytes: starts full with `cap` bytes, refills at `rate`
/// bytes per second.
pub struct Bucket {
    tokens: f64,
    cap: f64,
    rate: f64,
    last: Instant,
}

impl Bucket {
    pub fn new(rate_kib: u64) -> Self {
        let cap = 8.0 * 1024.0 * 1024.0;
        Bucket { tokens: cap, cap, rate: rate_kib as f64 * 1024.0, last: Instant::now() }
    }

    fn refill(&mut self) {
        let now = Instant::now();
        self.tokens = (self.tokens + now.duration_since(self.last).as_secs_f64() * self.rate).min(self.cap);
        self.last = now;
    }

    /// Waits until `n` bytes are in the bucket, then takes them.
    pub fn take(&mut self, n: u64) {
        let n = (n as f64).min(self.cap);
        self.refill();
        if self.tokens < n && self.rate > 0.0 {
            std::thread::sleep(Duration::from_secs_f64((n - self.tokens) / self.rate));
            self.refill();
        }
        self.tokens = (self.tokens - n).max(0.0);
    }
}

pub struct RunArgs<'a> {
    pub root: &'a Path,
    pub proc: u32,
    pub seed: u64,
    pub journal: &'a Path,
    pub model: Model,
    pub model_hash: String,
    pub rate_kib: u64,
    pub stop_file: Option<&'a Path>,
}

/// The run loop. Exit status: 0 at the stop file, 3 when an operation
/// failed, 2 on an error of the journal or of the model.
pub fn run(a: RunArgs) -> u8 {
    let mut model = a.model;
    let mut j = match Writer::create(a.journal, a.proc, a.seed, &a.model_hash) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crash_load run: journal {}: {e}", a.journal.display());
            return 2;
        }
    };
    let mut g = Gen::new(a.seed, a.proc);
    let mut bucket = Bucket::new(a.rate_kib);
    let mut k = 0u64;
    loop {
        if a.stop_file.is_some_and(Path::exists) {
            return 0;
        }
        let op = g.next_op(&model);
        if let Op::Write { len, .. } | Op::Append { len, .. } = op {
            bucket.take(len);
        }
        k += 1;
        if let Err(e) = j.start(k, &op) {
            eprintln!("crash_load run: journal: {e}");
            return 2;
        }
        match exec(a.root, &op) {
            Ok(()) => {
                let r = j.done(k).and_then(|()| if op.is_sync() { j.fsynced(k) } else { Ok(()) });
                if let Err(e) = r {
                    eprintln!("crash_load run: journal: {e}");
                    return 2;
                }
                if let Err(e) = model.apply(&op) {
                    eprintln!("crash_load run: operation {k} does not apply to the model: {e}");
                    return 2;
                }
            }
            Err(e) => {
                let errno = e.raw_os_error().unwrap_or(-1);
                eprintln!("crash_load run: p{} operation {k} ({}) failed: {e}", a.proc, op.text());
                if let Err(e) = j.failed(k, errno) {
                    eprintln!("crash_load run: journal: {e}");
                }
                return 3;
            }
        }
    }
}
