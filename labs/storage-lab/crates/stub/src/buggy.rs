//! What only the bugs of a test use. The good stub does nothing of this.

use crate::format;
use crate::gc::LiveSet;
use crate::object::replace;
use crate::{MAX_ITEMS, MAX_OBJECT, OBJECTS, StubBug, StubSession, blob_name, err, name_id};
use lab_facade::{BlobSpace, ErrorKind, ObjId, OpenMode, PutCond, Result, Space, StoreError};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The place of the copies of the bug CopyWins.
const COPIES: &str = "p/";
/// The list of a host of the bug LocalListIsTrusted.
const LIST: &str = "list";
/// The list of a session of the bug ListOutlivesObjects.
const LISTS: &str = "x/";

#[derive(Default)]
pub(crate) struct Buggy {
    /// OpenTrustsList and ReaderIsStale: the objects of the list at the open.
    /// LocalListIsTrusted and ListOutlivesObjects: the objects of the lists.
    pub known: Mutex<HashSet<ObjId>>,
    /// SyncOnlyWhenChanged: what changed, the blobs and the log.
    changed: [AtomicBool; 2],
    /// OpenTrustsList: the objects that are only in memory.
    pub staged: Mutex<HashMap<ObjId, Vec<u8>>>,
    /// FailsOnceMore: an error came, and the calls since then.
    failed: AtomicBool,
    calls: AtomicU64,
    /// FsyncJoinsTooLate: the log is clean.
    clean: AtomicBool,
}

impl StubSession {
    pub(crate) fn open_buggy(&mut self) -> Result<()> {
        let reader = self.mode == OpenMode::Reader;
        let known = match self.bug {
            StubBug::OpenTrustsList | StubBug::UnknownIsDead => self.list_once()?,
            StubBug::ReaderIsStale if reader => self.list_once()?,
            StubBug::ListOutlivesObjects | StubBug::EpochNamesList => {
                let mut ids = HashSet::new();
                for (name, len) in self.blobs().list(LISTS, None, MAX_ITEMS)?.items {
                    let mut data = vec![0; len as usize];
                    self.blobs().get_range(&name, 0, &mut data)?;
                    ids.extend(ids_of(&data));
                }
                ids
            }
            StubBug::LocalListIsTrusted | StubBug::LocalListIsAll => {
                let mut data = Vec::new();
                if let Some(local) = self.world.local()
                    && let Ok(len) = local.len(LIST)
                {
                    data.resize(len as usize, 0);
                    local.read_at(LIST, 0, &mut data)?;
                }
                ids_of(&data).collect()
            }
            StubBug::ReaderKnowsPlaces if reader => {
                let page = self.blobs().list(COPIES, None, MAX_ITEMS)?;
                let ids = page.items.iter();
                ids.filter_map(|(n, _)| name_id(&n.replacen(COPIES, OBJECTS, 1)))
                    .collect()
            }
            _ => return Ok(()),
        };
        self.buggy.known = Mutex::new(known);
        Ok(())
    }

    /// The ids of one list.
    fn list_once(&self) -> Result<HashSet<ObjId>> {
        let page = self.blobs().list(OBJECTS, None, MAX_ITEMS)?;
        Ok(page.items.iter().filter_map(|(n, _)| name_id(n)).collect())
    }

    pub(crate) fn is_known(&self, id: &ObjId) -> bool {
        self.buggy.known.lock().unwrap().contains(id)
    }

    /// True when the bugs of this file say that the object is not there.
    pub(crate) fn is_hidden(&self, id: &ObjId) -> Result<bool> {
        let writer = self.mode == OpenMode::Writer;
        Ok(match self.bug {
            StubBug::ReaderIsStale => !writer && !self.is_known(id),
            StubBug::OpenTrustsList | StubBug::LocalListIsAll | StubBug::EpochNamesList => {
                !self.is_known(id)
            }
            StubBug::GoneAfterFailedSync => self.broken.load(Ordering::SeqCst),
            StubBug::OldWriterFindsNothing => {
                writer && self.load()?.is_some_and(|(h, _)| h.epoch > self.epoch.0)
            }
            _ => false,
        })
    }

    /// SyncOnlyWhenChanged.
    pub(crate) fn must_sync(&self, space: Space) -> bool {
        let flag = &self.buggy.changed[usize::from(space == Space::Log)];
        self.bug != StubBug::SyncOnlyWhenChanged || flag.swap(false, Ordering::SeqCst)
    }

    pub(crate) fn note_change(&self, space: Space) {
        let flag = &self.buggy.changed[usize::from(space == Space::Log)];
        flag.store(true, Ordering::SeqCst);
    }

    /// LocalListIsTrusted: a commit writes the list of the host.
    /// ListOutlivesObjects: the session writes a list.
    pub(crate) fn note_list(&self) -> Result<()> {
        if self.bug == StubBug::EpochNamesList {
            let data: Vec<u8> = self.list_once()?.iter().flat_map(|id| id.0).collect();
            let number = self.buggy.calls.fetch_add(1, Ordering::SeqCst);
            let name = format!("{LISTS}{}/{number}", self.epoch.0);
            return match self.blobs().put(&name, &data, PutCond::IfAbsent) {
                Err(e) if e.kind == ErrorKind::AlreadyExists => Ok(()),
                r => r.and_then(|_| self.blobs().sync()),
            };
        }
        if self.bug == StubBug::ListOutlivesObjects {
            let data: Vec<u8> = self.list_once()?.iter().flat_map(|id| id.0).collect();
            let name = format!("{LISTS}{}", self.epoch.0);
            return self.blobs().put(&name, &data, PutCond::Always).map(drop);
        }
        if !matches!(
            self.bug,
            StubBug::LocalListIsTrusted | StubBug::LocalListIsAll
        ) {
            return Ok(());
        }
        let Some(local) = self.world.local() else {
            return Ok(());
        };
        let data: Vec<u8> = self.list_once()?.iter().flat_map(|id| id.0).collect();
        match local.create(LIST) {
            Err(e) if e.kind != ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        local.set_len(LIST, 0)?;
        local.write_at(LIST, 0, &data)?;
        local.sync(LIST)?;
        local.sync_dir()
    }

    /// OpenTrustsList: writes what is only in memory.
    pub(crate) fn write_staged(&self) -> Result<()> {
        let mut staged = self.buggy.staged.lock().unwrap();
        while let Some((id, data)) = staged.iter().next().map(|(id, d)| (*id, d.clone())) {
            let frame = format::compress(&data)
                .map_err(|e| StoreError::with(ErrorKind::Io, "stub.put", e))?;
            let bytes = format::wrap(&frame);
            replace(&self.blobs(), &blob_name(&id), &bytes, PutCond::Always)?;
            staged.remove(&id);
            self.buggy.known.lock().unwrap().insert(id);
        }
        Ok(())
    }

    /// FailsOnceMore: after an error each second call fails.
    pub(crate) fn fails_once_more(&self, op: &'static str) -> Result<()> {
        if self.bug != StubBug::FailsOnceMore || !self.buggy.failed.load(Ordering::SeqCst) {
            return Ok(());
        }
        match self.buggy.calls.fetch_add(1, Ordering::SeqCst) % 2 {
            0 => Ok(()),
            _ => err(ErrorKind::Transient, op),
        }
    }

    pub(crate) fn note_error<T>(&self, r: Result<T>) -> Result<T> {
        if r.is_err() {
            self.buggy.failed.store(true, Ordering::SeqCst);
        }
        r
    }

    /// PinComesLate: looks at the names first, then reads, and goes by what
    /// the names said.
    pub(crate) fn names_there(&self, ids: &[ObjId]) -> Result<bool> {
        let mut there = true;
        for id in ids {
            let found = self.blobs().head(&blob_name(id))?;
            there &= found.is_some_and(|(len, _)| len != format::GONE.len() as u64);
        }
        if there {
            for id in ids {
                self.look(id)?;
            }
        }
        Ok(there)
    }

    /// FsyncJoinsTooLate: an append came since the last call. This takes the
    /// note away before the sync is done.
    pub(crate) fn log_is_dirty(&self) -> bool {
        !self.buggy.clean.swap(true, Ordering::SeqCst)
    }

    pub(crate) fn log_gets_dirty(&self) {
        self.buggy.clean.store(false, Ordering::SeqCst);
    }

    /// The notes of other sessions say nothing to these.
    pub(crate) fn forgets_notes(&self) -> bool {
        matches!(
            self.bug,
            StubBug::ForgetsOtherSyncs
                | StubBug::TrustsLostBytes
                | StubBug::EpochNamesList
                | StubBug::SyncsAtOnce
        )
    }

    /// A GC moves the live objects.
    pub(crate) fn moves(&self) -> bool {
        matches!(
            self.bug,
            StubBug::CopyWins | StubBug::MovesWithNoSync | StubBug::ReaderKnowsPlaces
        )
    }

    /// CopyWins: the name of the blob to read.
    pub(crate) fn name_of(&self, id: &ObjId) -> Result<String> {
        let copy = copy_name(id);
        if self.bug == StubBug::ReaderKnowsPlaces && self.mode == OpenMode::Reader {
            return Ok(match self.is_known(id) {
                true => copy,
                false => blob_name(id),
            });
        }
        let copies = self.moves();
        if copies && self.blobs().head(&copy)?.is_some() {
            return Ok(copy);
        }
        Ok(blob_name(id))
    }

    /// CopyWins: moves the live objects.
    pub(crate) fn move_live(&self, live: &mut LiveSet) -> Result<()> {
        let mut moved = Vec::new();
        for id in self.list_once()? {
            let (old, copy) = (blob_name(&id), copy_name(&id));
            if self.blobs().head(&copy)?.is_some() {
                // The copy counts, and nobody knows if it was synced.
                self.blobs().delete(&[&old])?;
            } else if live.has(&self.blobs(), &id)? {
                let mut data = vec![0; format::most_stored(MAX_OBJECT)];
                let n = self.blobs().get_range(&old, 0, &mut data)?;
                replace(&self.blobs(), &copy, &data[..n], PutCond::Always)?;
                if self.bug == StubBug::MovesWithNoSync {
                    self.blobs().delete(&[&old])?;
                } else {
                    moved.push(old);
                }
            }
        }
        if !moved.is_empty() {
            self.blobs().sync()?;
        }
        for old in moved {
            self.blobs().delete(&[&old])?;
        }
        Ok(())
    }
}

fn ids_of(data: &[u8]) -> impl Iterator<Item = ObjId> {
    data.as_chunks::<33>().0.iter().map(|c| ObjId(*c))
}

fn copy_name(id: &ObjId) -> String {
    format!("{COPIES}{id}")
}
