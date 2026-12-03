//! The root log: one small file for each head change and each open as
//! Writer. The file with the highest number is the head. `put_durable` with
//! `if_absent` of the next number is the compare and swap, and the only one
//! of design A. A root also holds the epoch, so a new epoch and a commit can
//! never both win.

use crate::files::{FileKey, FileStore, Ns, list_all, read_all};
use lab_facade::{ErrorKind, HeadRecord, ObjId, Result, StoreError, Version};
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 8] = b"SLAROOT1";
const CHECK: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub num: u64,
    pub epoch: u64,
    /// Makes each write of a root differ from every other one.
    pub nonce: u64,
    /// The log records below this position are covered.
    pub covered: u64,
    pub head: Option<HeadRecord>,
}

pub fn key(num: u64) -> FileKey {
    FileKey::new(Ns::Root, num)
}

/// A number that does not come again in practice.
fn nonce() -> u64 {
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
            num: 0,
            epoch: 0,
            nonce: 0,
            covered: 0,
            head: None,
        }
    }

    /// The next root.
    pub fn next(&self, epoch: u64, covered: u64, head: Option<HeadRecord>) -> Root {
        Root {
            num: self.num + 1,
            epoch,
            nonce: nonce(),
            covered,
            head,
        }
    }

    /// The number and the nonce: no later write has the same ones.
    pub fn version(&self) -> Version {
        let mut v = self.num.to_le_bytes().to_vec();
        v.extend_from_slice(&self.nonce.to_le_bytes());
        Version(v)
    }

    /// The head and its version.
    pub fn published(&self) -> Option<(HeadRecord, Version)> {
        self.head.clone().map(|h| (h, self.version()))
    }

    fn encode(&self) -> Vec<u8> {
        let mut d = MAGIC.to_vec();
        for n in [self.num, self.epoch, self.nonce, self.covered] {
            d.extend_from_slice(&n.to_le_bytes());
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
        let (num, epoch, nonce, covered) = (long()?, long()?, long()?, long()?);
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
            num,
            epoch,
            nonce,
            covered,
            head,
        })
    }

    /// Writes this root as a new file. CasConflict: another root with this
    /// number is there.
    pub fn publish(&self, fs: &dyn FileStore) -> Result<()> {
        let d = self.encode();
        if d.len() > fs.info(Ns::Root).max_put_bytes {
            return Err(StoreError::new(ErrorKind::Unsupported, "root.publish"));
        }
        match fs.put_durable(key(self.num), &d, true) {
            Err(e) if e.kind == ErrorKind::AlreadyExists => {
                Err(StoreError::with(ErrorKind::CasConflict, "root.publish", e))
            }
            r => r,
        }
    }
}

/// Reads one root. `None`: it does not exist.
fn read(fs: &dyn FileStore, num: u64) -> Result<Option<Root>> {
    // A root is written as a whole, so a wrong one is a wrong read.
    for _ in 0..3 {
        let Some(d) = read_all(fs, key(num))? else {
            return Ok(None);
        };
        if let Some(r) = Root::decode(&d).filter(|r| r.num == num) {
            return Ok(Some(r));
        }
    }
    Err(StoreError::new(ErrorKind::Corrupt, "root.read"))
}

/// The newest root, and the numbers of all roots.
pub fn newest(fs: &dyn FileStore) -> Result<(Root, Vec<u64>)> {
    loop {
        let nums = list_all(fs, Ns::Root)?;
        let Some(last) = nums.last() else {
            return Ok((Root::none(), nums));
        };
        // A newer root can take its place between the list and the read.
        if let Some(r) = read(fs, *last)? {
            return Ok((r, nums));
        }
    }
}

/// Removes the roots below `num`. The fence of an older session is the file
/// of its last root: when it is gone, the session is over.
pub fn remove_below(fs: &dyn FileStore, nums: &[u64], num: u64) -> Result<()> {
    let old = nums.iter().filter(|n| **n < num);
    let keys: Vec<FileKey> = old.map(|n| key(*n)).collect();
    if keys.is_empty() {
        return Ok(());
    }
    fs.remove(&keys)
}
