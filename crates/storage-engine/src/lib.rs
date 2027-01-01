//! A store of objects that many writers on many hosts share.
//!
//! - A [`Writer`] stores objects. It publishes a tag, which is made one time,
//!   or it commits to a branch, which has one writer at a time.
//! - A [`Reader`] reads one commit, which never changes under it.
//! - [`collect`] deletes what nobody needs, beside all of them.
//!
//! The protocol, and why it is safe, is in
//! `docs/design/storage-many-writers.md`.

pub mod bad_copies;
mod branch_log;
mod buffers;
pub mod build;
mod busy;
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
mod reserve;
mod record;
pub mod snapshot;
pub mod snap_make;
mod slots;
mod stall;
mod snap_file;
mod store;
pub mod store_index;
pub mod index_scrub;
pub mod tasks;
mod writer;

#[cfg(feature = "conformance")]
pub mod conformance;

pub use bad_copies::BadCopies;
pub use branch_log::{BranchLog, BranchRecord, DirHome, LogHome, Locked, OnDead, OnForce, OnWait, OpenOptions, WaitInfo, read_aside, read_records};
pub use buffers::{Buffers, BUFFER_CLASSES, DEFAULT_BUFFER_BYTES};
pub use busy::{BusyCounters, BusySnapshot};
pub use stall::{HandBack, OwnStall, Stall, StallVerdict, StopEnds, StopFlag, progress_at};
pub use reserve::{OwnerScope, SlotReservation};
pub use codecs::{CodecStats, Codecs, DEFAULT_CODECS};
pub use collect::{CollectOptions, Collected, IndexBuild, collect, collect_until, compact_index};
pub use dedup::DedupMap;
pub use error::{Error, Result};
pub use fetch::Fetched;
pub use liveness::{Alive, HostIds, Verdict, judge};
pub use object_core::ObjectId;
pub use pools::{BufferPool, BufferStats, ByteClasses, NoBuffers, Poison, POISON, PooledBuf, Shrink};
pub use pack::{object_id, BIG_OBJECT};
pub use pack::{Origin, Table, key_of, read_table};
/// The check of an object where it lies: for the read path and its tests.
pub use pack::check_into;
/// The place of an object in a pack: in the index, in
/// `benchmarks/index-bench`, and in the location table of a snapshot object.
pub use pack::Loc;
pub use storage::WriterId;
pub use reader::{Reader, walk};
pub use slots::{FetchClaim, Lookup, SharedChunk, SlotOwner, SlotStats, Slots, DEFAULT_SLOT_BYTES, DEFAULT_SLOT_CHUNKS};
pub use record::Commit;
pub use manual_clock::{ManualClock, SETTLE_CAP, SLEEP_CAP};
pub use store::{Clock, HoldWatch, InScope, LoopTrack, Refs, Siblings, SliceScope, Store, SystemClock, TICK, Tuning};
pub use writer::{Put, SlotWait, Stream, Take, Writer};
