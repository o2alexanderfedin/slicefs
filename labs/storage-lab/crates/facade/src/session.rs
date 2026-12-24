//! The comparison surface: what SliceFS needs from storage. Design A (files),
//! design B (blobs, refs and a log) and design C (an object engine) each
//! implement [`Candidate`] and [`Session`]. This is not the product trait.
//!
//! The code of this file names no design. The test `session_names_no_design`
//! checks that. How each design can do each method:
//!
//! | Method | A (files) | B (blobs, refs, log) | C (object engine) |
//! |---|---|---|---|
//! | `info` | Gives the limits of its pack files. | Gives the limits of the blob store. | Gives the limits of the engine. |
//! | `epoch` | Reads a number from a lock file. | Reads a number from the head ref. | Gets the number from the engine at open. |
//! | `put` | Appends records to a pack file and adds index entries. | Adds records to a staged pack blob. | Sends the batch to the engine. |
//! | `get` | Reads ranges of pack files. | Reads ranges of pack blobs. | Asks the engine, which can decompress and check. |
//! | `exists` | Looks in its index. | Looks in its index on the host. | Asks the engine. |
//! | `verify` | Reads and hashes. | Reads and hashes. | Asks the engine, or reads and hashes. |
//! | `chunk` | Cuts on the host. | Cuts on the host. | Cuts on the engine when it can. |
//! | `scan` | Walks its index. | Walks its index. | Asks the engine for a page of ids. |
//! | `open_reader` | Keeps the pack file open. | Holds the pack blob back from removal. | Reads by id each time. |
//! | `write_stream` | Uses the helper of this crate, or writes one file. | Uses the helper, or one multipart upload. | Uses the helper, or an ingest call of the engine. |
//! | `read_stream` | Reads its own layout. | Reads its own layout. | Reads its own layout. |
//! | `stream_objects` | Gives the ids of its own layout. | Gives the ids of its own layout. | Gives the ids of its own layout. |
//! | `barrier` | Syncs the pack files and the directory. | Ends the open uploads. | Sends a flush. |
//! | `log_append` | Appends to a log file. | Appends to the log space. | Appends to the log space. |
//! | `fsync` | Syncs the log file. | Syncs the log space. | Syncs the log space. |
//! | `replay` | Reads log files from the covered position on. | Reads the log from the position in the head. | Reads the log from the position in the head. |
//! | `head` | Reads the head file. | Reads the head ref. | Reads the head ref or key. |
//! | `commit` | Syncs packs, then renames a new head file. | Ends uploads, then swaps the head ref. | Sends a flush, then swaps the head. |
//! | `gc_begin` | Starts to note the ids that are used. | The same, beside its index. | Tells the engine to pin used ids. |
//! | `gc_feed` | Merges the ids with its sorted index. | Merges the ids with its sorted index. | Sends the ids to the engine. |
//! | `gc_finish` | Rewrites or punches pack files. | Writes new pack blobs and removes old ones. | The engine sweeps and compacts. |
//! | `close` | Closes the files. | Ends the open uploads. | Closes the engine. |
//!
//! Rules for every method:
//!
//! - An `out` list is cleared first. After an error its content has no
//!   meaning.
//! - A call of `put`, `get`, `exists`, `verify` or `gc_feed` with more than
//!   `info().max_batch_items` items, or a `put` over a byte limit, gives
//!   Unsupported and changes nothing. [`crate::batch`] has helpers that
//!   split.
//! - Changing calls are `put`, `write_stream`, `log_append`, `commit`,
//!   `gc_begin`, `gc_feed` and `gc_finish`. In an older writer session they
//!   give CasConflict and change nothing. In a Reader session they give
//!   Unsupported.
//! - `Ambiguous` means that the outcome is unknown. The caller reads again
//!   before it tries again.
//! - [`Exec::Device`] gives Unsupported when the op is not in `info().ops`.
//!   [`Exec::Host`] always works. [`Exec::Auto`] picks one.

use crate::error::Result;

/// Receives a batch position and the bytes, if found.
pub type ReadSink<'a> = dyn FnMut(usize, Option<&[u8]>) -> Result<()> + 'a;
use crate::types::{Epoch, Lsn, ObjId, Page, Source, Version};
use crate::world::World;
use std::sync::Arc;

/// How a session is opened.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenMode {
    /// May change the store. It starts a new epoch.
    Writer,
    /// Only reads.
    Reader,
}

/// Where an operation runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Exec {
    /// The candidate picks.
    Auto,
    /// On the host.
    Host,
    /// On the device, or Unsupported.
    Device,
}

/// An operation that a device can do.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Op {
    Verify,
    Sweep,
    Compact,
    Exists,
    Decompress,
    Chunk,
}

impl Op {
    /// Every operation.
    pub const ALL: [Op; 6] = [
        Op::Verify,
        Op::Sweep,
        Op::Compact,
        Op::Exists,
        Op::Decompress,
        Op::Chunk,
    ];
}

/// A set of operations.
#[derive(Clone, Copy, Debug, Default)]
pub struct OpSet(pub u32);

impl OpSet {
    /// This set and one more operation.
    #[must_use]
    pub fn with(self, op: Op) -> Self {
        OpSet(self.0 | 1 << op as u32)
    }

    /// True when the operation is in the set.
    pub fn has(self, op: Op) -> bool {
        self.0 & (1 << op as u32) != 0
    }

    /// The operations of the set.
    pub fn iter(self) -> impl Iterator<Item = Op> {
        Op::ALL.into_iter().filter(move |op| self.has(*op))
    }
}

/// What a session can do.
#[derive(Clone, Debug)]
pub struct Info {
    /// The most items of one batch.
    pub max_batch_items: usize,
    /// The most bytes of one `put`.
    pub max_batch_bytes: usize,
    /// The most bytes of one object.
    pub max_object_bytes: usize,
    /// An object is durable when `put` returns.
    pub durable_on_return: bool,
    /// What an open reader gives after its object was removed: true means
    /// the right bytes, false means NotFound or the right bytes.
    pub reads_survive_removal: bool,
    /// The operations that the device can do.
    pub ops: OpSet,
}

/// The value that a commit publishes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HeadRecord {
    /// A number that the caller picks.
    pub number: u64,
    /// The root object.
    pub root: Option<ObjId>,
    /// More bytes of the caller.
    pub payload: Vec<u8>,
}

/// The result of a check of one object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The bytes match the id.
    Good,
    /// The bytes do not match the id.
    Bad,
    /// The object does not exist.
    Missing,
}

/// The sizes of content-defined chunks (FastCDC, version 2020).
#[derive(Clone, Copy, Debug)]
pub struct ChunkParams {
    pub min: u32,
    pub avg: u32,
    pub max: u32,
}

/// One chunk of a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkRef {
    pub off: u64,
    pub len: u32,
    pub id: ObjId,
}

/// The name of a stored stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamRef {
    pub root: ObjId,
    pub len: u64,
}

/// The handle of a GC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GcTicket(pub u64);

/// What a GC did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GcReport {
    pub removed_objects: u64,
    pub removed_bytes: u64,
    pub copied_bytes: u64,
}

/// An open object. After the object was removed it gives the right bytes or
/// NotFound, as `Info::reads_survive_removal` says. It never gives wrong
/// bytes and never Corrupt for a removed object.
pub trait ObjReader: Send {
    /// The length in bytes.
    fn len(&self) -> u64;
    /// Whether this source contains zero bytes.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Fills `buf` from `off`. A range past the end is an error of kind Io.
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()>;
}

/// A design under test.
pub trait Candidate: Send + Sync {
    /// A short name.
    fn name(&self) -> &'static str;
    /// Opens the store of a world and makes it when there is none. A Writer
    /// starts a new epoch, and the sessions of older epochs can change
    /// nothing from then on. A Reader changes nothing.
    ///
    /// This holds at each removal and at each publish of an older session,
    /// not only at the start of a call. A call of an older session that has
    /// passed its check publishes no head, takes no object away that a newer
    /// session needs, and adds no log record that a newer session does not
    /// replay. A new object that such a call stores and that nobody needs is
    /// no change.
    ///
    /// A log belongs to one host. A Writer never drops or replays the log of
    /// another host, and a covered position of one log says nothing about
    /// another log.
    ///
    /// Bytes that a failed sync did not save are not saved for a later
    /// session either, when no crash came in between. It writes them again,
    /// or it does not open.
    ///
    /// Damage never shows as "does not exist". A session gives Corrupt for a
    /// damaged object. A design that cannot open a damaged store gives
    /// Corrupt at the open.
    fn open(&self, world: &Arc<dyn World>, mode: OpenMode) -> Result<Arc<dyn Session>>;
}

/// An open store. The module doc has the rules for every method.
pub trait Session: Send + Sync {
    /// What this session can do. It does not change while the session lives.
    fn info(&self) -> Info;

    /// The epoch of a Writer, or the epoch that a Reader saw at open.
    fn epoch(&self) -> Epoch;

    /// Stores objects. Content addressed: the same bytes twice give one
    /// stored object. `out` gets one id per item. An object can be read as
    /// soon as the call returns; it is durable after `barrier` or `commit`,
    /// or at once when `info().durable_on_return` is true.
    fn put(&self, items: &[&[u8]], out: &mut Vec<ObjId>) -> Result<()>;

    /// Reads objects. `sink` gets each index of `ids` once, in any order,
    /// with the bytes or with `None` for an object that does not exist.
    /// Wrong stored bytes give Corrupt. `sink` must not call the session.
    fn get(
        &self,
        ids: &[ObjId],
        via: Exec,
        sink: &mut ReadSink<'_>,
    ) -> Result<()>;

    /// Tells which objects exist. This does not pin an object in a GC.
    fn exists(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()>;

    /// Checks the bytes of objects against their ids.
    fn verify(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()>;

    /// Cuts data into chunks and names them. It stores nothing. The chunks
    /// cover the data with no gap. Sizes that the cutter does not take give
    /// Unsupported.
    fn chunk(&self, data: &[u8], p: ChunkParams, via: Exec, out: &mut Vec<ChunkRef>) -> Result<()>;

    /// Lists the ids of all objects in any order. While nothing changes, the
    /// pages give each id once.
    fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>>;

    /// Opens one object, or `None` when it does not exist.
    fn open_reader(&self, id: &ObjId) -> Result<Option<Box<dyn ObjReader>>>;

    /// Stores a stream of any length. It holds a bounded amount of data.
    /// [`crate::stream`] has a helper over `put` and `get`.
    fn write_stream(&self, src: &mut dyn Source) -> Result<StreamRef>;

    /// Reads a part of a stream and gives the number of bytes, which is less
    /// than the buffer only at the end. It holds a bounded amount of data.
    /// A missing object of the stream gives NotFound.
    fn read_stream(&self, s: &StreamRef, off: u64, buf: &mut [u8]) -> Result<usize>;

    /// Gives the ids that a live set must hold so that the stream survives
    /// a GC, the root too. An id can come more than once. The candidate
    /// picks the layout of a stream, so only it knows these ids. `f` must
    /// not call the session.
    fn stream_objects(&self, s: &StreamRef, f: &mut dyn FnMut(&ObjId) -> Result<()>) -> Result<()>;

    /// After Ok, every object that was put before the call survives a crash.
    fn barrier(&self) -> Result<()>;

    /// Adds a record to the log of this host.
    fn log_append(&self, rec: &[u8]) -> Result<Lsn>;

    /// After Ok, a crash keeps every record that was appended before the
    /// call. With no `fsync` a crash keeps a prefix of the records.
    fn fsync(&self) -> Result<()>;

    /// Gives the records of the log of this host that no commit covers, in
    /// order.
    fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()>;

    /// The published head and its version, or `None` before the first
    /// commit.
    fn head(&self) -> Result<Option<(HeadRecord, Version)>>;

    /// Publishes a head. First every object that was put before is durable,
    /// then the head changes by compare and swap: `expected` is the version
    /// of the head that this caller saw (`None`: there was no head). Else it
    /// gives CasConflict and changes nothing. After Ok the new head survives
    /// a crash. A new epoch makes older versions old, so a new session reads
    /// the head first. CasConflict is only for a compare that failed and for an
    /// older epoch, never for a server that could not decide. `Ambiguous` is
    /// only for a change whose answer got lost, or whose sync failed.
    ///
    /// It covers every log record that this session appended before the
    /// call: `replay` never gives those records again. The cover is one
    /// position, so it takes in older records of earlier sessions too. A
    /// caller replays the log before its first commit.
    fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version>;

    /// Starts a GC. An earlier GC of the session that has not ended is
    /// dropped, and its ticket then gives NotFound.
    ///
    /// These objects survive the GC:
    ///
    /// - Each object of the live set.
    /// - Each object that was put (a dedup hit too) or read through this
    ///   session after `gc_begin`, by an open reader too.
    /// - Each object of a `put`, `get` or `write_stream` of this session that
    ///   was running at `gc_begin` (the call may wait for them).
    /// - Each object that a `put` or `write_stream` of this session stored or
    ///   found before `gc_begin`, until a commit that started after that call
    ///   returned has given Ok. So a writer that is parked between a dedup
    ///   hit and the publish of its head loses no object, also when the GC
    ///   starts after the hit (S3-04).
    ///
    /// So the live set holds at least the objects of the head that is
    /// published when `gc_begin` returns. All other objects go. A design may
    /// keep a dead object for a grace bound, counted in GCs: after three
    /// whole GCs with no call that uses the object it is gone.
    fn gc_begin(&self) -> Result<GcTicket>;

    /// Adds ids to the live set. The ids ascend inside a call and over all
    /// calls of a GC; the same id twice is fine. Ids that go down give
    /// Unsupported.
    fn gc_feed(&self, t: GcTicket, sorted_live: &[ObjId]) -> Result<()>;

    /// Removes dead objects and ends the GC. After an error the ticket stays
    /// good and the call can be made again.
    fn gc_finish(&self, t: GcTicket, via: Exec) -> Result<GcReport>;

    /// Ends the session. No other call may follow. It makes nothing durable.
    fn close(&self) -> Result<()>;
}
