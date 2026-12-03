//! Helpers that split a batch of any size by the limits of the session.

use crate::error::Result;
use crate::session::{Exec, Session, Verdict};
use crate::types::ObjId;

/// [`Session::put`] for any number of items. `out` is cleared first.
pub fn put_all(s: &dyn Session, items: &[&[u8]], out: &mut Vec<ObjId>) -> Result<()> {
    let info = s.info();
    out.clear();
    let mut part = Vec::new();
    let mut rest = items;
    while !rest.is_empty() {
        let mut bytes = 0usize;
        let mut n = 0;
        while n < rest.len() && n < info.max_batch_items.max(1) {
            bytes = bytes.saturating_add(rest[n].len());
            // One item alone always goes: the session says if it is too big.
            if n > 0 && bytes > info.max_batch_bytes {
                break;
            }
            n += 1;
        }
        s.put(&rest[..n], &mut part)?;
        out.append(&mut part);
        rest = &rest[n..];
    }
    Ok(())
}

/// [`Session::get`] for any number of ids. The index that `sink` gets is the
/// index in `ids`.
pub fn get_all(
    s: &dyn Session,
    ids: &[ObjId],
    via: Exec,
    sink: &mut dyn FnMut(usize, Option<&[u8]>) -> Result<()>,
) -> Result<()> {
    let n = s.info().max_batch_items.max(1);
    for (k, part) in ids.chunks(n).enumerate() {
        s.get(part, via, &mut |i, d| sink(k * n + i, d))?;
    }
    Ok(())
}

/// [`Session::exists`] for any number of ids. `out` is cleared first.
pub fn exists_all(s: &dyn Session, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()> {
    out.clear();
    let mut part = Vec::new();
    for ids in ids.chunks(s.info().max_batch_items.max(1)) {
        s.exists(ids, via, &mut part)?;
        out.append(&mut part);
    }
    Ok(())
}

/// [`Session::verify`] for any number of ids. `out` is cleared first.
pub fn verify_all(s: &dyn Session, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()> {
    out.clear();
    let mut part = Vec::new();
    for ids in ids.chunks(s.info().max_batch_items.max(1)) {
        s.verify(ids, via, &mut part)?;
        out.append(&mut part);
    }
    Ok(())
}
