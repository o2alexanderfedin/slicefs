//! The contract of this design: an engine of objects that takes batches. The
//! engine owns placement, index and GC. The caller owns the policy: what to
//! cut, what is live, when to commit.
//!
//! | Rule of the caller | Where it is in the contract |
//! |---|---|
//! | one call has many items | every call takes a slice, and `info()` has the limits |
//! | the caller has the newest epoch | each changing call takes an [`Epoch`] |
//! | what is live | `gc_feed` gets sorted ids; there is no callback per object |
//! | what to copy | [`GcPace`] gives numbers |
//! | where it runs | [`Exec`], and `info().ops` says what is there |
//!
//! A sink gets results inside its call. It must not call the engine.

use lab_facade::{
    ChunkParams, ChunkRef, Epoch, Exec, GcReport, ObjId, OpSet, Page, Result, Verdict,
};

/// How much of the store lives behind the contract.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    /// Ranges of bytes.
    Bytes,
    /// Keys, index, packs, sweep and compaction.
    Objects,
    /// Objects, and cutting and hashing of new data.
    Pipeline,
}

/// The limits and the abilities of an engine.
#[derive(Clone, Copy, Debug)]
pub struct EngineInfo {
    /// How much lives behind the contract.
    pub level: Level,
    /// The most items of one call.
    pub max_batch_items: usize,
    /// The most payload bytes of one put.
    pub max_batch_bytes: usize,
    /// The most bytes of one object.
    pub max_object_bytes: usize,
    /// A put is durable when it returns.
    pub durable_on_return: bool,
    /// An old epoch changes nothing.
    pub fencing: bool,
    /// The operations that a device does.
    pub ops: OpSet,
}

/// What a put did with one item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Put {
    /// It is stored now.
    New,
    /// It was there.
    Dup,
}

/// The handle of a GC. A number and no open thing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GcId(pub u64);

/// How much a GC may do.
#[derive(Clone, Copy, Debug)]
pub struct GcPace {
    /// A pack is copied when at least one byte of this many is dead.
    pub dead_one_of: u64,
    /// Small packs are put together when there are this many.
    pub small_packs: usize,
    /// The most bytes to copy.
    pub max_copy_bytes: u64,
}

impl Default for GcPace {
    fn default() -> Self {
        GcPace {
            dead_one_of: 5,
            small_packs: 8,
            max_copy_bytes: u64::MAX,
        }
    }
}

/// Takes the objects of a get, by index, in any order.
pub type Sink<'a> = dyn FnMut(usize, Option<&[u8]>) -> Result<()> + 'a;

/// The engine.
pub trait ObjectEngine: Send + Sync {
    /// The limits. They do not change.
    fn info(&self) -> EngineInfo;
    /// Stores objects. `ids` and `out` get one entry per item.
    fn put_batch(
        &self,
        ep: Epoch,
        items: &[&[u8]],
        ids: &mut Vec<ObjId>,
        out: &mut Vec<Put>,
    ) -> Result<()>;
    /// Reads objects. The bytes are checked.
    fn get_batch(&self, ids: &[ObjId], via: Exec, sink: &mut Sink<'_>) -> Result<()>;
    /// Tells which objects exist.
    fn contains_batch(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()>;
    /// Checks stored objects.
    fn verify_batch(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()>;
    /// Cuts data and names the pieces. It stores nothing.
    fn cut(&self, data: &[u8], p: ChunkParams, via: Exec, out: &mut Vec<ChunkRef>) -> Result<()>;
    /// A page of ids, in no order that the caller may use.
    fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>>;
    /// After Ok all earlier puts are durable.
    fn barrier(&self, ep: Epoch) -> Result<()>;
    /// Starts a GC. From now on each put and each get pins its objects.
    fn gc_begin(&self, ep: Epoch) -> Result<GcId>;
    /// Adds live ids, which ascend over all calls.
    fn gc_feed(&self, ep: Epoch, gc: GcId, sorted_live: &[ObjId]) -> Result<()>;
    /// Removes what is not live and not pinned.
    fn gc_finish(&self, ep: Epoch, gc: GcId, pace: GcPace, via: Exec) -> Result<GcReport>;
}
