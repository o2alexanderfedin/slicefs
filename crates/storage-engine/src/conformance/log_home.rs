//! For tests: the journals of a machine in RAM, and a clock that no test waits
//! for.

use crate::branch_log::LogHome;
use crate::error::{Error, Result};
use crate::store::{Clock, key_of};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage::mem::MemStore;
use storage::{Journal, Lsn};

/// The journals of one machine, in RAM. A test gets the [`MemStore`] of a
/// branch, to make faults and crashes.
pub struct MemHome {
    host: u128,
    journals: Mutex<HashMap<String, Arc<MemStore>>>,
    locks: Arc<Mutex<HashSet<String>>>,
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
    /// A machine with the id `host`.
    pub fn new(host: u128) -> MemHome {
        MemHome {
            host,
            journals: Mutex::default(),
            locks: Arc::default(),
            asides: Mutex::new(0),
        }
    }

    /// The journal of a branch, as the store of the fault switches.
    pub fn mem(&self, branch: &str) -> Arc<MemStore> {
        let key = key_of(branch).expect("a name of a branch");
        self.store(&key).expect("a journal")
    }

    /// A copy of the whole home, as a restore from a backup makes it: the same
    /// id of the machine, the same records, and no lock held.
    pub fn copy(&self) -> MemHome {
        self.copy_as(self.host)
    }

    /// A copy of the journals in a machine with the id `host`.
    pub fn copy_as(&self, host: u128) -> MemHome {
        let to = MemHome::new(host);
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
    fn lock(&self, key: &str) -> Result<Box<dyn Any + Send + Sync>> {
        if !self.locks.lock().unwrap().insert(key.to_string()) {
            return Err(Error::BranchBusy);
        }
        Ok(Box::new(Held {
            key: key.to_string(),
            locks: self.locks.clone(),
        }))
    }

    fn journal(&self, key: &str) -> Result<Arc<dyn Journal>> {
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

    fn host(&self) -> Result<u128> {
        Ok(self.host)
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
