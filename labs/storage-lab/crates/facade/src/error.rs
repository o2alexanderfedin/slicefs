//! The one error type of the lab.

use std::error::Error;
use std::fmt;

/// What went wrong. The kinds are never folded into each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The thing does not exist. This is certain.
    NotFound,
    /// A create found that the name is taken.
    AlreadyExists,
    /// The compare of a compare and swap failed, or the epoch of the caller
    /// is old. Nothing changed.
    CasConflict,
    /// The call, the batch size or the offload is not offered.
    Unsupported,
    /// No space is left. Nothing changed.
    NoSpace,
    /// The call failed and nothing changed. A new try can work.
    Transient,
    /// Stored bytes are wrong.
    Corrupt,
    /// The call took too long. Nothing changed.
    TimedOut,
    /// The outcome is unknown: the change is there as a whole or not at all.
    /// The caller reads again before it tries again.
    Ambiguous,
    /// The world has crashed. Every call fails until `World::crash`.
    Crashed,
    /// Any other failure.
    Io,
}

/// An error of any call in the lab.
#[derive(Debug)]
pub struct StoreError {
    /// The kind, for decisions.
    pub kind: ErrorKind,
    /// The call that failed, for people.
    pub op: &'static str,
    /// The cause, when there is one.
    pub source: Option<Box<dyn Error + Send + Sync>>,
}

/// The result of any call in the lab.
pub type Result<T> = std::result::Result<T, StoreError>;

impl StoreError {
    /// An error with no cause.
    pub fn new(kind: ErrorKind, op: &'static str) -> Self {
        StoreError {
            kind,
            op,
            source: None,
        }
    }

    /// An error with a cause, which can be a text.
    pub fn with(
        kind: ErrorKind,
        op: &'static str,
        source: impl Into<Box<dyn Error + Send + Sync>>,
    ) -> Self {
        StoreError {
            kind,
            op,
            source: Some(source.into()),
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {:?}", self.op, self.kind)?;
        match &self.source {
            Some(s) => write!(f, ": {s}"),
            None => Ok(()),
        }
    }
}

impl Error for StoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_deref()
            .map(|e| -> &(dyn Error + 'static) { e })
    }
}
