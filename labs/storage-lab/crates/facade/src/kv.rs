//! A key-value store with the limits of a stock NVMe KV device.

use crate::error::Result;

/// The condition of a store. A condition that does not hold changes nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KvCond {
    /// No condition.
    Always,
    /// The key must exist, else NotFound.
    IfExists,
    /// The key must be free, else AlreadyExists.
    IfAbsent,
}

/// The limits.
#[derive(Clone, Copy, Debug)]
pub struct KvInfo {
    /// The longest key.
    pub max_key_bytes: usize,
    /// The longest value.
    pub max_value_bytes: usize,
    /// The most keys.
    pub max_keys: u64,
}

/// The store. A key or a value over its limit gives Unsupported.
pub trait KvSpace: Send + Sync {
    /// The limits.
    fn info(&self) -> KvInfo;
    /// Writes a value.
    fn store(&self, key: &[u8], value: &[u8], cond: KvCond) -> Result<()>;
    /// Fills `buf` with a prefix of the value and gives the full length.
    fn retrieve(&self, key: &[u8], buf: &mut [u8]) -> Result<u64>;
    /// True when the key exists.
    fn exist(&self, key: &[u8]) -> Result<bool>;
    /// Removes a key. A key that does not exist is NotFound.
    fn delete(&self, key: &[u8]) -> Result<()>;
    /// At most `max` keys from `start` on (the start key too, when it
    /// exists), in an order of the store that can change at each write.
    fn list(&self, start: Option<&[u8]>, max: usize) -> Result<Vec<Vec<u8>>>;
    /// After Ok, every earlier change survives a power loss.
    fn flush(&self) -> Result<()>;
    /// Drops what was not flushed. Only a test calls it.
    fn power_loss(&self);
}
