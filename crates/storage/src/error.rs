//! The one error type of the storage layer.

use std::error::Error;
use std::fmt;
use std::io;

/// What went wrong. A caller decides on the kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The thing does not exist. This is certain.
    NotFound,
    /// A create found that the name is taken by another write. This is certain.
    AlreadyExists,
    /// The compare of a swap failed, or the epoch of the caller is old.
    /// Nothing changed. This is certain.
    CasConflict,
    /// The call is outside the limits of the backend. Nothing changed.
    Unsupported,
    /// No space is left.
    NoSpace,
    /// Nothing changed. A new try can work.
    Transient,
    /// Stored bytes are wrong.
    Corrupt,
    /// A read took too long.
    TimedOut,
    /// The outcome is unknown: the change is there as a whole or not at all,
    /// or it can still arrive. The caller reads before it tries again.
    Ambiguous,
    /// Any other failure.
    Io,
}

/// An error of any storage call.
#[derive(Debug)]
pub struct StoreError {
    /// The kind, for decisions.
    pub kind: ErrorKind,
    /// The call that failed, for people.
    pub op: &'static str,
    /// The cause, when there is one.
    pub source: Option<Box<dyn Error + Send + Sync>>,
}

/// The result of any storage call.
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

    /// A call outside the limits.
    pub fn unsupported(op: &'static str, why: &'static str) -> Self {
        Self::with(ErrorKind::Unsupported, op, why)
    }
}

/// A file system error as a storage error.
pub(crate) fn io_err(op: &'static str) -> impl Fn(io::Error) -> StoreError {
    move |e| {
        let kind = match e.kind() {
            io::ErrorKind::NotFound => ErrorKind::NotFound,
            io::ErrorKind::AlreadyExists => ErrorKind::AlreadyExists,
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => ErrorKind::NoSpace,
            _ => ErrorKind::Io,
        };
        StoreError::with(kind, op, e)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_cause() {
        let e = StoreError::new(ErrorKind::Io, "put");
        assert_eq!(e.to_string(), "put: Io");
        assert!(e.source().is_none());
        let e = io_err("get")(io::ErrorKind::StorageFull.into());
        assert_eq!(e.kind, ErrorKind::NoSpace);
        assert!(e.to_string().starts_with("get: NoSpace: "));
        assert!(e.source().is_some());
    }
}
