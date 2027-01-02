//! The error type of the engine.

use object_core::ObjectId;
use std::fmt;
use storage::{ErrorKind, StoreError};

/// What went wrong.
#[derive(Debug)]
pub enum Error {
    /// The store does not work, or does not answer.
    Store(StoreError),
    /// A local file does not work.
    Io(std::io::Error),
    /// This writer or reader did not renew its lease in time, or another
    /// writer took the branch over. It can do nothing more.
    LeaseLost,
    /// Another writer made this tag, or it was deleted.
    NameTaken,
    /// Another live writer has this branch.
    BranchBusy,
    /// Another collector runs.
    CollectorBusy,
    /// The caller asked a long call to stop (`collect_until`). The store is
    /// whole.
    Stopped,
    /// The tag or the branch does not exist.
    NotFound,
    /// Published data is damaged or missing.
    Corrupt(String),
    /// An object that a new commit needs is not there. Nothing is published.
    Missing(ObjectId),
    /// The call is wrong.
    BadInput(String),
    /// A put waited for a free upload slot, and the wait ended. `d` is the
    /// limit that ended it: the stall limit (`Tuning::slot_stall`, no upload
    /// of the store ended for this time) or the hand-back of a caller that
    /// tries again by itself: a park, or the final commit of an unmount (see
    /// [`crate::HandBack`]). Nothing is lost and the writer works: the same
    /// call can be tried again.
    Busy(std::time::Duration),
    /// The store does not say if the publish worked. Make the same call again.
    /// When this process ends, the collector finishes a tag, and the branch
    /// shows if the commit is there.
    Unfinished(StoreError),
}

/// The result of a call of the engine.
pub type Result<T> = std::result::Result<T, Error>;

impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Error::Store(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl Error {
    /// The kind of a store error.
    pub fn kind(&self) -> Option<ErrorKind> {
        match self {
            Error::Store(e) | Error::Unfinished(e) => Some(e.kind),
            _ => None,
        }
    }

    /// A copy of the error, for each caller that gets it (an error of an
    /// upload thread, or of a fetch that many lookups share): the kind, the
    /// call and the text stay.
    pub(crate) fn copy(&self) -> Error {
        let store = |s: &StoreError| StoreError::with(s.kind, s.op, s.to_string());
        match self {
            Error::Store(s) => Error::Store(store(s)),
            Error::Unfinished(s) => Error::Unfinished(store(s)),
            Error::Io(io) => Error::Io(std::io::Error::new(io.kind(), io.to_string())),
            Error::LeaseLost => Error::LeaseLost,
            Error::NameTaken => Error::NameTaken,
            Error::BranchBusy => Error::BranchBusy,
            Error::CollectorBusy => Error::CollectorBusy,
            Error::Stopped => Error::Stopped,
            Error::NotFound => Error::NotFound,
            Error::Corrupt(t) => Error::Corrupt(t.clone()),
            Error::Missing(id) => Error::Missing(*id),
            Error::BadInput(t) => Error::BadInput(t.clone()),
            Error::Busy(d) => Error::Busy(*d),
        }
    }
}

pub(crate) fn bad(why: &str) -> Error {
    Error::BadInput(why.to_string())
}

pub(crate) fn corrupt(what: impl fmt::Display) -> Error {
    Error::Corrupt(what.to_string())
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Store(e) => write!(f, "{e}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::LeaseLost => f.write_str("the lease is lost; start again"),
            Error::NameTaken => f.write_str("the name is taken, or was used before"),
            Error::BranchBusy => f.write_str("another writer has this branch"),
            Error::CollectorBusy => f.write_str("another collector runs"),
            Error::Stopped => f.write_str("the call was stopped"),
            Error::NotFound => f.write_str("it does not exist"),
            Error::Corrupt(what) => write!(f, "damaged data: {what}"),
            Error::Missing(id) => write!(f, "object {} is not there", id.to_hex()),
            Error::BadInput(why) => f.write_str(why),
            Error::Busy(d) => write!(f, "all upload slots stayed busy for {} ms", d.as_millis()),
            Error::Unfinished(e) => write!(f, "nobody knows if the publish worked: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Store(e) | Error::Unfinished(e) => Some(e),
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}
