//! The check rule: after a crash and a remount, the real subtree must equal
//! the model after some operation k with lo <= k <= hi.

use crate::content::BLOCK;
use crate::journal::Journal;
use crate::model::{Digest, Entry, FileM, Model};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// The errno values that a failed operation may have after the daemon
/// died (Linux values; the check runs on the Linux results).
pub const ENOTCONN: i32 = 107;
pub const ECONNABORTED: i32 = 103;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Crashed,
    Clean,
}

#[derive(Debug)]
pub struct Outcome {
    pub pass: bool,
    pub k: u64,
    /// The in-flight write that matched: (m, LEN).
    pub partial: Option<(u64, u64)>,
    pub lo: u64,
    pub hi: u64,
    pub reason: String,
    pub details: Vec<String>,
    /// The matched model (on a pass).
    pub model: Option<Model>,
}

impl Outcome {
    /// The output lines of the check of process `proc`.
    pub fn lines(&self, proc: u32) -> Vec<String> {
        let mut v = Vec::new();
        if self.pass {
            let part = self.partial.map(|(m, l)| format!(" partial={m}/{l}")).unwrap_or_default();
            v.push(format!("check p{proc}: pass k={} lo={} hi={} ops={}{part}", self.k, self.lo, self.hi, self.hi));
        } else {
            v.push(format!("check p{proc}: FAIL {}", self.reason));
            v.extend(self.details.iter().take(10).map(|d| format!("  {d}")));
        }
        v
    }
}

/// BLAKE3 and size of a real file, read in blocks of `BLOCK`.
pub fn real_file_hash(p: &Path) -> io::Result<(u64, [u8; 32])> {
    let mut f = File::open(p)?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; BLOCK];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, *h.finalize().as_bytes()))
}

/// The digest of a real tree below `root` (each path once, files hashed).
pub fn walk(root: &Path) -> io::Result<Digest> {
    let mut d = Digest::new();
    let mut todo = vec![String::new()];
    while let Some(rel) = todo.pop() {
        let dir = if rel.is_empty() { root.to_path_buf() } else { root.join(&rel) };
        for e in std::fs::read_dir(&dir)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let p = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let t = std::fs::symlink_metadata(e.path())?.file_type();
            if t.is_dir() {
                d.insert(p.clone(), Entry::Dir);
                todo.push(p);
            } else if t.is_file() {
                let (size, hash) = real_file_hash(&e.path())?;
                d.insert(p, Entry::File { size, hash });
            } else {
                d.insert(p, Entry::Other);
            }
        }
    }
    Ok(d)
}

/// The paths where two digests differ.
fn diff_paths(real: &Digest, want: &Digest) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for (p, e) in want {
        if real.get(p) != Some(e) {
            v.push(p.clone());
        }
    }
    for p in real.keys() {
        if !want.contains_key(p) {
            v.push(p.clone());
        }
    }
    v.sort();
    v
}

fn kind(e: Option<&Entry>) -> String {
    match e {
        None => "none".into(),
        Some(Entry::Dir) => "d".into(),
        Some(Entry::File { size, .. }) => format!("f size={size}"),
        Some(Entry::Other) => "other".into(),
    }
}

/// The first offset where a real file and a model file differ.
fn first_diff(p: &Path, f: &FileM) -> io::Result<Option<u64>> {
    let mut r = File::open(p)?;
    let mut a = vec![0u8; BLOCK];
    let mut b = vec![0u8; BLOCK];
    let mut off = 0u64;
    loop {
        let n = read_full(&mut r, &mut a)?;
        let want = f.size.saturating_sub(off).min(BLOCK as u64) as usize;
        Model::fill_file(f, off, &mut b[..want]);
        let same = n.min(want);
        if let Some(i) = (0..same).find(|&i| a[i] != b[i]) {
            return Ok(Some(off + i as u64));
        }
        if n != want {
            return Ok(Some(off + same as u64));
        }
        if n == 0 {
            return Ok(None);
        }
        off += n as u64;
    }
}

/// Reads until `buf` is full or the file ends.
pub fn read_full(r: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let m = r.read(&mut buf[n..])?;
        if m == 0 {
            break;
        }
        n += m;
    }
    Ok(n)
}

/// The detail lines of the differences between the real tree and a model.
fn describe(root: &Path, real: &Digest, m: &Model, want: &Digest, k: u64) -> Vec<String> {
    let paths = diff_paths(real, want);
    let mut v = vec![format!("nearest k={k}: {} different paths", paths.len())];
    for p in paths.iter().take(9) {
        let mut s = format!("{p}: expected {}, found {}", kind(want.get(p)), kind(real.get(p)));
        if let (Some(Entry::File { .. }), Some(f)) = (real.get(p), m.files.get(p)) {
            match first_diff(&root.join(p), f) {
                Ok(Some(x)) => s.push_str(&format!(", first different offset {x}")),
                Ok(None) => {}
                Err(e) => s.push_str(&format!(", read error {e}")),
            }
        }
        v.push(s);
    }
    v
}

/// The closest model so far: (number of different paths, k, model, digest).
struct Nearest(Option<(usize, u64, Model, Digest)>);

impl Nearest {
    fn see(&mut self, real: &Digest, k: u64, m: &Model, d: &Digest) {
        let n = diff_paths(real, d).len();
        if self.0.as_ref().is_none_or(|b| n < b.0) {
            self.0 = Some((n, k, m.clone(), d.clone()));
        }
    }
}

/// Checks the real subtree below `root` against the journal and the model
/// that the round started from. An `Err` is an input error (exit 2).
pub fn check(root: &Path, j: &Journal, model_in: &Model, mode: Mode) -> Result<Outcome, String> {
    let lo = j.lo;
    let hi = j.hi();
    let mut out = Outcome { pass: false, k: 0, partial: None, lo, hi, reason: String::new(), details: Vec::new(), model: None };
    if mode == Mode::Clean {
        return Err("clean mode is not built yet".into());
    }
    let real = walk(root).map_err(|e| format!("walk {}: {e}", root.display()))?;
    let mut m = model_in.clone();
    for (i, op) in j.ops.iter().enumerate().take(lo as usize) {
        m.apply(op).map_err(|e| format!("operation {} does not apply to the model: {e}", i + 1))?;
    }
    if let Some((k, errno)) = j.error
        && errno != ENOTCONN
        && errno != ECONNABORTED
    {
        out.reason = format!("operation {k} failed with errno {errno}");
        return Ok(out);
    }
    let mut d = m.digest();
    let mut near = Nearest(None);
    let mut k = lo;
    loop {
        if real == d {
            out.pass = true;
            out.k = k;
            out.model = Some(m);
            return Ok(out);
        }
        near.see(&real, k, &m, &d);
        if k == hi {
            break;
        }
        let op = &j.ops[k as usize];
        m.apply(op).map_err(|e| format!("operation {} does not apply to the model: {e}", k + 1))?;
        m.update_digest(&mut d, op);
        k += 1;
    }
    out.reason = format!("the tree equals no model k in [{lo}, {hi}]");
    if let Some((_, nk, nm, nd)) = near.0 {
        let paths = diff_paths(&real, &nd);
        out.reason.push_str(&format!("; nearest k={nk} differs at {} paths, first {}", paths.len(), paths.first().map_or("-", |p| p.as_str())));
        out.details = describe(root, &real, &nm, &nd, nk);
    }
    Ok(out)
}
