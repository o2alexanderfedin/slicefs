//! The reference S3 backend: packs and roots as objects.
//!
//! - The tokio runtime is private. Never call this from a tokio worker.
//! - The SDK does not retry. This crate does, because only it can tell if an
//!   earlier try worked.
//! - Each write carries a mark that no other write has. When an answer does
//!   not say what happened, this crate reads the object and looks for its mark.
//! - A pack or a root that a call wrote is durable when the call returns.
//! - A call holds one copy of its part in memory, and nothing larger.
//! - Only plain HTTP to this host is accepted: there is no TLS yet.

mod answer;

use answer::{failed, Failed, Why};
use aws_sdk_s3::config::retry::RetryConfig;
use aws_sdk_s3::config::timeout::TimeoutConfig;
use aws_sdk_s3::config::{
    BehaviorVersion, Credentials, Region, RequestChecksumCalculation, ResponseChecksumValidation,
    StalledStreamProtectionConfig,
};
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart, Delete, ObjectIdentifier};
use aws_sdk_s3::Client;
use std::fs::File;
use std::future::Future;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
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

/// Where the store is and how to log in.
#[derive(Clone)]
pub struct S3Config {
    /// `http://127.0.0.1:<port>` or `http://localhost:<port>`.
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    /// One plain name. Each store has its own.
    pub prefix: String,
    pub access_key: String,
    pub secret_key: String,
    /// The items of one page of a list and of one removal, 1 to 1000.
    pub page: u16,
}

/// The packs and the roots of one store.
pub struct S3Store {
    rt: Runtime,
    client: Client,
    bucket: String,
    prefix: String,
    page: u16,
    /// Random bytes of this handle, for the marks.
    nonce: [u8; 16],
    marks: AtomicU64,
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

fn pause(tried: u32) {
    std::thread::sleep(WAIT * 4u32.pow(tried));
}

/// Makes a call again while that does no harm.
fn again<T>(
    mut f: impl FnMut() -> std::result::Result<T, Failed>,
) -> std::result::Result<T, Failed> {
    for tried in 0..TRIES - 1 {
        match f() {
            Err(e) if matches!(e.why, Why::Unknown { .. } | Why::Busy | Why::Conflict) => {}
            r => return r,
        }
        pause(tried);
    }
    f()
}

/// Makes a write that works one time at most, and finds out what happened.
/// `taken` is the kind of the error when another write was first.
fn settle<T>(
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
        pause(tried);
    }
    let kind = match unsure {
        true => ErrorKind::Ambiguous,
        false => ErrorKind::Transient,
    };
    Err(StoreError::with(kind, op, "too many tries"))
}

impl S3Store {
    /// Makes a handle. It sends nothing.
    pub fn connect(c: S3Config) -> Result<S3Store> {
        let op = "s3.connect";
        let good = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        if c.prefix.is_empty() || c.prefix.starts_with('.') || !c.prefix.chars().all(good) {
            return Err(StoreError::unsupported(
                op,
                "the prefix is not a plain name",
            ));
        }
        let host = ["http://127.0.0.1:", "http://localhost:"];
        if !host.iter().any(|h| c.endpoint.starts_with(h)) {
            let why = "only plain HTTP to this host; there is no TLS yet";
            return Err(StoreError::unsupported(op, why));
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
        let config = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(c.region))
            .endpoint_url(c.endpoint)
            .force_path_style(true)
            .credentials_provider(Credentials::new(
                c.access_key,
                c.secret_key,
                None,
                None,
                "slicefs",
            ))
            .http_client(aws_smithy_http_client::Builder::new().build_http())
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
        match again(head) {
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
        match again(get) {
            Err(e) if e.why == Why::Missing => Ok(None),
            Err(e) => Err(e.of_read(op)),
            Ok((v, _)) if v.len() < MARK || v.len() > MARK + MAX_ROOT => {
                Err(StoreError::with(ErrorKind::Corrupt, op, "a wrong length"))
            }
            Ok(got) => Ok(Some(got)),
        }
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
        settle(op, ErrorKind::AlreadyExists, send, look)
    }

    /// A lost answer leaves an upload that the next `abort_below` drops.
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
        let id = again(begin).map_err(|e| e.of_change(op))?;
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
        let tag = again(part).map_err(|e| e.of_change("part"))?;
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
        settle(op, ErrorKind::AlreadyExists, send, look)
    }

    fn abort(&self, w: &PartWriter) -> Result<()> {
        self.abort_upload("abort", &self.pack(w.id), upload(w).1)
            .map(drop)
    }

    /// Lists until a whole list has no old upload. A page starts after a key,
    /// not after an upload: a server can refuse the name of an upload that is
    /// gone, and two uploads of one key can be on two pages.
    fn abort_below(&self, epoch: u64) -> Result<()> {
        let op = "abort_below";
        let mut after: Option<String> = None;
        let mut dropped = false;
        loop {
            let key = after.take();
            let list = || {
                let list = self.client.list_multipart_uploads();
                let list = list.bucket(&self.bucket).prefix(self.packs());
                let list = list.max_uploads(self.page.into());
                let list = list.set_key_marker(key.clone());
                self.rt.block_on(list.send()).map_err(failed)
            };
            let out = again(list).map_err(|e| e.of_read(op))?;
            for u in out.uploads() {
                let (Some(key), Some(id)) = (u.key(), u.upload_id()) else {
                    return Err(Failed::strange("an upload with no name").of_read(op));
                };
                after = Some(key.to_string());
                // A newer writer needs its own parts.
                if self.parse(u.key()).is_some_and(|p| p.epoch() < epoch) {
                    dropped |= self.abort_upload(op, key, id)?;
                }
            }
            if out.is_truncated() == Some(true) {
                if after.is_none() {
                    return Err(Failed::strange("an empty page that goes on").of_read(op));
                }
            } else if dropped {
                (after, dropped) = (None, false);
            } else {
                return Ok(());
            }
        }
    }

    fn read(&self, id: PackId, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "read";
        let key = self.pack(id);
        // S3 has no empty range.
        let Some(more) = (buf.len() as u64).checked_sub(1) else {
            return match self.look_pack(op, &key, "")? {
                Found::Free => Err(StoreError::new(ErrorKind::NotFound, op)),
                _ => Ok(0),
            };
        };
        let range = format!("bytes={off}-{}", off.saturating_add(more));
        let mut get = || {
            self.read_it(async {
                let get = self.client.get_object().bucket(&self.bucket);
                let mut out = get.key(&key).range(&range).send().await.map_err(failed)?;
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
        match again(&mut get) {
            Err(e) if e.why == Why::Range => Ok(0),
            r => r.map_err(|e| e.of_read(op)),
        }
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
            again(delete).map_err(|e| e.of_change(op))?;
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
            let out = again(list).map_err(|e| e.of_read(op))?;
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

impl S3Store {
    /// Drops an upload. False when it was gone, which is no error.
    fn abort_upload(&self, op: &'static str, key: &str, id: &str) -> Result<bool> {
        let abort = || {
            let abort = self.client.abort_multipart_upload();
            let abort = abort.bucket(&self.bucket).key(key).upload_id(id);
            self.rt.block_on(abort.send()).map_err(failed)
        };
        match again(abort) {
            Err(e) if e.why == Why::NoUpload => Ok(false),
            r => r.map(|_| true).map_err(|e| e.of_change(op)),
        }
    }
}

impl Roots for S3Store {
    fn get(&self, key: RootKey) -> Result<Option<(Vec<u8>, Version)>> {
        Ok(self.get_root(&self.root(key))?.map(|(mut v, version)| {
            v.drain(..MARK);
            (v, version)
        }))
    }

    fn swap(&self, key: RootKey, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        let op = "swap";
        if new.len() > MAX_ROOT {
            return Err(StoreError::unsupported(op, "the value is too long"));
        }
        // A version that is no text is not of this backend.
        let tag = match expected.map(|v| String::from_utf8(v.0.clone())) {
            None => None,
            Some(Ok(tag)) => Some(tag),
            Some(Err(_)) => return Err(StoreError::new(ErrorKind::CasConflict, op)),
        };
        let key = self.root(key);
        // An ETag comes from the bytes. The mark makes it new for each write.
        let mark = self.mark();
        let value = [&mark[..], new].concat();
        let send = || {
            let put = self.client.put_object().bucket(&self.bucket).key(&key);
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
            Ok(match self.get_root(&key)? {
                Some((v, version)) if v.starts_with(&mark) => Found::Mine(version),
                now if now.as_ref().map(|(_, v)| v) == expected => Found::Free,
                _ => Found::Other,
            })
        };
        settle(op, ErrorKind::CasConflict, send, look)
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
    fn ranges() {
        assert_eq!(span("bytes 5-9/20"), Some((5, 20)));
        for wrong in ["", "bytes", "bytes 5-9", "5-9/20", "bytes */20"] {
            assert_eq!(span(wrong), None, "{wrong}");
        }
    }
}
