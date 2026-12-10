//! The reference S3 backend: packs and roots as objects.
//!
//! - The tokio runtime is private. Never call this from a tokio worker.
//! - The waits between tries are tokio sleeps. `connect_with_timer` puts them
//!   on a runtime that the caller gives, so a test can pause their time.
//!   `TokioClock` is a `storage_engine::Clock` on a tokio runtime.
//! - The SDK does not retry. This crate does, because only it can tell if an
//!   earlier try worked.
//! - Each write carries a mark that no other write has. When an answer does
//!   not say what happened, this crate reads the object and looks for its mark.
//! - A pack or a root that a call wrote is durable when the call returns.
//! - A call holds one copy of its part in memory, and nothing larger.
//! - TLS is rustls. Plain HTTP is only for this host, or when the caller asks
//!   for it.
//! - The login is the standard chain of AWS: variables, profiles, SSO, web
//!   identity, containers and instances. It is never in an error text.

mod answer;
pub mod clock;
mod shared;

use answer::{failed, Failed, Why};
pub use clock::TokioClock;
use aws_sdk_s3::config::retry::RetryConfig;
use aws_sdk_s3::config::timeout::TimeoutConfig;
use aws_sdk_s3::config::{
    BehaviorVersion, Credentials, Region, RequestChecksumCalculation, ResponseChecksumValidation,
    SharedCredentialsProvider, SharedHttpClient, StalledStreamProtectionConfig,
};
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart, Delete, ObjectIdentifier};
use aws_sdk_s3::Client;
use aws_smithy_http_client::tls::{rustls_provider::CryptoMode, Provider, TlsContext, TrustStore};
use rustls::pki_types::{pem::PemObject, CertificateDer};
use std::fs::File;
use std::future::Future;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage::{
    check_write, ErrorKind, PackId, PackLimits, Packs, PartWriter, Result, RootKey, Roots,
    StoreError, Version, MAX_ROOT,
};
use tokio::runtime::Runtime;

/// The limits of S3, and a bound for the memory of one call.
const LIMITS: PackLimits = PackLimits {
    max_write: 64 << 20,
    min_part: 5 << 20,
    max_parts: 10_000,
    durable_on_return: true,
};
/// The bytes of a mark. A root starts with it.
const MARK: usize = 24;
/// The name of the mark of a pack in its metadata.
const MARK_KEY: &str = "slicefs-mark";
/// No request takes longer.
const CALL_LIMIT: Duration = Duration::from_secs(120);
/// The tries of one call, and the first wait between them.
const TRIES: u32 = 4;
const WAIT: Duration = Duration::from_millis(20);

/// How to log in.
#[derive(Clone)]
pub enum Login {
    /// The standard chain of AWS.
    Chain,
    /// These keys.
    Keys {
        access_key: String,
        secret_key: String,
    },
}

/// Where the store is and how to log in.
#[derive(Clone)]
pub struct S3Config {
    /// The URL of the server. `None`: the variable AWS_ENDPOINT_URL_S3 or
    /// AWS_ENDPOINT_URL, the profile, or AWS itself.
    pub endpoint: Option<String>,
    /// `None`: from the variables or the profile.
    pub region: Option<String>,
    pub bucket: String,
    /// Plain names with `/` between them. Each store has its own.
    pub prefix: String,
    pub login: Login,
    /// The bucket is in the path of the URL, not in the name of the host.
    pub path_style: bool,
    /// Plain HTTP also to other hosts. Then anybody on the way can read and
    /// change the data.
    pub allow_http: bool,
    /// A file of certificates to trust, beside those of the system.
    pub ca_file: Option<PathBuf>,
    /// The items of one page of a list and of one removal, 1 to 1000.
    pub page: u16,
}

/// The packs and the roots of one store.
pub struct S3Store {
    rt: Runtime,
    /// The runtime that the waits between tries run on. `None`: `rt`.
    timer: Option<Arc<Runtime>>,
    client: Client,
    bucket: String,
    prefix: String,
    page: u16,
    /// Random bytes of this handle, for the marks.
    nonce: [u8; 16],
    marks: AtomicU64,
}

/// HTTP and TLS: one client for the store and for the login chain, and if it
/// has TLS. A machine with no certificates can still use plain HTTP.
fn http_client(ca_file: Option<&std::path::Path>) -> Result<(SharedHttpClient, bool)> {
    let op = "s3.connect";
    // The SDK panics with a wrong certificate and with none, so they are
    // looked at here.
    let (mut good, mut pem) = system_certs();
    if let Some(path) = ca_file {
        let text = std::fs::read(path).map_err(io(op))?;
        let bad = || StoreError::unsupported(op, "the file has a wrong certificate, or none");
        let mut any = false;
        for der in CertificateDer::pem_slice_iter(&text) {
            let der = der.map_err(|_| bad())?;
            good.add(der.clone()).map_err(|_| bad())?;
            pem.push_str(&to_pem(&der));
            any = true;
        }
        if !any {
            return Err(bad());
        }
    }
    let builder = aws_smithy_http_client::Builder::new();
    if good.is_empty() {
        return Ok((builder.build_http(), false));
    }
    let trust = TrustStore::empty().with_pem_certificate(pem);
    let tls = TlsContext::builder().with_trust_store(trust).build();
    let tls = tls.map_err(|e| StoreError::with(ErrorKind::Io, op, e))?;
    let builder = builder.tls_provider(Provider::rustls(CryptoMode::Ring));
    Ok((builder.tls_context(tls).build_https(), true))
}

/// The certificates of the system. To load them can take a second, so they are
/// kept, but only when there are some.
fn system_certs() -> (rustls::RootCertStore, String) {
    static KEPT: Mutex<Option<(rustls::RootCertStore, String)>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(all) = &*kept {
        return all.clone();
    }
    let mut all = (rustls::RootCertStore::empty(), String::new());
    for der in rustls_native_certs::load_native_certs().certs {
        if all.0.add(der.clone()).is_ok() {
            all.1.push_str(&to_pem(&der));
        }
    }
    if !all.0.is_empty() {
        *kept = Some(all.clone());
    }
    all
}

/// The text form of a certificate.
fn to_pem(der: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in der.chunks(48) {
        for three in line.chunks(3) {
            let n = three.iter().fold(0u32, |n, b| n << 8 | u32::from(*b));
            let n = n << (8 * (3 - three.len()));
            for i in 0..4 {
                out.push(match i <= three.len() {
                    true => CHARS[(n >> (18 - 6 * i)) as usize & 63] as char,
                    false => '=',
                });
            }
        }
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// Plain HTTP only to this host, or when the caller asks for it.
fn check_url(op: &'static str, url: &str, allow_http: bool) -> Result<()> {
    let rest = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(_), _) => return Ok(()),
        (_, Some(rest)) => rest,
        _ => return Err(StoreError::unsupported(op, "the endpoint is not a URL")),
    };
    let host = rest.split('/').next().unwrap_or("");
    let local = ["127.0.0.1", "localhost", "[::1]"].iter().any(|l| {
        host.strip_prefix(l)
            .is_some_and(|p| p.is_empty() || p.starts_with(':'))
    });
    match local || allow_http {
        true => Ok(()),
        false => Err(StoreError::unsupported(
            op,
            "plain HTTP to another host must be allowed",
        )),
    }
}

/// What a look at an object found.
enum Found<T> {
    /// The write of this call.
    Mine(T),
    /// Nothing that says that this call cannot work.
    Free,
    /// The write of another call.
    Other,
}

/// The first byte and the length of the object, from `bytes 5-9/20`.
fn span(range: &str) -> Option<(u64, u64)> {
    let (part, len) = range.strip_prefix("bytes ")?.split_once('/')?;
    let (first, _) = part.split_once('-')?;
    Some((first.parse().ok()?, len.parse().ok()?))
}

fn io(op: &'static str) -> impl Fn(std::io::Error) -> StoreError {
    move |e| StoreError::with(ErrorKind::Io, op, e)
}

/// Waits on a tokio clock before the next try: the one of the timer runtime,
/// or else the one of the runtime of the store. The wait grows by 4 times with
/// each try.
fn pause(s: &S3Store, tried: u32) {
    let wait = WAIT * 4u32.pow(tried);
    let rt = s.timer.as_deref().unwrap_or(&s.rt);
    rt.block_on(async { tokio::time::sleep(wait).await });
}

/// Makes a call again while that does no harm.
fn again<T>(
    s: &S3Store,
    mut f: impl FnMut() -> std::result::Result<T, Failed>,
) -> std::result::Result<T, Failed> {
    for tried in 0..TRIES - 1 {
        match f() {
            Err(e) if matches!(e.why, Why::Unknown { .. } | Why::Busy | Why::Conflict) => {}
            r => return r,
        }
        pause(s, tried);
    }
    f()
}

/// Makes a write that works one time at most, and finds out what happened.
/// `taken` is the kind of the error when another write was first.
fn settle<T>(
    s: &S3Store,
    op: &'static str,
    taken: ErrorKind,
    send: impl Fn() -> std::result::Result<T, Failed>,
    look: impl Fn() -> Result<Found<T>>,
) -> Result<T> {
    let mut unsure = false;
    for tried in 0..TRIES {
        let e = match send() {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        unsure |= matches!(e.why, Why::Unknown { .. });
        let error = |kind| match unsure {
            true => StoreError::with(ErrorKind::Ambiguous, op, e.text.clone()),
            false => StoreError::with(kind, op, e.text.clone()),
        };
        match e.why {
            Why::Fatal(k) => return Err(error(k)),
            Why::Busy => {}
            _ => match look() {
                // Nobody can tell.
                Err(l) => return Err(StoreError::with(ErrorKind::Ambiguous, op, l)),
                Ok(Found::Mine(v)) => return Ok(v),
                // A root that this call wrote can be written over by now. A
                // pack cannot.
                Ok(Found::Other) if taken == ErrorKind::CasConflict => return Err(error(taken)),
                Ok(Found::Other) => return Err(StoreError::with(taken, op, e.text)),
                Ok(Found::Free) if e.why == Why::NoUpload => {
                    return Err(error(ErrorKind::NotFound))
                }
                Ok(Found::Free) => {}
            },
        }
        pause(s, tried);
    }
    let kind = match unsure {
        true => ErrorKind::Ambiguous,
        false => ErrorKind::Transient,
    };
    Err(StoreError::with(kind, op, "too many tries"))
}

impl S3Store {
    /// Makes a handle. It sends nothing to the store. The login chain can ask
    /// its own servers.
    pub fn connect(c: S3Config) -> Result<S3Store> {
        S3Store::connect_in(c, None)
    }

    /// Like `connect`, but the waits between tries run on the tokio clock of
    /// this runtime. A test gives a `current_thread` runtime with paused time
    /// and moves the clock with no real wait. The calls to the server stay on
    /// the runtime of the store, in real time.
    pub fn connect_with_timer(c: S3Config, timer: Arc<Runtime>) -> Result<S3Store> {
        S3Store::connect_in(c, Some(timer))
    }

    fn connect_in(c: S3Config, timer: Option<Arc<Runtime>>) -> Result<S3Store> {
        let op = "s3.connect";
        let good = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        let part = |p: &str| !p.is_empty() && !p.starts_with('.') && p.chars().all(good);
        if !c.prefix.split('/').all(part) {
            return Err(StoreError::unsupported(
                op,
                "the prefix is not plain names with / between them",
            ));
        }
        if !(1..=1000).contains(&c.page) {
            return Err(StoreError::unsupported(op, "the page is not 1 to 1000"));
        }
        let mut nonce = [0; 16];
        File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut nonce))
            .map_err(io(op))?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(io(op))?;
        let (http, tls) = http_client(c.ca_file.as_deref())?;
        let var = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
        let mut region = c.region.map(Region::new);
        let mut endpoint = c.endpoint;
        let mut config = aws_sdk_s3::Config::builder();
        match c.login {
            Login::Keys {
                access_key,
                secret_key,
            } => {
                let keys = Credentials::new(access_key, secret_key, None, None, "slicefs");
                config.set_credentials_provider(Some(SharedCredentialsProvider::new(keys)));
            }
            Login::Chain => {
                let mut chain = aws_config::defaults(BehaviorVersion::latest())
                    .http_client(http.clone())
                    .retry_config(RetryConfig::standard());
                if let Some(r) = &region {
                    chain = chain.region(r.clone());
                }
                let found = rt.block_on(chain.load());
                region = region.or_else(|| found.region().cloned());
                endpoint = endpoint
                    .or_else(|| var("AWS_ENDPOINT_URL_S3"))
                    .or_else(|| found.endpoint_url().map(str::to_string));
                config.set_credentials_provider(found.credentials_provider());
            }
        }
        if !tls && !endpoint.as_ref().is_some_and(|u| u.starts_with("http://")) {
            return Err(StoreError::unsupported(
                op,
                "this machine has no certificates to trust; give a file of them",
            ));
        }
        if let Some(url) = &endpoint {
            check_url(op, url, c.allow_http)?;
            config = config.endpoint_url(url);
            // A server that is not AWS takes each region.
            region = region.or_else(|| Some(Region::new("us-east-1")));
        }
        let Some(region) = region else {
            return Err(StoreError::unsupported(
                op,
                "no region: set AWS_REGION or give one",
            ));
        };
        let config = config
            .behavior_version(BehaviorVersion::latest())
            .region(region)
            .force_path_style(c.path_style)
            .http_client(http)
            .retry_config(RetryConfig::disabled())
            .timeout_config(
                TimeoutConfig::builder()
                    .connect_timeout(Duration::from_secs(5))
                    .operation_timeout(CALL_LIMIT)
                    .build(),
            )
            .stalled_stream_protection(StalledStreamProtectionConfig::disabled())
            .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
            .response_checksum_validation(ResponseChecksumValidation::WhenRequired)
            .build();
        Ok(S3Store {
            rt,
            timer,
            client: Client::from_conf(config),
            bucket: c.bucket,
            prefix: c.prefix,
            page: c.page,
            nonce,
            marks: AtomicU64::new(0),
        })
    }

    /// Makes the bucket. One that is there and ours is no error.
    pub fn create_bucket(&self) -> Result<()> {
        let sent = self
            .rt
            .block_on(self.client.create_bucket().bucket(&self.bucket).send());
        match sent {
            Err(e)
                if e.as_service_error()
                    .is_some_and(|e| e.is_bucket_already_owned_by_you()) =>
            {
                Ok(())
            }
            r => r
                .map(drop)
                .map_err(|e| failed(e).of_change("create_bucket")),
        }
    }

    fn mark(&self) -> [u8; MARK] {
        let mut m = [0; MARK];
        m[..16].copy_from_slice(&self.nonce);
        let n = self.marks.fetch_add(1, Ordering::Relaxed);
        m[16..].copy_from_slice(&n.to_le_bytes());
        m
    }

    fn mark_text(&self) -> String {
        self.mark().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn packs(&self) -> String {
        format!("{}/pack/", self.prefix)
    }

    fn pack(&self, id: PackId) -> String {
        format!("{}/pack/{}", self.prefix, id.name())
    }

    /// The pack of a key.
    fn parse(&self, key: Option<&str>) -> Option<PackId> {
        PackId::parse(key?.strip_prefix(&self.packs())?)
    }

    /// Runs a request that reads. The limit also holds for the body.
    fn read_it<T>(
        &self,
        read: impl Future<Output = std::result::Result<T, Failed>>,
    ) -> std::result::Result<T, Failed> {
        let late = Failed {
            why: Why::Unknown { timed_out: true },
            text: "the body takes too long".into(),
        };
        self.rt
            .block_on(async { tokio::time::timeout(CALL_LIMIT, read).await })
            .unwrap_or(Err(late))
    }

    /// Looks for a pack, and if it has the mark.
    fn look_pack(&self, op: &'static str, key: &str, mark: &str) -> Result<Found<()>> {
        let head = || {
            let head = self.client.head_object().bucket(&self.bucket).key(key);
            self.rt.block_on(head.send()).map_err(failed)
        };
        match again(self, head) {
            Err(e) if e.why == Why::Missing => Ok(Found::Free),
            Err(e) => Err(e.of_read(op)),
            Ok(o) => match o.metadata().and_then(|m| m.get(MARK_KEY)) {
                Some(m) if m == mark => Ok(Found::Mine(())),
                _ => Ok(Found::Other),
            },
        }
    }

    /// The stored bytes of a root, with the mark.
    fn get_root(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        let op = "get";
        let get = || {
            self.read_it(async {
                let get = self.client.get_object().bucket(&self.bucket).key(key);
                let mut out = get.send().await.map_err(failed)?;
                let mut v = Vec::new();
                while let Some(piece) = out.body.next().await {
                    let piece = piece.map_err(|e| Failed::strange(&e.to_string()))?;
                    // One byte more is enough to see that it is too long.
                    let room = (MARK + MAX_ROOT + 1).saturating_sub(v.len());
                    v.extend_from_slice(&piece[..piece.len().min(room)]);
                }
                match out.e_tag {
                    Some(t) => Ok((v, Version(t.into_bytes()))),
                    None => Err(Failed::strange("no ETag")),
                }
            })
        };
        match again(self, get) {
            Err(e) if e.why == Why::Missing => Ok(None),
            Err(e) => Err(e.of_read(op)),
            Ok((v, _)) if v.len() < MARK || v.len() > MARK + MAX_ROOT => {
                Err(StoreError::with(ErrorKind::Corrupt, op, "a wrong length"))
            }
            Ok(got) => Ok(Some(got)),
        }
    }

    /// The value of a root, with no mark.
    fn get_value(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        Ok(self.get_root(key)?.map(|(mut v, version)| {
            v.drain(..MARK);
            (v, version)
        }))
    }

    fn read_object(&self, op: &'static str, key: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        // S3 has no empty range.
        let Some(more) = (buf.len() as u64).checked_sub(1) else {
            return match self.look_pack(op, key, "")? {
                Found::Free => Err(StoreError::new(ErrorKind::NotFound, op)),
                _ => Ok(0),
            };
        };
        let range = format!("bytes={off}-{}", off.saturating_add(more));
        let mut get = || {
            self.read_it(async {
                let get = self.client.get_object().bucket(&self.bucket);
                let mut out = get.key(key).range(&range).send().await.map_err(failed)?;
                let mut n = 0;
                while let Some(piece) = out.body.next().await {
                    let piece = piece.map_err(|e| Failed::strange(&e.to_string()))?;
                    let Some(to) = buf.get_mut(n..n + piece.len()) else {
                        return Err(Failed::strange("more bytes than the range"));
                    };
                    to.copy_from_slice(&piece);
                    n += piece.len();
                }
                // A server that ignored the range or cut the body is no
                // reason to give wrong bytes.
                match out.content_range().and_then(span) {
                    Some((first, len))
                        if first == off && (n == buf.len() || off + n as u64 == len) =>
                    {
                        Ok(n)
                    }
                    _ => Err(Failed::strange("not the range of the request")),
                }
            })
        };
        match again(self, &mut get) {
            Err(e) if e.why == Why::Range => Ok(0),
            r => r.map_err(|e| e.of_read(op)),
        }
    }

    fn swap_value(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        let op = "swap";
        // A version that is no text is not of this backend.
        let tag = match expected.map(|v| String::from_utf8(v.0.clone())) {
            None => None,
            Some(Ok(tag)) => Some(tag),
            Some(Err(_)) => return Err(StoreError::new(ErrorKind::CasConflict, op)),
        };
        // An ETag comes from the bytes. The mark makes it new for each write.
        let mark = self.mark();
        let value = [&mark[..], new].concat();
        let send = || {
            let put = self.client.put_object().bucket(&self.bucket).key(key);
            let put = match &tag {
                None => put.if_none_match("*"),
                Some(tag) => put.if_match(tag),
            };
            let sent = self.rt.block_on(put.body(body(&value)).send());
            let tag = sent.map_err(failed)?.e_tag;
            let tag = tag.ok_or_else(|| Failed::strange("no ETag"))?;
            Ok(Version(tag.into_bytes()))
        };
        let look = || {
            Ok(match self.get_root(key)? {
                Some((v, version)) if v.starts_with(&mark) => Found::Mine(version),
                now if now.as_ref().map(|(_, v)| v) == expected => Found::Free,
                _ => Found::Other,
            })
        };
        settle(self, op, ErrorKind::CasConflict, send, look)
    }

    fn root(&self, key: RootKey) -> String {
        format!("{}/root/{}", self.prefix, key.name())
    }
}

/// The body of a request: the one copy of the bytes.
fn body(data: &[u8]) -> ByteStream {
    data.to_vec().into()
}

/// The mark and the upload of a writer.
fn upload(w: &PartWriter) -> (&str, &str) {
    w.upload.split_once(':').expect("an upload of this backend")
}

impl Packs for S3Store {
    fn limits(&self) -> PackLimits {
        LIMITS
    }

    fn write(&self, id: PackId, data: &[u8]) -> Result<()> {
        let op = "write";
        check_write(&LIMITS, id, data)?;
        let (key, mark) = (self.pack(id), self.mark_text());
        let send = || {
            let put = self.client.put_object().bucket(&self.bucket).key(&key);
            let put = put.if_none_match("*").metadata(MARK_KEY, &mark);
            let sent = self.rt.block_on(put.body(body(data)).send());
            sent.map(drop).map_err(failed)
        };
        let look = || self.look_pack(op, &key, &mark);
        settle(self, op, ErrorKind::AlreadyExists, send, look)
    }

    /// A lost answer, or a killed process, leaves an upload. The lifecycle rule
    /// of the bucket removes it, see `docs/design/storage-backends.md`.
    fn begin(&self, id: PackId) -> Result<PartWriter> {
        let op = "begin";
        let mut w = PartWriter::start(id, String::new())?;
        let mark = self.mark_text();
        let begin = || {
            let begin = self.client.create_multipart_upload();
            let begin = begin.bucket(&self.bucket).key(self.pack(id));
            let sent = self.rt.block_on(begin.metadata(MARK_KEY, &mark).send());
            let id = sent.map_err(failed)?.upload_id;
            id.ok_or_else(|| Failed::strange("no upload"))
        };
        let id = again(self, begin).map_err(|e| e.of_change(op))?;
        w.upload = format!("{mark}:{id}");
        Ok(w)
    }

    fn part(&self, w: &mut PartWriter, data: &[u8]) -> Result<()> {
        let number = w.next(&LIMITS, data.len())?;
        let part = || {
            let part = self.client.upload_part().bucket(&self.bucket);
            let part = part.key(self.pack(w.id)).upload_id(upload(w).1);
            let part = part.part_number(number as i32).body(body(data));
            let tag = self.rt.block_on(part.send()).map_err(failed)?.e_tag;
            tag.ok_or_else(|| Failed::strange("no ETag"))
        };
        let tag = again(self, part).map_err(|e| e.of_change("part"))?;
        w.stored(tag, data.len());
        Ok(())
    }

    fn finish(&self, w: &PartWriter) -> Result<()> {
        let op = "finish";
        w.check_finish()?;
        let (key, (mark, id)) = (self.pack(w.id), upload(w));
        let parts = w.tags.iter().zip(1..).map(|(tag, n)| {
            let part = CompletedPart::builder().part_number(n);
            part.e_tag(tag).build()
        });
        let parts = CompletedMultipartUpload::builder()
            .set_parts(Some(parts.collect()))
            .build();
        let send = || {
            let end = self.client.complete_multipart_upload();
            let end = end.bucket(&self.bucket).key(&key).upload_id(id);
            let end = end.if_none_match("*").multipart_upload(parts.clone());
            self.rt.block_on(end.send()).map(drop).map_err(failed)
        };
        let look = || self.look_pack(op, &key, mark);
        settle(self, op, ErrorKind::AlreadyExists, send, look)
    }

    fn abort(&self, w: &PartWriter) -> Result<()> {
        let abort = || {
            let abort = self.client.abort_multipart_upload();
            let abort = abort.bucket(&self.bucket).key(self.pack(w.id));
            let sent = self.rt.block_on(abort.upload_id(upload(w).1).send());
            sent.map(drop).map_err(failed)
        };
        match again(self, abort) {
            Err(e) if e.why == Why::NoUpload => Ok(()),
            r => r.map_err(|e| e.of_change("abort")),
        }
    }

    fn read(&self, id: PackId, off: u64, buf: &mut [u8]) -> Result<usize> {
        self.read_object("read", &self.pack(id), off, buf)
    }

    fn remove(&self, ids: &[PackId]) -> Result<()> {
        let op = "remove";
        for ids in ids.chunks(self.page.into()) {
            let mut list = Delete::builder().quiet(true);
            for id in ids {
                let o = ObjectIdentifier::builder().key(self.pack(*id)).build();
                list = list.objects(o.expect("it has a key"));
            }
            let list = list.build().expect("it has an object");
            let delete = || {
                let delete = self.client.delete_objects().bucket(&self.bucket);
                let sent = self.rt.block_on(delete.delete(list.clone()).send());
                let out = sent.map_err(failed)?;
                match out.errors().iter().find(|e| e.code() != Some("NoSuchKey")) {
                    None => Ok(()),
                    Some(e) => Err(Failed::strange(&format!("{e:?}"))),
                }
            };
            again(self, delete).map_err(|e| e.of_change(op))?;
        }
        Ok(())
    }

    fn each(&self, f: &mut dyn FnMut(PackId, u64) -> Result<()>) -> Result<()> {
        let op = "each";
        let mut after: Option<String> = None;
        loop {
            let start = after.take();
            let list = || {
                let list = self.client.list_objects_v2().bucket(&self.bucket);
                let list = list.prefix(self.packs()).max_keys(self.page.into());
                let list = list.set_start_after(start.clone());
                self.rt.block_on(list.send()).map_err(failed)
            };
            let out = again(self, list).map_err(|e| e.of_read(op))?;
            for o in out.contents() {
                after = o.key().map(str::to_string);
                if let (Some(id), Some(len)) = (self.parse(o.key()), o.size()) {
                    f(id, len as u64)?;
                }
            }
            if out.is_truncated() != Some(true) {
                return Ok(());
            }
            if after.is_none() {
                return Err(Failed::strange("an empty page that goes on").of_read(op));
            }
        }
    }

    /// Does nothing: a pack is durable when its call returns.
    fn barrier(&self) -> Result<()> {
        Ok(())
    }
}

impl Roots for S3Store {
    fn get(&self, key: RootKey) -> Result<Option<(Vec<u8>, Version)>> {
        self.get_value(&self.root(key))
    }

    fn swap(&self, key: RootKey, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        if new.len() > MAX_ROOT {
            return Err(StoreError::unsupported("swap", "the value is too long"));
        }
        self.swap_value(&self.root(key), expected, new)
    }

    /// Does nothing: a root is durable when its call returns.
    fn barrier(&self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificates_as_text() {
        for len in [0usize, 1, 2, 3, 47, 48, 49, 500] {
            let der: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
            let text = to_pem(&der);
            let back = CertificateDer::pem_slice_iter(text.as_bytes());
            let back: Vec<_> = back.map(|c| c.unwrap().to_vec()).collect();
            assert_eq!(back, [der]);
        }
    }

    #[test]
    fn ranges() {
        assert_eq!(span("bytes 5-9/20"), Some((5, 20)));
        for wrong in ["", "bytes", "bytes 5-9", "5-9/20", "bytes */20"] {
            assert_eq!(span(wrong), None, "{wrong}");
        }
    }
}
