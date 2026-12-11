//! The load: a seeded generator of operations that are valid in the model,
//! the one syscall of each operation, and the run loop with its journal.

use crate::content::{fill, pool_tag, splitmix, Rng, POOL};
use crate::journal::Writer;
use crate::model::{depth, Model, Op, MAX_DIR_DEPTH};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

/// After this many operations with no fsync or fsyncdir, the next one is an fsync.
pub const SYNC_EVERY: u32 = 20;
/// The caps of one process.
pub const MAX_FILES: usize = 40;
pub const MAX_DIRS: usize = 8;
pub const MAX_BYTES: u64 = 24 << 20;
/// The largest file.
pub const MAX_FILE: u64 = 8 << 20;

#[derive(Clone, Copy, Debug)]
enum Kind {
    Create,
    Write,
    Append,
    Truncate,
    Rename,
    Unlink,
    Mkdir,
    Rmdir,
    Fsync,
    Fsyncdir,
}

/// The draw weights.
const WEIGHTS: [(Kind, u64); 10] = [
    (Kind::Create, 12),
    (Kind::Write, 22),
    (Kind::Append, 14),
    (Kind::Truncate, 8),
    (Kind::Rename, 10),
    (Kind::Unlink, 8),
    (Kind::Mkdir, 4),
    (Kind::Rmdir, 3),
    (Kind::Fsync, 15),
    (Kind::Fsyncdir, 4),
];

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

pub struct Gen {
    rng: Rng,
    since_sync: u32,
}

impl Gen {
    /// The generator of process `proc` of a round with seed `seed`.
    pub fn new(seed: u64, proc: u32) -> Self {
        Gen { rng: Rng::new(splitmix(seed ^ splitmix(u64::from(proc) + 1))), since_sync: 0 }
    }

    fn pick<T: Clone>(&mut self, v: &[T]) -> Option<T> {
        if v.is_empty() { None } else { Some(v[self.rng.below(v.len() as u64) as usize].clone()) }
    }

    /// The next operation; it is valid in `m`.
    pub fn next_op(&mut self, m: &Model) -> Op {
        let op = if self.since_sync >= SYNC_EVERY { self.forced_sync(m) } else { self.draw(m) };
        if op.is_sync() { self.since_sync = 0 } else { self.since_sync += 1 }
        op
    }

    fn forced_sync(&mut self, m: &Model) -> Op {
        let files: Vec<String> = m.files.keys().cloned().collect();
        match self.pick(&files) {
            Some(p) => Op::Fsync(p),
            None => Op::Fsyncdir(".".into()),
        }
    }

    /// Draws a kind by weight; a kind with no valid operation is dropped and
    /// the draw runs again. `fsyncdir .` is always valid.
    fn draw(&mut self, m: &Model) -> Op {
        let mut kinds = WEIGHTS.to_vec();
        loop {
            let total: u64 = kinds.iter().map(|k| k.1).sum();
            if total == 0 {
                return Op::Fsyncdir(".".into());
            }
            let mut x = self.rng.below(total);
            let i = kinds.iter().position(|k| if x < k.1 { true } else { x -= k.1; false }).expect("x is below the total");
            if let Some(op) = self.build(kinds[i].0, m) {
                return op;
            }
            kinds.remove(i);
        }
    }

    /// A write length: 60 % 1 B to 8 KiB, 30 % to 256 KiB, 10 % to 4 MiB.
    fn len(&mut self) -> u64 {
        match self.rng.below(100) {
            0..60 => self.rng.range(1, 8 << 10),
            60..90 => self.rng.range((8 << 10) + 1, 256 << 10),
            _ => self.rng.range((256 << 10) + 1, 4 << 20),
        }
    }

    /// A tag: 30 % from the shared pool, else a new one.
    fn tag(&mut self) -> u64 {
        if self.rng.below(100) < 30 { pool_tag(self.rng.below(POOL)) } else { self.rng.next() }
    }

    fn build(&mut self, kind: Kind, m: &Model) -> Option<Op> {
        let files: Vec<String> = m.files.keys().cloned().collect();
        let total: u64 = m.files.values().map(|f| f.size).sum();
        // The end that a file may grow to under the caps.
        let max_end = |size: u64| MAX_FILE.min(size + MAX_BYTES.saturating_sub(total));
        let mut file_parents = vec![String::new()];
        file_parents.extend(m.dirs.iter().cloned());
        match kind {
            Kind::Create => {
                if m.files.len() >= MAX_FILES {
                    return None;
                }
                let d = self.pick(&file_parents)?;
                Some(Op::Create(join(&d, &format!("f{}", m.next_id))))
            }
            Kind::Write => {
                let path = self.pick(&files)?;
                let size = m.files[&path].size;
                let off = self.rng.below(size);
                let len = self.len().min(max_end(size).saturating_sub(off));
                (len > 0).then(|| Op::Write { path, off, len, tag: self.tag() })
            }
            Kind::Append => {
                let path = self.pick(&files)?;
                let size = m.files[&path].size;
                let len = self.len().min(max_end(size).saturating_sub(size));
                (len > 0).then(|| Op::Append { path, off: size, len, tag: self.tag() })
            }
            Kind::Truncate => {
                let path = self.pick(&files)?;
                let size = m.files[&path].size;
                let top = max_end(size).min(size + (4 << 20));
                let new = if size > 0 && (self.rng.below(2) == 0 || top <= size) {
                    self.rng.below(size)
                } else if top > size {
                    self.rng.range(size + 1, top)
                } else {
                    return None;
                };
                Some(Op::Truncate { path, size: new })
            }
            Kind::Rename => {
                let dirs: Vec<String> = m.dirs.iter().cloned().collect();
                let n = (files.len() + dirs.len()) as u64;
                if n == 0 {
                    return None;
                }
                let i = self.rng.below(n) as usize;
                if i < files.len() {
                    let from = files[i].clone();
                    let others: Vec<String> = files.iter().filter(|f| **f != from).cloned().collect();
                    if !others.is_empty() && self.rng.below(10) < 3 {
                        let to = self.pick(&others)?;
                        return Some(Op::Rename { from, to });
                    }
                    let d = self.pick(&file_parents)?;
                    Some(Op::Rename { from, to: join(&d, &format!("f{}", m.next_id)) })
                } else {
                    let from = dirs[i - files.len()].clone();
                    let pre = format!("{from}/");
                    // Folders keep at most MAX_DIR_DEPTH parts.
                    let height = if m.dirs.iter().any(|d| d.starts_with(&pre)) { 2 } else { 1 };
                    let mut parents: Vec<String> = Vec::new();
                    if height <= MAX_DIR_DEPTH {
                        parents.push(String::new());
                    }
                    parents.extend(m.dirs.iter().filter(|d| **d != from && !d.starts_with(&pre) && depth(d) + height <= MAX_DIR_DEPTH).cloned());
                    let d = self.pick(&parents)?;
                    Some(Op::Rename { from, to: join(&d, &format!("d{}", m.next_id)) })
                }
            }
            Kind::Unlink => Some(Op::Unlink(self.pick(&files)?)),
            Kind::Mkdir => {
                if m.dirs.len() >= MAX_DIRS {
                    return None;
                }
                let mut parents = vec![String::new()];
                parents.extend(m.dirs.iter().filter(|d| depth(d) < MAX_DIR_DEPTH).cloned());
                let d = self.pick(&parents)?;
                Some(Op::Mkdir(join(&d, &format!("d{}", m.next_id))))
            }
            Kind::Rmdir => {
                let empty: Vec<String> = m.dirs.iter().filter(|d| !m.has_children(d)).cloned().collect();
                Some(Op::Rmdir(self.pick(&empty)?))
            }
            Kind::Fsync => Some(Op::Fsync(self.pick(&files)?)),
            Kind::Fsyncdir => {
                let mut v = vec![".".to_string()];
                v.extend(m.dirs.iter().cloned());
                Some(Op::Fsyncdir(self.pick(&v)?))
            }
        }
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

    fn refill(&mut self, now: Instant) {
        self.tokens = (self.tokens + now.duration_since(self.last).as_secs_f64() * self.rate).min(self.cap);
        self.last = now;
    }

    /// Refills the bucket at `now` and gives the time until `n` bytes are in
    /// it (zero if they are, or if the rate is zero).
    fn wait_for(&mut self, n: u64, now: Instant) -> Duration {
        let n = (n as f64).min(self.cap);
        self.refill(now);
        if self.tokens < n && self.rate > 0.0 {
            Duration::from_secs_f64((n - self.tokens) / self.rate)
        } else {
            Duration::ZERO
        }
    }

    /// Waits until `n` bytes are in the bucket, then takes them.
    pub fn take(&mut self, n: u64) {
        let wait = self.wait_for(n, Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
            self.refill(Instant::now());
        }
        self.tokens = (self.tokens - (n as f64).min(self.cap)).max(0.0);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::pool_tag;

    /// 20000 operations of 3 seeds: each drawn operation applies to the
    /// model, the syncs come often enough, the caps hold, and the size mix
    /// and the shared tags show up.
    #[test]
    fn generator_draws_valid_operations_in_the_caps() {
        let pool: Vec<u64> = (0..16).map(pool_tag).collect();
        let (mut pool_used, mut big_write, mut big_file) = (false, false, false);
        let mut kinds = std::collections::BTreeSet::new();
        for seed in [1u64, 2, 3] {
            let mut g = Gen::new(seed, 0);
            let mut m = Model::empty();
            let mut run = 0;
            for i in 0..20000 / 3 + 1 {
                let op = g.next_op(&m);
                m.apply(&op).unwrap_or_else(|e| panic!("seed {seed} op {i} ({}): {e}", op.text()));
                kinds.insert(op.text().split(' ').next().unwrap().to_string());
                run = if op.is_sync() { 0 } else { run + 1 };
                assert!(run <= SYNC_EVERY, "seed {seed} op {i}: {run} operations with no sync");
                if let Op::Write { len, tag, .. } | Op::Append { len, tag, .. } = op {
                    pool_used |= pool.contains(&tag);
                    big_write |= len >= 1 << 20;
                }
                let total: u64 = m.files.values().map(|f| f.size).sum();
                assert!(m.files.len() <= MAX_FILES && m.dirs.len() <= MAX_DIRS, "seed {seed} op {i}");
                assert!(total <= MAX_BYTES, "seed {seed} op {i}: {total} bytes");
                for (p, f) in &m.files {
                    assert!(f.size <= MAX_FILE, "{p}: {}", f.size);
                    big_file |= f.size >= 3 << 20;
                }
            }
        }
        assert!(pool_used, "a pool tag is used");
        assert!(big_write, "a write of at least 1 MiB");
        assert!(big_file, "a file of at least 3 MiB");
        let all = ["append", "create", "fsync", "fsyncdir", "mkdir", "rename", "rmdir", "truncate", "unlink", "write"];
        assert_eq!(kinds.into_iter().collect::<Vec<_>>(), all, "every operation is drawn");
    }

    /// The same seed and model give the same operations.
    #[test]
    fn generator_is_seeded() {
        let draw = |seed| {
            let mut g = Gen::new(seed, 1);
            let mut m = Model::empty();
            (0..200).map(|_| { let op = g.next_op(&m); m.apply(&op).unwrap(); op.text() }).collect::<Vec<_>>()
        };
        assert_eq!(draw(7), draw(7));
        assert_ne!(draw(7), draw(8));
    }

    /// Each operation runs on a plain folder and gives the tree of the model.
    #[test]
    fn exec_gives_the_model_tree() {
        let dir = tempfile::tempdir().unwrap();
        let mut g = Gen::new(11, 0);
        let mut m = Model::empty();
        for _ in 0..300 {
            let op = g.next_op(&m);
            exec(dir.path(), &op).unwrap_or_else(|e| panic!("{}: {e}", op.text()));
            m.apply(&op).unwrap();
        }
        assert_eq!(crate::check::walk(dir.path()).unwrap(), m.digest());
    }

    /// The wait of `take` is the missing bytes over the rate, from instants
    /// that the test builds: no real time.
    #[test]
    fn bucket_wait_is_the_missing_bytes_over_the_rate() {
        let mut b = Bucket::new(64 * 1024); // 64 MiB/s
        let t0 = b.last;
        assert_eq!(b.wait_for(8 << 20, t0), Duration::ZERO, "the bucket starts full");
        b.tokens -= (8 << 20) as f64; // `take` takes the 8 MiB
        let wait = b.wait_for(4 << 20, t0);
        let want = Duration::from_micros(62_500); // 4 MiB at 64 MiB/s
        assert!(wait.abs_diff(want) <= Duration::from_micros(1), "4 MiB at 64 MiB/s waits {wait:?}, not {want:?}");
        assert_eq!(b.wait_for(4 << 20, t0 + want), Duration::ZERO, "after the wait the 4 MiB are in the bucket");
    }
}
