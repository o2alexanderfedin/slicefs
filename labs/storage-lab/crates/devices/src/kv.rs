//! The stock key-value mock.
//!
//! The list order is a hash of the key and of the number of changes. So it
//! is fixed while nothing changes, and it is different after each store,
//! delete and power loss. A start key that does not exist has a place in
//! this order too. A page that starts at the last key of the page before can
//! skip or repeat keys when a change came between them.
//!
//! An empty key gives Unsupported. A new key when the store has `max_keys`
//! keys gives NoSpace.

use crate::over_limit;
use lab_facade::{ErrorKind, KvCond, KvInfo, KvSpace, Result, StoreError};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

/// The limits of a stock device. The number of keys is a free choice.
pub const KV_INFO: KvInfo = KvInfo {
    max_key_bytes: 16,
    max_value_bytes: 2 << 20,
    max_keys: 1 << 20,
};

#[derive(Default)]
struct State {
    values: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The durable value of each key that changed since the last flush.
    undo: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    /// The number of changes. The list order depends on it.
    changes: u64,
}

impl State {
    fn change(&mut self, key: &[u8], value: Option<&[u8]>) {
        let old = match value {
            Some(v) => self.values.insert(key.to_vec(), v.to_vec()),
            None => self.values.remove(key),
        };
        self.undo.entry(key.to_vec()).or_insert(old);
        self.changes += 1;
    }
}

/// A key-value store in memory.
pub struct KvLowerMock {
    info: KvInfo,
    seed: u64,
    state: Mutex<State>,
}

fn not_found(op: &'static str) -> StoreError {
    StoreError::new(ErrorKind::NotFound, op)
}

impl KvLowerMock {
    /// An empty store. The seed decides the list order.
    pub fn new(info: KvInfo, seed: u64) -> KvLowerMock {
        KvLowerMock {
            info,
            seed,
            state: Mutex::default(),
        }
    }

    /// The state, for a call with this key.
    fn with_key(&self, key: &[u8], op: &'static str) -> Result<MutexGuard<'_, State>> {
        if key.is_empty() || key.len() > self.info.max_key_bytes {
            return Err(over_limit(op));
        }
        Ok(self.state.lock().unwrap())
    }

    /// The place of a key in the list order after this many changes.
    fn place(&self, changes: u64, key: &[u8]) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(&self.seed.to_le_bytes());
        h.update(&changes.to_le_bytes());
        h.update(key);
        *h.finalize().as_bytes()
    }
}

impl KvSpace for KvLowerMock {
    fn info(&self) -> KvInfo {
        self.info
    }

    fn store(&self, key: &[u8], value: &[u8], cond: KvCond) -> Result<()> {
        let op = "kv.store";
        let mut s = self.with_key(key, op)?;
        if value.len() > self.info.max_value_bytes {
            return Err(over_limit(op));
        }
        let there = s.values.contains_key(key);
        match cond {
            KvCond::IfExists if !there => return Err(not_found(op)),
            KvCond::IfAbsent if there => {
                return Err(StoreError::new(ErrorKind::AlreadyExists, op));
            }
            _ => {}
        }
        if !there && s.values.len() as u64 >= self.info.max_keys {
            return Err(StoreError::new(ErrorKind::NoSpace, op));
        }
        s.change(key, Some(value));
        Ok(())
    }

    fn retrieve(&self, key: &[u8], buf: &mut [u8]) -> Result<u64> {
        let s = self.with_key(key, "kv.retrieve")?;
        let v = s.values.get(key).ok_or_else(|| not_found("kv.retrieve"))?;
        let n = v.len().min(buf.len());
        buf[..n].copy_from_slice(&v[..n]);
        Ok(v.len() as u64)
    }

    fn exist(&self, key: &[u8]) -> Result<bool> {
        Ok(self.with_key(key, "kv.exist")?.values.contains_key(key))
    }

    fn delete(&self, key: &[u8]) -> Result<()> {
        let mut s = self.with_key(key, "kv.delete")?;
        if !s.values.contains_key(key) {
            return Err(not_found("kv.delete"));
        }
        s.change(key, None);
        Ok(())
    }

    fn list(&self, start: Option<&[u8]>, max: usize) -> Result<Vec<Vec<u8>>> {
        let s = match start {
            Some(k) => self.with_key(k, "kv.list")?,
            None => self.state.lock().unwrap(),
        };
        let from = start.map(|k| self.place(s.changes, k));
        let mut found: Vec<([u8; 32], &Vec<u8>)> = s
            .values
            .keys()
            .map(|k| (self.place(s.changes, k), k))
            .filter(|(place, _)| from.is_none_or(|f| *place >= f))
            .collect();
        found.sort_unstable();
        Ok(found.iter().take(max).map(|(_, k)| (*k).clone()).collect())
    }

    fn flush(&self) -> Result<()> {
        self.state.lock().unwrap().undo.clear();
        Ok(())
    }

    fn power_loss(&self) {
        let mut s = self.state.lock().unwrap();
        for (key, old) in std::mem::take(&mut s.undo) {
            match old {
                Some(v) => s.values.insert(key, v),
                None => s.values.remove(&key),
            };
        }
        s.changes += 1;
    }
}
