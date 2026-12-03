//! The one place that turns a failed request into an error of the facade.

use aws_sdk_s3::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};
use lab_facade::{ErrorKind, StoreError};

/// What the request wanted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Call {
    /// To read.
    Read,
    /// To change something, with no condition.
    Change,
    /// To write a blob under a free name.
    Create,
    /// To write over one version, or to change a ref.
    Swap,
}

/// How a request failed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Answer<'a> {
    /// The server answered with this status and maybe an error code.
    Status(u16, Option<&'a str>),
    /// No answer came in time.
    TimedOut,
    /// No answer that can be read. The server may have done the request.
    Lost,
    /// The request never left this process.
    NotSent,
}

/// The table. A changing call gives Ambiguous when it is not certain that
/// nothing changed.
pub(crate) fn kind(call: Call, answer: Answer<'_>) -> ErrorKind {
    let unknown = |reading| match call {
        Call::Read => reading,
        _ => ErrorKind::Ambiguous,
    };
    match answer {
        Answer::NotSent => ErrorKind::Io,
        Answer::TimedOut | Answer::Status(408, _) => unknown(ErrorKind::TimedOut),
        Answer::Lost => unknown(ErrorKind::Transient),
        Answer::Status(503 | 429, _) => ErrorKind::Transient,
        Answer::Status(status @ 400..=499, code) => match (status, code, call) {
            (_, Some("NoSuchBucket"), _) => ErrorKind::Io,
            (_, Some("NoSuchUpload" | "InvalidPart"), _) => ErrorKind::NotFound,
            (_, Some("EntityTooSmall" | "EntityTooLarge" | "InvalidPartOrder"), _) => {
                ErrorKind::Unsupported
            }
            (412, _, Call::Create) => ErrorKind::AlreadyExists,
            (412, _, Call::Swap) => ErrorKind::CasConflict,
            (409, _, Call::Create | Call::Swap) => ErrorKind::CasConflict,
            (409, _, Call::Change) => ErrorKind::Transient,
            (404, _, Call::Swap) => ErrorKind::CasConflict,
            (404, _, Call::Read | Call::Change) => ErrorKind::NotFound,
            _ => ErrorKind::Io,
        },
        // A server error, and an error in the body of a good status.
        Answer::Status(..) => unknown(ErrorKind::Transient),
    }
}

pub(crate) fn answer<E: ProvideErrorMetadata>(e: &SdkError<E>) -> Answer<'_> {
    match e {
        SdkError::ConstructionFailure(_) => Answer::NotSent,
        SdkError::TimeoutError(_) => Answer::TimedOut,
        SdkError::DispatchFailure(d) if d.is_timeout() => Answer::TimedOut,
        SdkError::ServiceError(s) => Answer::Status(s.raw().status().as_u16(), s.err().code()),
        SdkError::ResponseError(r) if r.raw().status().as_u16() >= 400 => {
            Answer::Status(r.raw().status().as_u16(), None)
        }
        _ => Answer::Lost,
    }
}

/// The error of a call.
pub(crate) fn failed<E>(op: &'static str, call: Call) -> impl Fn(SdkError<E>) -> StoreError
where
    E: ProvideErrorMetadata + std::error::Error + Send + Sync + 'static,
{
    move |e| {
        let kind = kind(call, answer(&e));
        StoreError::with(kind, op, DisplayErrorContext(&e).to_string())
    }
}

/// The error of a good answer that has a part missing.
pub(crate) fn strange(op: &'static str, call: Call, what: &'static str) -> StoreError {
    StoreError::with(kind(call, Answer::Lost), op, what)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_s3::config::http::HttpResponse;
    use aws_sdk_s3::error::{ConnectorError, ErrorMetadata};
    use aws_sdk_s3::primitives::SdkBody;

    #[test]
    fn the_error_table() {
        use Answer::{Lost, NotSent, Status, TimedOut};
        use ErrorKind as K;
        let calls = [Call::Read, Call::Change, Call::Create, Call::Swap];
        let same = |k: ErrorKind| [k; 4];
        let maybe = |read| [read, K::Ambiguous, K::Ambiguous, K::Ambiguous];
        let table = [
            (
                Status(412, Some("PreconditionFailed")),
                [K::Io, K::Io, K::AlreadyExists, K::CasConflict],
            ),
            (
                Status(409, Some("ConditionalRequestConflict")),
                [K::Io, K::Transient, K::CasConflict, K::CasConflict],
            ),
            (
                Status(404, Some("NoSuchKey")),
                [K::NotFound, K::NotFound, K::Io, K::CasConflict],
            ),
            (Status(404, Some("NoSuchBucket")), same(K::Io)),
            (Status(404, Some("NoSuchUpload")), same(K::NotFound)),
            (Status(400, Some("InvalidPart")), same(K::NotFound)),
            (Status(400, Some("EntityTooSmall")), same(K::Unsupported)),
            (Status(400, Some("EntityTooLarge")), same(K::Unsupported)),
            (Status(400, Some("InvalidPartOrder")), same(K::Unsupported)),
            (Status(403, Some("AccessDenied")), same(K::Io)),
            (Status(503, Some("SlowDown")), same(K::Transient)),
            (Status(429, None), same(K::Transient)),
            (Status(500, Some("InternalError")), maybe(K::Transient)),
            (Status(502, None), maybe(K::Transient)),
            (Status(200, Some("PreconditionFailed")), maybe(K::Transient)),
            (Status(408, None), maybe(K::TimedOut)),
            (TimedOut, maybe(K::TimedOut)),
            (Lost, maybe(K::Transient)),
            (NotSent, same(K::Io)),
        ];
        for (answer, want) in table {
            for (call, want) in calls.into_iter().zip(want) {
                assert_eq!(kind(call, answer), want, "{call:?} {answer:?}");
            }
        }
    }

    #[test]
    fn the_failures_of_the_client_are_told_apart() {
        type E = SdkError<ErrorMetadata>;
        let raw = |status: u16| HttpResponse::new(status.try_into().unwrap(), SdkBody::empty());
        let coded = ErrorMetadata::builder().code("NoSuchUpload").build();
        for (e, want) in [
            (
                E::service_error(coded, raw(404)),
                Answer::Status(404, Some("NoSuchUpload")),
            ),
            (E::construction_failure("x"), Answer::NotSent),
            (E::timeout_error("x"), Answer::TimedOut),
            (
                E::dispatch_failure(ConnectorError::timeout("x".into())),
                Answer::TimedOut,
            ),
            (
                E::dispatch_failure(ConnectorError::io("x".into())),
                Answer::Lost,
            ),
            (E::response_error("x", raw(200)), Answer::Lost),
            (E::response_error("x", raw(502)), Answer::Status(502, None)),
        ] {
            assert_eq!(answer(&e), want, "{e:?}");
        }
    }
}
