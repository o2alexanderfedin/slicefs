//! The frames of the log, and which of them count.
//!
//! The log is on one host, and the head is for all hosts. So the log has a
//! name, each frame holds it, and the head has one cover for each name. A
//! name is the epoch of the Writer that found the log empty.
//!
//! A Writer appends a marker with its epoch when it opens. A record of an
//! older epoch after a marker does not count. So a Writer that looks for a
//! newer marker before its record knows if the record counts. A commit can
//! drop a marker, so it notes it in the head first.
//!
//! A Writer that opens also writes the records again that no head covers:
//! the sync of an earlier session can have failed, and then a later sync does
//! not save them. Such a copy counts only when the cover of the head is at or
//! above its `base`, so the swap of the head takes the copies in the place of
//! the records in one step.

use crate::format::{Stored, rest_unchecked, unwrap, wrap};
use crate::head::{Cover, HeadValue};
use crate::retry::TRIES;
use crate::{HEAD, OPEN_TRIES, StubBug, StubSession, err};
use lab_facade::{ErrorKind, LogSpace, Lsn, RefSpace, Result, Space};
use std::collections::HashSet;
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Record,
    Marker,
    /// The record at position `base` does not count.
    Void,
}

struct Frame {
    kind: Kind,
    epoch: u64,
    log: u64,
    base: u64,
    data: Vec<u8>,
}

/// The bytes before the data.
const BEFORE: usize = 25;

impl Frame {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(BEFORE + self.data.len());
        out.push(self.kind as u8);
        for n in [self.epoch, self.log, self.base] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&self.data);
        wrap(&out)
    }

    fn decode(rest: &[u8]) -> Option<Frame> {
        let (head, data) = rest.split_first_chunk::<BEFORE>()?;
        let n = |at: usize| {
            let mut b = [0; 8];
            b.copy_from_slice(&head[at..at + 8]);
            u64::from_le_bytes(b)
        };
        Some(Frame {
            kind: match head[0] {
                0 => Kind::Record,
                1 => Kind::Marker,
                2 => Kind::Void,
                _ => return None,
            },
            epoch: n(1),
            log: n(9),
            base: n(17),
            data: data.to_vec(),
        })
    }

    /// Only for a bug of a test: the bytes with no check.
    fn unchecked(rec: &[u8]) -> Frame {
        let rest = rest_unchecked(rec);
        Frame::decode(rest).unwrap_or(Frame {
            kind: Kind::Record,
            epoch: u64::MAX,
            log: 0,
            base: 0,
            data: Vec::new(),
        })
    }
}

impl StubSession {
    /// Reads one record again. `None`: its bytes are wrong each time.
    fn read_again(&self, l: Lsn) -> Result<Option<Frame>> {
        let mut out = None;
        for _ in 1..TRIES {
            self.log().read(l, &mut |at, rec| {
                if let (true, Stored::Good(rec)) = (at == l, unwrap(rec)) {
                    out = Frame::decode(rec);
                }
                Ok(false)
            })?;
            if out.is_some() {
                break;
            }
        }
        Ok(out)
    }

    /// Gives the frames from `from` on, until `f` gives false.
    fn frames(&self, from: u64, f: &mut dyn FnMut(u64, Frame) -> Result<bool>) -> Result<()> {
        self.log().read(Lsn(from), &mut |l, rec| {
            let frame = match unwrap(rec) {
                _ if self.bug == StubBug::LogNotChecked => Some(Frame::unchecked(rec)),
                Stored::Good(rest) => Frame::decode(rest),
                // A crash cut it, so it was never durable.
                Stored::Cut => return Ok(true),
                Stored::Bad if self.bug == StubBug::BadRecordEndsLog => return Ok(false),
                Stored::Bad => self.read_again(l)?,
            };
            match frame {
                Some(frame) => f(l.0, frame),
                None => err(ErrorKind::Corrupt, "stub.log"),
            }
        })
    }

    /// The name of the log, or `None` when it is empty.
    fn find_log_name(&self) -> Result<Option<u64>> {
        let mut name = None;
        self.frames(0, &mut |_, frame| {
            name = Some(frame.log);
            Ok(false)
        })?;
        Ok(name)
    }

    /// What a head covers of a log. The epoch of the cover counts as a
    /// marker.
    pub(crate) fn cover_in(&self, head: &HeadValue, log: u64) -> Cover {
        if self.bug == StubBug::OneCover {
            // One number for all hosts.
            let last = head.covers.last().cloned().unwrap_or_default();
            return Cover {
                epoch: 0,
                log,
                markers: Vec::new(),
                ..last
            };
        }
        head.cover(log)
    }

    /// The cover of this session after a head, up to a position.
    pub(crate) fn cover_of(&self, head: &HeadValue, pos: u64) -> Cover {
        let mut cover = head.cover(self.log_name);
        cover.pos = cover.pos.max(pos);
        cover.epoch = self.epoch.0;
        cover.add_markers(&self.markers);
        cover
    }

    fn cover(&self, log: u64) -> Result<Cover> {
        let head = self.load()?.map(|(h, _)| h).unwrap_or_default();
        Ok(self.cover_in(&head, log))
    }

    /// Gives the records that count, up to the position `end`.
    fn records(
        &self,
        cover: &Cover,
        end: u64,
        f: &mut dyn FnMut(u64, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut void: HashSet<u64> = self.void.lock().unwrap().iter().copied().collect();
        self.frames(cover.pos, &mut |_, frame| {
            if frame.kind == Kind::Void {
                void.insert(frame.base);
            }
            Ok(true)
        })?;
        let mut epoch = cover.epoch;
        self.frames(cover.pos, &mut |at, frame| {
            if at >= end {
                return Ok(false);
            }
            match frame.kind {
                Kind::Marker => epoch = epoch.max(frame.epoch),
                Kind::Record => {
                    let late = frame.epoch < epoch && self.bug != StubBug::LateRecordCounts;
                    let counts = frame.base <= cover.pos || self.bug == StubBug::ReplayIgnoresHead;
                    if !late && counts && !void.contains(&at) {
                        f(at, &frame.data)?;
                    }
                }
                Kind::Void => {}
            }
            Ok(true)
        })
    }

    fn add(&self, kind: Kind, base: u64, data: &[u8]) -> Result<u64> {
        let frame = Frame {
            kind,
            epoch: self.epoch.0,
            log: self.log_name,
            base,
            data: data.to_vec(),
        };
        Ok(self.log().append(&frame.encode())?.0)
    }

    /// The session knows the log up to the record at this position.
    fn knows(&self, at: u64) {
        self.log_next.fetch_max(at + 1, Ordering::SeqCst);
    }

    /// The open of a Writer.
    pub(crate) fn open_log(&mut self) -> Result<()> {
        // `None`: the log is empty, so this session names it.
        self.log_name = self.find_log_name()?.unwrap_or(self.epoch.0);
        let cover = self.cover(self.log_name)?;
        // A crash can come between a commit and its drop. This also makes
        // sure that no covered position is given again.
        self.log().drop_before(Lsn(cover.pos))?;
        let marker = self.add(Kind::Marker, 0, &[])?;
        self.knows(marker);
        let mut markers = Vec::new();
        self.frames(0, &mut |at, frame| {
            if frame.kind == Kind::Marker && at <= marker {
                markers.push((frame.epoch, at));
            }
            Ok(true)
        })?;
        self.markers = markers;
        if matches!(
            self.bug,
            StubBug::TrustsLostBytes | StubBug::SyncOnlyWhenChanged
        ) {
            return Ok(());
        }
        let mut tail = Vec::new();
        self.records(&cover, marker, &mut |_, rec| {
            tail.push(rec.to_vec());
            Ok(())
        })?;
        for rec in &tail {
            let at = self.add(Kind::Record, marker, rec)?;
            self.knows(at);
        }
        if tail.is_empty() {
            return Ok(());
        }
        if self.bug == StubBug::OpenDropsEarly {
            self.log().drop_before(Lsn(marker))?;
        }
        self.log().sync()?;
        for _ in 0..TRIES {
            let Some((mut head, seen)) = self.load()? else {
                break;
            };
            if head.epoch != self.epoch.0 {
                return err(ErrorKind::CasConflict, "stub.open");
            }
            if head.cover(self.log_name).pos != marker {
                head.set_cover(self.cover_of(&head, marker));
                match self.refs().cas(HEAD, Some(&seen), &head.encode()) {
                    Ok(_) => {}
                    Err(e) if matches!(e.kind, ErrorKind::CasConflict | ErrorKind::Ambiguous) => {
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            self.refs().sync()?;
            // What stays only costs space.
            let _ = self.log().drop_before(Lsn(marker));
            return Ok(());
        }
        err(ErrorKind::Transient, "stub.open")
    }

    /// Adds a record. After that it looks if a newer Writer of this host came
    /// before the record. Then the record does not count.
    pub(crate) fn append(&self, rec: &[u8]) -> Result<Lsn> {
        self.write_voids()?;
        self.note_change(Space::Log);
        let from = self.log_next.load(Ordering::SeqCst);
        let at = self.add(Kind::Record, 0, rec)?;
        let look = || -> Result<bool> {
            if matches!(
                self.bug,
                StubBug::LateRecordCounts | StubBug::EpochNotChecked
            ) {
                return Ok(false);
            }
            let mut newer = false;
            self.frames(from.min(at), &mut |l, frame| {
                newer |= l < at && frame.epoch > self.epoch.0;
                Ok(l < at)
            })?;
            Ok(newer || self.cover(self.log_name)?.fences(self.epoch.0, at))
        };
        match look() {
            Ok(false) => {
                self.knows(at);
                Ok(Lsn(at))
            }
            Ok(true) => err(ErrorKind::CasConflict, "stub.log_append"),
            Err(e) => {
                // It is not known if the record counts, so it must not.
                self.void.lock().unwrap().push(at);
                Err(e)
            }
        }
    }

    /// Writes the voids that are only in memory. It must come before each
    /// sync and each new record.
    pub(crate) fn write_voids(&self) -> Result<()> {
        let mut void = self.void.lock().unwrap();
        while let Some(at) = void.last().copied() {
            let at = self.add(Kind::Void, at, &[])?;
            self.knows(at);
            void.pop();
        }
        Ok(())
    }

    /// Gives the records that no commit covers. A Writer that opens meanwhile
    /// moves them, and a commit drops them. Then the cover is another one, and
    /// the log is read again.
    pub(crate) fn uncovered(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        for _ in 0..OPEN_TRIES {
            let Some(name) = self.find_log_name()? else {
                return Ok(());
            };
            let cover = match self.bug {
                StubBug::ReplayIgnoresHead => Cover::default(),
                _ => self.cover(name)?,
            };
            let mut found = Vec::new();
            self.records(&cover, u64::MAX, &mut |at, rec| {
                found.push((at, rec.to_vec()));
                Ok(())
            })?;
            let same = self.bug == StubBug::ReplayIgnoresHead || self.cover(name)? == cover;
            if same || self.bug == StubBug::ReplayKeepsCover {
                return found.iter().try_for_each(|(at, rec)| f(Lsn(*at), rec));
            }
        }
        err(ErrorKind::Transient, "stub.replay")
    }
}
