//! A device that runs programs on its own memory, in the form of NVMe 2.0
//! computational storage.
//!
//! A program works on a range set of the device memory (SLM: subsystem local
//! memory) and gets a small parameter buffer. Numbers in ranges and
//! parameters are little endian. An id is the 33 bytes of an `ObjId`.
//!
//! | DevOp | Ranges of the set | Params | Result |
//! |---|---|---|---|
//! | VerifyHash | 0: objects one after the other; 1: out, 1 byte per object (1 good, 0 bad) | per object: id 33 B, len u32 | count of bad objects |
//! | Decompress | 0: one zstd frame; 1: out | none | bytes written |
//! | GcFilter | 0: sorted table ids (33 B each); 1: sorted live ids; 2: out bitmap, bit set = dead | table count u32, live count u32 | count of dead ids |
//! | ExistsBatch | 0: sorted table ids; 1: query ids; 2: out bitmap, bit set = found | table count u32, query count u32 | count found |
//! | CompactCopy | none (zone to zone) | target zone u32, then per range: zone u32, off u64, len u32 | offset of the first byte in the target zone |
//! | Chunk | 0: data; 1: out, per chunk: len u32, id 33 B | min, avg, max u32 | count of chunks |
//!
//! In a bitmap, item `i` is the bit `i % 8` (bit 0 is the lowest) of the
//! byte `i / 8`.

use crate::error::Result;

/// The programs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DevOp {
    VerifyHash,
    Decompress,
    GcFilter,
    ExistsBatch,
    CompactCopy,
    Chunk,
}

/// How a program behaves in a test.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Knob {
    /// It works.
    Normal,
    /// The completion is Refused and nothing is written.
    Refuse,
    /// The completion is ProgramFailed.
    Fail,
    /// The completion is Ok and the result is wrong.
    Wrong,
    /// The completion is Busy.
    Busy,
    /// No completion comes.
    LostCompletion,
}

/// A range of the device memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlmRange {
    pub off: u64,
    pub len: u64,
}

/// The handle of a range set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeSet(pub u32);

/// The handle of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CmdId(pub u64);

/// The status of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmdStatus {
    Ok,
    Refused,
    ProgramFailed,
    Busy,
    InvalidRange,
    NotActive,
    InUse,
}

/// The end of a command.
#[derive(Clone, Copy, Debug)]
pub struct Completion {
    /// The command.
    pub id: CmdId,
    /// The status.
    pub status: CmdStatus,
    /// The result of the program table. It has a meaning only with Ok.
    pub result: u64,
}

/// The limits.
#[derive(Clone, Copy, Debug)]
pub struct DeviceInfo {
    pub slm_bytes: u64,
    pub max_transfer_bytes: u64,
    pub max_ranges: u32,
    pub max_range_sets: u32,
    pub max_active: u32,
    pub max_param_bytes: u32,
    pub zones: u32,
    pub zone_bytes: u64,
}

/// The bytes that moved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceCounters {
    /// Bytes from the host to the device.
    pub host_to_device: u64,
    /// Bytes from the device to the host.
    pub device_to_host: u64,
    /// Bytes that moved inside the device.
    pub internal: u64,
    /// Submitted commands.
    pub commands: u64,
}

/// The device. The memory and the active programs are lost at a power loss;
/// zone data stays after a flush.
pub trait Device: Send + Sync {
    /// The limits.
    fn info(&self) -> DeviceInfo;
    /// The programs that the device has.
    fn programs(&self) -> Vec<DevOp>;
    /// Makes a program active or not active.
    fn activate(&self, op: DevOp, on: bool) -> Result<CmdStatus>;
    /// Appends to a zone and gives the offset, which the device picks.
    fn zone_append(&self, zone: u32, data: &[u8]) -> Result<u64>;
    /// Reads from a zone.
    fn zone_read(&self, zone: u32, off: u64, buf: &mut [u8]) -> Result<()>;
    /// Makes a zone empty.
    fn zone_reset(&self, zone: u32) -> Result<()>;
    /// After Ok, every earlier zone change survives a power loss.
    fn flush(&self) -> Result<()>;
    /// Writes to the device memory.
    fn slm_write(&self, off: u64, data: &[u8]) -> Result<()>;
    /// Reads from the device memory.
    fn slm_read(&self, off: u64, buf: &mut [u8]) -> Result<()>;
    /// Copies a zone range to the device memory, inside the device.
    fn copy_zone_to_slm(&self, zone: u32, off: u64, to: SlmRange) -> Result<()>;
    /// Appends a range of the device memory to a zone, inside the device,
    /// and gives the offset.
    fn copy_slm_to_zone(&self, from: SlmRange, zone: u32) -> Result<u64>;
    /// Makes a range set.
    fn make_range_set(&self, ranges: &[SlmRange]) -> Result<RangeSet>;
    /// Drops a range set. One that a command uses gives InUse.
    fn drop_range_set(&self, s: RangeSet) -> Result<CmdStatus>;
    /// Starts a program. Commands can end in any order.
    fn submit(&self, op: DevOp, set: RangeSet, params: &[u8]) -> Result<CmdId>;
    /// The end of one command, or `None` when no command has ended.
    fn poll(&self) -> Option<Completion>;
    /// The counters.
    fn counters(&self) -> DeviceCounters;
    /// Sets how a program behaves. Only a test calls it.
    fn set_knob(&self, op: DevOp, k: Knob);
    /// Loses the power. Only a test calls it.
    fn power_loss(&self);
}
