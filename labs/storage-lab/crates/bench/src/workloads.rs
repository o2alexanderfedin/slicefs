//! The workloads. Each one is defined here once and sees a candidate only
//! through the facade.
//!
//! Every run starts on an empty store. W2, W4 and N1 seed the W1 files first;
//! that part is not measured. The session is opened again between the two
//! parts.

use crate::config::Sizes;
use crate::measure::Mark;
use crate::report::Metric;
use crate::scratch::{FileRec, ID, Origin, Sorter, Table, source, walk};
use crate::{Failure, Run, check, counts, crash_loop, io};
use clap::ValueEnum;
use lab_facade::{
    Candidate, ErrorKind, Exec, GcReport, GcTicket, HeadRecord, ObjId, OpenMode, Rng, SeededSource,
    Session, Source, StoreError, StreamRef, Version, World, exists_all, get_all, names, put_all,
};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The workloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Workload {
    /// Seeds a tree.
    W1,
    /// Random reads.
    W2,
    /// Small writes, each with an fsync.
    W3,
    /// Removes half of the files, then a full GC.
    W4Full,
    /// Removes half of the files, then a GC with W3 beside it.
    W4Online,
    /// The call counts of five operations.
    N1,
    /// The requests of a ref change.
    D3,
    /// The crash loop.
    W5,
}

impl Workload {
    /// The name on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Workload::W1 => "w1",
            Workload::W2 => "w2",
            Workload::W3 => "w3",
            Workload::W4Full => "w4-full",
            Workload::W4Online => "w4-online",
            Workload::N1 => "n1",
            Workload::D3 => "d3",
            Workload::W5 => "w5",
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
    /// The switch of an injected latency. The set-up and the checks do not
    /// wait.
    pub latency_on: Arc<AtomicBool>,
    /// The sizes.
    pub sizes: Sizes,
    /// A tree for W1.
    pub tree: Option<PathBuf>,
    /// A shell command that runs between the set-up and the measured part,
    /// for example to drop the caches of the system.
    pub after_setup: Option<String>,
    /// Gives the command of the child of a W5 round.
    pub spawn: &'a dyn Fn(u64) -> Run<Command>,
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
        Workload::W3 => w3(ctx),
        Workload::W4Full => w4_full(ctx),
        Workload::W4Online => w4_online(ctx),
        Workload::N1 => counts::n1(ctx),
        Workload::D3 => counts::d3(ctx),
        Workload::W5 => w5(ctx),
    }
}

/// The checks after the measured part do not stop the report.
pub(crate) fn outcome(metrics: Vec<Metric>, checks: Run<()>) -> Run<Outcome> {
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
    pub(crate) fn open_new(&self, world: &Arc<dyn World>) -> Run<Arc<dyn Session>> {
        let s = self.open(world)?;
        if s.head()?.is_some() {
            return Err(Failure::Usage("the store is not empty".into()));
        }
        Ok(s)
    }

    /// Does a part that is not measured, with no injected latency.
    pub(crate) fn quiet<T>(&self, part: impl FnOnce() -> Run<T>) -> Run<T> {
        self.latency_on.store(false, Ordering::SeqCst);
        let got = part();
        self.latency_on.store(true, Ordering::SeqCst);
        got
    }

    /// Seeds the W1 files, then opens the store again.
    pub(crate) fn seeded(&self, world: &Arc<dyn World>) -> Run<(Arc<dyn Session>, Files)> {
        self.quiet(|| {
            let s = self.open_new(world)?;
            let files = seed(self, &*s)?;
            s.close()?;
            drop(s);
            self.between()?;
            Ok((self.open(world)?, files))
        })
    }

    /// Runs the command between the set-up and the measured part.
    fn between(&self) -> Run<()> {
        let Some(command) = &self.after_setup else {
            return Ok(());
        };
        let status = Command::new("sh")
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
pub(crate) struct Head {
    number: u64,
    version: Option<Version>,
}

impl Head {
    pub(crate) fn of(s: &dyn Session) -> Run<Head> {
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

    pub(crate) fn commit(
        &mut self,
        s: &dyn Session,
        root: Option<ObjId>,
        payload: Vec<u8>,
    ) -> Run<()> {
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

/// One file in an object of the list.
fn entry(f: &FileRec, out: &mut Vec<u8>) {
    out.extend_from_slice(&(f.name.len() as u32).to_le_bytes());
    out.extend_from_slice(&f.name);
    out.extend_from_slice(&f.stream.root.0);
    out.extend_from_slice(&f.stream.len.to_le_bytes());
}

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
        entry(f, &mut self.buf);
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
pub(crate) struct Files {
    table: Table,
    root: Option<ObjId>,
}

/// A log-uniform size.
fn size(rng: &mut Rng, min: u64, max: u64) -> u64 {
    let u = rng.next_u64() as f64 / u64::MAX as f64;
    let n = min as f64 * (max as f64 / min as f64).powf(u);
    (n as u64).clamp(min, max)
}

/// Writes the files of W1 in the sorted order of their paths: `big`, `random`,
/// then the tree, which counts as a directory of the name `tree`.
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

/// The list of files can be read from its last object back and holds every
/// `step`-th file of the table.
fn check_list(s: &dyn Session, root: Option<ObjId>, table: &Table, step: u64) -> Run<()> {
    let wrong = || "the list of files is wrong".to_string();
    let mut left = table.len().div_ceil(step);
    let mut at = root;
    while let Some(id) = at {
        let mut page = Vec::new();
        get_all(s, &[id], Exec::Auto, &mut |_, d| {
            page.extend_from_slice(d.unwrap_or(&[]));
            Ok(())
        })?;
        let Some((before, names)) = page.split_first_chunk::<ID>() else {
            return Err(Failure::Check(wrong()));
        };
        // From the last name back, each one must be the end of the rest.
        let mut rest = names;
        while !rest.is_empty() {
            check(left > 0, wrong)?;
            left -= 1;
            let mut want = Vec::new();
            entry(&table.get(left * step)?, &mut want);
            match rest.strip_suffix(want.as_slice()) {
                Some(front) => rest = front,
                None => return Err(Failure::Check(wrong())),
            }
        }
        at = (*before != [0; ID]).then_some(ObjId(*before));
    }
    check(left == 0, wrong)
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
        check_list(&*s, files.root, &files.table, 1)?;
        (0..files.table.len())
            .try_for_each(|i| check_file(&*s, &files.table.get(i)?, ctx.tree.as_deref()))
    };
    outcome(cost.metrics(), ctx.quiet(checks))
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

/// The bytes of one W3 write. The first 8 are its number.
fn write_data(z: &Sizes, i: u64) -> Run<Vec<u8>> {
    let mut data = vec![0; z.write_bytes as usize];
    SeededSource::new(z.seed ^ 3 ^ i.rotate_left(32), z.write_bytes).read_at(0, &mut data)?;
    data[..8].copy_from_slice(&i.to_le_bytes());
    Ok(data)
}

/// Makes the writes of W3. Each one is a log record with an fsync. A commit
/// stores the data of its writes as objects, and a root: the id of the root
/// before it (zeros in the first one) and the ids of the data. So every
/// committed write can be reached from the head.
fn write_part(z: &Sizes, s: &dyn Session, head: &mut Head, payload: &[u8]) -> Run<()> {
    let root_bytes = (z.commit_every + 1) * ID as u64;
    if root_bytes > s.info().max_object_bytes as u64 {
        return Err(Failure::Usage(
            "commit-every is too large for one root object".into(),
        ));
    }
    let mut held: Vec<Vec<u8>> = Vec::new();
    let mut before = [0; ID];
    let mut ids = Vec::new();
    for i in 0..z.writes {
        let data = write_data(z, i)?;
        s.log_append(&data)?;
        s.fsync()?;
        held.push(data);
        if held.len() as u64 == z.commit_every {
            let items: Vec<&[u8]> = held.iter().map(Vec::as_slice).collect();
            put_all(s, &items, &mut ids)?;
            let mut root = before.to_vec();
            root.extend(ids.iter().flat_map(|id| id.0));
            put_all(s, &[&root], &mut ids)?;
            check(ids.len() == 1, || "a put gave no id".into())?;
            before = ids[0].0;
            head.commit(s, Some(ids[0]), payload.to_vec())?;
            held.clear();
        }
    }
    Ok(())
}

/// Every write of W3 is there: the committed ones from the head back, the
/// later ones in the log, each once.
fn check_writes(z: &Sizes, s: &dyn Session, payload: &[u8]) -> Run<()> {
    let commits = z.writes / z.commit_every;
    let head = s.head()?.map(|(h, _)| h);
    let mut at = head.as_ref().and_then(|h| h.root);
    if commits > 0 {
        check(head.is_some_and(|h| h.payload == payload), || {
            "the head is not the last one".into()
        })?;
    }
    for c in (0..commits).rev() {
        let lost = || format!("commit {c} of the writes cannot be read");
        let mut root = Vec::new();
        if let Some(id) = at {
            get_all(s, &[id], Exec::Auto, &mut |_, d| {
                root.extend_from_slice(d.unwrap_or(&[]));
                Ok(())
            })?;
        }
        let (ids, rest) = root.as_chunks::<ID>();
        check(
            rest.is_empty() && ids.len() as u64 == z.commit_every + 1,
            lost,
        )?;
        let data: Vec<ObjId> = ids[1..].iter().map(|c| ObjId(*c)).collect();
        let mut good = 0;
        let mut first_error = None;
        get_all(s, &data, Exec::Auto, &mut |k, d| {
            match write_data(z, c * z.commit_every + k as u64) {
                Ok(want) if d == Some(want.as_slice()) => good += 1,
                Ok(_) => {}
                Err(e) => first_error = Some(e),
            }
            Ok(())
        })?;
        if let Some(e) = first_error {
            return Err(e);
        }
        check(good == z.commit_every, lost)?;
        at = Some(ObjId(ids[0]));
    }
    check_log(z, s, commits * z.commit_every)
}

/// The log has the writes from `next` on, each once and in order.
fn check_log(z: &Sizes, s: &dyn Session, mut next: u64) -> Run<()> {
    let mut bad = None;
    s.replay(&mut |_, rec| {
        match write_data(z, next) {
            Ok(want) if want == rec => {}
            Ok(_) => {
                bad.get_or_insert(Failure::Check(format!("the log record of write {next}")));
            }
            Err(e) => {
                bad.get_or_insert(e);
            }
        }
        next += 1;
        Ok(())
    })?;
    match bad {
        Some(e) => Err(e),
        None => check(next == z.writes, || {
            format!("the log ends at write {next}, not {}", z.writes)
        }),
    }
}

fn w5(ctx: &Ctx<'_>) -> Run<Outcome> {
    let report = crash_loop::run(&crash_loop::Plan {
        candidate: ctx.candidate,
        make: ctx.make,
        seed: ctx.sizes.crash_seed,
        rounds: ctx.sizes.rounds,
        kill_ms: ctx.sizes.kill_ms,
        spawn: ctx.spawn,
    })?;
    let bad = report.bad.join("; ");
    outcome(report.metrics(), check(report.bad.is_empty(), || bad))
}

fn w3(ctx: &Ctx<'_>) -> Run<Outcome> {
    let world = (ctx.make)()?;
    let s = ctx.open_new(&world)?;
    let mut head = Head::of(&*s)?;
    let mark = Mark::new(&*world);
    write_part(&ctx.sizes, &*s, &mut head, b"w3")?;
    let cost = mark.cost(&*world);
    let checks = || check_writes(&ctx.sizes, &*s, b"w3");
    outcome(cost.metrics(), ctx.quiet(checks))
}

/// The list of files with no file of an odd index, as new objects and
/// commits. `live` gets the ids of these objects.
fn remove_half(s: &dyn Session, files: &Files, live: &mut Sorter) -> Run<Pages> {
    let mut pages = Pages::new(s)?;
    for i in (0..files.table.len()).step_by(2) {
        pages.add(s, &files.table.get(i)?)?;
    }
    pages.end(s)?;
    // From the last object back, as a mark of the caller does it.
    let mut at = pages.last;
    while let Some(id) = at {
        live.push(&id)?;
        let mut before = [0; ID];
        get_all(s, &[id], Exec::Auto, &mut |_, d| {
            if let Some(b) = d.and_then(|d| d.first_chunk::<ID>()) {
                before = *b;
            }
            Ok(())
        })?;
        at = (before != [0; ID]).then_some(ObjId(before));
    }
    Ok(pages)
}

/// The most ids of one `gc_feed`.
const FEED: usize = 1024;

/// Feeds the live set and ends the GC.
pub(crate) fn feed_and_finish(s: &dyn Session, t: GcTicket, live: Sorter) -> Run<GcReport> {
    feed(s, t, live)?;
    Ok(s.gc_finish(t, Exec::Auto)?)
}

/// Feeds the live set in ascending batches.
pub(crate) fn feed(s: &dyn Session, t: GcTicket, live: Sorter) -> Run<()> {
    let n = s.info().max_batch_items.clamp(1, FEED);
    let mut batch = Vec::with_capacity(n);
    live.finish(&mut |id| {
        batch.push(*id);
        if batch.len() == n {
            s.gc_feed(t, &batch)?;
            batch.clear();
        }
        Ok(())
    })?;
    if !batch.is_empty() {
        s.gc_feed(t, &batch)?;
    }
    Ok(())
}

/// Marks the live files, then feeds and ends the GC.
fn collect(s: &dyn Session, files: &Files, t: GcTicket, mut live: Sorter) -> Run<GcReport> {
    for i in (0..files.table.len()).step_by(2) {
        let mut bad = None;
        s.stream_objects(&files.table.get(i)?.stream, &mut |id| {
            live.push(id).map_err(|e| {
                bad = Some(e);
                StoreError::new(ErrorKind::Io, "live set")
            })
        })
        .map_err(|e| bad.take().unwrap_or(e.into()))?;
    }
    feed_and_finish(s, t, live)
}

/// The live files can be read and the dead ones are gone.
fn check_collected(
    ctx: &Ctx<'_>,
    s: &dyn Session,
    files: &Files,
    list: Option<ObjId>,
    report: GcReport,
    copied: u64,
) -> Run<()> {
    check_list(s, list, &files.table, 2)?;
    for i in (0..files.table.len()).step_by(2) {
        check_file(s, &files.table.get(i)?, ctx.tree.as_deref())?;
    }
    let mut dead = Vec::new();
    let mut found = Vec::new();
    let mut any = false;
    for i in (1..files.table.len()).step_by(2) {
        let f = files.table.get(i)?;
        // Two files of the tree can have the same bytes.
        if f.origin != Origin::Tree {
            dead.push(f.stream.root);
            any = true;
        }
        if dead.len() == FEED || i + 2 >= files.table.len() {
            exists_all(s, &dead, Exec::Auto, &mut found)?;
            check(!found.contains(&true), || {
                "a removed file is still there".into()
            })?;
            dead.clear();
        }
    }
    check(!any || report.removed_objects > 0, || {
        "the GC removed nothing".into()
    })?;
    check(report.copied_bytes <= copied, || {
        format!(
            "the GC copied {} bytes but counted {copied}",
            report.copied_bytes
        )
    })
}

fn w4_full(ctx: &Ctx<'_>) -> Run<Outcome> {
    let world = (ctx.make)()?;
    let (s, files) = ctx.seeded(&world)?;
    let mut live = Sorter::new()?;
    let mark = Mark::new(&*world);
    let pages = remove_half(&*s, &files, &mut live)?;
    let ticket = s.gc_begin()?;
    let report = collect(&*s, &files, ticket, live)?;
    let cost = mark.cost(&*world);
    let copied = cost.count(names::GC_COPY_BYTES);
    let checks = || {
        check_head(&*s, pages.last)?;
        check_collected(ctx, &*s, &files, pages.last, report, copied)
    };
    outcome(cost.metrics(), ctx.quiet(checks))
}

fn w4_online(ctx: &Ctx<'_>) -> Run<Outcome> {
    let world = (ctx.make)()?;
    let (s, files) = ctx.seeded(&world)?;
    let mut live = Sorter::new()?;
    let mark = Mark::new(&*world);
    let mut pages = remove_half(&*s, &files, &mut live)?;
    // The head of a W3 commit still names the list of the files.
    let payload = pages.last.map_or(Vec::new(), |id| id.0.to_vec());
    // Before the first write: an object that is put later is pinned.
    let ticket = s.gc_begin()?;
    let report = std::thread::scope(|scope| {
        let gc = scope.spawn(|| collect(&*s, &files, ticket, live));
        let wrote = write_part(&ctx.sizes, &*s, &mut pages.head, &payload);
        let report = gc
            .join()
            .map_err(|_| Failure::Check("the GC thread panicked".into()))?;
        wrote.and(report)
    })?;
    let cost = mark.cost(&*world);
    let copied = cost.count(names::GC_COPY_BYTES);
    let checks = || {
        check_writes(&ctx.sizes, &*s, &payload)?;
        check_collected(ctx, &*s, &files, pages.last, report, copied)
    };
    outcome(cost.metrics(), ctx.quiet(checks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Scale, SizeArgs};
    use crate::latency::LatencyWorld;
    use lab_facade::{CrashModel, WorldSpec};
    use lab_stub::Stub;
    use std::time::Duration;

    #[test]
    fn the_set_up_and_the_checks_do_not_wait() {
        let on = Arc::new(AtomicBool::new(true));
        let spec = WorldSpec {
            model: CrashModel::AckDurable,
            payload_on_disk: false,
            seed: 1,
        };
        let mem = lab_world::FaultWorld::new(spec, None, None);
        let world = LatencyWorld::switched(mem, Duration::ZERO, on.clone());
        let made = world.clone();
        let mut sizes = SizeArgs::default().sizes(Scale::Smoke);
        sizes.reads = 1;
        sizes.read_max = sizes.read_min;
        let ctx = Ctx {
            candidate: &Stub::default(),
            make: &move || Ok(made.clone()),
            latency_on: on.clone(),
            sizes,
            tree: None,
            after_setup: None,
            spawn: &|_| unreachable!("no child"),
        };
        assert!(w2(&ctx).unwrap().bad.is_none());
        // One read: some nodes and a leaf or two.
        assert!((1..10).contains(&world.waits()), "{}", world.waits());
        assert!(on.load(Ordering::SeqCst));
    }
}
