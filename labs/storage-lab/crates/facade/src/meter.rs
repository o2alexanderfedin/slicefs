//! Counters by name.

use std::collections::BTreeMap;
use std::sync::Mutex;

/// The counters of a world.
#[derive(Default, Debug)]
pub struct Meter {
    m: Mutex<BTreeMap<&'static str, u64>>,
}

impl Meter {
    /// Adds to a counter.
    pub fn add(&self, name: &'static str, n: u64) {
        *self.m.lock().unwrap().entry(name).or_default() += n;
    }

    /// Raises a counter to `n` when it is lower.
    pub fn max(&self, name: &'static str, n: u64) {
        let mut m = self.m.lock().unwrap();
        let e = m.entry(name).or_default();
        *e = (*e).max(n);
    }

    /// All counters now.
    pub fn snapshot(&self) -> BTreeMap<&'static str, u64> {
        self.m.lock().unwrap().clone()
    }
}

/// The names of the counters. A candidate adds `call.<name>` for each call
/// of its own contract.
pub mod names {
    /// Sync calls of any space.
    pub const SYNCS: &str = "syncs";
    /// Blob puts with no condition.
    pub const REQ_PUT: &str = "req_put";
    /// Blob and ref reads.
    pub const REQ_GET: &str = "req_get";
    /// Blob head calls.
    pub const REQ_HEAD: &str = "req_head";
    /// Blob list calls.
    pub const REQ_LIST: &str = "req_list";
    /// Conditional blob puts and ref swaps.
    pub const REQ_CAS: &str = "req_cas";
    /// Blob delete calls.
    pub const REQ_DELETE: &str = "req_delete";
    /// Upload calls.
    pub const REQ_UPLOAD: &str = "req_upload";
    /// Payload bytes of the write calls.
    pub const WRITE_BYTES: &str = "write_bytes";
    /// Payload bytes of the read calls.
    pub const READ_BYTES: &str = "read_bytes";
    /// Bytes that a GC copied. The candidate adds them.
    pub const GC_COPY_BYTES: &str = "gc_copy_bytes";
    /// The most payload bytes of one call. Set with `Meter::max`.
    pub const MAX_CALL_BYTES: &str = "max_call_bytes";
}
