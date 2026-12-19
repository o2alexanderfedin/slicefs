//! For tests: the journals of a machine in RAM, and a clock that no test waits
//! for.

use crate::branch_log::{LogHome, Locked};
use crate::error::{Error, Result};
use crate::liveness::HostIds;
use crate::store::{Clock, key_of};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage::mem::MemStore;
use storage::{Gather, Journal, JournalClock, Lsn};

/// The next fake id of a lock file. Each file of each [`MemHome`] has its own.
static NEXT_FILE: AtomicU64 = AtomicU64::new(1);

/// The journals of one machine, in RAM. A test gets the [`MemStore`] of a
/// branch, to make faults and crashes.
pub struct MemHome {
    ids: HostIds,
    journals: Arc<Mutex<HashMap<String, Arc<MemStore>>>>,
    locks: Arc<Mutex<HashSet<String>>>,
    /// The fake device and inode of the lock file of each key.
    files: Arc<Mutex<HashMap<String, (u64, u64)>>>,
    asides: Mutex<u32>,
}

/// The lock of one journal, in this process.
struct Held {
    key: String,
    locks: Arc<Mutex<HashSet<String>>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.locks.lock().unwrap().remove(&self.key);
    }
}

impl MemHome {
    /// A machine with the number `n`: its machine id and its boot id both come
    /// from `n`, so two numbers are two machines.
    pub fn new(n: u128) -> MemHome {
        MemHome {
            ids: HostIds::new(Some(n.to_le_bytes()), Some((!n).to_le_bytes())),
            journals: Arc::default(),
            locks: Arc::default(),
            files: Arc::default(),
            asides: Mutex::new(0),
        }
    }

    /// The same machine after a restart: the same journals, the same lock
    /// files, and the boot id `boot`.
    pub fn with_boot(&self, boot: u128) -> MemHome {
        let ids = HostIds::new(self.ids.machine_bytes(), Some(boot.to_le_bytes()));
        MemHome {
            ids,
            journals: self.journals.clone(),
            locks: self.locks.clone(),
            files: self.files.clone(),
            asides: Mutex::new(0),
        }
    }

    /// The same home with another set of ids, for a test of a host that has
    /// less (or more) than this one.
    pub fn with_ids(mut self, ids: HostIds) -> MemHome {
        self.ids = ids;
        self
    }

    /// A host that has no machine id.
    pub fn without_machine(mut self) -> MemHome {
        self.ids = self.ids.without_machine();
        self
    }

    /// A host that has no machine id and no boot id.
    pub fn without_ids(mut self) -> MemHome {
        self.ids = HostIds::none();
        self
    }

    /// The journal of a branch, as the store of the fault switches.
    pub fn mem(&self, branch: &str) -> Arc<MemStore> {
        let key = key_of(branch).expect("a name of a branch");
        self.store(&key).expect("a journal")
    }

    /// A copy of the whole home, as a copy of the folder makes it: the same
    /// ids of the host, the same records, no lock held, and other lock files
    /// (another file is another inode).
    pub fn copy(&self) -> MemHome {
        let to = MemHome {
            ids: self.ids.clone(),
            journals: Arc::default(),
            locks: Arc::default(),
            files: Arc::default(),
            asides: Mutex::new(0),
        };
        for (key, from) in self.journals.lock().unwrap().iter() {
            let copy = to.store(key).expect("a journal");
            from.read(Lsn(0), &mut |_, rec| {
                copy.append(rec)?;
                Ok(true)
            })
            .expect("a read of RAM");
            copy.sync().expect("a sync of RAM");
        }
        to
    }

    fn store(&self, key: &str) -> Result<Arc<MemStore>> {
        let mut all = self.journals.lock().unwrap();
        if let Some(s) = all.get(key) {
            return Ok(s.clone());
        }
        let s = Arc::new(MemStore::new()?);
        all.insert(key.to_string(), s.clone());
        Ok(s)
    }
}

impl LogHome for MemHome {
    fn lock(&self, key: &str) -> Result<Locked> {
        if !self.locks.lock().unwrap().insert(key.to_string()) {
            return Err(Error::BranchBusy);
        }
        let file = *self
            .files
            .lock()
            .unwrap()
            .entry(key.to_string())
            .or_insert_with(|| (1, NEXT_FILE.fetch_add(1, Ordering::SeqCst)));
        let held = Held {
            key: key.to_string(),
            locks: self.locks.clone(),
        };
        Ok((Box::new(held), Some(file)))
    }

    fn journal(&self, key: &str, _: Gather, _: Arc<dyn JournalClock>) -> Result<Arc<dyn Journal>> {
        Ok(self.store(key)?)
    }

    fn set_aside(&self, key: &str) -> Result<String> {
        let mut n = self.asides.lock().unwrap();
        *n += 1;
        let to = format!("{key}.aside-{n}");
        let mut all = self.journals.lock().unwrap();
        if let Some(s) = all.remove(key) {
            all.insert(to.clone(), s);
        }
        Ok(to)
    }

    fn ids(&self) -> HostIds {
        self.ids.clone()
    }
}

type Hook = Arc<dyn Fn(Duration) + Send + Sync>;

/// A clock that only `sleep` moves, so no test waits. A hook that is set by
/// [`VirtualClock::beside`] runs after each sleep with the new time; it lets
/// a live writer renew.
#[derive(Default)]
pub struct VirtualClock {
    now: Mutex<Duration>,
    hook: Mutex<Option<Hook>>,
}

impl Clock for VirtualClock {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }

    fn sleep(&self, d: Duration) {
        let now = {
            let mut t = self.now.lock().unwrap();
            *t += d;
            *t
        };
        let hook = self.hook.lock().unwrap().clone();
        if let Some(f) = hook {
            f(now);
        }
    }
}

impl VirtualClock {
    /// Runs `f` while `live` runs after each sleep.
    pub fn beside<T>(
        &self,
        live: impl Fn(Duration) + Send + Sync + 'static,
        f: impl FnOnce() -> T,
    ) -> T {
        *self.hook.lock().unwrap() = Some(Arc::new(live));
        let out = f();
        *self.hook.lock().unwrap() = None;
        out
    }
}
