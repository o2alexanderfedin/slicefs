//! The journal of one load process: a text file outside the mount, one
//! record per line.
//!
//! - `H 1 proc=<I> seed=<16 hex> model=<BLAKE3 hex of the model-in file>`
//! - `S <k> <op>`: synced before operation k starts (k = 1, 2, 3, ...)
//! - `D <k>`: after operation k returned ok (not synced)
//! - `F <k>`: synced after an fsync or fsyncdir operation k returned ok
//! - `E <k> <errno>`: synced when operation k failed; it is the last record
//!
//! A last record with no line end (cut by a stop of the whole container)
//! counts as absent; any other bad record is an error.

use crate::model::Op;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

pub struct Writer {
    f: File,
    /// The records marked "synced" get a data sync. The in-process crash
    /// suite stops no system, so it gives false: there a sync on macOS costs
    /// much and proves nothing (#490).
    durable: bool,
}

impl Writer {
    /// Makes a new journal (an old file of the same name is replaced) and
    /// writes the `H` record, synced.
    pub fn create(path: &Path, proc: u32, seed: u64, model_hash: &str) -> io::Result<Self> {
        Self::create_with(path, proc, seed, model_hash, true)
    }

    /// `create`; `durable` false: no record gets a sync.
    pub fn create_with(path: &Path, proc: u32, seed: u64, model_hash: &str, durable: bool) -> io::Result<Self> {
        let f = OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
        let mut w = Writer { f, durable };
        w.line(&format!("H 1 proc={proc} seed={seed:016x} model={model_hash}"), true)?;
        Ok(w)
    }

    /// One record in one write call; `sync` adds a data sync.
    fn line(&mut self, s: &str, sync: bool) -> io::Result<()> {
        self.f.write_all(format!("{s}\n").as_bytes())?;
        if sync && self.durable {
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
    pub model_hash: String,
    /// Operation k is `ops[k - 1]`.
    pub ops: Vec<Op>,
    /// `done[k - 1]`: operation k has a `D` record.
    pub done: Vec<bool>,
    /// The largest k with an `F` record (0 if none).
    pub lo: u64,
    /// The `E` record: (k, errno).
    pub error: Option<(u64, i32)>,
    /// The text of a cut last record (no line end at the end of the file),
    /// which counts as absent. `docker kill` can cut the last write of the
    /// journal. A cut S means that the operation did not start; a cut D or F
    /// only lowers what the check can claim.
    pub cut: Option<String>,
}

impl Journal {
    /// The largest started k (0 if none).
    pub fn hi(&self) -> u64 {
        self.ops.len() as u64
    }
}

/// The NOTE line of a dropped cut last record, for the check output.
pub fn cut_note(j: &Journal) -> Option<String> {
    let c = j.cut.as_ref()?;
    let shown: String = c.chars().take(80).collect();
    Some(format!("NOTE p{}: the last journal record has no line end (cut by the stop); it counts as absent: {shown:?}", j.proc))
}

/// Parses a journal; any record out of the rules is an error. A last record
/// with no line end is dropped and kept in `cut`; the records before it
/// follow the rules as usual.
pub fn parse(text: &str) -> Result<Journal, String> {
    let (text, cut) = if text.is_empty() || text.ends_with('\n') {
        (text, None)
    } else {
        let i = text.rfind('\n').map_or(0, |i| i + 1);
        (&text[..i], Some(text[i..].to_string()))
    };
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
    // The seed is only for a person who reads the journal; it must be hex.
    u64::from_str_radix(&field(hw[3], "seed=")?, 16).map_err(|e| format!("line 1: seed: {e}"))?;
    let model_hash = field(hw[4], "model=")?;
    let mut j = Journal { proc, model_hash, ops: Vec::new(), done: Vec::new(), lo: 0, error: None, cut };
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

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "H 1 proc=2 seed=00000000000000ff model=abc\n";

    #[test]
    fn a_good_journal_parses() {
        let j = parse(&format!("{H}S 1 create f1\nD 1\nS 2 fsync f1\nD 2\nF 2\nS 3 create f3\nE 3 107\n")).unwrap();
        assert_eq!((j.proc, j.model_hash.as_str()), (2, "abc"));
        assert_eq!((j.lo, j.hi(), j.error), (2, 3, Some((3, 107))));
        assert_eq!(j.done, [true, true, false]);
    }

    #[test]
    fn the_writer_gives_a_journal_that_parses() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("j");
        let mut w = Writer::create(&p, 1, 7, "abc").unwrap();
        w.start(1, &Op::Create("f1".into())).unwrap();
        w.done(1).unwrap();
        w.start(2, &Op::Fsync("f1".into())).unwrap();
        w.done(2).unwrap();
        w.fsynced(2).unwrap();
        w.start(3, &Op::Unlink("f1".into())).unwrap();
        w.failed(3, 103).unwrap();
        let j = parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().starts_with("H 1 proc=1 seed=0000000000000007 model=abc\n"));
        assert_eq!((j.proc, j.lo, j.hi(), j.error), (1, 2, 3, Some((3, 103))));
    }

    #[test]
    fn a_gap_in_the_s_numbers_is_refused() {
        assert!(parse(&format!("{H}S 1 create f1\nS 3 create f3\n")).unwrap_err().contains("S 3 after S 1"));
        assert!(parse(&format!("{H}S 2 create f1\n")).is_err());
    }

    #[test]
    fn a_record_of_an_operation_that_did_not_start_is_refused() {
        assert!(parse(&format!("{H}S 1 create f1\nF 2\n")).is_err());
        assert!(parse(&format!("{H}S 1 create f1\nD 2\n")).is_err());
        assert!(parse(&format!("{H}D 1\n")).is_err());
        assert!(parse(&format!("{H}S 1 create f1\nD 0\n")).is_err());
    }

    #[test]
    fn an_e_record_must_be_the_last_record() {
        assert!(parse(&format!("{H}S 1 create f1\nE 1 107\nS 2 create f2\n")).is_err());
        assert!(parse(&format!("{H}S 1 create f1\nE 1 107\nE 1 107\n")).is_err());
        assert!(parse(&format!("{H}S 1 create f1\nS 2 create f2\nE 1 107\n")).is_err(), "E names the last started operation");
    }

    #[test]
    fn a_bad_head_or_a_torn_line_is_refused() {
        assert!(parse("").is_err());
        assert!(parse("S 1 create f1\n").is_err());
        assert!(parse("H 2 proc=1 seed=1 model=a\n").is_err());
        assert!(parse(&format!("{H}S 1 chmod f1\n")).is_err());
    }

    /// `docker kill` can cut the last write of the journal (stop mode). A cut
    /// last record counts as absent: a cut S means that the operation did not
    /// start; a cut D or F only lowers what the check can claim.
    #[test]
    fn a_cut_last_record_counts_as_absent() {
        let j = parse(&format!("{H}S 1 create f1\nD 1\nS 2 write f1 0 4")).unwrap();
        assert_eq!((j.hi(), j.lo, j.done.clone()), (1, 0, vec![true]), "cut S");
        let j = parse(&format!("{H}S 1 create f1\nD")).unwrap();
        assert_eq!((j.hi(), j.done.clone()), (1, vec![false]), "cut D");
        // "F 1" of a cut "F 12" must not count as a record of operation 1.
        let j = parse(&format!("{H}S 1 fsync f1\nD 1\nF 1")).unwrap();
        assert_eq!((j.hi(), j.lo), (1, 0), "cut F");
        let j = parse(&format!("{H}S 1 create f1\nE 1 10")).unwrap();
        assert_eq!((j.hi(), j.error), (1, None), "cut E");
        assert_eq!(j.cut.as_deref(), Some("E 1 10"));
        assert!(cut_note(&j).unwrap().starts_with("NOTE p2: the last journal record has no line end"));
        let j = parse(&format!("{H}S 1 create f1\n")).unwrap();
        assert!(j.cut.is_none() && cut_note(&j).is_none());
    }

    #[test]
    fn a_bad_record_before_the_cut_one_is_still_refused() {
        // A cut record that is not the last one: the next record follows it
        // on the same line.
        assert!(parse(&format!("{H}S 1 create f1\nD 1S 2 create f2\nD 2\n")).is_err());
        assert!(parse(&format!("{H}S 1 create f1\nD 1S 2 create f2\nD 2")).is_err());
        assert!(parse(&format!("{H}S 1 chmod f1\nD")).is_err());
        assert!(parse(&format!("{H}S 2 create f1\nS 3 cr")).is_err());
        // A cut H record leaves no record at all.
        assert!(parse("H 1 proc=2 seed=00").unwrap_err().contains("empty"));
    }
}
