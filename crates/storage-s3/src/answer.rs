//! What the failure of a request says about the work of the request.

use aws_sdk_s3::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};
use storage::{ErrorKind, StoreError};

/// Why a request failed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Why {
    /// No answer that says if the work was done.
    Unknown { timed_out: bool },
    /// The server did nothing and wants a later try.
    Busy,
    /// 412: a condition was false.
    Condition,
    /// 409: another request on the key was running.
    Conflict,
    /// The upload does not exist.
    NoUpload,
    /// 404: the object does not exist.
    Missing,
    /// 416: the range starts after the end.
    Range,
    /// A new try does not help.
    Fatal(ErrorKind),
}

/// A failed request.
#[derive(Debug)]
pub(crate) struct Failed {
    pub why: Why,
    pub text: String,
}

impl Failed {
    /// An answer that has no meaning. The work can be done.
    pub fn strange(text: &str) -> Self {
        Failed {
            why: Why::Unknown { timed_out: false },
            text: text.to_string(),
        }
    }

    /// The error of a read, which changes nothing.
    pub fn of_read(self, op: &'static str) -> StoreError {
        let kind = match self.why {
            Why::Unknown { timed_out: true } => ErrorKind::TimedOut,
            Why::Unknown { .. } | Why::Busy => ErrorKind::Transient,
            Why::Missing | Why::NoUpload => ErrorKind::NotFound,
            Why::Fatal(k) => k,
            Why::Condition | Why::Conflict | Why::Range => ErrorKind::Io,
        };
        StoreError::with(kind, op, self.text)
    }

    /// The error of a change without a condition that can be made again.
    pub fn of_change(self, op: &'static str) -> StoreError {
        match self.why {
            Why::Unknown { .. } => StoreError::with(ErrorKind::Ambiguous, op, self.text),
            Why::Conflict => StoreError::with(ErrorKind::Transient, op, self.text),
            _ => self.of_read(op),
        }
    }
}

/// `sent`: the request left this process. Only the status and the code count,
/// so each server can write its texts as it likes.
fn why(status: Option<u16>, code: Option<&str>) -> Why {
    let Some(status) = status else {
        return Why::Unknown { timed_out: false };
    };
    match (status, code) {
        // A 503 of a proxy has no such code, and the server can have done
        // the work.
        (503, Some("SlowDown" | "ServiceUnavailable")) | (429, _) => Why::Busy,
        (408, _) => Why::Unknown { timed_out: true },
        (_, Some("NoSuchBucket")) => Why::Fatal(ErrorKind::Io),
        (_, Some("NoSuchUpload")) => Why::NoUpload,
        (_, Some("InvalidPart")) => Why::NoUpload,
        (400, Some("EntityTooSmall" | "EntityTooLarge")) => Why::Fatal(ErrorKind::Unsupported),
        (404, _) => Why::Missing,
        (409, _) => Why::Conflict,
        (412, _) => Why::Condition,
        (416, _) => Why::Range,
        (400..=499, _) => Why::Fatal(ErrorKind::Io),
        // A server error, also in the body of a good status.
        _ => Why::Unknown { timed_out: false },
    }
}

pub(crate) fn failed<E>(e: SdkError<E>) -> Failed
where
    E: ProvideErrorMetadata + std::error::Error + Send + Sync + 'static,
{
    let why = match &e {
        // The request never left this process.
        SdkError::ConstructionFailure(_) => Why::Fatal(ErrorKind::Io),
        SdkError::TimeoutError(_) => Why::Unknown { timed_out: true },
        SdkError::DispatchFailure(d) if d.is_timeout() => Why::Unknown { timed_out: true },
        SdkError::ServiceError(s) => why(Some(s.raw().status().as_u16()), s.err().code()),
        SdkError::ResponseError(r) => why(Some(r.raw().status().as_u16()), None),
        _ => why(None, None),
    };
    let text = DisplayErrorContext(&e).to_string();
    Failed { why, text }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_s3::config::http::HttpResponse;
    use aws_sdk_s3::error::{ConnectorError, ErrorMetadata};
    use aws_sdk_s3::primitives::SdkBody;

    const UNKNOWN: Why = Why::Unknown { timed_out: false };
    const LATE: Why = Why::Unknown { timed_out: true };

    #[test]
    fn the_table() {
        use ErrorKind as K;
        let table = [
            // The status, the code, what it is, and the errors of a read and
            // of a change.
            (412, "PreconditionFailed", Why::Condition, K::Io, K::Io),
            (
                409,
                "ConditionalRequestConflict",
                Why::Conflict,
                K::Io,
                K::Transient,
            ),
            (404, "NoSuchKey", Why::Missing, K::NotFound, K::NotFound),
            (404, "NoSuchBucket", Why::Fatal(K::Io), K::Io, K::Io),
            (404, "NoSuchUpload", Why::NoUpload, K::NotFound, K::NotFound),
            (400, "InvalidPart", Why::NoUpload, K::NotFound, K::NotFound),
            (
                400,
                "EntityTooSmall",
                Why::Fatal(K::Unsupported),
                K::Unsupported,
                K::Unsupported,
            ),
            (403, "AccessDenied", Why::Fatal(K::Io), K::Io, K::Io),
            (416, "InvalidRange", Why::Range, K::Io, K::Io),
            (503, "SlowDown", Why::Busy, K::Transient, K::Transient),
            (429, "", Why::Busy, K::Transient, K::Transient),
            (503, "", UNKNOWN, K::Transient, K::Ambiguous),
            (500, "InternalError", UNKNOWN, K::Transient, K::Ambiguous),
            (200, "InternalError", UNKNOWN, K::Transient, K::Ambiguous),
            (408, "", LATE, K::TimedOut, K::Ambiguous),
        ];
        for (status, code, want, read, change) in table {
            let got = why(Some(status), Some(code).filter(|c| !c.is_empty()));
            assert_eq!(got, want, "{status} {code}");
            let f = || Failed {
                why: got,
                text: String::new(),
            };
            assert_eq!(f().of_read("t").kind, read, "{status} {code}");
            assert_eq!(f().of_change("t").kind, change, "{status} {code}");
        }
    }

    #[test]
    fn the_failures_of_the_client() {
        type E = SdkError<ErrorMetadata>;
        let raw = |status: u16| HttpResponse::new(status.try_into().unwrap(), SdkBody::empty());
        let coded = ErrorMetadata::builder().code("NoSuchUpload").build();
        for (e, want) in [
            (E::service_error(coded, raw(404)), Why::NoUpload),
            (E::construction_failure("x"), Why::Fatal(ErrorKind::Io)),
            (E::timeout_error("x"), LATE),
            (
                E::dispatch_failure(ConnectorError::timeout("x".into())),
                LATE,
            ),
            (E::dispatch_failure(ConnectorError::io("x".into())), UNKNOWN),
            (E::response_error("x", raw(200)), UNKNOWN),
            (E::response_error("x", raw(502)), UNKNOWN),
        ] {
            assert_eq!(failed(e).why, want);
        }
        assert_eq!(Failed::strange("x").why, UNKNOWN);
    }
}
