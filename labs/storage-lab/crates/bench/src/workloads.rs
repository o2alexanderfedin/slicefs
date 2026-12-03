//! The workloads. Each one is defined here once and sees a candidate only
//! through the facade.
//!
//! Every run starts on an empty store. W2 and W4 seed the W1 files first;
//! that part is not measured. The session is opened again between the two
//! parts.

use crate::config::Sizes;
use crate::measure::Mark;
use crate::report::Metric;
use crate::scratch::{FileRec, ID, Origin, Table, source, walk};
use crate::{Failure, Run, check, io};
use clap::ValueEnum;
use lab_facade::{
    Candidate, HeadRecord, ObjId, OpenMode, Rng, SeededSource, Session, Source, StreamRef, Version,
    World,
};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The workloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Workload {
    /// Seeds a tree.
    W1,
    /// Random reads.
    W2,
}

impl Workload {
    /// The name on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Workload::W1 => "w1",
            Workload::W2 => "w2",
        }
    }
}

/// Makes the world of a run. On real storage a second call gives the same
/// store again.
pub type MakeWorld<'a> = dyn Fn() -> Run<Arc<dyn World>> + 'a;

/// What a run needs.
pub struct Ctx<'a> {
    /// The design under test.
    pub candidate: &'a dyn Candidate,
    /// Makes the world.
    pub make: &'a MakeWorld<'a>,
    /// The sizes.
    pub sizes: Sizes,
    /// A tree for W1.
    pub tree: Option<PathBuf>,
    /// A shell command that runs between the set-up and the measured part,
    /// for example to drop the caches of the system.
    pub after_setup: Option<String>,
}

/// What a run gives.
pub struct Outcome {
    /// The numbers.
    pub metrics: Vec<Metric>,
    /// The check that does not hold.
    pub bad: Option<String>,
}

/// Runs one workload.
pub fn run(ctx: &Ctx<'_>, workload: Workload) -> Run<Outcome> {
    match workload {
        Workload::W1 => w1(ctx),
        Workload::W2 => w2(ctx),
    }
}

/// The checks after the measured part do not stop the report.
fn outcome(metrics: Vec<Metric>, checks: Run<()>) -> Run<Outcome> {
    let bad = match checks {
        Ok(()) => None,
        Err(Failure::Check(why)) => Some(why),
        Err(e) => return Err(e),
    };
    Ok(Outcome { metrics, bad })
}

impl Ctx<'_> {
    fn open(&self, world: &Arc<dyn World>) -> Run<Arc<dyn Session>> {
        Ok(self.candidate.open(world, OpenMode::Writer)?)
    }

    /// Opens the store, which must be empty.
    fn open_new(&self, world: &Arc<dyn World>) -> Run<Arc<dyn Session>> {
        let s = self.open(world)?;
        if s.head()?.is_some() {
            return Err(Failure::Usage("the store is not empty".into()));
        }
        Ok(s)
    }

    /// Seeds the W1 files, then opens the store again.
    fn seeded(&self, world: &Arc<dyn World>) -> Run<(Arc<dyn Session>, Files)> {
        let s = self.open_new(world)?;
        let files = seed(self, &*s)?;
        s.close()?;
        drop(s);
        self.between()?;
        Ok((self.open(world)?, files))
    }

    /// Runs the command between the set-up and the measured part.
    fn between(&self) -> Run<()> {
        let Some(command) = &self.after_setup else {
            return Ok(());
        };
        let status = std::process::Command::new("sh")
            .args(["-c", command])
            .stdin(std::process::Stdio::null())
            .status()
            .map_err(io("the command after the set-up"))?;
        if status.success() {
            Ok(())
        } else {
            Err(Failure::Usage(format!(
                "the command after the set-up: {status}"
            )))
        }
    }
}

/// Publishes heads. One thread uses it.
struct Head {
    number: u64,
    version: Option<Version>,
}

impl Head {
    fn of(s: &dyn Session) -> Run<Head> {
        Ok(match s.head()? {
            Some((h, v)) => Head {
                number: h.number,
                version: Some(v),
            },
            None => Head {
                number: 0,
                version: None,
            },
        })
    }

    fn commit(&mut self, s: &dyn Session, root: Option<ObjId>, payload: Vec<u8>) -> Run<()> {
        let head = HeadRecord {
            number: self.number + 1,
            root,
            payload,
        };
        self.version = Some(s.commit(self.version.as_ref(), &head)?);
        self.number += 1;
        Ok(())
    }
}

/// The most names in one object of the list of files.
const PAGE_NAMES: usize = 1000;

/// Writes the list of files as objects. Each object starts with the id of
/// the one before it (zeros in the first one), so the last one is the root
/// of the list. Each object is one commit.
struct Pages {
    buf: Vec<u8>,
    names: usize,
    max: usize,
    last: Option<ObjId>,
    head: Head,
}

impl Pages {
    fn new(s: &dyn Session) -> Run<Pages> {
        let info = s.info();
        Ok(Pages {
            buf: Vec::new(),
            names: 0,
            max: info.max_object_bytes.min(info.max_batch_bytes),
            last: None,
            head: Head::of(s)?,
        })
    }

    fn add(&mut self, s: &dyn Session, f: &FileRec) -> Run<()> {
        let bytes = 4 + f.name.len() + ID + 8;
        if self.names == PAGE_NAMES || self.names > 0 && self.buf.len() + bytes > self.max {
            self.write(s)?;
        }
        if self.names == 0 {
            let before = self.last.map_or([0; ID], |id| id.0);
            self.buf.extend_from_slice(&before);
        }
        self.buf
            .extend_from_slice(&(f.name.len() as u32).to_le_bytes());
        self.buf.extend_from_slice(&f.name);
        self.buf.extend_from_slice(&f.stream.root.0);
        self.buf.extend_from_slice(&f.stream.len.to_le_bytes());
        self.names += 1;
        Ok(())
    }

    fn write(&mut self, s: &dyn Session) -> Run<()> {
        let mut ids = Vec::new();
        s.put(&[&self.buf], &mut ids)?;
        check(ids.len() == 1, || "a put gave no id".into())?;
        self.buf.clear();
        self.names = 0;
        self.last = Some(ids[0]);
        self.head.commit(s, self.last, Vec::new())
    }

    /// Writes the last object. An empty list is a head with no root.
    fn end(&mut self, s: &dyn Session) -> Run<()> {
        if self.names > 0 {
            self.write(s)
        } else if self.last.is_none() {
            self.head.commit(s, None, Vec::new())
        } else {
            Ok(())
        }
    }
}

/// The files of W1 and the root of their list.
struct Files {
    table: Table,
    root: Option<ObjId>,
}

/// A log-uniform size.
fn size(rng: &mut Rng, min: u64, max: u64) -> u64 {
    let u = rng.next_u64() as f64 / u64::MAX as f64;
    let n = min as f64 * (max as f64 / min as f64).powf(u);
    (n as u64).clamp(min, max)
}

/// Writes the files of W1 in the order of their paths.
fn seed(ctx: &Ctx<'_>, s: &dyn Session) -> Run<Files> {
    let z = &ctx.sizes;
    let mut rng = Rng::new(z.seed);
    let mut table = Table::new()?;
    let mut pages = Pages::new(s)?;
    let mut add = |name: Vec<u8>, origin: Origin, src: &mut dyn Source| -> Run<()> {
        let stream = s.write_stream(src)?;
        let f = FileRec {
            name,
            origin,
            stream,
        };
        check(stream.len == src.len(), || {
            format!("a stream of {} bytes became {}", src.len(), stream.len)
        })?;
        pages.add(s, &f)?;
        table.push(&f)
    };
    for i in 0..z.big_files {
        let seed = rng.next_u64();
        let name = format!("big/{i:08}").into_bytes();
        let mut src = SeededSource::new(seed, z.big_bytes);
        add(name, Origin::Seeded(seed), &mut src)?;
    }
    for i in 0..z.files {
        let len = size(&mut rng, z.file_min, z.file_max);
        let seed = rng.next_u64();
        let name = format!("random/{i:08}").into_bytes();
        let mut src = SeededSource::new(seed, len);
        add(name, Origin::Seeded(seed), &mut src)?;
    }
    if let Some(dir) = &ctx.tree {
        walk(dir, &mut |path| {
            let name = path.as_os_str().as_bytes().to_vec();
            let mut src = crate::scratch::FileSource::open(&dir.join(path))?;
            add(name, Origin::Tree, &mut src)
        })?;
    }
    pages.end(s)?;
    table.flush()?;
    Ok(Files {
        table,
        root: pages.last,
    })
}

/// The buffer of a check.
const CHECK: usize = 256 << 10;

/// Reads a whole file and compares it with its source.
fn check_file(s: &dyn Session, f: &FileRec, tree: Option<&Path>) -> Run<()> {
    let name = || String::from_utf8_lossy(&f.name).into_owned();
    let mut src = source(f, tree)?;
    let mut want = vec![0; CHECK.min(f.stream.len as usize)];
    let mut got = want.clone();
    let mut off = 0;
    while off < f.stream.len {
        let n = (f.stream.len - off).min(want.len() as u64) as usize;
        src.read_at(off, &mut want[..n])?;
        let read = s.read_stream(&f.stream, off, &mut got[..n]);
        let read = read.map_err(|e| Failure::Check(format!("the file {}: {e}", name())))?;
        check(read == n && got[..n] == want[..n], || {
            format!("the file {} is wrong at {off}", name())
        })?;
        off += n as u64;
    }
    Ok(())
}

/// The head is the one of the last commit.
fn check_head(s: &dyn Session, root: Option<ObjId>) -> Run<()> {
    let head = s.head()?.map(|(h, _)| h.root);
    check(head == Some(root), || "the head is not the last one".into())
}

fn w1(ctx: &Ctx<'_>) -> Run<Outcome> {
    let world = (ctx.make)()?;
    let s = ctx.open_new(&world)?;
    let mark = Mark::new(&*world);
    let files = seed(ctx, &*s)?;
    let cost = mark.cost(&*world);
    let checks = || {
        check_head(&*s, files.root)?;
        (0..files.table.len())
            .try_for_each(|i| check_file(&*s, &files.table.get(i)?, ctx.tree.as_deref()))
    };
    outcome(cost.metrics(), checks())
}

/// The bytes of a read that are compared. More would be in the CPU time.
const PEEK: usize = 64;

fn w2(ctx: &Ctx<'_>) -> Run<Outcome> {
    let world = (ctx.make)()?;
    let (s, files) = ctx.seeded(&world)?;
    let z = &ctx.sizes;
    check(files.table.len() > 0, || "there is no file to read".into())?;
    // Another stream of choices than the seed of the files.
    let mut rng = Rng::new(z.seed ^ 2);
    let mut buf = vec![0; z.read_max as usize];
    let mark = Mark::new(&*world);
    for i in 0..z.reads {
        let f = files.table.get(rng.below(files.table.len()))?;
        let StreamRef { len, .. } = f.stream;
        let n = (z.read_min + rng.below(z.read_max - z.read_min + 1)).min(len);
        let off = rng.below(len - n + 1);
        let buf = &mut buf[..n as usize];
        let got = s.read_stream(&f.stream, off, buf)?;
        check(got == buf.len(), || {
            format!("read {i}: {got} bytes, not {n}")
        })?;
        if let Origin::Seeded(seed) = f.origin {
            let mut want = [0; PEEK];
            let want = &mut want[..PEEK.min(got)];
            SeededSource::new(seed, len).read_at(off, want)?;
            check(buf.starts_with(want), || format!("read {i} is wrong"))?;
        }
    }
    let cost = mark.cost(&*world);
    outcome(cost.metrics(), Ok(()))
}
