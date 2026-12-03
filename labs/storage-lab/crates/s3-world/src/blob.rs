//! The blobs. Each call is one request. Only a delete of more than 1000 names
//! is more than one, and a delete of no name is none.

use crate::error::{Answer, Call, answer, failed, strange};
use crate::{MAX_CALL, S3World};
use aws_sdk_s3::primitives::{ByteStream, ByteStreamError};
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart, Delete, ObjectIdentifier};
use lab_facade::{
    BlobLimits, BlobSpace, ErrorKind, Page, PutCond, Result, StoreError, UploadId, Version, names,
};
use std::future::Future;
use std::time::Duration;

const PAGE: usize = 1000;
const MIN_PART: u64 = 5 << 20;
const MAX_PARTS: u32 = 10_000;
/// The S3 limit of a part that is a copy.
const MAX_COPY: u64 = 5 << 30;
/// The longest time of a read. The client has its own limit, but that limit
/// does not hold for the body of a reply.
const READ_LIMIT: Duration = Duration::from_secs(120);

fn no(op: &'static str, why: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Unsupported, op, why)
}

/// Ends a read that takes too long.
pub(crate) async fn in_time<T>(
    op: &'static str,
    read: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(READ_LIMIT, read)
        .await
        .unwrap_or_else(|e| Err(StoreError::with(ErrorKind::TimedOut, op, e)))
}

/// The error of the body of a reply.
pub(crate) fn cut(op: &'static str) -> impl Fn(ByteStreamError) -> StoreError {
    move |e| StoreError::with(ErrorKind::Transient, op, e)
}

/// The version that a reply names.
pub(crate) fn version(op: &'static str, call: Call, etag: Option<&str>) -> Result<Version> {
    match etag {
        Some(t) => Ok(Version(t.as_bytes().to_vec())),
        None => Err(strange(op, call, "the reply has no ETag")),
    }
}

/// The ETag of a version. A version that is no text is not of this world, so
/// it cannot be the current one.
pub(crate) fn etag(op: &'static str, v: &Version) -> Result<String> {
    String::from_utf8(v.0.clone()).map_err(|_| StoreError::new(ErrorKind::CasConflict, op))
}

/// The upload and the key of the caller. No key has a line end.
fn upload(op: &'static str, u: &UploadId) -> Result<(String, String)> {
    u.0.split_once('\n')
        .map(|(id, key)| (id.to_string(), key.to_string()))
        .ok_or(StoreError::new(ErrorKind::NotFound, op))
}

fn upload_id(id: &str, key: &str) -> UploadId {
    UploadId(format!("{id}\n{key}"))
}

fn check_number(op: &'static str, number: u32) -> Result<()> {
    if (1..=MAX_PARTS).contains(&number) {
        Ok(())
    } else {
        Err(no(op, "the part number is not in the limits"))
    }
}

/// The body of a request. It is a copy, so it has a limit.
fn body(op: &'static str, data: &[u8]) -> Result<ByteStream> {
    if data.len() as u64 > MAX_CALL {
        return Err(no(op, "too many bytes for one call; use an upload"));
    }
    Ok(data.to_vec().into())
}

fn call_of(cond: PutCond<'_>) -> Call {
    match cond {
        PutCond::Always => Call::Change,
        PutCond::IfAbsent => Call::Create,
        PutCond::IfMatch(_) => Call::Swap,
    }
}

/// The text of a token that a page gave.
fn token(op: &'static str, after: &[u8]) -> Result<String> {
    String::from_utf8(after.to_vec()).map_err(|_| no(op, "not a token"))
}

/// The request cannot be made, so nothing was sent.
fn no_request(op: &'static str, e: impl std::error::Error + Send + Sync + 'static) -> StoreError {
    StoreError::with(ErrorKind::Io, op, e)
}

/// The first byte and the length of the blob, from `bytes 5-9/20`.
fn span(range: &str) -> Option<(u64, u64)> {
    let (part, len) = range.strip_prefix("bytes ")?.split_once('/')?;
    let (first, _) = part.split_once('-')?;
    Some((first.parse().ok()?, len.parse().ok()?))
}

/// The form of a name in a URL. The server decodes a copy source.
fn url_form(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"/._-".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl BlobSpace for S3World {
    fn limits(&self) -> BlobLimits {
        BlobLimits {
            max_put_bytes: MAX_CALL,
            min_part_bytes: MIN_PART,
            max_parts: MAX_PARTS,
            list_page: PAGE,
        }
    }

    fn put(&self, key: &str, data: &[u8], cond: PutCond<'_>) -> Result<Version> {
        let op = "put";
        let key = self.keys.blob(op, key)?;
        let put = self.lane.client().put_object();
        let put = match cond {
            PutCond::Always => put,
            PutCond::IfAbsent => put.if_none_match("*"),
            PutCond::IfMatch(v) => put.if_match(etag(op, v)?),
        };
        let put = put.bucket(self.lane.bucket()).key(key);
        let put = put.body(body(op, data)?);
        self.request(match cond {
            PutCond::Always => names::REQ_PUT,
            _ => names::REQ_CAS,
        });
        let call = call_of(cond);
        let out = self.lane.block_on(put.send()).map_err(failed(op, call))?;
        self.count_written(data.len());
        version(op, call, out.e_tag())
    }

    fn head(&self, key: &str) -> Result<Option<(u64, Version)>> {
        let op = "head";
        let key = self.keys.blob(op, key)?;
        let head = self.lane.client().head_object();
        let head = head.bucket(self.lane.bucket()).key(key);
        self.request(names::REQ_HEAD);
        let sent = self.lane.block_on(head.send());
        let out = match sent.map_err(failed(op, Call::Read)) {
            Err(e) if e.kind == ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let len = out
            .content_length()
            .ok_or_else(|| strange(op, Call::Read, "the reply has no length"))?;
        Ok(Some((len as u64, version(op, Call::Read, out.e_tag())?)))
    }

    fn get_range(&self, key: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "get_range";
        let full = self.keys.blob(op, key)?;
        // S3 has no empty range.
        let Some(more) = (buf.len() as u64).checked_sub(1) else {
            return match self.head(key)? {
                Some(_) => Ok(0),
                None => Err(StoreError::new(ErrorKind::NotFound, op)),
            };
        };
        let last = off
            .checked_add(more)
            .ok_or_else(|| no(op, "the range is too large"))?;
        let get = self.lane.client().get_object();
        let get = get.bucket(self.lane.bucket()).key(full);
        let get = get.range(format!("bytes={off}-{last}"));
        self.request(names::REQ_GET);
        let n = self.lane.block_on(in_time(op, async {
            let mut out = match get.send().await {
                // The range starts at the end or after it.
                Err(e) if matches!(answer(&e), Answer::Status(416, _)) => return Ok(0),
                other => other.map_err(failed(op, Call::Read))?,
            };
            let mut n = 0;
            while let Some(piece) = out.body.try_next().await.map_err(cut(op))? {
                let Some(to) = buf.get_mut(n..n + piece.len()) else {
                    return Err(strange(op, Call::Read, "the server sent too many bytes"));
                };
                to.copy_from_slice(&piece);
                n += piece.len();
            }
            let (first, len) = match out.content_range() {
                // An empty blob has no range to name.
                None if n == 0 && off == 0 => (0, 0),
                None => return Err(strange(op, Call::Read, "the server ignored the range")),
                Some(r) => span(r).ok_or_else(|| strange(op, Call::Read, "a wrong range"))?,
            };
            if first != off || (n < buf.len() && off + n as u64 != len) {
                return Err(strange(op, Call::Read, "the server sent another range"));
            }
            Ok(n)
        }))?;
        self.count_read(n);
        Ok(n)
    }

    fn delete(&self, keys: &[&str]) -> Result<()> {
        let op = "delete";
        let full: Vec<String> = keys
            .iter()
            .map(|k| self.keys.blob(op, k))
            .collect::<Result<_>>()?;
        for (i, keys) in full.chunks(PAGE).enumerate() {
            let mut list = Delete::builder().quiet(true);
            for key in keys {
                let id = ObjectIdentifier::builder().key(key).build();
                list = list.objects(id.map_err(|e| no_request(op, e))?);
            }
            let list = list.build().map_err(|e| no_request(op, e))?;
            let delete = self.lane.client().delete_objects();
            let delete = delete.bucket(self.lane.bucket()).delete(list);
            self.request(names::REQ_DELETE);
            let sent = self.lane.block_on(delete.send());
            let done =
                sent.map_err(failed(op, Call::Change))
                    .and_then(|out| match out.errors().first() {
                        None => Ok(()),
                        // The other names can be gone.
                        Some(e) => {
                            Err(StoreError::with(ErrorKind::Ambiguous, op, format!("{e:?}")))
                        }
                    });
            done.map_err(|mut e| {
                if i > 0 {
                    // The names of an earlier request are gone.
                    e.kind = ErrorKind::Ambiguous;
                }
                e
            })?;
        }
        Ok(())
    }

    fn list(
        &self,
        prefix: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<(String, u64)>> {
        let op = "list";
        // The token is the last name of the page before.
        let after = match after {
            Some(t) => Some(self.keys.blob(op, &token(op, t)?)?),
            None => None,
        };
        let list = self.lane.client().list_objects_v2();
        let list = list
            .bucket(self.lane.bucket())
            .prefix(self.keys.blob_start(op, prefix)?)
            .set_start_after(after)
            .max_keys(limit.clamp(1, PAGE) as i32);
        self.request(names::REQ_LIST);
        let sent = self.lane.block_on(list.send());
        let out = sent.map_err(failed(op, Call::Read))?;
        let mut items = Vec::new();
        for o in out.contents() {
            match (o.key().and_then(|k| self.keys.strip(k)), o.size()) {
                (Some(key), Some(len)) => items.push((key.to_string(), len as u64)),
                _ => return Err(strange(op, Call::Read, "a list with a wrong item")),
            }
        }
        let next = match (out.is_truncated() == Some(true), items.last()) {
            (false, _) => None,
            (true, Some((key, _))) => Some(key.clone().into_bytes()),
            (true, None) => return Err(strange(op, Call::Read, "an empty page that goes on")),
        };
        Ok(Page { items, next })
    }

    fn upload_begin(&self, key: &str) -> Result<UploadId> {
        let op = "upload_begin";
        let begin = self.lane.client().create_multipart_upload();
        let begin = begin
            .bucket(self.lane.bucket())
            .key(self.keys.blob(op, key)?);
        self.request(names::REQ_UPLOAD);
        let sent = self.lane.block_on(begin.send());
        let out = sent.map_err(failed(op, Call::Change))?;
        match out.upload_id() {
            Some(id) => Ok(upload_id(id, key)),
            None => Err(strange(op, Call::Change, "the reply has no upload")),
        }
    }

    fn upload_part(&self, u: &UploadId, number: u32, data: &[u8]) -> Result<Version> {
        let op = "upload_part";
        check_number(op, number)?;
        let (id, key) = upload(op, u)?;
        let part = self.lane.client().upload_part();
        let part = part
            .bucket(self.lane.bucket())
            .key(self.keys.blob(op, &key)?)
            .upload_id(id)
            .part_number(number as i32)
            .body(body(op, data)?);
        self.request(names::REQ_UPLOAD);
        let sent = self.lane.block_on(part.send());
        let out = sent.map_err(failed(op, Call::Change))?;
        self.count_written(data.len());
        version(op, Call::Change, out.e_tag())
    }

    fn upload_copy_part(
        &self,
        u: &UploadId,
        number: u32,
        src: &str,
        off: u64,
        len: u64,
    ) -> Result<Version> {
        let op = "upload_copy_part";
        check_number(op, number)?;
        let last = match len.checked_sub(1).and_then(|n| off.checked_add(n)) {
            Some(last) if len <= MAX_COPY => last,
            _ => return Err(no(op, "the range is empty or too large")),
        };
        let (id, key) = upload(op, u)?;
        let src = format!("{}/{}", self.lane.bucket(), self.keys.blob(op, src)?);
        let copy = self.lane.client().upload_part_copy();
        let copy = copy
            .bucket(self.lane.bucket())
            .key(self.keys.blob(op, &key)?)
            .upload_id(id)
            .part_number(number as i32)
            .copy_source(url_form(&src))
            .copy_source_range(format!("bytes={off}-{last}"));
        self.request(names::REQ_UPLOAD);
        let sent = self.lane.block_on(copy.send());
        let out = sent.map_err(failed(op, Call::Change))?;
        let etag = out.copy_part_result().and_then(|r| r.e_tag());
        version(op, Call::Change, etag)
    }

    fn upload_complete(
        &self,
        u: &UploadId,
        parts: &[(u32, Version)],
        cond: PutCond<'_>,
    ) -> Result<Version> {
        let op = "upload_complete";
        if parts.is_empty() || !parts.is_sorted_by(|a, b| a.0 < b.0) {
            return Err(no(op, "there is no part, or the parts are not in order"));
        }
        let (id, key) = upload(op, u)?;
        let mut list = CompletedMultipartUpload::builder();
        for (number, v) in parts {
            check_number(op, *number)?;
            // A version that is no text is of no part.
            let etag = etag(op, v).map_err(|_| StoreError::new(ErrorKind::NotFound, op))?;
            let part = CompletedPart::builder().part_number(*number as i32);
            list = list.parts(part.e_tag(etag).build());
        }
        let complete = self.lane.client().complete_multipart_upload();
        let complete = match cond {
            PutCond::Always => complete,
            PutCond::IfAbsent => complete.if_none_match("*"),
            PutCond::IfMatch(v) => complete.if_match(etag(op, v)?),
        };
        let complete = complete
            .bucket(self.lane.bucket())
            .key(self.keys.blob(op, &key)?)
            .upload_id(id)
            .multipart_upload(list.build());
        self.request(names::REQ_UPLOAD);
        let call = call_of(cond);
        let sent = self.lane.block_on(complete.send());
        let out = sent.map_err(failed(op, call))?;
        version(op, call, out.e_tag())
    }

    fn upload_abort(&self, u: &UploadId) -> Result<()> {
        let op = "upload_abort";
        let (id, key) = upload(op, u)?;
        let abort = self.lane.client().abort_multipart_upload();
        let abort = abort
            .bucket(self.lane.bucket())
            .key(self.keys.blob(op, &key)?)
            .upload_id(id);
        self.request(names::REQ_UPLOAD);
        let sent = self.lane.block_on(abort.send());
        sent.map(|_| ()).map_err(failed(op, Call::Change))
    }

    fn uploads(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<(String, UploadId)>> {
        let op = "uploads";
        let uploads = self.lane.client().list_multipart_uploads();
        let uploads = uploads
            .bucket(self.lane.bucket())
            .prefix(self.keys.blob_start(op, "")?)
            .max_uploads(limit.clamp(1, PAGE) as i32);
        // The token is the last upload of the page before.
        let uploads = match after {
            None => uploads,
            Some(t) => {
                let u = UploadId(token(op, t)?);
                let (id, key) = upload(op, &u).map_err(|_| no(op, "not a token"))?;
                let key = self.keys.blob(op, &key)?;
                uploads.key_marker(key).upload_id_marker(id)
            }
        };
        self.request(names::REQ_UPLOAD);
        let sent = self.lane.block_on(uploads.send());
        let out = sent.map_err(failed(op, Call::Read))?;
        let mut items = Vec::new();
        for u in out.uploads() {
            match (u.key().and_then(|k| self.keys.strip(k)), u.upload_id()) {
                (Some(key), Some(id)) => items.push((key.to_string(), upload_id(id, key))),
                _ => return Err(strange(op, Call::Read, "a list with a wrong item")),
            }
        }
        let next = match (out.is_truncated() == Some(true), items.last()) {
            (false, _) => None,
            (true, Some((_, u))) => Some(u.0.clone().into_bytes()),
            (true, None) => return Err(strange(op, Call::Read, "an empty page that goes on")),
        };
        Ok(Page { items, next })
    }

    /// Does nothing: a blob is durable when its call returns.
    fn sync(&self) -> Result<()> {
        self.meter.add(names::SYNCS, 1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_and_a_copy_source_have_their_form() {
        assert_eq!(span("bytes 5-9/20"), Some((5, 20)));
        for wrong in ["", "bytes", "bytes 5-9", "5-9/20", "bytes */20"] {
            assert_eq!(span(wrong), None, "{wrong}");
        }
        assert_eq!(url_form("b/p/o-1._~ %é"), "b/p/o-1._%7E%20%25%C3%A9");
    }
}
