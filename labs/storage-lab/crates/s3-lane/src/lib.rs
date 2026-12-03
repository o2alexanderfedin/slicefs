//! A small blocking S3 client for lab tests. It is not a storage design.
//!
//! - The tokio runtime is private. Callers use plain blocking calls from any
//!   thread that is not itself a tokio worker.
//! - SDK retries are off. If the reply to a successful create is lost, a retry
//!   gets 412, and the real winner looks like a loser.
//! - Bodies are streamed in both directions. The client keeps a small, fixed
//!   number of chunks in memory, for any object size.
//! - Only plain HTTP on `127.0.0.1` is accepted, so a wrong setting cannot
//!   reach a real S3 account. No AWS profile or AWS variable is read.

pub mod race;

use std::fmt;
use std::future::Future;
use std::io::{Read, Write};
use std::pin::{pin, Pin};
use std::task::{Context, Poll};
use std::time::Duration;

use aws_sdk_s3::config::retry::RetryConfig;
use aws_sdk_s3::config::timeout::TimeoutConfig;
use aws_sdk_s3::config::{
    BehaviorVersion, Credentials, Region, RequestChecksumCalculation, ResponseChecksumValidation,
    StalledStreamProtectionConfig,
};
use aws_sdk_s3::error::{DisplayErrorContext, SdkError};
use aws_sdk_s3::primitives::{ByteStream, SdkBody};
use aws_sdk_s3::Client;
use bytes::Bytes;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

/// Bytes that one streamed PUT reads from its source at a time.
pub const CHUNK: usize = 64 * 1024;
/// Chunks that wait between the source and the socket.
const QUEUE: usize = 4;
/// S3 limit for one PUT. Larger objects need a multipart upload.
pub const MAX_PUT: u64 = 5 * 1024 * 1024 * 1024;
/// No call may take longer than this.
const CALL_LIMIT: Duration = Duration::from_secs(120);

/// Where the server is and how to log in.
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub url: String,
    pub access_key: String,
    pub secret_key: String,
    pub bucket: String,
}

impl Endpoint {
    /// Reads `S3_LANE_ENDPOINT`, `S3_LANE_ACCESS_KEY` and `S3_LANE_SECRET_KEY`.
    pub fn from_env() -> Result<Self, LaneError> {
        let var = |name: &str| {
            std::env::var(name)
                .map_err(|_| LaneError::Input(format!("environment variable {name} is not set")))
        };
        Ok(Self {
            url: var("S3_LANE_ENDPOINT")?,
            access_key: var("S3_LANE_ACCESS_KEY")?,
            secret_key: var("S3_LANE_SECRET_KEY")?,
            bucket: "s3-lane".into(),
        })
    }
}

/// Result of a conditional PUT that the server answered as S3 describes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PutOutcome {
    /// The object is stored.
    Stored { etag: String },
    /// 412: the condition was false.
    PreconditionFailed,
    /// 409: another request on this key was in progress.
    Conflict,
}

/// Every failure that is not a 412 or 409 reply to a conditional PUT.
#[derive(Debug)]
pub enum LaneError {
    /// The caller gave a wrong argument.
    Input(String),
    /// The source or the sink of a body failed.
    Body(std::io::Error),
    /// The server replied with an error status.
    Status { code: u16, detail: String },
    /// No usable reply. The server may or may not have done the request.
    Transport(String),
}

impl fmt::Display for LaneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(m) => write!(f, "wrong input: {m}"),
            Self::Body(e) => write!(f, "body failed: {e}"),
            Self::Status { code, detail } => write!(f, "server replied {code}: {detail}"),
            Self::Transport(m) => write!(f, "no usable reply: {m}"),
        }
    }
}

impl std::error::Error for LaneError {}

/// What a ranged GET returned. The bytes went to the sink of the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GetInfo {
    pub etag: String,
    /// Bytes written to the sink. Less than asked for if the object ends first.
    pub bytes: u64,
    /// Size of the whole object, from `Content-Range`.
    pub object_len: u64,
}

pub struct S3Lane {
    rt: Runtime,
    client: Client,
    bucket: String,
}

impl S3Lane {
    pub fn connect(ep: &Endpoint) -> Result<Self, LaneError> {
        if !ep.url.starts_with("http://127.0.0.1:") {
            return Err(LaneError::Input(format!(
                "endpoint must start with http://127.0.0.1: but is {}",
                ep.url
            )));
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| LaneError::Transport(e.to_string()))?;
        let config = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .endpoint_url(&ep.url)
            .force_path_style(true)
            .credentials_provider(Credentials::new(
                &ep.access_key,
                &ep.secret_key,
                None,
                None,
                "s3-lane",
            ))
            .http_client(aws_smithy_http_client::Builder::new().build_http())
            .retry_config(RetryConfig::disabled())
            .timeout_config(
                TimeoutConfig::builder()
                    .connect_timeout(Duration::from_secs(5))
                    .read_timeout(CALL_LIMIT)
                    .operation_timeout(CALL_LIMIT)
                    .build(),
            )
            .stalled_stream_protection(StalledStreamProtectionConfig::disabled())
            .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
            .response_checksum_validation(ResponseChecksumValidation::WhenRequired)
            .build();
        Ok(Self {
            rt,
            client: Client::from_conf(config),
            bucket: ep.bucket.clone(),
        })
    }

    /// The client, for a call that this type does not have. Its settings are
    /// those of this type: no retry, and no server but the local one.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Runs a future of [`Self::client`] to its end, on the private runtime.
    /// Never call it from a tokio worker.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.rt.block_on(future)
    }

    /// The bucket of this lane.
    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    /// Creates the bucket of this lane. A bucket that we already own is fine.
    pub fn ensure_bucket(&self) -> Result<(), LaneError> {
        let made = self
            .rt
            .block_on(self.client.create_bucket().bucket(&self.bucket).send());
        match made {
            Ok(_) => Ok(()),
            Err(SdkError::ServiceError(e)) if e.err().is_bucket_already_owned_by_you() => Ok(()),
            Err(e) => Err(lane_error(e)),
        }
    }

    /// PUT with `If-None-Match: *`.
    pub fn create(
        &self,
        key: &str,
        len: u64,
        body: &mut dyn Read,
    ) -> Result<PutOutcome, LaneError> {
        self.put(key, None, len, body)
    }

    /// PUT with `If-Match: <etag>`.
    pub fn replace(
        &self,
        key: &str,
        etag: &str,
        len: u64,
        body: &mut dyn Read,
    ) -> Result<PutOutcome, LaneError> {
        self.put(key, Some(etag), len, body)
    }

    fn put(
        &self,
        key: &str,
        if_match: Option<&str>,
        len: u64,
        source: &mut dyn Read,
    ) -> Result<PutOutcome, LaneError> {
        if len > MAX_PUT {
            return Err(LaneError::Input(format!(
                "{len} bytes is over the {MAX_PUT} byte limit of one PUT"
            )));
        }
        let (tx, rx) = mpsc::channel(QUEUE);
        let request = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .content_length(len as i64)
            .body(ByteStream::new(SdkBody::from_body_1_x(QueueBody {
                rx,
                left: len,
            })));
        let request = match if_match {
            Some(etag) => request.if_match(etag),
            None => request.if_none_match("*"),
        };

        let reply = self.rt.block_on(async {
            let mut reply = pin!(request.send());
            let mut left = len;
            while left > 0 {
                tokio::select! {
                    biased;
                    // The server may answer before it reads the whole body.
                    r = &mut reply => return Ok(r),
                    slot = tx.reserve() => match slot {
                        // The request dropped its body, so the reply is near.
                        Err(_) => break,
                        Ok(slot) => {
                            let mut buf = vec![0u8; left.min(CHUNK as u64) as usize];
                            // This blocks only the thread of the caller.
                            source.read_exact(&mut buf).map_err(LaneError::Body)?;
                            left -= buf.len() as u64;
                            slot.send(Bytes::from(buf));
                        }
                    },
                }
            }
            drop(tx);
            Ok(reply.await)
        })?;

        match reply {
            Ok(out) => match out.e_tag() {
                Some(etag) => Ok(PutOutcome::Stored { etag: etag.into() }),
                None => Err(LaneError::Transport("PUT reply has no ETag".into())),
            },
            Err(e) => match lane_error(e) {
                LaneError::Status { code: 412, .. } => Ok(PutOutcome::PreconditionFailed),
                LaneError::Status { code: 409, .. } => Ok(PutOutcome::Conflict),
                other => Err(other),
            },
        }
    }

    /// Reads at most `len` bytes from `offset` into `sink`, piece by piece.
    pub fn get_range(
        &self,
        key: &str,
        offset: u64,
        len: u64,
        sink: &mut dyn Write,
    ) -> Result<GetInfo, LaneError> {
        let last = match len.checked_sub(1).and_then(|n| offset.checked_add(n)) {
            Some(last) => last,
            None => return Err(LaneError::Input("empty or too large range".into())),
        };
        self.rt.block_on(async {
            let mut out = self
                .client
                .get_object()
                .bucket(&self.bucket)
                .key(key)
                .range(format!("bytes={offset}-{last}"))
                .send()
                .await
                .map_err(lane_error)?;
            let object_len = out
                .content_range()
                .and_then(|r| r.rsplit('/').next()?.parse().ok())
                .ok_or_else(|| LaneError::Transport("GET reply has no Content-Range".into()))?;
            let etag = out.e_tag().unwrap_or_default().to_string();
            let mut bytes = 0u64;
            while let Some(piece) = out
                .body
                .try_next()
                .await
                .map_err(|e| LaneError::Transport(e.to_string()))?
            {
                bytes += piece.len() as u64;
                if bytes > len {
                    return Err(LaneError::Transport("server sent too many bytes".into()));
                }
                sink.write_all(&piece).map_err(LaneError::Body)?;
            }
            Ok(GetInfo {
                etag,
                bytes,
                object_len,
            })
        })
    }

    /// Calls `each` with every key under `prefix`, one page in memory at a time.
    pub fn list(
        &self,
        prefix: &str,
        page: i32,
        each: &mut dyn FnMut(&str),
    ) -> Result<(), LaneError> {
        let mut token: Option<String> = None;
        loop {
            let out = self
                .rt
                .block_on(
                    self.client
                        .list_objects_v2()
                        .bucket(&self.bucket)
                        .prefix(prefix)
                        .max_keys(page)
                        .set_continuation_token(token.take())
                        .send(),
                )
                .map_err(lane_error)?;
            for key in out.contents().iter().filter_map(|o| o.key()) {
                each(key);
            }
            if !out.is_truncated().unwrap_or(false) {
                return Ok(());
            }
            token = out.next_continuation_token().map(str::to_string);
            if token.is_none() {
                return Err(LaneError::Transport("cut list has no next token".into()));
            }
        }
    }

    pub fn delete(&self, key: &str) -> Result<(), LaneError> {
        self.rt
            .block_on(
                self.client
                    .delete_object()
                    .bucket(&self.bucket)
                    .key(key)
                    .send(),
            )
            .map(|_| ())
            .map_err(lane_error)
    }
}

/// Uses the HTTP status only, so each server may name its errors freely.
fn lane_error<E>(e: SdkError<E>) -> LaneError
where
    E: std::error::Error + Send + Sync + 'static,
{
    let code = e
        .raw_response()
        .map(|r| r.status().as_u16())
        .filter(|c| *c >= 300);
    let detail = DisplayErrorContext(&e).to_string();
    match code {
        Some(code) => LaneError::Status { code, detail },
        None => LaneError::Transport(detail),
    }
}

/// The request body: chunks from the queue, with an exact length.
struct QueueBody {
    rx: mpsc::Receiver<Bytes>,
    left: u64,
}

impl http_body::Body for QueueBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, std::io::Error>>> {
        self.rx.poll_recv(cx).map(|chunk| match chunk {
            Some(chunk) => {
                self.left -= chunk.len() as u64;
                Some(Ok(http_body::Frame::data(chunk)))
            }
            None if self.left == 0 => None,
            // The source stopped early. Never send a short object as complete.
            None => Some(Err(std::io::ErrorKind::UnexpectedEof.into())),
        })
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::SizeHint::with_exact(self.left)
    }
}
