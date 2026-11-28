//! The journal of one load process: a text file outside the mount, one
//! record per line.
//!
//! - `H 1 proc=<I> seed=<16 hex> model=<BLAKE3 hex of the model-in file>`
//! - `S <k> <op>`: synced before operation k starts (k = 1, 2, 3, ...)
//! - `D <k>`: after operation k returned ok (not synced)
//! - `F <k>`: synced after an fsync or fsyncdir operation k returned ok
//! - `E <k> <errno>`: synced when operation k failed; it is the last record

use crate::model::Op;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

pub struct Writer {
    f: File,
}

impl Writer {
    /// Makes a new journal (an old file of the same name is replaced) and
    /// writes the `H` record, synced.
    pub fn create(path: &Path, proc: u32, seed: u64, model_hash: &str) -> io::Result<Self> {
        let f = OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
        let mut w = Writer { f };
        w.line(&format!("H 1 proc={proc} seed={seed:016x} model={model_hash}"), true)?;
        Ok(w)
    }

    /// One record in one write call; `sync` adds a data sync.
    fn line(&mut self, s: &str, sync: bool) -> io::Result<()> {
        self.f.write_all(format!("{s}\n").as_bytes())?;
        if sync {
            self.f.sync_data()?;
        }
        Ok(())
    }

    pub fn start(&mut self, k: u64, op: &Op) -> io::Result<()> {
        self.line(&format!("S {k} {}", op.text()), true)
    }

    pub fn done(&mut self, k: u64) -> io::Result<()> {
        self.line(&format!("D {k}"), false)
    }

    pub fn fsynced(&mut self, k: u64) -> io::Result<()> {
        self.line(&format!("F {k}"), true)
    }

    pub fn failed(&mut self, k: u64, errno: i32) -> io::Result<()> {
        self.line(&format!("E {k} {errno}"), true)
    }
}

/// A parsed journal.
#[derive(Debug)]
pub struct Journal {
    pub proc: u32,
    pub seed: u64,
    pub model_hash: String,
    /// Operation k is `ops[k - 1]`.
    pub ops: Vec<Op>,
    /// `done[k - 1]`: operation k has a `D` record.
    pub done: Vec<bool>,
    /// The largest k with an `F` record (0 if none).
    pub lo: u64,
    /// The `E` record: (k, errno).
    pub error: Option<(u64, i32)>,
}

impl Journal {
    /// The largest started k (0 if none).
    pub fn hi(&self) -> u64 {
        self.ops.len() as u64
    }
}

/// Parses a journal; any record out of the rules is an error.
pub fn parse(text: &str) -> Result<Journal, String> {
    if !text.is_empty() && !text.ends_with('\n') {
        return Err("the last record has no line end".into());
    }
    let mut lines = text.lines().enumerate();
    let (_, h) = lines.next().ok_or("the journal is empty")?;
    let hw: Vec<&str> = h.split(' ').collect();
    if hw.len() != 5 || hw[0] != "H" || hw[1] != "1" {
        return Err(format!("line 1 is not an H record: {h}"));
    }
    let field = |s: &str, key: &str| -> Result<String, String> {
        s.strip_prefix(key).map(str::to_string).ok_or_else(|| format!("line 1: no {key}"))
    };
    let proc = field(hw[2], "proc=")?.parse::<u32>().map_err(|e| format!("line 1: proc: {e}"))?;
    let seed = u64::from_str_radix(&field(hw[3], "seed=")?, 16).map_err(|e| format!("line 1: seed: {e}"))?;
    let model_hash = field(hw[4], "model=")?;
    let mut j = Journal { proc, seed, model_hash, ops: Vec::new(), done: Vec::new(), lo: 0, error: None };
    for (i, l) in lines {
        let n = i + 1;
        if j.error.is_some() {
            return Err(format!("line {n}: a record after the E record"));
        }
        let (kind, rest) = l.split_once(' ').ok_or_else(|| format!("line {n}: bad record: {l}"))?;
        let (knum, tail) = match rest.split_once(' ') {
            Some((a, b)) => (a, Some(b)),
            None => (rest, None),
        };
        let k: u64 = knum.parse().map_err(|e| format!("line {n}: bad number: {e}"))?;
        let started = k >= 1 && k <= j.hi();
        match (kind, tail) {
            ("S", Some(op)) => {
                if k != j.hi() + 1 {
                    return Err(format!("line {n}: S {k} after S {}", j.hi()));
                }
                j.ops.push(Op::parse(op).map_err(|e| format!("line {n}: {e}"))?);
                j.done.push(false);
            }
            ("D", None) | ("F", None) => {
                if !started {
                    return Err(format!("line {n}: {kind} {k} names an operation that did not start"));
                }
                j.done[(k - 1) as usize] = true;
                if kind == "F" {
                    j.lo = j.lo.max(k);
                }
            }
            ("E", Some(e)) => {
                if k != j.hi() || k == 0 {
                    return Err(format!("line {n}: E {k} does not name the last started operation"));
                }
                let errno = e.parse::<i32>().map_err(|x| format!("line {n}: bad errno: {x}"))?;
                j.error = Some((k, errno));
            }
            _ => return Err(format!("line {n}: bad record: {l}")),
        }
    }
    Ok(j)
}
