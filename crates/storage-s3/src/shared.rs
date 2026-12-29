//! A shared store on S3: see `docs/design/storage-many-writers.md`.

use crate::answer::{failed, Failed, Why};
use crate::{again, body, pause, settle, Found, S3Store, LIMITS, MARK, MARK_KEY};
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart, Delete, ObjectIdentifier};
use bytes::Bytes;
use std::sync::Arc;
use storage::{
    check_key, check_pack, check_snap, check_value, read_snap, ErrorKind, Listed, PackKey,
    PackName, Result, SharedPacks, SnapName, Space, StoreError, Values, Version,
};

/// The bytes of the parts 1 to 1,000 of the upload of a snapshot object. An
/// object of at most these bytes goes up with one PUT.
const PART: u64 = 16 << 20;
/// The most parts of one upload on S3.
const MAX_PARTS: u32 = 10_000;
// At most four requests and 64 MiB of payload per parallel batch. Oversize
// parts retain the existing one-part-at-a-time path.
const MAX_WORKERS: usize = 4;
const MAX_BATCH_BYTES: u64 = 64 << 20;

pub(crate) fn multipart_workers() -> usize {
    std::env::var("SLICEFS_S3_MULTIPART_WORKERS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(4)
        .clamp(1, MAX_WORKERS)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Part {
    off: u64,
    size: u64,
    number: u32,
}

fn plan_batch(len: u64, off: &mut u64, number: &mut u32, workers: usize) -> Result<Vec<Part>> {
    let mut batch = Vec::new();
    let mut bytes = 0;
    while *off < len && batch.len() < workers {
        if *number > MAX_PARTS {
            return Err(StoreError::unsupported("snap_write", "too many parts"));
        }
        let size = (len - *off).min(part_size(*number));
        if !batch.is_empty() && bytes + size > MAX_BATCH_BYTES {
            break;
        }
        batch.push(Part { off: *off, size, number: *number });
        *off += size;
        *number += 1;
        bytes += size;
    }
    Ok(batch)
}

/// The bytes of part `n` (from 1) of the upload of a snapshot object: 16 MiB
/// for the parts 1 to 1,000, and two times more after each 1,000 parts. So
/// 10,000 parts hold more than 5 TiB, and an object of at most 5 TiB has no
/// part above 4 GiB (the S3 limit is 5 GiB).
fn part_size(n: u32) -> u64 {
    PART << ((n.max(1) - 1) / 1000)
}

impl S3Store {
    /// The prefix of all packs: `PREFIX/pack/`.
    fn shared_packs(&self) -> String {
        format!("{}/pack/", self.prefix)
    }

    /// `PREFIX/pack/<h2>/<hex>`.
    fn shared_pack(&self, name: PackName) -> String {
        format!("{}{}", self.shared_packs(), name.key.path())
    }

    /// The prefix of all snapshot objects: `PREFIX/snap/`.
    fn snaps(&self) -> String {
        format!("{}/snap/", self.prefix)
    }

    /// `PREFIX/snap/<h2>/<hex>`.
    fn snap(&self, name: SnapName) -> String {
        format!("{}{}", self.snaps(), name.key.path())
    }

    fn value(&self, space: Space, key: &str) -> String {
        format!("{}/{}/{key}", self.prefix, space.dir())
    }

    /// One page of keys and lengths after a key, and if there are more.
    fn page(
        &self,
        op: &'static str,
        prefix: &str,
        after: Option<&str>,
        max: i32,
    ) -> Result<(Vec<(String, u64)>, bool)> {
        let list = || {
            let list = self.client.list_objects_v2().bucket(&self.bucket);
            let list = list.prefix(prefix).max_keys(max);
            let list = list.set_start_after(after.map(str::to_string));
            self.rt.block_on(list.send()).map_err(failed)
        };
        let out = again(self, list).map_err(|e| e.of_read(op))?;
        let mut items = Vec::new();
        for o in out.contents() {
            match (o.key(), o.size()) {
                (Some(k), Some(n)) => items.push((k.to_string(), n as u64)),
                _ => return Err(Failed::strange("an object with no name").of_read(op)),
            }
        }
        let more = out.is_truncated() == Some(true);
        if more && items.is_empty() {
            return Err(Failed::strange("an empty page that goes on").of_read(op));
        }
        Ok((items, more))
    }

    fn delete(&self, op: &'static str, keys: &[String]) -> Result<()> {
        for keys in keys.chunks(self.page.into()) {
            let mut list = Delete::builder().quiet(true);
            for key in keys {
                let o = ObjectIdentifier::builder().key(key).build();
                list = list.objects(o.map_err(|e| StoreError::with(ErrorKind::Io, op, e))?);
            }
            let list = list.build();
            let list = list.map_err(|e| StoreError::with(ErrorKind::Io, op, e))?;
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
}

/// The bytes of a pack that the caller keeps in an `Arc`.
struct Shared(Arc<Vec<u8>>);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl S3Store {
    /// Sends a pack or a small snapshot object with one request, which is sent
    /// one time. When the answer does not say what happened, it looks for its
    /// own mark.
    fn put_once(&self, op: &'static str, key: &str, body: ByteStream) -> Result<()> {
        let mark = self.mark_text();
        let put = self.client.put_object().bucket(&self.bucket).key(key);
        let put = put.if_none_match("*").metadata(MARK_KEY, &mark);
        let Err(e) = self.rt.block_on(put.body(body).send()) else {
            return Ok(());
        };
        let e = failed(e);
        match e.why {
            Why::Fatal(k) => return Err(StoreError::with(k, op, e.text)),
            // The server did nothing.
            Why::Busy => return Err(StoreError::with(ErrorKind::Transient, op, e.text)),
            _ => {}
        }
        match self.look_pack(op, key, &mark) {
            Ok(Found::Mine(())) => Ok(()),
            Ok(Found::Other) => Err(StoreError::with(ErrorKind::AlreadyExists, op, e.text)),
            // It can come later.
            Ok(Found::Free) => Err(StoreError::with(ErrorKind::Ambiguous, op, e.text)),
            Err(l) => Err(StoreError::with(ErrorKind::Ambiguous, op, l)),
        }
    }
}

impl S3Store {
    /// Sends a snapshot object above one part as a multipart upload from its
    /// file, in bounded batches. On an error it aborts the upload (best
    /// effort; a lifecycle rule takes away an upload that stays).
    fn upload_snap(&self, key: &str, name: SnapName, from: &std::fs::File) -> Result<()> {
        let op = "snap_write";
        let mark = self.mark_text();
        let begin = || {
            let begin = self.client.create_multipart_upload().bucket(&self.bucket).key(key);
            let sent = self.rt.block_on(begin.metadata(MARK_KEY, &mark).send());
            let id = sent.map_err(failed)?.upload_id;
            id.ok_or_else(|| Failed::strange("no upload"))
        };
        // No upload makes an object before its complete.
        let id = again(self, begin).map_err(|e| e.of_read(op))?;
        let done = self.send_parts(key, &id, &mark, name, from);
        if done.is_err() {
            let abort = || {
                let abort = self.client.abort_multipart_upload().bucket(&self.bucket);
                let sent = self.rt.block_on(abort.key(key).upload_id(&id).send());
                sent.map(drop).map_err(failed)
            };
            // The error of the write stays the result.
            let _ = again(self, abort);
        }
        done
    }

    /// The parts and the complete of an upload. The complete has
    /// `If-None-Match: *`. When its answer does not say what happened, the
    /// writer looks for its own mark.
    fn send_parts(
        &self,
        key: &str,
        id: &str,
        mark: &str,
        name: SnapName,
        from: &std::fs::File,
    ) -> Result<()> {
        let op = "snap_write";
        let mut parts = Vec::new();
        let (mut off, mut n) = (0, 1);
        // Other uploads can continue serially without waiting. This bounds
        // the additional payload memory per handle, not just per upload.
        let permit = self.multipart_parallel.try_lock().ok();
        let workers = if permit.is_some() { self.multipart_workers } else { 1 };
        while off < name.len {
            let batch = plan_batch(name.len, &mut off, &mut n, workers)?;
            if batch.len() == 1 {
                parts.push(self.send_part(key, id, from, batch[0])?);
                continue;
            }
            // Join every started worker before returning any error, so abort
            // and complete cannot race an active UploadPart. In particular,
            // leave the completion list in part-number order, not wire order.
            let results = std::thread::scope(|scope| {
                let mut handles = Vec::new();
                let mut results = Vec::new();
                for part in batch {
                    match std::thread::Builder::new().spawn_scoped(scope, move || self.send_part(key, id, from, part)) {
                        Ok(worker) => handles.push(worker),
                        Err(e) => {
                            results.push(Err(StoreError::with(ErrorKind::Io, op, e)));
                            break;
                        }
                    }
                }
                results.extend(handles.into_iter().map(|h| {
                    h.join().unwrap_or_else(|_| {
                        Err(StoreError::with(ErrorKind::Io, op, "multipart worker panicked"))
                    })
                }));
                results
            });
            for result in results {
                parts.push(result?);
            }
        }
        drop(permit);
        let parts = CompletedMultipartUpload::builder().set_parts(Some(parts)).build();
        let send = || {
            let end = self.client.complete_multipart_upload().bucket(&self.bucket);
            let end = end.key(key).upload_id(id).if_none_match("*");
            let sent = self.rt.block_on(end.multipart_upload(parts.clone()).send());
            sent.map(drop).map_err(failed)
        };
        let look = || self.look_pack(op, key, mark);
        settle(self, op, ErrorKind::AlreadyExists, send, look)
    }

    fn send_part(&self, key: &str, id: &str, from: &std::fs::File, p: Part) -> Result<CompletedPart> {
        let mut buf = vec![0; p.size as usize];
        read_snap(from, p.off, &mut buf)?;
        // A retry uses the identical part number and payload, without copying.
        let data = Bytes::from(buf);
        let number = p.number as i32;
        let part = || {
            let part = self.client.upload_part().bucket(&self.bucket).key(key);
            let part = part.upload_id(id).part_number(number);
            let sent = self.rt.block_on(part.body(ByteStream::from(data.clone())).send());
            let tag = sent.map_err(failed)?.e_tag;
            tag.ok_or_else(|| Failed::strange("no ETag"))
        };
        let tag = again(self, part).map_err(|e| e.of_read("snap_write"))?;
        Ok(CompletedPart::builder().part_number(number).e_tag(tag).build())
    }
}

impl SharedPacks for S3Store {
    fn max_pack(&self) -> u64 {
        LIMITS.max_write
    }

    /// Sends the request one time. When the answer does not say what happened,
    /// it looks for its own mark.
    fn write(&self, name: PackName, data: &[u8]) -> Result<()> {
        check_pack(LIMITS.max_write, name, data)?;
        self.put_once("write", &self.shared_pack(name), body(data))
    }

    /// The body is the buffer of the caller: no copy, so two uploads at the same
    /// time hold no more memory than the packs themselves.
    fn write_shared(&self, name: PackName, data: Arc<Vec<u8>>) -> Result<()> {
        check_pack(LIMITS.max_write, name, &data)?;
        let body = ByteStream::from(Bytes::from_owner(Shared(data)));
        self.put_once("write", &self.shared_pack(name), body)
    }

    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> Result<usize> {
        let key = self.shared_pack(name);
        if storage_engine::tasks::enabled() && off < name.len && !buf.is_empty() {
            return self.windows.read(name, off, buf, |start, out| {
                let len = (name.len - start).min(out.len() as u64) as usize;
                self.read_object("read", &key, start, &mut out[..len])
            });
        }
        self.read_object("read", &key, off, buf)
    }

    fn remove(&self, names: &[PackName]) -> Result<()> {
        let keys: Vec<String> = names.iter().map(|n| self.shared_pack(*n)).collect();
        self.delete("remove", &keys)
    }

    /// Gives only keys of the form `PREFIX/pack/<h2>/<hex>`
    /// ([`PackKey::path`]); it skips all other keys.
    fn each(&self, f: &mut dyn FnMut(Listed) -> Result<()>) -> Result<()> {
        let prefix = self.shared_packs();
        let mut after: Option<String> = None;
        loop {
            let (items, more) = self.page("each", &prefix, after.as_deref(), self.page.into())?;
            after = items.last().map(|i| i.0.clone());
            for (key, len) in items {
                if let Some(key) = key.strip_prefix(&prefix).and_then(PackKey::of_path) {
                    let name = PackName { key, len };
                    f(Listed { name, len, sure: true })?;
                }
            }
            if !more {
                return Ok(());
            }
        }
    }

    /// An object of at most one part goes up with one PUT, a bigger one as a
    /// multipart upload. The RAM of the call is one part.
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> Result<()> {
        check_snap(name, from)?;
        let key = self.snap(name);
        if name.len > PART {
            return self.upload_snap(&key, name, from);
        }
        let mut data = vec![0; name.len as usize];
        read_snap(from, 0, &mut data)?;
        self.put_once("snap_write", &key, ByteStream::from(data))
    }

    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> Result<usize> {
        self.read_object("snap_read", &self.snap(name), off, buf)
    }

    /// One GET of the whole object; each piece of the body goes to `to` as
    /// it comes, so the RAM is one piece.
    fn snap_copy(&self, name: SnapName, to: &mut dyn FnMut(u64, &[u8]) -> Result<()>) -> Result<()> {
        self.copy_object("snap_copy", &self.snap(name), name.len, to)
    }

    /// Gives only keys of the form `PREFIX/snap/<h2>/<hex>`
    /// ([`PackKey::path`]); it skips all other keys.
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> Result<()>) -> Result<()> {
        let prefix = self.snaps();
        let mut after: Option<String> = None;
        loop {
            let (items, more) = self.page("snap_each", &prefix, after.as_deref(), self.page.into())?;
            after = items.last().map(|i| i.0.clone());
            for (key, len) in items {
                if let Some(key) = key.strip_prefix(&prefix).and_then(PackKey::of_path) {
                    f(SnapName { key, len })?;
                }
            }
            if !more {
                return Ok(());
            }
        }
    }

    fn snap_remove(&self, names: &[SnapName]) -> Result<()> {
        let keys: Vec<String> = names.iter().map(|n| self.snap(*n)).collect();
        self.delete("snap_remove", &keys)
    }
}

impl Values for S3Store {
    fn get(&self, space: Space, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        check_key("get", key)?;
        self.get_value(&self.value(space, key))
    }

    fn swap(
        &self,
        space: Space,
        key: &str,
        expected: Option<&Version>,
        new: &[u8],
    ) -> Result<Version> {
        check_key("swap", key)?;
        check_value("swap", new)?;
        self.swap_value(&self.value(space, key), expected, new)
    }

    fn remove(&self, space: Space, key: &str) -> Result<()> {
        check_key("remove", key)?;
        self.delete("remove", &[self.value(space, key)])
    }

    /// A delete with `If-Match`. After an unclear answer it reads: when the
    /// old value is still there, it sends the delete again.
    fn remove_if(&self, space: Space, key: &str, version: &Version) -> Result<()> {
        let op = "remove_if";
        check_key(op, key)?;
        let key = self.value(space, key);
        let tag = String::from_utf8(version.0.clone())
            .map_err(|_| StoreError::new(ErrorKind::CasConflict, op))?;
        let mut unsure = false;
        let mut tag = tag;
        for tried in 0..4u32 {
            let delete = self.client.delete_object().bucket(&self.bucket).key(&key);
            let sent = self.rt.block_on(delete.if_match(&tag).send());
            let e = match sent {
                Ok(_) => return Ok(()),
                Err(e) => failed(e),
            };
            match e.why {
                Why::Missing => return Ok(()),
                // Some servers compare a delete with the tag with no quotes.
                Why::Condition if tag.starts_with('"') => {
                    tag = tag.trim_matches('"').to_string();
                    continue;
                }
                Why::Condition if !unsure => {
                    // A server that refuses a condition that holds does not
                    // know conditional deletes.
                    let kind = match self.get_value(&key)?.map(|(_, v)| v) {
                        // Some servers say 412 for a key that is not there.
                        None => return Ok(()),
                        Some(now) if now == *version => ErrorKind::Unsupported,
                        Some(_) => ErrorKind::CasConflict,
                    };
                    return Err(StoreError::with(kind, op, e.text));
                }
                Why::Fatal(k) => return Err(StoreError::with(k, op, e.text)),
                Why::Busy | Why::Conflict => {}
                _ => unsure = true,
            }
            match self.get_value(&key)? {
                None => return Ok(()),
                Some((_, v)) if v != *version => {
                    let kind = if unsure {
                        ErrorKind::Ambiguous
                    } else {
                        ErrorKind::CasConflict
                    };
                    return Err(StoreError::new(kind, op));
                }
                Some(_) => {}
            }
            pause(self, tried);
        }
        Err(StoreError::new(ErrorKind::Ambiguous, op))
    }

    fn list(
        &self,
        space: Space,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, u64)>> {
        let start = self.value(space, "");
        let prefix = self.value(space, prefix);
        let mut after = after.map(|a| format!("{start}{a}"));
        let mut out: Vec<(String, u64)> = Vec::new();
        let limit = limit.max(1);
        loop {
            let max = (limit - out.len()).min(self.page.into()) as i32;
            let (items, more) = self.page("list", &prefix, after.as_deref(), max)?;
            after = items.last().map(|i| i.0.clone());
            for (key, len) in items {
                let key = key[start.len()..].to_string();
                // Something else that somebody put there.
                if check_key("list", &key).is_ok() {
                    out.push((key, len.saturating_sub(MARK as u64)));
                }
            }
            if !more || out.len() >= limit {
                return Ok(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planned_batches_bound_payload_and_preserve_offsets() {
        let len = 9 * PART + 13;
        let (mut off, mut number) = (0, 1);
        let mut all = Vec::new();
        while off < len {
            let batch = plan_batch(len, &mut off, &mut number, MAX_WORKERS).unwrap();
            assert!(!batch.is_empty() && batch.len() <= MAX_WORKERS);
            assert!(batch.iter().map(|p| p.size).sum::<u64>() <= MAX_BATCH_BYTES);
            all.extend(batch);
        }
        assert_eq!(all.len(), 10);
        assert_eq!(all.last().unwrap().size, 13);
        for (i, p) in all.iter().enumerate() {
            assert_eq!(p.number, i as u32 + 1);
            assert_eq!(p.off, i as u64 * PART);
        }
        let (mut off, mut number) = (0, 3001);
        let batch = plan_batch(256 << 20, &mut off, &mut number, MAX_WORKERS).unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].size, 128 << 20);
    }

    /// D-18: 16 MiB parts that double every 1,000 parts reach the 5 TiB of
    /// one object in 10,000 parts, and no part of such an object is above
    /// the 5 GiB part limit of S3.
    #[test]
    fn the_part_size_doubles_every_1000_parts() {
        assert_eq!(part_size(1), 16 << 20);
        assert_eq!(part_size(1000), 16 << 20);
        assert_eq!(part_size(1001), 32 << 20);
        assert_eq!(part_size(2001), 64 << 20);
        let all: u64 = (1..=MAX_PARTS).map(part_size).sum();
        assert!(all >= storage::MAX_SNAP, "{all}");
        let (mut sum, mut n) = (0, 0);
        while sum < storage::MAX_SNAP {
            n += 1;
            sum += part_size(n);
        }
        assert!(n <= MAX_PARTS, "{n} parts");
        assert!(part_size(n) <= 5 << 30, "the last part is {} bytes", part_size(n));
    }
}
