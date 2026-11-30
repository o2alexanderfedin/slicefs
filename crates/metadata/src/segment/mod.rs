//! Segment file format for SliceFS metadata persistence.
//!
//! A segment file is an append-only log of records. Records are framed as:
//!   record_type: u8
//!   payload_len: u32 LE
//!   seq:         u64 LE (records of this segment, from 0)
//!   payload:     [u8; payload_len]
//!   crc32c:      u32 LE over all bytes above
//!
//! The file begins with a 16-byte header:
//!   magic:      [u8; 4]  = [0x53, 0x4C, 0x53, 0x47] ("SLSG")
//!   version:    u32 LE   = 3
//!   segment_id: u64 LE
//!
//! RootUpdate payload (`RootState`, version 2): version(1) + owner ref id(16) +
//!   head commit key(KEY_BYTES) + tree root key(KEY_BYTES) + registry
//!   length(4) + registry bytes. Keys are ObjectKeys (tag + digest).
//! SnapshotRecord payload: `SNAPSHOT_MIN` (53)+ bytes — version(8) + root(KEY_BYTES) + created_at(8) + name_len(4) + name_bytes(variable)
//! Cut payload: 16 bytes — prev_id(8) + records(8): the first record of a
//!   segment that a commit started (#108). The write log goes on from segment
//!   `prev_id`, which had `records` records at the cut.
//! RefPut payload (0x05): one `RefEntry` (`RefEntry::encode`).
//! RefDel payload (0x06): 16 bytes, the `RefId` of the ref to remove.
//! EofMarker: no payload (payload_len = 0), terminates iteration
//!
//! The reader stops at the first cut, bad-CRC or out-of-sequence record (a
//! torn tail). A record with a good CRC and sequence that it cannot decode,
//! or whose type it does not know, is `SegmentEntry::Bad`: a replay refuses
//! the store and never skips the record.

pub mod writer;
pub mod reader;
pub mod switch;

pub use writer::SegmentWriter;
pub use reader::SegmentReader;
pub use switch::{remove_switch_tmps, segment_file_count, write_switch_segment};

use std::path::Path;
use slicefs_traits::key::{ObjectKey, KEY_BYTES};

/// Offsets in a SnapshotRecord payload.
const SNAPSHOT_ROOT: usize = 8;
const SNAPSHOT_CREATED_AT: usize = SNAPSHOT_ROOT + KEY_BYTES;
pub(crate) const SNAPSHOT_NAME_LEN: usize = SNAPSHOT_CREATED_AT + 8;
/// Size of a SnapshotRecord payload without a name.
pub(crate) const SNAPSHOT_MIN: usize = SNAPSHOT_NAME_LEN + 4;
use thiserror::Error;

use crate::registry::{RefEntry, RefId, Registry, RegistryError};
use crate::snapshot::SnapshotEntry;

/// Errors returned by segment-level operations.
#[derive(Debug, Error)]
pub enum SegmentError {
    #[error("segment I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// A record that the log must hold does not decode. A reader refuses the
    /// store; it never skips the record.
    #[error("corrupt store: {0}")]
    Corrupt(String),
}

/// Load all segment files from `segments_dir`, replay them, and return the last
/// `RootUpdate` tree root seen along with the last `SnapshotRecord` of each
/// snapshot version (see [`last_per_version`]). A wrapper of [`scan_store`].
///
/// Returns `(Option<last_root_digest>, Vec<SnapshotEntry>)`.
pub fn load_store_from_segments(
    segments_dir: &Path,
) -> Result<(Option<ObjectKey>, Vec<SnapshotEntry>), SegmentError> {
    let state = scan_store(segments_dir)?;
    Ok((state.head.map(|h| h.root), state.snapshots))
}

/// The last record of each snapshot version, in ascending version. `all` is
/// in file order (segments by id, records in order), so a later record
/// replaces an earlier one. The switch of `slicefs rehash` (a new root for a
/// snapshot) and a crash between a commit's sync and its removal of older
/// segments both leave two records of one version; the later one is current.
fn last_per_version(all: Vec<SnapshotEntry>) -> Vec<SnapshotEntry> {
    let mut by_version = std::collections::BTreeMap::new();
    for s in all {
        by_version.insert(s.version, s);
    }
    by_version.into_values().collect()
}

/// The root, the snapshots and the operation records of [`load_store_with_log`].
type StoreWithLog = (Option<ObjectKey>, Vec<SnapshotEntry>, Vec<Vec<u8>>);

/// Like [`load_store_from_segments`], and also return the operation records
/// after the last `RootUpdate`, in order (the write log, #20), all in RAM.
/// For tests and tools; a mount streams them with [`scan_store_with_log`].
pub fn load_store_with_log(segments_dir: &Path) -> Result<StoreWithLog, SegmentError> {
    let (root, snapshots, log) = scan_store_with_log(segments_dir)?;
    let ops = log.records().collect::<Result<Vec<_>, _>>()?;
    Ok((root, snapshots, ops))
}

/// Like [`load_store_from_segments`], and also find the write log (#20): the
/// operation records after the last `RootUpdate`. A wrapper of [`scan_store`].
pub fn scan_store_with_log(
    segments_dir: &Path,
) -> Result<(Option<ObjectKey>, Vec<SnapshotEntry>, WriteLog), SegmentError> {
    let state = scan_store(segments_dir)?;
    Ok((state.head.map(|h| h.root), state.snapshots, state.log))
}

/// The head of a store: the ref that owns it, its head commit and the tree
/// root of that commit (from the last `RootUpdate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub owner: RefId,
    pub commit: ObjectKey,
    pub root: ObjectKey,
}

/// What one replay of the segments finds (see [`scan_store`]).
#[derive(Debug)]
pub struct StoreState {
    /// The last `RootUpdate`, if any.
    pub head: Option<Head>,
    /// The registry of the last `RootUpdate` (empty before any).
    pub registry: Registry,
    /// The last record of each snapshot version.
    pub snapshots: Vec<SnapshotEntry>,
    /// Where the write log is.
    pub log: WriteLog,
}

impl StoreState {
    /// The GC roots of this state: every ref of the registry and the head
    /// (see `Registry::gc_roots`). Offline GC and scrub call this. A state
    /// with no head gives the roots of the registry alone.
    pub fn gc_roots(&self, io: &mut impl crate::store_io::NodeRead) -> Result<crate::gc::GcRoots, RegistryError> {
        let mounted = self.head.as_ref().map(|h| (&h.commit, &h.root));
        self.registry.gc_roots(mounted, io)
    }
}

/// The one replay of the segments of `segments_dir`: the head (the last
/// `RootUpdate`), the snapshots and the write log (#20), the operation
/// records after the last `RootUpdate`. Pass 1 of 2: it keeps only
/// where the log is, not its records, so memory does not grow with the log
/// (#106). [`WriteLog::records`] is pass 2.
pub fn scan_store(segments_dir: &Path) -> Result<StoreState, SegmentError> {
    let mut head: Option<Head> = None;
    let mut registry = Registry::new();
    let mut snapshots = Vec::new();
    let mut spans: Vec<LogSpan> = Vec::new();
    let mut ops = 0usize;
    // Id and record count of each segment read, and the id of the segment
    // of the last root.
    let mut counts: Vec<(u64, u64)> = Vec::new();
    let mut root_seg: Option<u64> = None;
    // The log after a broken link of the chain (see `SegmentEntry::Cut`) is
    // not replayed, up to the next root.
    let mut broken = false;
    for path in segment_paths(segments_dir)? {
        let mut reader = SegmentReader::open(&path)?;
        let seg_name = path.display().to_string();
        let id = reader.segment_id();
        let (pos, seq) = reader.cursor();
        spans.push(LogSpan { path, pos, seq, end_seq: seq });
        let mut first = true;
        while let Some(entry) = reader.next() {
            // The number of the record that `next` returned.
            let rec_no = reader.cursor().1 - 1;
            if first && !matches!(entry, SegmentEntry::Cut { .. }) {
                // A segment that a mount started (no Cut record): its
                // requests come after the replay of that mount, so they
                // apply on top of what was replayed then.
                broken = false;
            }
            match entry {
                SegmentEntry::RootUpdate(state) => {
                    // Every RootUpdate holds the whole registry, so the last
                    // one replaces it. A checkpoint that does not decode
                    // refuses the store: GC would free what a ref keeps.
                    registry = Registry::decode_checkpoint(&state.registry).map_err(|e| {
                        SegmentError::Corrupt(format!(
                            "the registry checkpoint in {seg_name} does not decode: {e}"
                        ))
                    })?;
                    head = Some(Head { owner: state.owner, commit: state.commit, root: state.root });
                    root_seg = Some(id);
                    broken = false;
                    // The log starts after this record, in this segment.
                    let (pos, seq) = reader.cursor();
                    let span = spans.pop().expect("span of this segment");
                    spans.clear();
                    spans.push(LogSpan { path: span.path, pos, seq, end_seq: seq });
                    ops = 0;
                }
                ref snap @ SegmentEntry::SnapshotRecord { .. } => {
                    if let Some(s) = snap.as_snapshot_entry() {
                        snapshots.push(s);
                    }
                }
                SegmentEntry::Cut { prev_id, records } if first => {
                    // A commit started this segment after `records` records of
                    // segment `prev_id`. A root read from a later segment (the
                    // root segment between them) makes the link whole. Else
                    // segment `prev_id` must have all its records: after a
                    // power loss its tail can be lost while this segment is
                    // on disk, and this log would then skip requests (#108).
                    let whole = root_seg.is_some_and(|r| r > prev_id)
                        || counts.iter().any(|&(i, n)| i == prev_id && n == records);
                    broken = !whole;
                }
                SegmentEntry::Cut { .. } => {}
                // A ref change between commits. It is synced on its own, so
                // it applies whatever the write log's link says. A later
                // RootUpdate replaces the whole registry, so a change in an
                // older segment cannot reach a later checkpoint.
                SegmentEntry::RefPut(bytes) => {
                    let e = RefEntry::decode(&bytes).map_err(|e| {
                        SegmentError::Corrupt(format!("{seg_name}: record {rec_no}: a RefPut does not decode: {e}"))
                    })?;
                    registry.apply_put(e);
                }
                SegmentEntry::RefDel(id) => {
                    registry.apply_del(&id);
                }
                SegmentEntry::Bad { record_type, reason } => {
                    return Err(SegmentError::Corrupt(format!(
                        "{seg_name}: record {rec_no}: type 0x{record_type:02x}: {reason}"
                    )));
                }
                SegmentEntry::Op { .. } if !broken => ops += 1,
                SegmentEntry::Op { .. } => {}
            }
            first = false;
        }
        // Pass 2 reads this segment up to here, and no further.
        let end = reader.cursor().1;
        counts.push((id, end));
        if broken {
            // Nothing of this segment is replayed (no root came after the break).
            let span = spans.last_mut().expect("span of this segment");
            span.seq = end;
            span.end_seq = end;
            continue;
        }
        spans.last_mut().expect("span of this segment").end_seq = end;
    }
    spans.retain(|s| s.end_seq > s.seq);
    Ok(StoreState { head, registry, snapshots: last_per_version(snapshots), log: WriteLog { spans, ops } })
}

/// Where the write log is, from pass 1 ([`scan_store_with_log`]).
#[derive(Debug)]
pub struct WriteLog {
    spans: Vec<LogSpan>,
    ops: usize,
}

/// The part of one segment file that is in the write log: the records with
/// sequence numbers `seq..end_seq`, the first at byte `pos`.
#[derive(Debug)]
struct LogSpan {
    path: std::path::PathBuf,
    pos: u64,
    seq: u64,
    end_seq: u64,
}

impl WriteLog {
    /// Number of operation records that pass 1 found.
    pub fn len(&self) -> usize {
        self.ops
    }

    /// True if there is nothing to replay.
    pub fn is_empty(&self) -> bool {
        self.ops == 0
    }

    /// Pass 2: the operation records, in order, read from the files one at a
    /// time. It reads exactly the records that pass 1 saw: none after them
    /// (records added since), and an error if one of them is not there any
    /// more (the file changed between the passes).
    pub fn records(&self) -> WriteLogRecords<'_> {
        WriteLogRecords { spans: &self.spans, next: 0, reader: None, end_seq: 0, ops: 0, want: self.ops, done: false }
    }
}

/// Iterator of [`WriteLog::records`].
pub struct WriteLogRecords<'a> {
    spans: &'a [LogSpan],
    /// Index of the next span to open.
    next: usize,
    reader: Option<SegmentReader>,
    /// End (exclusive sequence number) of the span of `reader`.
    end_seq: u64,
    /// Operation records returned so far, and the number pass 1 found.
    ops: usize,
    want: usize,
    done: bool,
}

impl WriteLogRecords<'_> {
    fn changed(&mut self, what: &str) -> Option<Result<Vec<u8>, SegmentError>> {
        self.done = true;
        Some(Err(SegmentError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("the write log changed while it was read: {what}"),
        ))))
    }
}

impl Iterator for WriteLogRecords<'_> {
    type Item = Result<Vec<u8>, SegmentError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        loop {
            let reader = match &mut self.reader {
                Some(r) if r.cursor().1 < self.end_seq => r,
                _ => {
                    self.reader = None;
                    let Some(span) = self.spans.get(self.next) else {
                        if self.ops != self.want {
                            return self.changed("it has other records");
                        }
                        self.done = true;
                        return None;
                    };
                    self.next += 1;
                    match SegmentReader::open_at(&span.path, span.pos, span.seq) {
                        Ok(r) => {
                            self.end_seq = span.end_seq;
                            self.reader = Some(r);
                            continue;
                        }
                        Err(e) => {
                            self.done = true;
                            return Some(Err(e.into()));
                        }
                    }
                }
            };
            let entry = reader.next();
            match entry {
                Some(SegmentEntry::Op { bytes }) => {
                    self.ops += 1;
                    return Some(Ok(bytes));
                }
                // Not operation records: ref changes are replayed by pass 1.
                Some(SegmentEntry::SnapshotRecord { .. })
                | Some(SegmentEntry::Cut { .. })
                | Some(SegmentEntry::RefPut(_))
                | Some(SegmentEntry::RefDel(_)) => {}
                Some(SegmentEntry::RootUpdate(_)) => return self.changed("a root after the last root"),
                Some(SegmentEntry::Bad { .. }) => return self.changed("a record that does not decode"),
                // A record that pass 1 also read as the end of the segment
                // (an EOF marker, a bad root): the span ends here.
                None if reader.cursor().1 == self.end_seq => {}
                None => return self.changed("a record is cut or changed"),
            }
        }
    }
}

/// Segment files of `segments_dir` with at least a header, in id order.
fn segment_paths(segments_dir: &Path) -> Result<Vec<std::path::PathBuf>, SegmentError> {
    let mut paths: Vec<std::path::PathBuf> = std::fs::read_dir(segments_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with("segment-") && n.ends_with(".seg")
        })
        .map(|e| e.path())
        .filter(|p| std::fs::metadata(p).map(|m| m.len() >= 16).unwrap_or(false))
        .collect();
    paths.sort_by_key(|p| segment_order(p));
    Ok(paths)
}

/// Sort key of a segment file: its numeric id (then the name, for a name
/// that has no number).
fn segment_order(p: &std::path::Path) -> (u64, String) {
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let id = name.strip_prefix("segment-").and_then(|n| n.strip_suffix(".seg")).and_then(|n| n.parse().ok());
    (id.unwrap_or(u64::MAX), name)
}

#[cfg(test)]
mod order_tests {
    #[test]
    fn segments_sort_by_id_past_six_digits() {
        let mut v: Vec<std::path::PathBuf> =
            ["segment-1000000.seg", "segment-999999.seg", "segment-000002.seg"].iter().map(|n| n.into()).collect();
        v.sort_by_key(|p| super::segment_order(p));
        let names: Vec<_> = v.iter().map(|p| p.to_string_lossy().to_string()).collect();
        assert_eq!(names, ["segment-000002.seg", "segment-999999.seg", "segment-1000000.seg"]);
    }
}

/// Magic bytes identifying a SliceFS segment file: "SLSG"
pub const SEGMENT_MAGIC: [u8; 4] = [0x53, 0x4C, 0x53, 0x47];

/// Segment file format version. Version 2 adds a sequence number and a
/// CRC32C to each record (#20); version 3 has 33-byte tagged keys. Older
/// files are not read.
pub const SEGMENT_VERSION: u32 = 3;

/// Bytes of a record frame before the payload: type, payload length, seq.
pub(crate) const FRAME_HEAD: usize = 1 + 4 + 8;

/// Largest payload the reader accepts (a bad length must not allocate GiBs).
pub(crate) const MAX_PAYLOAD: usize = 64 << 20;

/// Frame one record: type(u8) + payload_len(u32 LE) + seq(u64 LE) + payload +
/// crc32c(u32 LE) over all bytes before the CRC.
pub fn frame_record(record_type: u8, seq: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(FRAME_HEAD + payload.len() + 4);
    out.push(record_type);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(payload);
    let crc = crc32c::crc32c(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

/// Record type discriminants. 0x01 (formerly DictEntry) is not used; it is
/// an unknown type, like any other value not listed.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordType {
    RootUpdate     = 0x02,
    SnapshotRecord = 0x03,
    Cut            = 0x04,
    RefPut         = 0x05,
    RefDel         = 0x06,
    Op             = 0x10,
    EofMarker      = 0xFF,
}

impl RecordType {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0x02 => Some(RecordType::RootUpdate),
            0x03 => Some(RecordType::SnapshotRecord),
            0x04 => Some(RecordType::Cut),
            0x05 => Some(RecordType::RefPut),
            0x06 => Some(RecordType::RefDel),
            0x10 => Some(RecordType::Op),
            0xFF => Some(RecordType::EofMarker),
            _ => None,
        }
    }
}

/// 16-byte segment file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentHeader {
    pub magic:      [u8; 4],
    pub version:    u32,
    pub segment_id: u64,
}

impl SegmentHeader {
    pub fn new(segment_id: u64) -> Self {
        SegmentHeader {
            magic: SEGMENT_MAGIC,
            version: SEGMENT_VERSION,
            segment_id,
        }
    }

    /// Serialize to 16 bytes.
    pub fn to_bytes(&self) -> [u8; 16] {
        let mut buf = [0u8; 16];
        buf[0..4].copy_from_slice(&self.magic);
        buf[4..8].copy_from_slice(&self.version.to_le_bytes());
        buf[8..16].copy_from_slice(&self.segment_id.to_le_bytes());
        buf
    }

    /// Parse from 16 bytes. Returns None if magic or version is wrong.
    pub fn from_bytes(buf: &[u8; 16]) -> Option<Self> {
        let magic: [u8; 4] = buf[0..4].try_into().ok()?;
        if magic != SEGMENT_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes(buf[4..8].try_into().ok()?);
        if version != SEGMENT_VERSION {
            return None;
        }
        let segment_id = u64::from_le_bytes(buf[8..16].try_into().ok()?);
        Some(SegmentHeader { magic, version, segment_id })
    }
}

/// Version of the `RootUpdate` payload.
pub const ROOT_STATE_VERSION: u8 = 2;

/// Bytes of a `RootUpdate` payload without the registry bytes: version,
/// owner, commit key, tree root key, registry length.
pub(crate) const ROOT_STATE_HEAD: usize = 1 + 16 + KEY_BYTES + KEY_BYTES + 4;

/// The payload of a `RootUpdate` record (type 0x02, version 2): the head of
/// the store. `commit` is the head commit object; `root` is the tree root of
/// that commit (a reader checks that they agree). `registry` is the
/// checkpoint of the ref registry (`Registry::encode_checkpoint`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootState {
    pub owner: RefId,
    pub commit: ObjectKey,
    pub root: ObjectKey,
    pub registry: Vec<u8>,
}

impl RootState {
    /// The state of a store with no refs. The registry field is the empty
    /// checkpoint; callers do not build it themselves.
    pub fn empty_registry(owner: RefId, commit: ObjectKey, root: ObjectKey) -> Self {
        RootState { owner, commit, root, registry: Registry::new().encode_checkpoint() }
    }

    /// The payload bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(ROOT_STATE_HEAD + self.registry.len());
        out.push(ROOT_STATE_VERSION);
        out.extend_from_slice(self.owner.as_bytes());
        out.extend_from_slice(&self.commit.0);
        out.extend_from_slice(&self.root.0);
        out.extend_from_slice(&(self.registry.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.registry);
        out
    }

    /// Parse a payload. A wrong version, a short payload, a length that
    /// does not match and trailing bytes give `None`.
    pub fn decode(payload: &[u8]) -> Option<RootState> {
        if payload.len() < ROOT_STATE_HEAD || payload[0] != ROOT_STATE_VERSION {
            return None;
        }
        let owner = RefId(payload[1..17].try_into().ok()?);
        let commit = ObjectKey::read(payload, 17);
        let root = ObjectKey::read(payload, 17 + KEY_BYTES);
        let len_at = 17 + 2 * KEY_BYTES;
        let len = u32::from_le_bytes(payload[len_at..len_at + 4].try_into().ok()?) as usize;
        if payload.len() - ROOT_STATE_HEAD != len {
            return None;
        }
        Some(RootState { owner, commit, root, registry: payload[ROOT_STATE_HEAD..].to_vec() })
    }
}

/// A logical entry in a segment file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentEntry {
    RootUpdate(RootState),
    SnapshotRecord { version: u64, root: ObjectKey, created_at: u64, name: Option<String> },
    /// A file system request since the last root (opaque bytes, #20).
    Op { bytes: Vec<u8> },
    /// First record of a segment that a commit started (#108): the log goes
    /// on from segment `prev_id`, which had `records` records at the cut.
    Cut { prev_id: u64, records: u64 },
    /// A ref added or replaced between commits: the bytes of a `RefEntry`
    /// (decoded by the replay, so the reader stays cheap).
    RefPut(Vec<u8>),
    /// A ref removed between commits.
    RefDel(RefId),
    /// A record with a good CRC and sequence that the reader cannot decode,
    /// or of a type it does not know. Never written; a replay refuses it.
    Bad { record_type: u8, reason: String },
}

impl SegmentEntry {
    pub fn record_type(&self) -> RecordType {
        match self {
            SegmentEntry::RootUpdate(_) => RecordType::RootUpdate,
            SegmentEntry::SnapshotRecord { .. } => RecordType::SnapshotRecord,
            SegmentEntry::Op { .. } => RecordType::Op,
            SegmentEntry::Cut { .. } => RecordType::Cut,
            SegmentEntry::RefPut(_) => RecordType::RefPut,
            SegmentEntry::RefDel(_) => RecordType::RefDel,
            // Never written (`write_entry` refuses it); a Cut is a harmless
            // placeholder for the match.
            SegmentEntry::Bad { .. } => RecordType::Cut,
        }
    }

    /// Serialize payload bytes (does not include type byte or payload_len).
    pub fn payload_bytes(&self) -> Vec<u8> {
        match self {
            SegmentEntry::Op { bytes } => bytes.clone(),
            SegmentEntry::Cut { prev_id, records } => {
                let mut buf = Vec::with_capacity(16);
                buf.extend_from_slice(&prev_id.to_le_bytes());
                buf.extend_from_slice(&records.to_le_bytes());
                buf
            }
            SegmentEntry::RootUpdate(state) => state.encode(),
            SegmentEntry::RefPut(bytes) => bytes.clone(),
            SegmentEntry::RefDel(id) => id.as_bytes().to_vec(),
            SegmentEntry::Bad { .. } => Vec::new(),
            SegmentEntry::SnapshotRecord { version, root, created_at, name } => {
                let name_bytes = name.as_deref().unwrap_or("").as_bytes();
                let name_len = name_bytes.len() as u32;
                let mut buf = Vec::with_capacity(SNAPSHOT_MIN + name_bytes.len());
                // version: u64 LE (8 bytes)
                buf.extend_from_slice(&version.to_le_bytes());
                // root: KEY_BYTES (tag + digest)
                buf.extend_from_slice(&root.0);
                // created_at: u64 LE (8 bytes)
                buf.extend_from_slice(&created_at.to_le_bytes());
                // name_len: u32 LE (4 bytes)
                buf.extend_from_slice(&name_len.to_le_bytes());
                // name bytes (0 or more)
                buf.extend_from_slice(name_bytes);
                buf
            }
        }
    }

    /// Parse a Cut from a 16-byte payload.
    pub fn parse_cut(payload: &[u8]) -> Option<Self> {
        if payload.len() < 16 { return None; }
        let prev_id = u64::from_le_bytes(payload[0..8].try_into().unwrap());
        let records = u64::from_le_bytes(payload[8..16].try_into().unwrap());
        Some(SegmentEntry::Cut { prev_id, records })
    }

    /// Parse a RefDel payload: exactly the 16 bytes of a ref id.
    pub fn parse_ref_del(payload: &[u8]) -> Option<Self> {
        let id: [u8; 16] = payload.try_into().ok()?;
        Some(SegmentEntry::RefDel(RefId(id)))
    }

    /// Parse a RootUpdate payload (see [`RootState::decode`]).
    pub fn parse_root_update(payload: &[u8]) -> Option<Self> {
        RootState::decode(payload).map(SegmentEntry::RootUpdate)
    }

    /// Parse a SnapshotRecord from a payload.
    ///
    /// Layout: version(8) + root(KEY_BYTES) + created_at(8) + name_len(4) + name_bytes(name_len)
    /// Minimum `SNAPSHOT_MIN` bytes (name_len = 0).
    pub fn parse_snapshot_record(payload: &[u8]) -> Option<Self> {
        if payload.len() < SNAPSHOT_MIN { return None; }
        let version = u64::from_le_bytes(payload[0..8].try_into().unwrap());
        let root = ObjectKey::read(payload, SNAPSHOT_ROOT);
        let created_at = u64::from_le_bytes(payload[SNAPSHOT_CREATED_AT..SNAPSHOT_NAME_LEN].try_into().unwrap());
        let name_len = u32::from_le_bytes(payload[SNAPSHOT_NAME_LEN..SNAPSHOT_MIN].try_into().unwrap()) as usize;
        if payload.len() < SNAPSHOT_MIN + name_len { return None; }
        let name = if name_len == 0 {
            None
        } else {
            let name_bytes = &payload[SNAPSHOT_MIN..SNAPSHOT_MIN + name_len];
            Some(String::from_utf8(name_bytes.to_vec()).ok()?)
        };
        Some(SegmentEntry::SnapshotRecord { version, root, created_at, name })
    }

    /// Convert this entry to a `SnapshotEntry` if it is a `SnapshotRecord`.
    pub fn as_snapshot_entry(&self) -> Option<SnapshotEntry> {
        match self {
            SegmentEntry::SnapshotRecord { version, root, created_at, name } => {
                Some(SnapshotEntry {
                    version: *version,
                    name: name.clone(),
                    root: *root,
                    created_at: *created_at,
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod root_state_tests {
    use super::*;

    fn state(registry: &[u8]) -> RootState {
        RootState {
            owner: RefId([9; 16]),
            commit: ObjectKey::example(1),
            root: ObjectKey::example(2),
            registry: registry.to_vec(),
        }
    }

    #[test]
    fn a_root_state_round_trips() {
        for registry in [&b""[..], b"x", &[7u8; 300][..]] {
            let s = state(registry);
            assert_eq!(RootState::decode(&s.encode()), Some(s));
        }
        assert_eq!(state(b"").encode().len(), ROOT_STATE_HEAD);
        assert_eq!(ROOT_STATE_HEAD, 87);
    }

    #[test]
    fn a_bad_payload_gives_none() {
        let good = state(b"abc").encode();
        let mut wrong_version = good.clone();
        wrong_version[0] = 1;
        assert_eq!(RootState::decode(&wrong_version), None);
        assert_eq!(RootState::decode(&good[..good.len() - 1]), None, "length mismatch");
        let mut trailing = good.clone();
        trailing.push(0);
        assert_eq!(RootState::decode(&trailing), None);
        for n in 0..ROOT_STATE_HEAD {
            assert_eq!(RootState::decode(&good[..n]), None, "short payload of {n}");
        }
        // The old 33-byte payload (version 1 had no version byte) is not read.
        assert_eq!(RootState::decode(&ObjectKey::example(3).0), None);
    }
}
