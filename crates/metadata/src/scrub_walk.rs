//! The walk of one commit for `slicefs scrub`.
//!
//! [`scrub_commit`] reads every object that a commit reaches, one time each,
//! and checks it: the engine checks the hash of each object that it reads. It
//! does not use `storage_engine::walk`, which keeps a set of every id and so
//! grows with the object count. Here the memory is fixed:
//!
//! - The node objects (the commit, the root record, the prolly nodes of the five
//!   maps, the manifest pages and the SFM1 nodes of the files) are walked depth
//!   first. A set of the ids that were visited keeps a node that many parents
//!   link to from being read again. The set holds at most [`MAX_VISITED`] ids
//!   (about 70 MiB); when it is full it is emptied, and a node that is seen
//!   again after that is walked again. The walk is then slower, and no object is
//!   missed.
//! - The chunks (kind `K_CHUNK`) are the most objects, and they never go in that
//!   set. Their ids go to an external sorter (`object_core::extsort`, temp files
//!   in the scratch directory, 4 MiB of RAM), which returns them in order and
//!   with no repeats. A chunk that many files share is read one time.
//! - The reads go in batches (`Reader::get_many`) that a byte budget bounds,
//!   with the length that the table of the pack gives (`Reader::len_of`), so a
//!   store with 16 MiB chunks does not read a batch of 16 MiB chunks.
//!
//! Damage is a [`Finding`], never an `Err`. `Err` means that scrub could not run
//! (a sorter cannot write, the hold of the commit is lost).
//!
//! The three problems stay apart: an object that no pack of the commit has is
//! `Missing`; one that a pack has and whose bytes do not match its id is
//! `Damaged`; a read that the backend failed is `Io`. An I/O error is never
//! reported as damage.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use chunk_store::extsort::{MERGE_FAN_IN, SORT_CHUNK_BYTES, SortCfg, Sorter, TmpDir};
use chunk_store::{ID_LEN, ObjectId};
use std::sync::Arc;
use storage::ErrorKind;
use storage_engine::{Error, Reader, Refs};

use crate::kinds::K_CHUNK;

/// The most node ids that the walk remembers.
pub const MAX_VISITED: usize = 1_000_000;

/// The bytes that one batch of reads holds, at most (one object can be more:
/// it is a batch by itself).
const BATCH_BYTES: u64 = 32 << 20;

/// The objects of one batch, at most.
const BATCH_IDS: usize = 256;

/// How often the walk renews the hold of the reader.
const RENEW_EVERY: Duration = Duration::from_secs(10);

/// What is wrong with an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// No pack of the commit has the object.
    Missing,
    /// A pack has the object and its bytes are wrong (the hash does not match
    /// the id, or the stored form does not decode), or the object is no valid
    /// node of its kind.
    Damaged,
    /// The backend failed the read. The object can be whole.
    Io,
}

/// An object that scrub could not verify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub id: ObjectId,
    /// The kind of the object, from the link that reached it.
    pub kind: u8,
    pub problem: Problem,
    /// The commit object that reaches it (the hex of its id): the caller maps
    /// it to the refs that name that commit.
    pub via: String,
    /// What the engine said.
    pub detail: String,
}

/// What a walk read with no error.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScrubCounts {
    /// The node objects. A node that was seen again after the visited set was
    /// emptied counts again.
    pub nodes: u64,
    /// The unique chunks.
    pub chunks: u64,
}

impl ScrubCounts {
    /// All objects that were read with no error.
    pub fn objects(&self) -> u64 {
        self.nodes + self.chunks
    }
}

/// The limits of a walk. A test sets smaller ones.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// The most ids of the visited set.
    pub visited: usize,
    /// How often the hold is renewed.
    pub renew_every: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { visited: MAX_VISITED, renew_every: RENEW_EVERY }
    }
}

/// Reads and checks every object that the commit of `reader` reaches (the links
/// come from `refs`), and gives each object that cannot be verified to `f`. The
/// temp files of the sorter are in a new directory below `scratch`, and are
/// removed at the end, also on an error.
///
/// The reader should have a hold (`Reader::open_branch(.., true)`) when a
/// collector can run: the walk renews it.
///
/// # Errors
///
/// `Err` only when the walk cannot go on: a temp file cannot be written, the
/// hold is lost, or an index read fails.
pub fn scrub_commit(reader: &Reader, refs: &dyn Refs, scratch: &Path, f: &mut dyn FnMut(Finding)) -> io::Result<ScrubCounts> {
    scrub_with(reader, refs, scratch, f, Limits::default())
}

/// [`scrub_commit`] with the limits `limits`.
pub fn scrub_with(reader: &Reader, refs: &dyn Refs, scratch: &Path, f: &mut dyn FnMut(Finding), limits: Limits) -> io::Result<ScrubCounts> {
    let cfg = SortCfg { chunk_records: SORT_CHUNK_BYTES / ID_LEN, fan_in: MERGE_FAN_IN };
    let tmp = TmpDir::new(scratch)?;
    let mut walk = Walk {
        reader,
        refs,
        f,
        via: reader.commit().root.to_hex(),
        limits,
        visited: HashSet::new(),
        chunks: Some(Sorter::new(Arc::new(tmp), "scrub-chunks", cfg)),
        counts: ScrubCounts::default(),
        renewed: Instant::now(),
    };
    walk.nodes()?;
    walk.chunks()
}

struct Walk<'a> {
    reader: &'a Reader,
    refs: &'a dyn Refs,
    f: &'a mut dyn FnMut(Finding),
    via: String,
    limits: Limits,
    visited: HashSet<ObjectId>,
    chunks: Option<Sorter<ID_LEN>>,
    counts: ScrubCounts,
    renewed: Instant,
}

/// The error of a hold that is gone: what a collector could free is no damage,
/// so the scrub stops.
fn lost() -> io::Error {
    io::Error::other("the hold on the commit is lost: the collector may have freed it; run scrub again")
}

fn io_of(e: Error) -> io::Error {
    match e {
        Error::Io(e) => e,
        e => io::Error::other(e.to_string()),
    }
}

impl Walk<'_> {
    /// Gives an object that its link says is of `kind` to the next pass: a
    /// chunk to the sorter, a node to `stack` when it was not visited yet.
    fn reach(&mut self, stack: &mut Vec<(ObjectId, u8)>, id: ObjectId, kind: u8) -> io::Result<()> {
        if kind == K_CHUNK {
            return self.chunks.as_mut().expect("the sorter is there until the chunk pass").push(id.0);
        }
        if self.visited.contains(&id) {
            return Ok(());
        }
        if self.visited.len() >= self.limits.visited {
            self.visited.clear();
        }
        self.visited.insert(id);
        stack.push((id, kind));
        Ok(())
    }

    /// The depth first walk of the nodes.
    fn nodes(&mut self) -> io::Result<()> {
        let mut stack = Vec::new();
        let commit = self.reader.commit();
        let (root, kind) = (commit.root, commit.kind);
        self.reach(&mut stack, root, kind)?;
        while !stack.is_empty() {
            let items = self.take(&mut stack)?;
            let data = self.read(&items)?;
            for ((id, kind), data) in items.into_iter().zip(data) {
                let Some(data) = data else { continue };
                match self.refs.refs(kind, &data) {
                    Ok(links) => {
                        self.counts.nodes += 1;
                        for (to, to_kind) in links {
                            self.reach(&mut stack, to, to_kind)?;
                        }
                    }
                    Err(e) => self.find(id, kind, Problem::Damaged, e.to_string()),
                }
            }
        }
        Ok(())
    }

    /// Takes objects off `stack` until a batch is full. An object that no pack
    /// has is a finding at once, and is not in the batch.
    fn take(&mut self, stack: &mut Vec<(ObjectId, u8)>) -> io::Result<Vec<(ObjectId, u8)>> {
        let mut out = Vec::new();
        let mut bytes = 0u64;
        while out.len() < BATCH_IDS {
            let Some(&(id, kind)) = stack.last() else { break };
            let Some(len) = self.reader.len_of(&id).map_err(io_of)? else {
                stack.pop();
                self.find(id, kind, Problem::Missing, "no pack of the commit has the object".into());
                continue;
            };
            if !out.is_empty() && bytes + u64::from(len) > BATCH_BYTES {
                break;
            }
            stack.pop();
            bytes += u64::from(len);
            out.push((id, kind));
        }
        Ok(out)
    }

    /// The chunks, in the order of their ids and with no repeat.
    fn chunks(&mut self) -> io::Result<ScrubCounts> {
        let sorted = self.chunks.take().expect("the sorter is there until the chunk pass").finish()?;
        let mut ids = sorted.reader()?;
        let mut batch: Vec<(ObjectId, u8)> = Vec::new();
        let mut bytes = 0u64;
        while let Some(rec) = ids.next_rec()? {
            let id = ObjectId(rec);
            let Some(len) = self.reader.len_of(&id).map_err(io_of)? else {
                self.find(id, K_CHUNK, Problem::Missing, "no pack of the commit has the object".into());
                continue;
            };
            if !batch.is_empty() && (bytes + u64::from(len) > BATCH_BYTES || batch.len() >= BATCH_IDS) {
                self.chunk_batch(&batch)?;
                batch.clear();
                bytes = 0;
            }
            bytes += u64::from(len);
            batch.push((id, K_CHUNK));
        }
        self.chunk_batch(&batch)?;
        Ok(self.counts)
    }

    fn chunk_batch(&mut self, batch: &[(ObjectId, u8)]) -> io::Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let read = self.read(batch)?;
        self.counts.chunks += read.iter().flatten().count() as u64;
        Ok(())
    }

    /// Reads a batch. A batch that fails is read again object by object, so one
    /// bad object does not hide the others. An object that cannot be read is a
    /// finding and `None`.
    fn read(&mut self, items: &[(ObjectId, u8)]) -> io::Result<Vec<Option<Vec<u8>>>> {
        self.renew()?;
        let ids: Vec<ObjectId> = items.iter().map(|(id, _)| *id).collect();
        match self.reader.get_many(&ids) {
            Ok(data) => Ok(data.into_iter().map(Some).collect()),
            Err(Error::LeaseLost) => Err(lost()),
            Err(_) => items.iter().map(|(id, kind)| self.read_one(*id, *kind)).collect(),
        }
    }

    fn read_one(&mut self, id: ObjectId, kind: u8) -> io::Result<Option<Vec<u8>>> {
        match self.reader.get(&id) {
            Ok(data) => Ok(Some(data)),
            Err(Error::LeaseLost) => Err(lost()),
            Err(e) => {
                let problem = match &e {
                    Error::Missing(_) => Problem::Missing,
                    Error::Corrupt(_) => match self.reader.len_of(&id).map_err(io_of)? {
                        Some(_) => Problem::Damaged,
                        None => Problem::Missing,
                    },
                    Error::Store(s) if s.kind == ErrorKind::Corrupt => Problem::Damaged,
                    _ => Problem::Io,
                };
                self.find(id, kind, problem, e.to_string());
                Ok(None)
            }
        }
    }

    /// Renews the hold when it is time.
    fn renew(&mut self) -> io::Result<()> {
        if self.renewed.elapsed() < self.limits.renew_every {
            return Ok(());
        }
        self.renewed = Instant::now();
        match self.reader.renew() {
            Ok(()) => Ok(()),
            Err(Error::LeaseLost) => Err(lost()),
            Err(e) => Err(io_of(e)),
        }
    }

    fn find(&mut self, id: ObjectId, kind: u8, problem: Problem, detail: String) {
        (self.f)(Finding { id, kind, problem, via: self.via.clone(), detail });
    }
}
