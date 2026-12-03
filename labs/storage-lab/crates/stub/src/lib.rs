//! The pass-through stub: the simplest candidate that can pass the suite. It
//! is no design under test. It proves that the suite, the world and the bench
//! work.
//!
//! An object is one blob `o/<id>` with one zstd frame, written by an upload.
//! The head, the epoch and the covered log positions are one value of the ref
//! `head`. The log is the log space. `format` has the bytes of all of them,
//! and `journal` says which records of the log count.
//!
//! A GC puts a small mark in the place of each dead blob. It copies nothing.
//! The marks stay, so the number of blobs never goes down. `retired` says why
//! a late removal of an older session does nothing. The live set goes to the
//! store too.
//!
//! The pin of a put holds until a later commit of the session works. So an
//! object that a head will need survives each GC before that commit.
//!
//! After a failed sync the session is broken: each later changing call and
//! each sync gives an error, because the bytes that the sync did not save
//! still read well and a later sync would not save them. It leaves a note, the
//! blob `lost/<epoch>`. The next Writer writes the bytes again: the objects
//! when it finds a note, and the records of the log always. A session that
//! finds a note after its own sync is broken too, because a sync of an older
//! session loses the bytes of both. A process that is killed after the failed
//! sync and before its note is not covered, and no other process that syncs
//! between the two.
//!
//! [`Exec::Auto`] is the host.
//!
//! The epoch check of a changing call reads the ref before the change, so it
//! cannot stop a put that passed the check just before a new session opened.
//! Such a put stores a good object that nobody needs. `commit`, `log_append`
//! and the removals of a GC have a check at the change itself.

mod buggy;
mod device_path;
mod format;
mod gc;
mod head;
mod journal;
mod object;
mod retired;
mod retry;

use buggy::Buggy;
use device_path::{DevicePath, sample};
use fastcdc::v2020;
use gc::Gc;
use head::HeadValue;
use lab_facade::{
    BlobSpace, Candidate, ChunkParams, ChunkRef, CrashModel, Device, Epoch, ErrorKind, Exec,
    GcReport, GcTicket, HeadRecord, Info, LogSpace, Lsn, ObjId, ObjReader, Op, OpenMode, Page,
    RefSpace, Result, Session, Source, Space, StoreError, StreamRef, Verdict, Version, World,
    stream,
};
use retired::Retired;
use retry::{Retry, TRIES};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

/// The bugs that a test can switch on. Each one must make a property fail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StubBug {
    /// No bug.
    #[default]
    None,
    /// `commit` publishes the head with no sync of the objects before it.
    HeadBeforeObjects,
    /// `put` writes an object again that is there.
    DoubleStore,
    /// `fsync` does nothing.
    FsyncDoesNothing,
    /// `commit` does not look at the expected version.
    CasIgnoresVersion,
    /// `replay` starts at the first record of the log.
    ReplayIgnoresHead,
    /// A GC removes objects that were used after its start.
    GcIgnoresTouched,
    /// An open reader of a removed object gives Ok and no bytes.
    ReaderGivesWrongBytes,
    /// `scan` loses the last id of a page that is not the last page.
    ScanLosesLastOfPage,
    /// `put` does not store the last item of a batch of more than one.
    BatchDropsLast,
    /// A changing call does not check the epoch.
    EpochNotChecked,
    /// `replay` gives a record with no check of its bytes.
    LogNotChecked,
    /// `put` takes a blob that is there for good and does not read it.
    DedupTrustsBlob,
    /// `commit` swaps again after Ambiguous and does not read first.
    AmbiguousTriedAgain,
    /// A pin ends with its call and not with the GC.
    PinEndsWithCall,
    /// `put` finds its dedup hits first, reads them, and pins them last.
    PinComesLate,
    /// A read does not check the bytes.
    ReadNotChecked,
    /// After a failed sync a second one makes it good.
    SyncTriedAgain,
    /// `write_stream` holds the whole stream in memory.
    HoldsWholeStream,
    /// A GC walks the list and the live set in step and trusts the list.
    SweepTrustsList,
    /// The device result of `verify` is one place off.
    DeviceResultShifted,
    /// The host does not check the device result of this operation.
    TrustsDevice(Op),
    /// An open as Writer leaves old uploads there.
    UploadsNotAborted,
    /// A pin of a put holds only for a GC that started before it.
    PinsStartAtBegin,
    /// A call that runs at `gc_begin` has no pin.
    RunningNotPinned,
    /// A GC of an older session goes on, and it deletes with no condition.
    OldGcGoesOn,
    /// A GC that another one replaced goes on with the pins of the other one.
    DroppedGcGoesOn,
    /// A log record of an older session that comes late counts.
    LateRecordCounts,
    /// The head has one covered position for the logs of all hosts.
    OneCover,
    /// `log_append` looks only at the log of its host.
    AppendLooksAtLogOnly,
    /// A commit that lost the compare and swap takes the newest version and
    /// tries again, in an older session too.
    OldCommitWins,
    /// An open that lost the swap of the epoch goes on with the number.
    EpochTwice,
    /// A commit with a lost answer says CasConflict when it finds another
    /// head.
    LostAnswerIsConflict,
    /// A new session trusts bytes that a failed sync did not save.
    TrustsLostBytes,
    /// Two syncs at one time do not see that the other one failed.
    SyncsAtOnce,
    /// `fsync` of a thread says Ok while the sync of another one runs.
    FsyncJoinsTooLate,
    /// The open takes one list as all that there is, and a put of an object
    /// that is not in it stays in memory until a sync. A GC takes that copy
    /// for the good one.
    OpenTrustsList,
    /// An object whose blob is cut does not exist.
    CutIsMissing,
    /// `verify` says Bad after one wrong read.
    BadAtOnce,
    /// A read error has the kind Ambiguous.
    ReadIsAmbiguous,
    /// After an error the next call fails too.
    FailsOnceMore,
    /// 409 is a lost race.
    ConflictIsLostRace,
    /// 409 is tried again with no end.
    ConflictForever,
    /// A slow open goes on when a newer Writer is there, and removes what the
    /// newer one needs.
    SlowOpenGoesOn,
    /// A GC moves the live objects. After a killed process the next GC takes
    /// a copy for good that was never synced, and removes the original.
    CopyWins,
    /// A Reader knows only the objects of its open.
    ReaderIsStale,
    /// After a failed sync the objects of the session are gone for it.
    GoneAfterFailedSync,
    /// A sync says Ok when another sync of the session runs.
    JoinsRunningSync,
    /// `barrier` does nothing.
    BarrierDoesNothing,
    /// A GC moves the live objects and removes each original before a sync.
    MovesWithNoSync,
    /// A GC removes the objects that the open did not find in its list.
    UnknownIsDead,
    /// A sync does nothing when this session changed nothing since its last
    /// one. The note goes away before the sync is done.
    SyncOnlyWhenChanged,
    /// A barrier and a commit write a list of the objects. A later session
    /// trusts it, also when the objects went.
    ListOutlivesObjects,
    /// An open drops the old log records before the head covers the copies.
    OpenDropsEarly,
    /// A head with wrong bytes is no head.
    BadHeadIsNoHead,
    /// An older writer finds no object.
    OldWriterFindsNothing,
    /// An object that is not in the list of the host does not exist.
    LocalListIsAll,
    /// A host trusts its own list of the stored objects, also after another
    /// host changed the store.
    LocalListIsTrusted,
    /// A sync does not look if a sync of another session failed.
    ForgetsOtherSyncs,
    /// After a failed sync an object that reads wrong once is not written
    /// again.
    WrongReadIsSkipped,
    /// `replay` goes by the head that it read first.
    ReplayKeepsCover,
    /// A GC moves the live objects, and a Reader goes by the places that it
    /// found at its open. `scan` gives only what was not moved.
    ReaderKnowsPlaces,
    /// What was put while a stream ran goes with the stream.
    StreamOwnsObjects,
    /// The lists of the stored objects are named by the epoch. A list that is
    /// there is not written again.
    EpochNamesList,
    /// A GC does not make the head durable first.
    GcTrustsHead,
    /// After a failed sync the bytes of one wrong read are written again.
    WrongReadIsKept,
    /// A GC removes a live object that is damaged.
    GcDropsDamaged,
    /// A wrong log record is the end of the log.
    BadRecordEndsLog,
}

/// The stub.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stub {
    /// The bug that is switched on.
    pub bug: StubBug,
}

/// The most items of one batch.
const MAX_ITEMS: usize = 1024;
/// The most bytes of one `put`.
const MAX_BATCH: usize = 4 << 20;
/// The most bytes of one object.
const MAX_OBJECT: usize = 64 << 10;
/// The ref of the head.
const HEAD: &str = "head";
/// The tries of an open against other opens.
const OPEN_TRIES: usize = 16;

fn err<T>(kind: ErrorKind, op: &'static str) -> Result<T> {
    Err(StoreError::new(kind, op))
}

/// The blobs of the objects.
const OBJECTS: &str = "o/";

fn blob_name(id: &ObjId) -> String {
    format!("{OBJECTS}{id}")
}

/// The id in a blob name.
fn name_id(name: &str) -> Option<ObjId> {
    let hex = name.strip_prefix(OBJECTS)?.as_bytes();
    let (pairs, []) = hex.as_chunks::<2>() else {
        return None;
    };
    let mut id = [0; 33];
    if pairs.len() != id.len() {
        return None;
    }
    for (b, p) in id.iter_mut().zip(pairs) {
        *b = u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()?;
    }
    Some(ObjId(id))
}

impl Candidate for Stub {
    fn name(&self) -> &'static str {
        "stub"
    }

    fn open(&self, world: &Arc<dyn World>, mode: OpenMode) -> Result<Arc<dyn Session>> {
        if world.blobs().is_none() || world.refs().is_none() || world.log().is_none() {
            return err(ErrorKind::Unsupported, "stub.open");
        }
        let mut s = StubSession {
            world: world.clone(),
            bug: self.bug,
            mode,
            epoch: Epoch(0),
            log_name: 0,
            markers: Vec::new(),
            log_next: AtomicU64::new(0),
            void: Mutex::default(),
            gc: Gc::new(self.bug),
            retired: Mutex::default(),
            streams: RwLock::new(()),
            syncs: Mutex::default(),
            broken: AtomicBool::new(false),
            device: DevicePath::default(),
            samples: AtomicU64::new(0),
            buggy: Buggy::default(),
            me: Weak::new(),
        };
        s.open_buggy()?;
        match mode {
            OpenMode::Reader => {
                let seen = s.load()?.map(|(v, _)| v).unwrap_or_default();
                s.epoch = Epoch(seen.epoch);
            }
            OpenMode::Writer => {
                // A sync of an older session that fails in between can lose
                // what the open wrote, so it starts again.
                for n in 0.. {
                    if n == OPEN_TRIES {
                        return err(ErrorKind::Io, "stub.open");
                    }
                    s.take_epoch()?;
                    s.take_retired()?;
                    // The head must be durable before the log is cut.
                    if s.write_lost_again()? && !s.forgets_notes() {
                        continue;
                    }
                    if self.bug != StubBug::UploadsNotAborted {
                        s.abort_uploads()?;
                    }
                    s.drop_live_sets()?;
                    s.open_log()?;
                    if s.forgets_notes() || s.lost_notes()?.is_empty() {
                        break;
                    }
                }
                s.device = DevicePath::open(world.device());
            }
        }
        Ok(Arc::new_cyclic(|me| {
            s.me = me.clone();
            s
        }))
    }
}

struct StubSession {
    world: Arc<dyn World>,
    bug: StubBug,
    mode: OpenMode,
    epoch: Epoch,
    /// The name of the log of this host.
    log_name: u64,
    /// The markers of the log up to the one of this session.
    markers: Vec<(u64, u64)>,
    /// The position after the last record that this session knows.
    log_next: AtomicU64,
    /// Records that must not count, and whose void is not in the log yet.
    void: Mutex<Vec<u64>>,
    gc: Gc,
    retired: Mutex<Retired>,
    /// A stream write holds this, and the start of a GC waits for it.
    streams: RwLock<()>,
    /// One sync at a time.
    syncs: Mutex<()>,
    /// A sync failed.
    broken: AtomicBool,
    device: DevicePath,
    /// The count of the samples so far, as a seed.
    samples: AtomicU64,
    /// Only for the bugs of a test.
    buggy: Buggy,
    /// This session, for the readers.
    me: Weak<StubSession>,
}

impl StubSession {
    // `open` checked that the three spaces are there.
    fn blobs(&self) -> Retry<'_, dyn BlobSpace + '_> {
        Retry(self.world.blobs().expect("the world has blobs"))
    }

    fn refs(&self) -> Retry<'_, dyn RefSpace + '_> {
        Retry(self.world.refs().expect("the world has refs"))
    }

    fn log(&self) -> Retry<'_, dyn LogSpace + '_> {
        Retry(self.world.log().expect("the world has a log"))
    }

    /// Counts a call of the contract.
    fn count(&self, name: &'static str) {
        self.world.meter().add(name, 1);
    }

    /// The value of the head ref.
    fn load(&self) -> Result<Option<(HeadValue, Version)>> {
        for _ in 0..TRIES {
            let Some((data, v)) = self.refs().get(HEAD)? else {
                return Ok(None);
            };
            if let Some(h) = HeadValue::decode(&data) {
                return Ok(Some((h, v)));
            }
            if self.bug == StubBug::BadHeadIsNoHead {
                return Ok(None);
            }
        }
        err(ErrorKind::Corrupt, "stub.head")
    }

    fn not_broken(&self, op: &'static str) -> Result<()> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(StoreError::with(
                ErrorKind::Io,
                op,
                "a sync of this session failed",
            ));
        }
        Ok(())
    }

    /// Swaps the head ref. After a lost answer, or when the compare failed, it
    /// reads before it tries again.
    fn swap_head(&self, seen: &Version, value: &HeadValue) -> Result<Version> {
        const OP: &str = "stub.commit";
        let bytes = value.encode();
        let mut seen = seen.clone();
        let mut lost = false;
        let mut n = 0;
        while n < TRIES || self.bug == StubBug::ConflictForever {
            n += 1;
            let e = match self.refs().cas(HEAD, Some(&seen), &bytes) {
                Err(e) if matches!(e.kind, ErrorKind::Ambiguous | ErrorKind::CasConflict) => e,
                r => return r,
            };
            if e.kind == ErrorKind::CasConflict && self.bug == StubBug::ConflictIsLostRace {
                return Err(e);
            }
            lost |= e.kind == ErrorKind::Ambiguous;
            if self.bug == StubBug::AmbiguousTriedAgain {
                if e.kind == ErrorKind::CasConflict {
                    return Err(e);
                }
                continue;
            }
            match self.load() {
                // The value names the epoch, so it is our own.
                Ok(Some((now, v))) if lost && now == *value => return Ok(v),
                // The server refused it, but nothing changed.
                Ok(Some((_, v))) if v == seen => {}
                Ok(Some((_, v))) if self.bug == StubBug::OldCommitWins => seen = v,
                // After a lost answer our head can have been there.
                Ok(_) if lost && self.bug != StubBug::LostAnswerIsConflict => {
                    return err(ErrorKind::Ambiguous, OP);
                }
                Ok(_) => return err(ErrorKind::CasConflict, OP),
                Err(_) if lost => return err(ErrorKind::Ambiguous, OP),
                Err(e) => return Err(e),
            }
        }
        err(
            if lost {
                ErrorKind::Ambiguous
            } else {
                ErrorKind::Transient
            },
            OP,
        )
    }

    /// Starts a new epoch.
    fn take_epoch(&mut self) -> Result<()> {
        for _ in 0..OPEN_TRIES {
            let (mut value, seen) = match self.load()? {
                Some((h, v)) => (h, Some(v)),
                None => (HeadValue::default(), None),
            };
            value.epoch += 1;
            match self.refs().cas(HEAD, seen.as_ref(), &value.encode()) {
                Ok(_) => {}
                Err(e)
                    if e.kind == ErrorKind::CasConflict
                        && self.bug == StubBug::ConflictIsLostRace =>
                {
                    return Err(e);
                }
                Err(e) if e.kind == ErrorKind::CasConflict && self.bug == StubBug::EpochTwice => {}
                // After a lost answer one epoch is not used.
                Err(e) if matches!(e.kind, ErrorKind::CasConflict | ErrorKind::Ambiguous) => {
                    continue;
                }
                Err(e) => return Err(e),
            }
            self.refs().sync()?;
            self.epoch = Epoch(value.epoch);
            return Ok(());
        }
        err(ErrorKind::Transient, "stub.open")
    }

    /// Stops a changing call of a Reader or of an older epoch.
    fn may_change(&self, op: &'static str) -> Result<Option<(HeadValue, Version)>> {
        if self.mode == OpenMode::Reader {
            return err(ErrorKind::Unsupported, op);
        }
        self.not_broken(op)?;
        let now = self.load()?;
        match &now {
            Some((h, _)) if h.epoch == self.epoch.0 => Ok(now),
            Some(_) if self.bug == StubBug::EpochNotChecked => Ok(now),
            _ => err(ErrorKind::CasConflict, op),
        }
    }

    /// A call that failed because a newer Writer is there says so.
    fn fenced<T>(&self, op: &'static str, r: Result<T>) -> Result<T> {
        match r {
            Err(e) if matches!(e.kind, ErrorKind::NotFound | ErrorKind::Corrupt) => {
                match self.load() {
                    Ok(Some((h, _))) if h.epoch > self.epoch.0 => err(ErrorKind::CasConflict, op),
                    _ => Err(e),
                }
            }
            r => r,
        }
    }

    /// Aborts the uploads of sessions that did not end them.
    fn abort_uploads(&self) -> Result<()> {
        loop {
            let page = match self.blobs().uploads(None, MAX_ITEMS) {
                // A world with no uploads has none to abort.
                Err(e) if e.kind == ErrorKind::Unsupported => return Ok(()),
                r => r?,
            };
            if page.items.is_empty() {
                return Ok(());
            }
            for (_, u) in &page.items {
                match self.blobs().upload_abort(u) {
                    Err(e) if e.kind != ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
        }
    }

    /// Removes the live sets of GCs of older sessions.
    fn drop_live_sets(&self) -> Result<()> {
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = self.blobs().list(gc::PREFIX, after.as_deref(), MAX_ITEMS)?;
            let old = |name: &&str| {
                let epoch = gc::epoch_of(name);
                epoch < self.epoch.0 || self.bug == StubBug::SlowOpenGoesOn
            };
            let names = page.items.iter().map(|(n, _)| n.as_str());
            let names: Vec<&str> = names.filter(old).collect();
            if !names.is_empty() {
                self.blobs().delete(&names)?;
            }
            match page.next {
                Some(next) => after = Some(next),
                None => return Ok(()),
            }
        }
    }

    /// Removes the blobs of a live set that is not needed. What stays goes
    /// at the next open.
    fn drop_parts(&self, parts: &[Arc<gc::LivePart>]) {
        for names in parts.chunks(MAX_ITEMS) {
            let names: Vec<&str> = names.iter().map(|p| p.name.as_str()).collect();
            let _ = self.blobs().delete(&names);
        }
    }

    /// The device, when the call must try it.
    fn device(&self, via: Exec, op: Op, name: &'static str) -> Result<Option<&dyn Device>> {
        match (via, self.world.device()) {
            (Exec::Auto | Exec::Host, _) => Ok(None),
            (Exec::Device, Some(d)) if self.device.ops.has(op) => Ok(Some(d)),
            (Exec::Device, _) => err(ErrorKind::Unsupported, name),
        }
    }

    /// The items of `n` device results that the host checks.
    fn sample(&self, n: usize, op: Op) -> std::collections::HashSet<usize> {
        if self.bug == StubBug::TrustsDevice(op) {
            return Default::default();
        }
        let count = self.samples.fetch_add(1, Ordering::SeqCst);
        sample(n, self.epoch.0 << 32 | count)
    }

    fn check_batch(&self, items: usize, op: &'static str) -> Result<()> {
        if items > MAX_ITEMS {
            return err(ErrorKind::Unsupported, op);
        }
        Ok(())
    }

    /// The ids of all objects, when they are not too many for one command.
    fn table(&self) -> Result<Option<Vec<ObjId>>> {
        let mut ids = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        for _ in 0..4 {
            let page = self.blobs().list(OBJECTS, after.as_deref(), MAX_ITEMS)?;
            ids.extend(page.items.iter().filter_map(|(n, _)| name_id(n)));
            match page.next {
                Some(next) => after = Some(next),
                None => {
                    ids.sort();
                    ids.dedup();
                    return Ok(Some(ids));
                }
            }
        }
        Ok(None)
    }

    /// `exists` by the device, or `None` when the host must do it. The host
    /// checks each id that was found.
    fn exists_by(&self, dev: &dyn Device, ids: &[ObjId]) -> Result<Option<Vec<bool>>> {
        let Some(table) = self.table()? else {
            return Ok(None);
        };
        let Some(found) = self.device.exists(dev, &table, ids) else {
            return Ok(None);
        };
        let sample = self.sample(ids.len(), Op::Exists);
        for (i, id) in ids.iter().enumerate() {
            if (found[i] && self.bug != StubBug::TrustsDevice(Op::Exists)) || sample.contains(&i) {
                let there = !matches!(self.look(id)?, Found::Missing);
                if there != found[i] {
                    return Ok(None);
                }
            }
        }
        Ok(Some(found))
    }

    /// `verify` by the device, or `None` when the host must do it. The host
    /// checks each bad object and a sample of the good ones.
    fn verify_by(&self, dev: &dyn Device, ids: &[ObjId]) -> Result<Option<Vec<Verdict>>> {
        /// The objects of one command. Their bytes fit in one transfer, and
        /// their ids in one parameter buffer.
        const GROUP: usize = 32;
        let mut out = Vec::new();
        for ids in ids.chunks(GROUP) {
            let mut objects = Vec::new();
            for id in ids {
                // The bytes as they are, also when they are wrong.
                let mut raw = None;
                let found = self.look_with(id, &mut |f| {
                    raw = format::decompress(f, MAX_OBJECT);
                    raw.clone()
                })?;
                objects.push(match (found, raw) {
                    (Found::Missing, _) => None,
                    (_, raw) => Some((*id, raw.unwrap_or_default())),
                });
            }
            let there: Vec<(ObjId, Vec<u8>)> = objects.iter().flatten().cloned().collect();
            let Some(good) = self.device.verify(dev, &there) else {
                return Ok(None);
            };
            let sample = self.sample(there.len(), Op::Verify);
            for (i, (id, data)) in there.iter().enumerate() {
                let check = !good[i] && self.bug != StubBug::TrustsDevice(Op::Verify);
                if (check || sample.contains(&i)) && (ObjId::of(data) == *id) != good[i] {
                    return Ok(None);
                }
            }
            let mut good = good.into_iter();
            out.extend(objects.iter().map(|o| match o {
                None => Verdict::Missing,
                Some(_) if good.next() == Some(true) => Verdict::Good,
                Some(_) => Verdict::Bad,
            }));
        }
        if self.bug == StubBug::DeviceResultShifted && !out.is_empty() {
            out.rotate_right(1);
        }
        Ok(Some(out))
    }

    /// `chunk` by the device, or `None` when the host must do it. The host
    /// cuts a sample of the chunks again.
    fn chunk_by(&self, dev: &dyn Device, data: &[u8], p: ChunkParams) -> Option<Vec<ChunkRef>> {
        let chunks = self.device.chunk(dev, data, p)?;
        let good = self.sample(chunks.len(), Op::Chunk).into_iter().all(|i| {
            let rest = &data[chunks[i].off as usize..];
            // A cut depends only on the bytes after the cut before it.
            let cut = v2020::FastCDC::new(rest, p.min, p.avg, p.max).next();
            cut.is_some_and(|c| {
                c.length == chunks[i].len as usize && ObjId::of(&rest[..c.length]) == chunks[i].id
            })
        });
        good.then_some(chunks)
    }

    /// Tells for each id, which ascend, if it is live.
    fn live_ids(
        &self,
        live: &mut gc::LiveSet,
        ids: &[ObjId],
        dev: Option<&dyn Device>,
    ) -> Result<Vec<bool>> {
        if let Some(dev) = dev
            && let Some(said) = self.live_by(dev, live, ids)?
        {
            return Ok(said);
        }
        ids.iter().map(|id| live.has(&self.blobs(), id)).collect()
    }

    /// The same by the device, or `None` when the host must do it. The host
    /// checks each dead id, and a sample of the live ones.
    fn live_by(
        &self,
        dev: &dyn Device,
        live: &mut gc::LiveSet,
        ids: &[ObjId],
    ) -> Result<Option<Vec<bool>>> {
        /// The most live ids for one command.
        const MOST: usize = 64 << 10;
        let (Some(first), Some(last)) = (ids.first(), ids.last()) else {
            return Ok(Some(Vec::new()));
        };
        let Some(near) = live.between(&self.blobs(), first, last, MOST)? else {
            return Ok(None);
        };
        let Some(said) = self.device.live(dev, ids, &near) else {
            return Ok(None);
        };
        let sample = self.sample(ids.len(), Op::Sweep);
        for (i, id) in ids.iter().enumerate() {
            let check = !said[i] && self.bug != StubBug::TrustsDevice(Op::Sweep);
            if (check || sample.contains(&i)) && live.has(&self.blobs(), id)? != said[i] {
                return Ok(None);
            }
        }
        Ok(Some(said))
    }
}

impl StubSession {
    fn publish(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        const OP: &str = "stub.commit";
        self.write_voids()?;
        let covered = self.log_next.load(Ordering::SeqCst);
        let Some((now, seen)) = self.may_change(OP)? else {
            return err(ErrorKind::CasConflict, OP);
        };
        // The open wrote the ref, so it has a version before the first
        // commit too. The caller does not know that one.
        let expects = match (&now.record, expected) {
            (None, None) => true,
            (Some(_), Some(v)) => *v == seen,
            _ => false,
        };
        if !expects && self.bug != StubBug::CasIgnoresVersion {
            return err(ErrorKind::CasConflict, OP);
        }
        if self.bug != StubBug::HeadBeforeObjects && self.must_sync(Space::Blob) {
            self.sync(OP, || {
                self.write_staged()?;
                self.blobs().sync()
            })?;
        }
        let mut value = HeadValue {
            record: Some(head.clone()),
            ..now
        };
        let cover = self.cover_of(&value, covered);
        let covered = cover.pos;
        value.set_cover(cover);
        let version = match self.swap_head(&seen, &value) {
            // The bug: take the newest version and try again.
            Err(e)
                if e.kind == ErrorKind::CasConflict && self.bug == StubBug::CasIgnoresVersion =>
            {
                return self.publish(expected, head);
            }
            r => r?,
        };
        // The head changed, but it can get lost in a crash.
        let synced = self.sync(OP, || self.refs().sync());
        synced.map_err(|e| StoreError::with(ErrorKind::Ambiguous, OP, e))?;
        // The head is durable, so the commit is done. A drop that fails only
        // costs space, and the next open or commit does it again. The last
        // covered frame stays: it has the name of the log.
        let _ = self.log().drop_before(Lsn(covered.saturating_sub(1)));
        self.note_list()?;
        Ok(version)
    }

    fn sweep(&self, t: GcTicket, via: Exec) -> Result<GcReport> {
        const OP: &str = "stub.gc_finish";
        self.may_change(OP)?;
        let dev = self.device(via, Op::Sweep, OP)?;
        let mut live = self.gc.live(t)?;
        // The head that the live set was made from must be durable first, or
        // a crash brings an older head back.
        if self.moves() {
            self.move_live(&mut live)?;
        } else {
            self.sync(OP, || self.blobs().sync())?;
        }
        if self.bug != StubBug::GcTrustsHead {
            self.sync(OP, || self.refs().sync())?;
        }
        let mut report = GcReport::default();
        let mut after: Option<Vec<u8>> = None;
        // Only for the bug: the live ids that the list did not reach.
        let mut in_step = match self.bug {
            StubBug::SweepTrustsList => live.all(&self.blobs())?.into(),
            _ => std::collections::VecDeque::new(),
        };
        loop {
            self.may_change(OP)?;
            let page = self.blobs().list(OBJECTS, after.as_deref(), MAX_ITEMS)?;
            // A list can give names twice or in another order.
            let mut sizes = HashMap::new();
            for (name, len) in &page.items {
                if let Some(id) = name_id(name)
                    && *len != format::GONE.len() as u64
                {
                    sizes.insert(id, *len);
                }
            }
            let mut ids: Vec<ObjId> = sizes.keys().copied().collect();
            ids.sort();
            let is_live = if self.bug == StubBug::SweepTrustsList {
                let mut step = |id| in_step.pop_front_if(|l| l == id).is_some();
                ids.iter().map(&mut step).collect()
            } else {
                self.live_ids(&mut live, &ids, dev)?
            };
            let dead = ids.iter().zip(is_live).filter(|(_, l)| !l);
            let dead: Vec<ObjId> = dead.map(|(id, _)| *id).collect();
            let pins = self.bug != StubBug::GcIgnoresTouched;
            let mut dead = self.gc.take(t, dead, pins)?;
            if self.bug == StubBug::OpenTrustsList {
                let staged = self.buggy.staged.lock().unwrap();
                dead.extend(ids.iter().filter(|id| staged.contains_key(id)));
            }
            if self.bug == StubBug::GcDropsDamaged {
                for id in &ids {
                    if matches!(self.look(id)?, Found::Bad) {
                        dead.push(*id);
                    }
                }
                dead.sort();
                dead.dedup();
            }
            if self.bug == StubBug::StreamOwnsObjects {
                dead.extend(ids.iter().filter(|id| self.is_known(id)));
                dead.sort();
                dead.dedup();
            }
            if self.bug == StubBug::UnknownIsDead {
                dead.extend(ids.iter().filter(|id| !self.is_known(id)));
                dead.sort();
                dead.dedup();
            }
            let gone = self.remove(&dead);
            self.gc.left(&dead);
            report.removed_objects += gone?;
            report.removed_bytes += dead.iter().map(|id| sizes[id]).sum::<u64>();
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        self.gc.end(t)?;
        self.drop_parts(&live.parts);
        Ok(report)
    }
}

/// What a read of one object gave.
enum Found {
    Missing,
    Good(Vec<u8>),
    Bad,
}

impl Session for StubSession {
    fn info(&self) -> Info {
        Info {
            max_batch_items: MAX_ITEMS,
            max_batch_bytes: MAX_BATCH,
            max_object_bytes: MAX_OBJECT,
            durable_on_return: self.world.crash_model(Space::Blob) == CrashModel::AckDurable,
            reads_survive_removal: false,
            ops: self.device.ops,
        }
    }

    fn epoch(&self) -> Epoch {
        self.epoch
    }

    fn put(&self, items: &[&[u8]], out: &mut Vec<ObjId>) -> Result<()> {
        self.count("call.put");
        out.clear();
        self.check_batch(items.len(), "stub.put")?;
        let bytes: usize = items.iter().map(|d| d.len()).sum();
        if bytes > MAX_BATCH || items.iter().any(|d| d.len() > MAX_OBJECT) {
            return err(ErrorKind::Unsupported, "stub.put");
        }
        self.may_change("stub.put")?;
        out.extend(items.iter().map(|d| ObjId::of(d)));
        self.fails_once_more("stub.put")?;
        if self.bug == StubBug::PinComesLate && self.names_there(out)? {
            let _late = self.gc.pin_put(out);
            return Ok(());
        }
        let _pin = self.gc.pin_put(out);
        let mut stored = items.len();
        if self.bug == StubBug::BatchDropsLast && stored > 1 {
            stored -= 1;
        }
        for (data, id) in items[..stored].iter().zip(out.iter()) {
            let stored = self.store(id, data);
            let stored = self.note_error(stored);
            self.fenced("stub.put", stored)?;
        }
        Ok(())
    }

    fn get(
        &self,
        ids: &[ObjId],
        via: Exec,
        sink: &mut dyn FnMut(usize, Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        self.count("call.get");
        self.check_batch(ids.len(), "stub.get")?;
        let dev = self.device(via, Op::Decompress, "stub.get")?;
        let _pin = self.gc.pin(ids);
        for (i, id) in ids.iter().enumerate() {
            let mut found = match dev {
                None => self.look(id)?,
                Some(dev) => self.look_with(id, &mut |f| {
                    let d = self.device.decompress(dev, f, MAX_OBJECT)?;
                    (self.bug == StubBug::TrustsDevice(Op::Decompress) || ObjId::of(&d) == *id)
                        .then_some(d)
                })?,
            };
            if matches!(found, Found::Bad) && dev.is_some() {
                found = self.look(id)?;
            }
            match found {
                Found::Good(d) => sink(i, Some(&d))?,
                Found::Bad if self.bug == StubBug::ReadIsAmbiguous => {
                    return err(ErrorKind::Ambiguous, "stub.get");
                }
                Found::Bad => return err(ErrorKind::Corrupt, "stub.get"),
                Found::Missing => sink(i, None)?,
            }
        }
        Ok(())
    }

    fn exists(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()> {
        self.count("call.exists");
        out.clear();
        self.check_batch(ids.len(), "stub.exists")?;
        if let Some(dev) = self.device(via, Op::Exists, "stub.exists")?
            && let Some(found) = self.exists_by(dev, ids)?
        {
            *out = found;
            return Ok(());
        }
        for id in ids {
            out.push(!matches!(self.look(id)?, Found::Missing));
        }
        Ok(())
    }

    fn verify(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()> {
        self.count("call.verify");
        out.clear();
        self.check_batch(ids.len(), "stub.verify")?;
        if let Some(dev) = self.device(via, Op::Verify, "stub.verify")?
            && let Some(verdicts) = self.verify_by(dev, ids)?
        {
            *out = verdicts;
            return Ok(());
        }
        for id in ids {
            out.push(match self.look(id)? {
                Found::Good(_) => Verdict::Good,
                Found::Bad => Verdict::Bad,
                Found::Missing => Verdict::Missing,
            });
        }
        Ok(())
    }

    fn chunk(&self, data: &[u8], p: ChunkParams, via: Exec, out: &mut Vec<ChunkRef>) -> Result<()> {
        self.count("call.chunk");
        out.clear();
        let dev = self.device(via, Op::Chunk, "stub.chunk")?;
        // The cutter panics on sizes out of its limits.
        if !(v2020::MINIMUM_MIN..=v2020::MINIMUM_MAX).contains(&p.min)
            || !(v2020::AVERAGE_MIN..=v2020::AVERAGE_MAX).contains(&p.avg)
            || !(v2020::MAXIMUM_MIN..=v2020::MAXIMUM_MAX).contains(&p.max)
            || p.min > p.avg
            || p.avg > p.max
        {
            return err(ErrorKind::Unsupported, "stub.chunk");
        }
        if let Some(chunks) = dev.and_then(|dev| self.chunk_by(dev, data, p)) {
            *out = chunks;
            return Ok(());
        }
        for c in v2020::FastCDC::new(data, p.min, p.avg, p.max) {
            out.push(ChunkRef {
                off: c.offset as u64,
                len: c.length as u32,
                id: ObjId::of(&data[c.offset..c.offset + c.length]),
            });
        }
        Ok(())
    }

    fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>> {
        self.count("call.scan");
        let page = self.blobs().list(OBJECTS, after, limit)?;
        let mut items = Vec::new();
        for id in page.items.iter().filter_map(|(n, _)| name_id(n)) {
            // A blob that a crash cut is no object.
            if !matches!(self.look(&id)?, Found::Missing) {
                items.push(id);
            }
        }
        if self.bug == StubBug::ScanLosesLastOfPage && page.next.is_some() {
            items.pop();
        }
        Ok(Page {
            items,
            next: page.next,
        })
    }

    fn open_reader(&self, id: &ObjId) -> Result<Option<Box<dyn ObjReader>>> {
        self.count("call.open_reader");
        let _pin = self.gc.pin(&[*id]);
        let len = match self.look(id)? {
            Found::Missing => return Ok(None),
            Found::Bad => return err(ErrorKind::Corrupt, "stub.open_reader"),
            Found::Good(d) => d.len() as u64,
        };
        Ok(Some(Box::new(StubReader {
            session: self.me.upgrade().expect("the caller holds the session"),
            id: *id,
            len,
        })))
    }

    fn write_stream(&self, src: &mut dyn Source) -> Result<StreamRef> {
        self.count("call.write_stream");
        let _running = self.streams.read().unwrap();
        if self.bug == StubBug::HoldsWholeStream {
            let mut whole = vec![0; src.len() as usize];
            src.read_at(0, &mut whole)?;
            // The frames of all of it, too, before the first write.
            let frames: Vec<_> = whole.chunks(stream::LEAF).map(format::compress).collect();
            let r = stream::write_stream(self, src);
            drop(frames);
            return r;
        }
        stream::write_stream(self, src)
    }

    fn read_stream(&self, s: &StreamRef, off: u64, buf: &mut [u8]) -> Result<usize> {
        self.count("call.read_stream");
        stream::read_stream(self, s, off, buf)
    }

    fn stream_objects(&self, s: &StreamRef, f: &mut dyn FnMut(&ObjId) -> Result<()>) -> Result<()> {
        self.count("call.stream_objects");
        stream::stream_objects(self, s, f)
    }

    fn barrier(&self) -> Result<()> {
        self.count("call.barrier");
        self.fails_once_more("stub.barrier")?;
        if !self.must_sync(Space::Blob) || self.bug == StubBug::BarrierDoesNothing {
            return Ok(());
        }
        let done = self.sync("stub.barrier", || {
            self.write_staged()?;
            self.blobs().sync()
        });
        self.note_list()?;
        self.note_error(done)
    }

    fn log_append(&self, rec: &[u8]) -> Result<Lsn> {
        self.count("call.log_append");
        if self.bug == StubBug::AppendLooksAtLogOnly {
            self.not_broken("stub.log_append")?;
        } else {
            self.may_change("stub.log_append")?;
        }
        self.fails_once_more("stub.log_append")?;
        self.log_gets_dirty();
        let done = self.append(rec);
        self.note_error(done)
    }

    fn fsync(&self) -> Result<()> {
        self.count("call.fsync");
        if self.bug == StubBug::FsyncDoesNothing {
            return Ok(());
        }
        if self.bug == StubBug::FsyncJoinsTooLate && !self.log_is_dirty() {
            return Ok(());
        }
        if !self.must_sync(Space::Log) {
            return Ok(());
        }
        self.sync("stub.fsync", || {
            self.write_voids()?;
            self.log().sync()
        })
    }

    fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        self.count("call.replay");
        self.uncovered(f)
    }

    fn head(&self) -> Result<Option<(HeadRecord, Version)>> {
        self.count("call.head");
        Ok(self.load()?.and_then(|(h, v)| Some((h.record?, v))))
    }

    fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        self.count("call.commit");
        let number = self.gc.commit_begin();
        let done = self.publish(expected, head);
        self.gc.commit_end(number, done.is_ok());
        done
    }

    fn gc_begin(&self) -> Result<GcTicket> {
        self.count("call.gc_begin");
        self.may_change("stub.gc_begin")?;
        let (ticket, old) = {
            let _no_stream = self.streams.write().unwrap();
            self.gc.begin()
        };
        if self.bug != StubBug::DroppedGcGoesOn {
            self.drop_parts(&old);
        }
        Ok(ticket)
    }

    fn gc_feed(&self, t: GcTicket, sorted_live: &[ObjId]) -> Result<()> {
        self.count("call.gc_feed");
        self.check_batch(sorted_live.len(), "stub.gc_feed")?;
        self.may_change("stub.gc_feed")?;
        let dir = format!("{}{}/{}", gc::PREFIX, self.epoch.0, t.0);
        let fed = self.gc.feed(&self.blobs(), &dir, t, sorted_live);
        self.fenced("stub.gc_feed", fed)
    }

    fn gc_finish(&self, t: GcTicket, via: Exec) -> Result<GcReport> {
        self.count("call.gc_finish");
        let done = self.sweep(t, via);
        match self.fenced("stub.gc_finish", done) {
            // Another gc_begin dropped the GC, and its live set.
            Err(e) if e.kind == ErrorKind::Corrupt && !self.gc.is_active(t) => {
                err(ErrorKind::NotFound, "stub.gc_finish")
            }
            r => r,
        }
    }

    fn close(&self) -> Result<()> {
        self.count("call.close");
        Ok(())
    }
}

/// Reads the whole object each time (64 KiB at the most), so it can check it.
struct StubReader {
    session: Arc<StubSession>,
    id: ObjId,
    len: u64,
}

impl ObjReader for StubReader {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        const OP: &str = "stub.reader.read_at";
        let end = off.checked_add(buf.len() as u64);
        if end.is_none_or(|e| e > self.len) {
            return err(ErrorKind::Io, OP);
        }
        let _pin = self.session.gc.pin(&[self.id]);
        match self.session.look(&self.id)? {
            Found::Missing if self.session.bug == StubBug::ReaderGivesWrongBytes => Ok(()),
            Found::Missing => err(ErrorKind::NotFound, OP),
            Found::Good(d) if d.len() as u64 == self.len => {
                buf.copy_from_slice(&d[off as usize..][..buf.len()]);
                Ok(())
            }
            _ => err(ErrorKind::Corrupt, OP),
        }
    }
}
