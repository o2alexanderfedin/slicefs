//! The head: one small value that changes by compare and swap. It holds what
//! the caller published, the epoch, and what a newer session must know: the
//! covered position of each log, and the Dead file. So a new epoch, a commit
//! and a GC can never win beside each other.
//!
//! The head is a ref of the world (on S3 an object with `If-Match`), or a
//! file under a file lock when there is only a directory.

use crate::files::again;
use lab_facade::{ErrorKind, HeadRecord, ObjId, Result, StoreError, Version, World};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const MAGIC: &[u8; 8] = b"SLAROOT3";
const CHECK: usize = 32;
const KEY: &str = "a/head";
const TRIES: usize = 3;
/// How often an open starts again because another one was faster.
const OPENS: usize = 100;

/// Where the head is. `sync` makes an earlier swap durable.
pub trait HeadCell: Send + Sync {
    fn get(&self) -> Result<Option<(Vec<u8>, Version)>>;
    fn swap(&self, expected: Option<&Version>, new: &[u8]) -> Result<Version>;
    fn sync(&self) -> Result<()>;
}

/// The head as a ref. The caller checked that the world has refs.
pub struct RefHead(pub Arc<dyn World>);

impl HeadCell for RefHead {
    fn get(&self) -> Result<Option<(Vec<u8>, Version)>> {
        self.0.refs().expect("the open checked it").get(KEY)
    }

    fn swap(&self, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        let refs = self.0.refs().expect("the open checked it");
        refs.cas(KEY, expected, new)
    }

    fn sync(&self) -> Result<()> {
        self.0.refs().expect("the open checked it").sync()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub epoch: u64,
    /// Makes each write of a root differ from every other one.
    pub nonce: u64,
    /// The log records of a log below its position are covered.
    pub covers: BTreeMap<u64, u64>,
    /// The number of the Dead file.
    pub dead: Option<u64>,
    /// The last GC that changed `dead`. A number never comes again, also when
    /// `dead` is empty again.
    pub gc: u64,
    /// The pack that took appends and the bytes of it that are durable. Less
    /// than that is damage. Newer marks are greater.
    pub mark: Option<(u64, u64)>,
    /// The version of the published head.
    pub version: u64,
    pub head: Option<HeadRecord>,
}

/// A number that does not come again in practice.
pub fn nonce() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let mut h = blake3::Hasher::new();
    h.update(&now.map_or(0, |d| d.as_nanos()).to_le_bytes());
    h.update(&std::process::id().to_le_bytes());
    h.update(&NEXT.fetch_add(1, Ordering::SeqCst).to_le_bytes());
    let mut b = [0; 8];
    b.copy_from_slice(&h.finalize().as_bytes()[..8]);
    u64::from_le_bytes(b)
}

impl Root {
    /// The root that a store with no root has.
    pub fn none() -> Root {
        Root {
            epoch: 0,
            nonce: 0,
            covers: BTreeMap::new(),
            dead: None,
            gc: 0,
            mark: None,
            version: 0,
            head: None,
        }
    }

    /// The same values with a new nonce.
    pub fn next(&self) -> Root {
        let mut r = self.clone();
        r.nonce = nonce();
        r
    }

    /// Publishes another head.
    pub fn with_head(&self, log: u64, covered: u64, head: HeadRecord) -> Root {
        let mut r = self.next();
        r.version = r.nonce;
        let at = r.covers.entry(log).or_default();
        *at = covered.max(*at);
        r.head = Some(head);
        r
    }

    /// The head and its version. A new epoch makes older versions old.
    pub fn published(&self) -> Option<(HeadRecord, Version)> {
        let mut v = self.epoch.to_le_bytes().to_vec();
        v.extend_from_slice(&self.version.to_le_bytes());
        self.head.clone().map(|h| (h, Version(v)))
    }

    fn encode(&self) -> Vec<u8> {
        let mut d = MAGIC.to_vec();
        let mut long = |n: u64| d.extend_from_slice(&n.to_le_bytes());
        long(self.epoch);
        long(self.nonce);
        long(self.version);
        long(self.dead.map_or(0, |n| n + 1));
        long(self.gc);
        let (pack, len) = self.mark.unwrap_or_default();
        long(pack);
        long(len);
        long(self.covers.len() as u64);
        for (log, at) in &self.covers {
            long(*log);
            long(*at);
        }
        if let Some(h) = &self.head {
            d.push(1 + u8::from(h.root.is_some()));
            d.extend_from_slice(&h.number.to_le_bytes());
            d.extend_from_slice(h.root.as_ref().map_or(&[], |r| &r.0));
            d.extend_from_slice(&h.payload);
        } else {
            d.push(0);
        }
        let sum = blake3::hash(&d);
        d.extend_from_slice(sum.as_bytes());
        d
    }

    fn decode(d: &[u8]) -> Option<Root> {
        let (d, sum) = d.split_at_checked(d.len().checked_sub(CHECK)?)?;
        if blake3::hash(d).as_bytes() != sum {
            return None;
        }
        let mut rest = d.strip_prefix(MAGIC)?;
        let mut long = || {
            let (a, b) = rest.split_first_chunk::<8>()?;
            rest = b;
            Some(u64::from_le_bytes(*a))
        };
        let (epoch, nonce, version, dead) = (long()?, long()?, long()?, long()?);
        let gc = long()?;
        let mark = Some((long()?, long()?)).filter(|m| m.1 > 0);
        let mut covers = BTreeMap::new();
        for _ in 0..long()? {
            covers.insert(long()?, long()?);
        }
        let (kind, rest) = rest.split_first()?;
        let head = match kind {
            0 => None,
            _ => {
                let (number, mut rest) = rest.split_first_chunk::<8>()?;
                let mut root = None;
                if *kind == 2 {
                    let (id, payload) = rest.split_first_chunk::<33>()?;
                    root = Some(ObjId(*id));
                    rest = payload;
                }
                Some(HeadRecord {
                    number: u64::from_le_bytes(*number),
                    root,
                    payload: rest.to_vec(),
                })
            }
        };
        Some(Root {
            epoch,
            nonce,
            covers,
            dead: dead.checked_sub(1),
            gc,
            mark,
            version,
            head,
        })
    }
}

/// A root, and the version of the cell that has it (`None`: there is none).
#[derive(Clone)]
pub struct Seen {
    pub root: Root,
    pub at: Option<Version>,
}

/// What the sessions of a host tell each other about failed syncs. A failed
/// sync loses what any session wrote before it.
pub trait Note: Send + Sync {
    /// This session had a failed sync.
    fn leave(&self);
    /// Gives Io when a session left a note since this one began.
    fn check(&self) -> Result<()>;
}

/// The head of a store.
pub struct Head {
    cell: Box<dyn HeadCell>,
    note: Arc<dyn Note>,
    /// A sync failed, so this session promises nothing more.
    broken: AtomicBool,
}

fn passing(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::Transient | ErrorKind::TimedOut)
}

impl Head {
    pub fn new(cell: Box<dyn HeadCell>, note: Arc<dyn Note>) -> Self {
        Head {
            cell,
            note,
            broken: AtomicBool::new(false),
        }
    }

    fn works(&self) -> Result<()> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(StoreError::with(
                ErrorKind::Io,
                "head",
                "an earlier sync failed; open the store again",
            ));
        }
        Ok(())
    }

    pub fn read(&self) -> Result<Seen> {
        // A root is written as a whole, so a wrong one is a wrong read.
        for _ in 0..TRIES {
            let Some((d, v)) = again(|| self.cell.get())? else {
                return Ok(Seen {
                    root: Root::none(),
                    at: None,
                });
            };
            if let Some(root) = Root::decode(&d) {
                return Ok(Seen { root, at: Some(v) });
            }
        }
        Err(StoreError::new(ErrorKind::Corrupt, "head"))
    }

    /// Makes what is in the head durable.
    pub fn sync(&self) -> Result<()> {
        self.works()?;
        let r = again(|| self.cell.sync());
        if r.as_ref().is_err_and(|e| e.kind == ErrorKind::Io) {
            self.broken.store(true, Ordering::SeqCst);
            self.note.leave();
        }
        r?;
        self.note.check()
    }

    /// Puts `new` in the place of `old`; it is not durable yet. CasConflict:
    /// the head is another one, and `new` was never there. Ambiguous: that is
    /// not known. A server that could not decide is not a lost compare: the
    /// head tells which of them it is.
    pub fn swap(&self, old: Option<&Version>, new: &Root) -> Result<Version> {
        let op = "head.swap";
        self.works()?;
        let data = new.encode();
        let mut lost = false;
        let mut n = 1;
        loop {
            let e = match self.cell.swap(old, &data) {
                Ok(v) => return Ok(v),
                Err(e) => e,
            };
            let unknown = e.kind == ErrorKind::Ambiguous;
            lost |= unknown;
            let kind = if lost { ErrorKind::Ambiguous } else { e.kind };
            if unknown || e.kind == ErrorKind::CasConflict {
                let now = match self.read() {
                    Ok(now) => now,
                    Err(r) if lost => return Err(StoreError::with(kind, op, r)),
                    Err(r) => return Err(r),
                };
                if now.root.nonce == new.nonce
                    && let Some(v) = now.at
                {
                    return Ok(v);
                }
                if now.at.as_ref() != old {
                    return Err(StoreError::with(kind, op, "the head is another one"));
                }
            } else if !passing(e.kind) {
                return Err(StoreError::with(kind, op, e));
            }
            n += 1;
            if n > TRIES {
                let kind = match kind {
                    // The head is still the old one: nothing was compared.
                    ErrorKind::CasConflict => ErrorKind::Transient,
                    k => k,
                };
                return Err(StoreError::with(kind, op, e));
            }
        }
    }

    /// Starts a new epoch. After this no older session can publish.
    pub fn take_over(&self) -> Result<Seen> {
        for _ in 0..OPENS {
            let now = self.read()?;
            let mut next = now.root.next();
            next.epoch += 1;
            match self.swap(now.at.as_ref(), &next) {
                Ok(v) => {
                    // Files of this epoch come after this.
                    self.sync()?;
                    let at = Some(v);
                    return Ok(Seen { root: next, at });
                }
                // Another session was faster. When the answer was lost, this
                // try is at most an epoch that nobody uses.
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                Err(e) if e.kind == ErrorKind::Ambiguous && self.read()?.at != now.at => {}
                // The head is still the old one: nothing was published.
                Err(e) if e.kind == ErrorKind::Ambiguous => {
                    return Err(StoreError::with(ErrorKind::Transient, "open", e));
                }
                Err(e) => return Err(e),
            }
        }
        Err(StoreError::new(ErrorKind::Transient, "open"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A server whose answers get lost. The first request arrives late.
    #[derive(Default)]
    struct Late {
        value: Mutex<Option<(Vec<u8>, Version)>>,
        late: Mutex<Option<Vec<u8>>>,
        lose: AtomicBool,
    }

    impl Note for () {
        fn leave(&self) {}
        fn check(&self) -> Result<()> {
            Ok(())
        }
    }

    impl HeadCell for Arc<Late> {
        fn get(&self) -> Result<Option<(Vec<u8>, Version)>> {
            Ok(self.value.lock().unwrap().clone())
        }

        fn swap(&self, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
            if self.lose.load(Ordering::SeqCst) {
                self.late.lock().unwrap().get_or_insert(new.to_vec());
                return Err(StoreError::new(ErrorKind::Ambiguous, "swap"));
            }
            let mut v = self.value.lock().unwrap();
            if v.as_ref().map(|(_, v)| v) != expected {
                return Err(StoreError::new(ErrorKind::CasConflict, "swap"));
            }
            let version = Version(blake3::hash(new).as_bytes().to_vec());
            *v = Some((new.to_vec(), version.clone()));
            Ok(version)
        }

        fn sync(&self) -> Result<()> {
            Ok(())
        }
    }

    /// A11: the head is still the old one, but the request can be on its way.
    /// So the outcome is unknown, and a later read shows the new head.
    #[test]
    fn a_request_that_can_still_arrive_is_ambiguous() {
        let late = Arc::new(Late::default());
        let head = Head::new(Box::new(late.clone()), Arc::new(()));
        let seen = head.take_over().unwrap();
        let next = seen.root.next();
        late.lose.store(true, Ordering::SeqCst);
        let e = head.swap(seen.at.as_ref(), &next).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Ambiguous);
        assert_eq!(head.read().unwrap().root, seen.root);
        late.lose.store(false, Ordering::SeqCst);
        let arrived = late.late.lock().unwrap().take().unwrap();
        late.swap(seen.at.as_ref(), &arrived).unwrap();
        assert_eq!(head.read().unwrap().root, next);
        // The second try of the same change is no second change.
        head.swap(seen.at.as_ref(), &next).unwrap();
        assert_eq!(head.read().unwrap().root, next);
    }

    /// An open whose answers get lost, with nothing published, is not
    /// Ambiguous.
    #[test]
    fn an_open_that_published_nothing_is_transient() {
        let late = Arc::new(Late::default());
        let head = Head::new(Box::new(late.clone()), Arc::new(()));
        late.lose.store(true, Ordering::SeqCst);
        let e = head.take_over().err().unwrap();
        assert_eq!(e.kind, ErrorKind::Transient);
    }

    #[test]
    fn a_root_comes_back_as_it_was_and_damage_is_found() {
        let head = HeadRecord {
            number: 7,
            root: Some(ObjId::of(b"x")),
            payload: vec![1, 2, 3],
        };
        let mut r = Root::none().with_head(4, 9, head);
        r.dead = Some(0);
        r.mark = Some((3, 5));
        let d = r.encode();
        assert_eq!(Root::decode(&d), Some(r));
        for at in 0..d.len() {
            let mut bad = d.clone();
            bad[at] ^= 1;
            assert_eq!(Root::decode(&bad), None);
            assert_eq!(Root::decode(&d[..at]), None);
        }
    }
}
