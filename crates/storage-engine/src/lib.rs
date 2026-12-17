//! A store of objects that many writers on many hosts share.
//!
//! - A [`Writer`] stores objects. It publishes a tag, which is made one time,
//!   or it commits to a branch, which has one writer at a time.
//! - A [`Reader`] reads one commit, which never changes under it.
//! - [`collect`] deletes what nobody needs, beside all of them.
//!
//! The protocol, and why it is safe, is in
//! `docs/design/storage-many-writers.md`.

mod branch_log;
mod buffers;
mod chunk_cache;
pub mod build;
mod codecs;
mod collect;
pub mod dedup;
mod error;
mod fetch;
#[cfg(feature = "index-internals")]
pub mod index;
#[cfg(not(feature = "index-internals"))]
mod index;
mod manual_clock;
pub mod liveness;
mod pack;
pub mod pack_list;
mod reader;
mod record;
pub mod snapshot;
pub mod snap_make;
mod slots;
mod snap_file;
mod store;
mod writer;

#[cfg(feature = "conformance")]
pub mod conformance;

pub use branch_log::{BranchLog, DirHome, LogHome, Locked, OnDead, OnForce, OnWait, OpenOptions, WaitInfo, read_aside, read_records};
pub use buffers::{Buffers, BUFFER_CLASSES, DEFAULT_BUFFER_BYTES};
pub use codecs::{CodecStats, Codecs, DEFAULT_CODECS};
pub use collect::{CollectOptions, Collected, collect, collect_until};
pub use dedup::DedupMap;
pub use error::{Error, Result};
pub use fetch::Fetched;
pub use liveness::{Alive, HostIds, Verdict, judge};
pub use object_core::ObjectId;
pub use pools::{BufferPool, BufferStats, ByteClasses, NoBuffers, Poison, POISON, PooledBuf};
pub use pack::{object_id, BIG_OBJECT};
pub use pack::{Origin, Table, key_of, read_table};
/// The check of an object where it lies: for the read path and its tests.
pub use pack::check_into;
/// The place of an object in a pack: in the index, in
/// `benchmarks/index-bench`, and in the location table of a snapshot object.
pub use pack::Loc;
pub use storage::WriterId;
pub use reader::{Reader, walk};
pub use chunk_cache::{chunk_charge, new_chunk_cache, ChunkCache, ChunkHandle, CHUNK_CACHE_SHARDS};
pub use slots::{slot_lock_stats, SharedChunk, SlotOwner, SlotStats, Slots, DEFAULT_SLOT_BYTES};
pub use record::Commit;
pub use manual_clock::{ManualClock, SETTLE_CAP, SLEEP_CAP};
pub use store::{Clock, HoldWatch, InScope, LoopTrack, Refs, SliceScope, Store, SystemClock, TICK, Tuning};
pub use writer::{Stream, Take, Writer};
