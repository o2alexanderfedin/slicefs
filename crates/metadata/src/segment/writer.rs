//! Append-only segment file writer.

use std::borrow::Borrow;
use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Arc;

use chunk_store::pack_io::SyncWait;

use super::{SegmentEntry, SegmentHeader, RecordType};

/// The sequential writes (`write_entry`) go to the file when their buffer
/// passes this size, so a long sequential write holds little RAM.
const BUF_CAP: usize = 64 * 1024;

/// Record bytes of a segment, not yet covered by a background sync, at which
/// a background sync of the segment starts (the write-behind, issue #170).
/// The write log gets the bytes of every write request, and it syncs only at
/// fsync and commit. Without this, the kernel held up to about 1 GiB of them
/// in the page cache and then wrote them back in one burst; on a slow disk
/// every other sync (a pack sync, a commit) waited behind that burst for
/// tens of seconds, and the 10 s waits of the chunk store and the log ended
/// in EIO.
pub const BEHIND_START: u64 = 8 << 20;

/// Record bytes not covered by a finished background sync at which the
/// write-out of a request waits for the running one (at most `BEHIND_WAIT`,
/// then it goes on). So the write log keeps at most about this many unsynced
/// bytes in the page cache, and a writer goes at the speed of the disk.
pub const BEHIND_CAP: u64 = 3 * BEHIND_START;

/// The longest wait of one write-out at `BEHIND_CAP`. The wait only paces
/// the writers (the packs pace them too, at their own cap), so it is short:
/// it stays inside the time bound of one request (`pool::SUBMIT_WAIT`).
pub const BEHIND_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The write-behind of a segment (see `BEHIND_START`). Linux only: there a
/// writeback error stays visible to every other open file description of
/// the file (errseq), so a background sync on a second open of the file does
/// not hide an error from the `sync` of the log, and its result is not
/// needed. Other systems have no write-behind.
struct WriteBehind {
    /// A second open of the segment file: its own open file description,
    /// not a clone of the writer's handle (see the type docs).
    file: Arc<File>,
    /// The end offset that the last finished background sync covers.
    synced: u64,
    /// The background sync that runs: the end offset it covers and its signal.
    running: Option<(u64, SyncWait)>,
}

/// What a record write must do for the write-behind, with no lock held
/// (see [`SegmentWriter::write_behind`]).
#[must_use = "run the step with no lock held"]
pub enum BehindStep {
    /// Start a background sync of the file.
    Start(Arc<File>, SyncWait),
    /// Wait for the background sync that runs (the log is at `BEHIND_CAP`).
    Wait(SyncWait),
}

impl BehindStep {
    /// Run the step; call it with no lock held. A background sync runs in
    /// its own thread (in this thread if no thread can start); its error is
    /// not used (see `WriteBehind`). A wait ends after `limit` at the
    /// latest, and the caller goes on: the write-behind only paces writers.
    pub fn run(self, limit: std::time::Duration) {
        match self {
            BehindStep::Start(file, done) => {
                let (f, end) = (Arc::clone(&file), done.clone());
                let spawned = std::thread::Builder::new().name("wal-sync".into()).spawn(move || {
                    let _ = f.sync_data();
                    end.done();
                });
                if spawned.is_err() {
                    let _ = file.sync_data();
                    done.done();
                }
            }
            BehindStep::Wait(w) => {
                let _ = w.wait_timeout(limit);
            }
        }
    }
}

thread_local! {
    /// Set while this thread runs inside [`unpaced`].
    static UNPACED: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` with no write-behind step on this thread: its record writes start
/// no background sync and never wait at `BEHIND_CAP`. For the records that a
/// commit logs again under its exclusive gate (the bytes of the open files
/// that are only in RAM, at most the dirty budget): a wait there would stop
/// every request of the mount, and so would a sync of the new segment that
/// the relog runs into (on btrfs a sync holds the inode lock, and the
/// record writes of the file wait for it). The next write-out after it
/// starts the sync of these bytes.
pub fn unpaced<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            UNPACED.with(|u| u.set(self.0));
        }
    }
    let _restore = Restore(UNPACED.with(|u| u.replace(true)));
    f()
}

/// What a [`SegmentWriter::begin_sync`] covered: the segment and the
/// number of record writes started or finished then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncMark {
    id: u64,
    writes: u64,
}

/// A record write that runs with no lock held (see
/// [`SegmentWriter::begin_write`]): the sequence numbers and the file
/// offset are reserved for it.
pub struct WriteSlot {
    file: Arc<File>,
    id: u64,
    offset: u64,
    seq: u64,
    n: u64,
    done: SyncWait,
    /// Test fault hook: this write fails.
    #[cfg(test)]
    fail: bool,
}

impl WriteSlot {
    /// Frame each entry with its reserved sequence number (the CRC is
    /// computed here, outside any lock) into one buffer and write it at the
    /// reserved offset with one positional write. Returns the bytes written.
    /// `entries` must hold exactly the number of records reserved.
    pub fn write<I>(&self, entries: I) -> io::Result<u64>
    where
        I: IntoIterator,
        I::Item: Borrow<SegmentEntry>,
    {
        #[cfg(test)]
        if self.fail {
            return Err(io::Error::other("injected write-log fault"));
        }
        let mut buf = Vec::new();
        let mut seq = self.seq;
        for entry in entries {
            let entry = entry.borrow();
            refuse_bad(entry)?;
            super::check_payload(entry.payload_len())?;
            buf.extend_from_slice(&super::frame_record(entry.record_type() as u8, seq, &entry.payload_bytes()));
            seq += 1;
        }
        if seq - self.seq != self.n {
            return Err(io::Error::other("a record write got another number of records than it reserved"));
        }
        self.file.write_all_at(&buf, self.offset)?;
        Ok(buf.len() as u64)
    }
}

/// Writes records to a segment file in append-only fashion.
///
/// Each record is framed as: record_type(u8) + payload_len(u32 LE) +
/// seq(u64 LE) + payload + crc32c(u32 LE) over all the bytes before it.
/// `seq` counts the records of this segment from 0. The file starts with a
/// 16-byte `SegmentHeader`.
///
/// All writes are positional, at the end offset. Two kinds of callers:
/// - sequential ones (seed records, the EOF marker): `write_entry` frames
///   into a small buffer, and `flush` (or `sync`) writes it at the end;
/// - the write log: `begin_write` reserves the sequence numbers and the
///   offset of a batch under the caller's lock, `WriteSlot::write` writes it
///   with no lock, and `end_write` publishes it. At most one such write is
///   in flight, at the end of the segment, so a segment never has a gap.
pub struct SegmentWriter {
    file: Arc<File>,
    /// End offset of the bytes written (header and published records).
    end: u64,
    /// Frames of `write_entry` not yet written, and their number.
    buf: Vec<u8>,
    buffered: u64,
    /// Sequence number of the next record.
    seq: u64,
    /// True when bytes were written since the last successful `sync`.
    unsynced: bool,
    /// Number of `sync_all` calls made (for tests).
    disk_syncs: u64,
    /// Id of this segment.
    id: u64,
    /// Number of record writes started or finished (for `end_sync`).
    writes: u64,
    /// The record write in flight (`begin_write` to `end_write`).
    in_flight: Option<SyncWait>,
    /// The write-behind (`None`: off, or no second open of the file).
    behind: Option<WriteBehind>,
    /// Test fault hook: the next `begin_write` (its slot write), `flush` or
    /// `sync` fails.
    #[cfg(test)]
    fail_next: bool,
}

impl SegmentWriter {
    /// Create a new segment file at `path` with the given `segment_id`.
    /// Writes the 16-byte header immediately. On Linux the record writes
    /// have a write-behind (see `BEHIND_START`).
    pub fn new(path: &Path, segment_id: u64) -> io::Result<Self> {
        Self::create(path, segment_id, cfg!(target_os = "linux"))
    }

    /// `new` with the write-behind on, on any system (tests of its rules).
    #[cfg(test)]
    pub(crate) fn new_with_write_behind(path: &Path, segment_id: u64) -> io::Result<Self> {
        Self::create(path, segment_id, true)
    }

    fn create(path: &Path, segment_id: u64, write_behind: bool) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(path)?;
        let header = SegmentHeader::new(segment_id);
        file.write_all_at(&header.to_bytes(), 0)?;
        // A second open, not `try_clone` (see `WriteBehind`). If it fails,
        // the segment works with no write-behind.
        let behind = write_behind
            .then(|| File::open(path).ok())
            .flatten()
            .map(|f| WriteBehind { file: Arc::new(f), synced: 0, running: None });
        Ok(SegmentWriter {
            file: Arc::new(file),
            end: 16,
            buf: Vec::new(),
            buffered: 0,
            seq: 0,
            unsynced: true,
            disk_syncs: 0,
            id: segment_id,
            writes: 0,
            in_flight: None,
            behind,
            #[cfg(test)]
            fail_next: false,
        })
    }

    /// Write a single entry (see the frame in the type docs). Returns its
    /// sequence number. The frame goes to a buffer; `flush` or `sync`
    /// writes it (and so does a buffer past `BUF_CAP`).
    pub fn write_entry(&mut self, entry: &SegmentEntry) -> io::Result<u64> {
        self.injected_fault()?;
        if self.in_flight.is_some() {
            return Err(in_flight_error());
        }
        refuse_bad(entry)?;
        super::check_payload(entry.payload_len())?;
        let payload = entry.payload_bytes();
        let frame = super::frame_record(entry.record_type() as u8, self.seq, &payload);
        self.buf.extend_from_slice(&frame);
        self.buffered += 1;
        self.seq += 1;
        let seq = self.seq - 1;
        if self.buf.len() >= BUF_CAP {
            self.write_buf()?;
        }
        Ok(seq)
    }

    /// Write the buffer at the end offset with one positional write. On an
    /// error the buffered records are dropped and their sequence numbers
    /// given back, so the next write goes to the same place.
    fn write_buf(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let r = self.file.write_all_at(&self.buf, self.end);
        if r.is_ok() {
            self.end += self.buf.len() as u64;
            self.writes += 1;
            self.unsynced = true;
        } else {
            self.seq -= self.buffered;
        }
        self.buf.clear();
        self.buffered = 0;
        r
    }

    /// Flush buffered data and call `sync_all` on the underlying file.
    ///
    /// Does nothing when no bytes were written since the last successful sync.
    /// `sync_all` is a full disk flush (F_FULLFSYNC on macOS, ~10-20 ms), and
    /// With the NFS backend (now removed), FUSE fsync called this on every
    /// file close.
    pub fn sync(&mut self) -> io::Result<()> {
        self.injected_fault()?;
        self.write_buf()?;
        if !self.unsynced {
            return Ok(());
        }
        self.file.sync_all()?;
        self.disk_syncs += 1;
        self.unsynced = false;
        Ok(())
    }

    /// Write the records in the user-space buffer into the file (one
    /// `write()` into the kernel), with no disk sync. After this, a crash of
    /// the process does not lose them; a power loss can. A later `sync` still
    /// syncs them.
    pub fn flush(&mut self) -> io::Result<()> {
        self.injected_fault()?;
        self.write_buf()
    }

    /// Reserve a record write of `n` records with no lock held across it:
    /// the sequence numbers `seq..seq + n` and the end offset. The buffer
    /// must be empty and no write in flight (the one-write rule). The caller
    /// writes the slot with no lock, then calls [`Self::end_write`].
    pub fn begin_write(&mut self, n: usize) -> io::Result<WriteSlot> {
        if self.in_flight.is_some() || !self.buf.is_empty() {
            return Err(in_flight_error());
        }
        let done = SyncWait::default();
        self.in_flight = Some(done.clone());
        self.writes += 1;
        Ok(WriteSlot {
            file: Arc::clone(&self.file),
            id: self.id,
            offset: self.end,
            seq: self.seq,
            n: n as u64,
            done,
            #[cfg(test)]
            fail: std::mem::take(&mut self.fail_next),
        })
    }

    /// Publish the write of `slot` with its result (the bytes written). On
    /// success the end offset, the sequence number and the write count move
    /// and the segment is unsynced. On an error they stay (the caller marks
    /// its log failed; a later write overwrites the partial bytes). Either
    /// way the write in flight ends and its waiters wake.
    pub fn end_write(&mut self, slot: WriteSlot, result: &io::Result<u64>) {
        if slot.id == self.id && slot.offset == self.end {
            if let Ok(len) = result {
                self.end += len;
                self.seq += slot.n;
                self.writes += 1;
                self.unsynced = true;
            }
            self.in_flight = None;
        }
        slot.done.done();
    }

    /// The end of the record write in flight, if one is.
    pub fn in_flight(&self) -> Option<SyncWait> {
        self.in_flight.clone()
    }

    /// The write-behind step after a published record write, under the
    /// caller's lock (issue #170). The caller runs it with no lock held
    /// ([`BehindStep::run`]), not as a part of the record write, so the
    /// other writers do not wait for it. With no background sync running and
    /// at least `BEHIND_START` bytes past the last one, a new one starts (it
    /// covers the file up to the end now). With one running and at least
    /// `BEHIND_CAP` bytes past the last finished one, the caller waits for it.
    /// No step inside [`unpaced`].
    pub fn write_behind(&mut self) -> Option<BehindStep> {
        if UNPACED.with(Cell::get) {
            return None;
        }
        let end = self.end;
        let b = self.behind.as_mut()?;
        if let Some((upto, w)) = &b.running
            && w.is_done()
        {
            b.synced = *upto;
            b.running = None;
        }
        match &b.running {
            Some((_, w)) => (end - b.synced >= BEHIND_CAP).then(|| BehindStep::Wait(w.clone())),
            None if end - b.synced >= BEHIND_START => {
                let done = SyncWait::default();
                b.running = Some((end, done.clone()));
                Some(BehindStep::Start(Arc::clone(&b.file), done))
            }
            None => None,
        }
    }

    /// Make the next record write (`begin_write`'s slot), `flush` or `sync`
    /// fail (test fault hook).
    #[cfg(test)]
    pub(crate) fn fail_next_io(&mut self) {
        self.fail_next = true;
    }

    #[cfg(test)]
    fn injected_fault(&mut self) -> io::Result<()> {
        if std::mem::take(&mut self.fail_next) {
            return Err(io::Error::other("injected write-log fault"));
        }
        Ok(())
    }

    #[cfg(not(test))]
    #[inline(always)]
    fn injected_fault(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Number of records written so far (the sequence number of the next).
    pub fn records(&self) -> u64 {
        self.seq
    }

    /// Write the user-space buffer into the file and return a second handle
    /// of the file, so a caller can sync it without holding this writer
    /// (`sync_all` on the clone syncs the same file).
    pub fn file_for_sync(&mut self) -> io::Result<File> {
        self.injected_fault()?;
        self.write_buf()?;
        self.file.try_clone()
    }

    /// First half of a sync that runs with no lock held: write the
    /// user-space buffer into the file and return a second handle of it for
    /// `sync_all`, and a mark for [`Self::end_sync`]. `None`: nothing was
    /// written since the last sync. A record write in flight is not covered.
    pub fn begin_sync(&mut self) -> io::Result<Option<(File, SyncMark)>> {
        self.injected_fault()?;
        self.write_buf()?;
        if !self.unsynced {
            return Ok(None);
        }
        let file = self.file.try_clone()?;
        Ok(Some((file, SyncMark { id: self.id, writes: self.writes })))
    }

    /// Second half of a sync, after `sync_all` on the handle of `mark`'s
    /// `begin_sync` succeeded: count the disk sync, and mark the segment
    /// synced if no write started or finished since. Does nothing if this
    /// writer is another segment (a cut or rotate replaced it meanwhile).
    pub fn end_sync(&mut self, mark: SyncMark) {
        if mark.id != self.id {
            return;
        }
        self.disk_syncs += 1;
        if mark.writes == self.writes && self.in_flight.is_none() {
            self.unsynced = false;
        }
    }

    /// Id of this segment.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Number of real disk syncs so far.
    pub fn disk_syncs(&self) -> u64 {
        self.disk_syncs
    }

    /// Write EOF marker, sync, and close the file.
    pub fn close(mut self) -> io::Result<()> {
        // EofMarker: type=0xFF, payload_len=0
        self.buf.push(RecordType::EofMarker as u8);
        self.buf.extend_from_slice(&0u32.to_le_bytes());
        self.sync()
    }
}

impl Drop for SegmentWriter {
    /// Write what is still buffered (best effort, as a buffered stream does
    /// on drop).
    fn drop(&mut self) {
        if self.in_flight.is_none() {
            let _ = self.write_buf();
        }
    }
}

/// A `Bad` entry stands for a record that cannot be read; it is not written.
fn refuse_bad(entry: &SegmentEntry) -> io::Result<()> {
    if matches!(entry, SegmentEntry::Bad { .. }) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a Bad segment entry is not written"));
    }
    Ok(())
}

fn in_flight_error() -> io::Error {
    io::Error::other("a segment write is in flight or buffered")
}

#[cfg(test)]
mod sync_tests {
    use super::*;
    use slicefs_traits::key::ObjectKey;
    use crate::registry::RefId;
    use crate::segment::RootState;

    #[test]
    fn sync_skips_disk_flush_when_nothing_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = SegmentWriter::new(&dir.path().join("s.seg"), 1).unwrap();
        w.sync().unwrap();
        assert_eq!(w.disk_syncs(), 1, "header must be synced once");
        w.sync().unwrap();
        w.sync().unwrap();
        assert_eq!(w.disk_syncs(), 1, "no new bytes: no disk flush");
        let root: ObjectKey = ObjectKey::example(7);
        w.write_entry(&SegmentEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(101), root))).unwrap();
        w.sync().unwrap();
        assert_eq!(w.disk_syncs(), 2);
    }

    /// One record write of `len` payload bytes by the one-write rule; then
    /// the write-behind step.
    fn record(w: &mut SegmentWriter, len: usize) -> Option<BehindStep> {
        let slot = w.begin_write(1).unwrap();
        let r = slot.write([SegmentEntry::Op { bytes: vec![7; len] }]);
        w.end_write(slot, &r);
        r.unwrap();
        w.write_behind()
    }

    // Issue #170: the write log starts a background sync every
    // `BEHIND_START` bytes and paces a writer at `BEHIND_CAP`, so it never
    // holds much more than `BEHIND_CAP` bytes that no sync covers.
    #[test]
    #[cfg_attr(miri, ignore = "writes 25 MiB of records: too slow under the interpreter")]
    fn write_behind_starts_a_sync_and_paces_at_the_cap() {
        const MIB: usize = 1 << 20;
        let dir = tempfile::tempdir().unwrap();
        let mut w = SegmentWriter::new_with_write_behind(&dir.path().join("s.seg"), 1).unwrap();
        for i in 0..7 {
            assert!(record(&mut w, MIB).is_none(), "record {i}: no sync below BEHIND_START");
        }
        let Some(BehindStep::Start(_, first)) = record(&mut w, MIB) else { panic!("no sync at BEHIND_START") };
        let first_end = w.end;
        // The sync runs (its signal is not done): no second one starts, and
        // the writer waits only from `BEHIND_CAP` on.
        while w.end + (MIB as u64) < BEHIND_CAP {
            assert!(record(&mut w, MIB).is_none(), "at {} bytes: no step while a sync runs below the cap", w.end);
        }
        let mut wait = None;
        for _ in 0..4 {
            if let Some(step) = record(&mut w, MIB) {
                wait = Some(step);
                break;
            }
        }
        let Some(BehindStep::Wait(at_cap)) = wait else { panic!("no wait at BEHIND_CAP") };
        assert!(w.end >= BEHIND_CAP);
        assert!(!at_cap.is_done(), "the writer waits for the running sync");
        // A wait with no time left returns at once (an fsync, a cut or an
        // install does not wait).
        let t = std::time::Instant::now();
        BehindStep::Wait(at_cap.clone()).run(std::time::Duration::ZERO);
        assert!(t.elapsed() < std::time::Duration::from_secs(1));
        // The sync ends: the next step counts from its end and starts a sync
        // of the rest at once (more than `BEHIND_START` is uncovered).
        first.done();
        assert!(at_cap.is_done(), "the wait is the signal of the running sync");
        let Some(BehindStep::Start(file, next)) = record(&mut w, 16) else { panic!("no new sync after the first ended") };
        assert_eq!(w.behind.as_ref().unwrap().synced, first_end, "the finished sync covered the end at its start");
        // A real start syncs the second handle in a thread and gives the signal.
        BehindStep::Start(file, next.clone()).run(std::time::Duration::from_secs(5));
        assert!(next.wait_timeout(std::time::Duration::from_secs(10)), "the background sync ended");
        assert!(record(&mut w, 16).is_none(), "nothing new to sync");
    }

    // Inside `unpaced` (the relog of a commit under its exclusive gate) a
    // record write gets no write-behind step: no sync starts, no wait. The
    // mark ends with the call, also when nested; the next record write
    // outside it starts the sync of all the bytes.
    #[test]
    #[cfg_attr(miri, ignore = "writes 9 MiB of records: too slow under the interpreter")]
    fn unpaced_gives_no_step() {
        const MIB: usize = 1 << 20;
        let dir = tempfile::tempdir().unwrap();
        let mut w = SegmentWriter::new_with_write_behind(&dir.path().join("s.seg"), 1).unwrap();
        let r = unpaced(|| {
            unpaced(|| assert!(record(&mut w, MIB).is_none()));
            (0..8).all(|_| record(&mut w, MIB).is_none())
        });
        assert!(r, "no step inside unpaced, also past BEHIND_START");
        assert!(!UNPACED.with(Cell::get), "the mark ends with the call");
        assert!(matches!(record(&mut w, 16), Some(BehindStep::Start(..))), "the next write starts the sync");
    }

    // The write-behind is on by default on Linux only (see `WriteBehind`),
    // and a failed record write moves nothing.
    #[test]
    fn write_behind_default_and_failed_write() {
        let dir = tempfile::tempdir().unwrap();
        let w = SegmentWriter::new(&dir.path().join("a.seg"), 1).unwrap();
        assert_eq!(w.behind.is_some(), cfg!(target_os = "linux"));
        let mut w = SegmentWriter::new_with_write_behind(&dir.path().join("b.seg"), 1).unwrap();
        w.fail_next_io();
        let slot = w.begin_write(1).unwrap();
        let r = slot.write([SegmentEntry::Op { bytes: vec![1; 16] }]);
        assert!(r.is_err());
        w.end_write(slot, &r);
        assert!(w.write_behind().is_none(), "a failed write adds no bytes");
    }
}
