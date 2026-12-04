//! The facade of the storage lab: every type and trait that a candidate, a
//! world, the conformance suite and the bench driver share. The traits are
//! sync.
//!
//! - [`session`] is the comparison surface: what SliceFS needs from storage.
//!   It names no design.
//! - [`world`] and [`spaces`] are what the storage gives. They are not a
//!   contract: a candidate uses the spaces that it wants.
//! - [`faults`], [`device`] and [`kv`] are the test side of a world.

// The sink of `get` is written out: an alias would hide what it takes.
#![allow(clippy::type_complexity)]

pub mod batch;
pub mod device;
pub mod error;
pub mod faults;
pub mod kv;
pub mod marks;
pub mod meter;
pub mod rng;
pub mod session;
pub mod spaces;
pub mod stream;
pub mod types;
pub mod world;

pub use batch::{exists_all, get_all, put_all, verify_all};
pub use device::{
    CmdId, CmdStatus, Completion, DevOp, Device, DeviceCounters, DeviceInfo, Knob, RangeSet,
    SlmRange,
};
pub use error::{ErrorKind, Result, StoreError};
pub use faults::{Fault, FaultRule, Faults, RuleId};
pub use kv::{KvCond, KvInfo, KvSpace};
pub use marks::{DirMarks, Mark, MarkState, Marks, MemMarks, Words};
pub use meter::{Meter, names};
pub use rng::{Rng, SeededSource};
pub use session::{
    Candidate, ChunkParams, ChunkRef, Exec, GcReport, GcTicket, HeadRecord, Info, ObjReader, Op,
    OpSet, OpenMode, Session, StreamRef, Verdict,
};
pub use spaces::{BlobLimits, BlobSpace, LocalSpace, LogSpace, PutCond, RefSpace, Space, UploadId};
pub use types::{Epoch, Lsn, ObjId, Page, Source, Version};
pub use world::{CrashModel, Location, S3Target, World, WorldSpec};
