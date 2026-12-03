//! A map with a current and a durable state.

use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

struct Slot<V> {
    now: Option<V>,
    durable: Option<V>,
}

/// A map with a current and a durable state. A key is in it once.
pub(crate) struct Table<K, V> {
    slots: BTreeMap<K, Slot<V>>,
    /// The keys that the next sync saves.
    dirty: BTreeSet<K>,
}

impl<K, V> Default for Table<K, V> {
    fn default() -> Self {
        Table {
            slots: BTreeMap::new(),
            dirty: BTreeSet::new(),
        }
    }
}

impl<K: Ord + Clone, V: Clone> Table<K, V> {
    pub fn get<Q: Ord + ?Sized>(&self, k: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.slots.get(k)?.now.as_ref()
    }

    /// The current values from `start` on, in order.
    pub fn range(&self, start: Bound<K>) -> impl Iterator<Item = (&K, &V)> {
        self.slots
            .range((start, Bound::Unbounded))
            .filter_map(|(k, s)| Some((k, s.now.as_ref()?)))
    }

    /// Changes the current value, and the durable one too when `at_once`.
    pub fn set(&mut self, k: K, v: Option<V>, at_once: bool) {
        let s = self.slots.entry(k.clone()).or_insert(Slot {
            now: None,
            durable: None,
        });
        if at_once {
            s.durable = v.clone();
        }
        s.now = v;
        if at_once {
            self.trim(&k);
        } else {
            self.dirty.insert(k);
        }
    }

    /// Changes what a crash shows until the key is saved.
    pub fn set_durable<Q: Ord + ?Sized>(&mut self, k: &Q, v: V)
    where
        K: Borrow<Q>,
    {
        if let Some(s) = self.slots.get_mut(k) {
            s.durable = Some(v);
        }
    }

    /// Puts a value made from it in the place of the current and of the
    /// durable value. Does nothing when there is no current value.
    pub fn change<Q: Ord + ?Sized, E>(
        &mut self,
        k: &Q,
        mut f: impl FnMut(&V) -> Result<V, E>,
    ) -> Result<(), E>
    where
        K: Borrow<Q>,
    {
        if let Some(s) = self.slots.get_mut(k)
            && let Some(now) = &s.now
        {
            s.now = Some(f(now)?);
            if let Some(d) = &s.durable {
                s.durable = Some(f(d)?);
            }
        }
        Ok(())
    }

    /// Drops each durable value that `gone` takes.
    pub fn drop_durable(&mut self, gone: impl Fn(&V) -> bool) {
        self.slots.retain(|_, s| {
            if s.durable.as_ref().is_some_and(&gone) {
                s.durable = None;
            }
            s.now.is_some() || s.durable.is_some()
        });
    }

    /// Removes a key for good.
    pub fn remove<Q: Ord + ?Sized>(&mut self, k: &Q)
    where
        K: Borrow<Q>,
    {
        self.slots.remove(k);
        self.dirty.remove(k);
    }

    /// Drops the slot when it is empty.
    fn trim(&mut self, k: &K) {
        if let Some(s) = self.slots.get(k)
            && s.now.is_none()
            && s.durable.is_none()
        {
            self.slots.remove(k);
        }
    }

    /// Saves every change.
    pub fn sync(&mut self) {
        for k in std::mem::take(&mut self.dirty) {
            if let Some(s) = self.slots.get_mut(&k) {
                s.durable = s.now.clone();
            }
            self.trim(&k);
        }
    }

    /// A sync that failed: the changes count as clean. They are lost at a
    /// crash, also when a later sync works.
    pub fn sync_failed(&mut self) {
        self.dirty.clear();
    }

    /// Goes back to the durable state.
    pub fn crash(&mut self) {
        self.dirty.clear();
        self.slots.retain(|_, s| {
            s.now = s.durable.clone();
            s.now.is_some()
        });
    }
}

impl<V: Clone> Table<String, V> {
    /// One page of the names with a prefix, and if there are more. The token
    /// `after` is the last name of the page before.
    pub fn page<T>(
        &self,
        prefix: &str,
        after: Option<&[u8]>,
        limit: usize,
        item: impl Fn(&String, &V) -> T,
    ) -> (Vec<T>, bool) {
        let start = match after.map(String::from_utf8_lossy) {
            Some(t) if t.as_ref() >= prefix => Bound::Excluded(t.into_owned()),
            _ => Bound::Included(prefix.to_string()),
        };
        let mut found = self.range(start).take_while(|(k, _)| k.starts_with(prefix));
        let items = found
            .by_ref()
            .take(limit)
            .map(|(k, v)| item(k, v))
            .collect();
        (items, found.next().is_some())
    }
}
