//! The check rule: after a crash and a remount, the real subtree must equal
//! the model after some operation k with lo <= k <= hi.

use crate::content::{fill, BLOCK};
use crate::journal::Journal;
use crate::model::{Digest, Entry, FileM, Model, Op};
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::FileExt;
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
    let real = walk(root).map_err(|e| format!("walk {}: {e}", root.display()))?;
    let apply = |m: &mut Model, k: u64| -> Result<(), String> {
        m.apply(&j.ops[(k - 1) as usize]).map_err(|e| format!("operation {k} does not apply to the model: {e}"))
    };
    let mut m = model_in.clone();
    if mode == Mode::Clean {
        // Each process ends a clean run at the stop file with whole records;
        // a cut record means that the writer did not end as it should.
        if let Some(c) = &j.cut {
            return Err(format!("the last record has no line end: {c:?} (a clean run writes whole records)"));
        }
        if let Some((k, errno)) = j.error {
            out.reason = format!("operation {k} failed with errno {errno}");
            return Ok(out);
        }
        if hi > 0 && !j.done[(hi - 1) as usize] {
            out.reason = format!("operation {hi} has no D record");
            return Ok(out);
        }
        for k in 1..=hi {
            apply(&mut m, k)?;
        }
        let d = m.digest();
        if real == d {
            out.pass = true;
            out.k = hi;
            out.model = Some(m);
        } else {
            out.reason = format!("the tree is not the model k={hi}; first {}", diff_paths(&real, &d).first().map_or("-", |p| p.as_str()));
            out.details = describe(root, &real, &m, &d, hi);
        }
        return Ok(out);
    }
    for k in 1..=lo {
        apply(&mut m, k)?;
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
    let mut before_hi: Option<Model> = None;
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
        if k + 1 == hi {
            before_hi = Some(m.clone());
        }
        apply(&mut m, k + 1)?;
        m.update_digest(&mut d, &j.ops[k as usize]);
        k += 1;
    }
    // The in-flight write: model(hi-1) with a prefix of the write of hi.
    if let (Some(prev), Some(Op::Write { path, off, len, tag } | Op::Append { path, off, len, tag })) = (before_hi, j.ops.last())
        && let Some(cut) = in_flight_cut(root, &real, &prev, path, *off, *len, *tag)?
    {
        let mut cand = prev;
        if cut > 0 {
            cand.apply(&Op::Write { path: path.clone(), off: *off, len: cut, tag: *tag })?;
        }
        let cd = cand.digest();
        if real == cd {
            out.pass = true;
            out.k = hi - 1;
            out.partial = Some((cut, *len));
            out.model = Some(cand);
            return Ok(out);
        }
        near.see(&real, hi - 1, &cand, &cd);
    }
    out.reason = format!("the tree equals no model k in [{lo}, {hi}]");
    if let Some((_, nk, nm, nd)) = near.0 {
        let paths = diff_paths(&real, &nd);
        out.reason.push_str(&format!("; nearest k={nk} differs at {} paths, first {}", paths.len(), paths.first().map_or("-", |p| p.as_str())));
        out.details = describe(root, &real, &nm, &nd, nk);
    }
    Ok(out)
}

/// The length m of the part of an in-flight write that the real file shows,
/// or None when no prefix can explain the file. If the real size is above
/// the old size, m = real size - off; else m is the first offset at or after
/// off where the real bytes differ from the write (min(len, old size - off)
/// when none differs), minus off.
fn in_flight_cut(root: &Path, real: &Digest, prev: &Model, path: &str, off: u64, len: u64, tag: u64) -> Result<Option<u64>, String> {
    let (Some(Entry::File { size: rs, .. }), Some(old)) = (real.get(path), prev.files.get(path)) else {
        return Ok(None);
    };
    let (rs, old) = (*rs, old.size);
    if rs > old {
        return Ok((rs >= off && rs - off <= len).then(|| rs - off));
    }
    let end = rs.min(off + len);
    let p = root.join(path);
    let f = File::open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut a = vec![0u8; BLOCK];
    let mut b = vec![0u8; BLOCK];
    let mut at = off;
    while at < end {
        let n = (end - at).min(BLOCK as u64) as usize;
        f.read_exact_at(&mut a[..n], at).map_err(|e| format!("{}: {e}", p.display()))?;
        fill(tag, at, &mut b[..n]);
        if let Some(i) = (0..n).find(|&i| a[i] != b[i]) {
            return Ok(Some(at + i as u64 - off));
        }
        at += n as u64;
    }
    Ok(Some(len.min(old.saturating_sub(off))))
}

/// The manifest lines of a tree: `<path>\t<d|f|other>\t<size or ->\t<BLAKE3 hex or ->`,
/// sorted by path bytes.
pub fn manifest(root: &Path) -> io::Result<Vec<String>> {
    Ok(walk(root)?
        .into_iter()
        .map(|(p, e)| match e {
            Entry::Dir => format!("{p}\td\t-\t-"),
            Entry::File { size, hash } => format!("{p}\tf\t{size}\t{}", blake3::Hash::from(hash).to_hex()),
            Entry::Other => format!("{p}\tother\t-\t-"),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::parse;
    use std::fs::OpenOptions;
    use std::io::{Seek, SeekFrom, Write};

    const TA: u64 = 0xA1;
    const TB: u64 = 0xB2;
    const TC: u64 = 0xC3;

    /// The operations of the test journal. Operation 3 is the last fsync,
    /// operation 7 is a write in flight: 9000 bytes at 1000 over a file of
    /// 5000 bytes.
    fn ops() -> Vec<Op> {
        vec![
            Op::Create("f1".into()),
            Op::Write { path: "f1".into(), off: 0, len: 5000, tag: TA },
            Op::Fsync("f1".into()),
            Op::Mkdir("d2".into()),
            Op::Create("d2/f3".into()),
            Op::Write { path: "d2/f3".into(), off: 0, len: 100, tag: TB },
            Op::Write { path: "f1".into(), off: 1000, len: 9000, tag: TC },
        ]
    }

    fn model_at(ops: &[Op], k: usize) -> Model {
        let mut m = Model::empty();
        for op in &ops[..k] {
            m.apply(op).unwrap();
        }
        m
    }

    /// A journal of `ops`; `recs[k - 1]` are the records after `S k`
    /// ("" for none, "D", or "DF"); `err` adds an E record at the end.
    fn journal(ops: &[Op], recs: &[&str], err: Option<i32>) -> Journal {
        let mut s = String::from("H 1 proc=0 seed=0000000000000001 model=x\n");
        for (i, op) in ops.iter().enumerate() {
            s += &format!("S {} {}\n", i + 1, op.text());
            for c in recs[i].chars() {
                s += &format!("{c} {}\n", i + 1);
            }
        }
        if let Some(e) = err {
            s += &format!("E {} {e}\n", ops.len());
        }
        parse(&s).unwrap()
    }

    /// The crash journal: operation 3 has its F record, 7 is in flight.
    fn crashed_journal() -> Journal {
        journal(&ops(), &["D", "D", "DF", "D", "D", "D", ""], None)
    }

    /// Writes the tree of a model below `root`.
    fn materialize(root: &Path, m: &Model) {
        for d in &m.dirs {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for (p, f) in &m.files {
            let mut file = File::create(root.join(p)).unwrap();
            let mut buf = vec![0u8; BLOCK];
            let mut off = 0;
            while off < f.size {
                let n = (f.size - off).min(BLOCK as u64) as usize;
                Model::fill_file(f, off, &mut buf[..n]);
                file.write_all(&buf[..n]).unwrap();
                off += n as u64;
            }
        }
    }

    /// A temp tree of model(k) of the test operations.
    fn tree_at(k: usize) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        materialize(d.path(), &model_at(&ops(), k));
        d
    }

    /// Writes bytes [a, b) of tag `t` into file `p` of the tree.
    fn put(root: &Path, p: &str, t: u64, a: u64, b: u64) {
        let f = OpenOptions::new().write(true).open(root.join(p)).unwrap();
        let mut buf = vec![0u8; (b - a) as usize];
        fill(t, a, &mut buf);
        f.write_all_at(&buf, a).unwrap();
    }

    fn crashed(root: &Path, j: &Journal) -> Outcome {
        check(root, j, &Model::empty(), Mode::Crashed).unwrap()
    }

    fn assert_pass(o: &Outcome, k: u64, partial: Option<(u64, u64)>) {
        assert!(o.pass, "expected a pass, got: {} {:?}", o.reason, o.details);
        assert_eq!((o.k, o.partial), (k, partial));
    }

    fn assert_fail(o: &Outcome) {
        assert!(!o.pass, "expected a FAIL, got a pass at k={} {:?}", o.k, o.partial);
        assert!(o.model.is_none());
    }

    #[test]
    fn pass_at_lo() {
        let d = tree_at(3);
        assert_pass(&crashed(d.path(), &crashed_journal()), 3, None);
    }

    #[test]
    fn pass_at_hi() {
        let d = tree_at(7);
        let o = crashed(d.path(), &crashed_journal());
        assert_pass(&o, 7, None);
        assert_eq!((o.lo, o.hi), (3, 7));
        assert_eq!(o.lines(0), ["check p0: pass k=7 lo=3 hi=7 ops=7"]);
    }

    #[test]
    fn pass_between_lo_and_hi() {
        let d = tree_at(5);
        assert_pass(&crashed(d.path(), &crashed_journal()), 5, None);
    }

    #[test]
    fn fail_when_a_synced_change_is_missing() {
        let d = tree_at(1);
        let o = crashed(d.path(), &crashed_journal());
        assert_fail(&o);
        assert!(o.reason.contains("first f1"), "{}", o.reason);
    }

    #[test]
    fn fail_on_a_path_that_no_operation_made() {
        let d = tree_at(5);
        std::fs::write(d.path().join("planted"), b"x").unwrap();
        let o = crashed(d.path(), &crashed_journal());
        assert_fail(&o);
        assert!(o.reason.contains("first planted"), "{}", o.reason);
        assert!(o.lines(0).iter().any(|l| l.contains("planted: expected none, found f size=1")), "{:?}", o.lines(0));
    }

    #[test]
    fn fail_on_one_changed_byte() {
        let d = tree_at(5);
        let mut f = OpenOptions::new().read(true).write(true).open(d.path().join("f1")).unwrap();
        let mut b = [0u8; 1];
        f.seek(SeekFrom::Start(100)).unwrap();
        std::io::Read::read_exact(&mut f, &mut b).unwrap();
        f.write_all_at(&[b[0] ^ 1], 100).unwrap();
        let o = crashed(d.path(), &crashed_journal());
        assert_fail(&o);
        assert!(o.details.iter().any(|l| l.contains("f1:") && l.contains("first different offset 100")), "{:?}", o.details);
    }

    #[test]
    fn fail_on_a_size_that_no_operation_made() {
        let d = tree_at(5);
        OpenOptions::new().write(true).open(d.path().join("f1")).unwrap().set_len(5001).unwrap();
        assert_fail(&crashed(d.path(), &crashed_journal()));
    }

    #[test]
    fn fail_on_a_folder_in_place_of_a_file() {
        let d = tree_at(5);
        std::fs::remove_file(d.path().join("d2/f3")).unwrap();
        std::fs::create_dir(d.path().join("d2/f3")).unwrap();
        assert_fail(&crashed(d.path(), &crashed_journal()));
    }

    #[test]
    fn in_flight_write_with_nothing_written() {
        let d = tree_at(6);
        assert_pass(&crashed(d.path(), &crashed_journal()), 6, None);
    }

    #[test]
    fn in_flight_write_cut_at_4096() {
        let d = tree_at(6);
        put(d.path(), "f1", TC, 1000, 1000 + 4096);
        assert_pass(&crashed(d.path(), &crashed_journal()), 6, Some((4096, 9000)));
    }

    #[test]
    fn in_flight_write_cut_one_byte_short() {
        let d = tree_at(6);
        put(d.path(), "f1", TC, 1000, 1000 + 8999);
        assert_pass(&crashed(d.path(), &crashed_journal()), 6, Some((8999, 9000)));
    }

    /// The write starts before the old end (5000) and ends after it; the cut
    /// at m = 2000 keeps the old size, so m comes from the first byte that
    /// differs from model(hi).
    #[test]
    fn in_flight_write_cut_before_the_old_end() {
        let d = tree_at(6);
        put(d.path(), "f1", TC, 1000, 3000);
        let o = crashed(d.path(), &crashed_journal());
        assert_pass(&o, 6, Some((2000, 9000)));
        assert_eq!(o.lines(0), ["check p0: pass k=6 lo=3 hi=7 ops=7 partial=2000/9000"]);
    }

    #[test]
    fn fail_on_a_part_of_a_write_that_is_not_a_prefix() {
        let d = tree_at(6);
        put(d.path(), "f1", TC, 1000, 2000);
        put(d.path(), "f1", TC, 3000, 4000);
        assert_fail(&crashed(d.path(), &crashed_journal()));
        let d = tree_at(6);
        put(d.path(), "f1", TC, 2000, 7000);
        assert_fail(&crashed(d.path(), &crashed_journal()));
    }

    #[test]
    fn fail_on_a_partial_write_of_an_operation_that_is_not_the_last() {
        let mut v = ops();
        v.push(Op::Create("f8".into()));
        let j = journal(&v, &["D", "D", "DF", "D", "D", "D", "D", ""], None);
        let d = tree_at(6);
        put(d.path(), "f1", TC, 1000, 1000 + 4096);
        assert_fail(&crashed(d.path(), &j));
    }

    #[test]
    fn fail_on_an_eio_record() {
        let j = journal(&ops(), &["D", "D", "DF", "D", "D", "D", ""], Some(5));
        let d = tree_at(6);
        let o = crashed(d.path(), &j);
        assert_fail(&o);
        assert!(o.reason.contains("errno 5"), "{}", o.reason);
    }

    #[test]
    fn pass_on_a_last_e_record_of_a_lost_connection() {
        for e in [ENOTCONN, ECONNABORTED] {
            let j = journal(&ops(), &["D", "D", "DF", "D", "D", "D", ""], Some(e));
            let d = tree_at(6);
            assert_pass(&crashed(d.path(), &j), 6, None);
        }
    }

    fn clean(root: &Path, j: &Journal) -> Outcome {
        check(root, j, &Model::empty(), Mode::Clean).unwrap()
    }

    #[test]
    fn clean_fails_when_hi_has_no_d_record() {
        let d = tree_at(7);
        assert_fail(&clean(d.path(), &crashed_journal()));
    }

    #[test]
    fn clean_fails_on_the_model_before_hi() {
        let j = journal(&ops(), &["D", "D", "DF", "D", "D", "D", "D"], None);
        let d = tree_at(6);
        assert_fail(&clean(d.path(), &j));
    }

    #[test]
    fn clean_fails_on_any_e_record() {
        let j = journal(&ops(), &["D", "D", "DF", "D", "D", "D", ""], Some(ENOTCONN));
        let d = tree_at(7);
        assert_fail(&clean(d.path(), &j));
    }

    /// A cut last record counts as absent in a crashed check, and is an
    /// input error in a clean check.
    #[test]
    fn a_cut_last_record_passes_crashed_and_is_refused_clean() {
        let mut s = String::from("H 1 proc=0 seed=0000000000000001 model=x\n");
        for (i, op) in ops().iter().enumerate() {
            s += &format!("S {} {}\nD {}\n", i + 1, op.text(), i + 1);
        }
        s += "S 8 wri";
        let j = parse(&s).unwrap();
        let d = tree_at(7);
        assert_pass(&crashed(d.path(), &j), 7, None);
        assert!(check(d.path(), &j, &Model::empty(), Mode::Clean).unwrap_err().contains("no line end"));
    }

    #[test]
    fn clean_passes_on_the_model_at_hi() {
        let j = journal(&ops(), &["D", "D", "DF", "D", "D", "D", "D"], None);
        let d = tree_at(7);
        assert_pass(&clean(d.path(), &j), 7, None);
    }

    /// The model-out of a pass with a partial write is the tree: a new check
    /// from it (with an empty journal) passes at k = 0.
    #[test]
    fn model_out_of_a_partial_pass_is_the_tree() {
        let d = tree_at(6);
        put(d.path(), "f1", TC, 1000, 1000 + 4096);
        let o = crashed(d.path(), &crashed_journal());
        assert_pass(&o, 6, Some((4096, 9000)));
        let next = o.model.unwrap();
        let empty = journal(&[], &[], None);
        let o2 = check(d.path(), &empty, &next, Mode::Crashed).unwrap();
        assert_pass(&o2, 0, None);
        assert_pass(&check(d.path(), &empty, &next, Mode::Clean).unwrap(), 0, None);
    }

    #[test]
    fn manifest_is_stable_and_names_the_changed_file() {
        let d = tree_at(7);
        let a = manifest(d.path()).unwrap();
        assert_eq!(a, manifest(d.path()).unwrap());
        assert_eq!(a.len(), 3);
        assert!(a[0].starts_with("d2\td\t-\t-"), "{}", a[0]);
        assert!(a[1].starts_with("d2/f3\tf\t100\t"), "{}", a[1]);
        put(d.path(), "f1", TC, 10, 11); // byte 10 holds TA
        let b = manifest(d.path()).unwrap();
        assert_eq!(a[..2], b[..2]);
        let (fa, fb): (Vec<&str>, Vec<&str>) = (a[2].split('\t').collect(), b[2].split('\t').collect());
        assert_eq!(fa[..3], fb[..3]);
        assert_ne!(fa[3], fb[3], "the hash field changes");
    }
}
