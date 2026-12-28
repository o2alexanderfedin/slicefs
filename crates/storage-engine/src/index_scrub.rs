//! Read-only integrity check of the active advisory store index (#730).
//! Unlike lookups and the collector's coverage check, verify every stored byte
//! of each named run/filter against its content-addressed name.

use crate::error::Result;
use crate::store::Store;
use crate::store_index::{DELTA_PREFIX, MANIFEST_PREFIX, REPAIR_PREFIX, Manifest, parse_delta_key, parse_manifest_key};
use storage::{ErrorKind, SnapName, Space, StoreError};

/// Verify the newest known manifest and all listed delta objects. Report
/// findings one at a time, without keeping a list of the deltas or allocating
/// memory proportional to an object. A concurrent GC may retire a key, so
/// an object read failure is reported only if its referencing key still exists.
/// Unknown manifest versions are deliberately not interpreted.
///
/// Each snapshot is copied as a stream (one GET on S3); a backend retry that
/// restarts at offset zero resets the digest. We do not alter keys, packs,
/// manifests, leases or collector state.
///
/// # Errors
/// The index key listing or the recheck of a key failed.
pub fn scrub_index(store: &Store, finding: &mut dyn FnMut(String)) -> Result<()> {
    scan_index(store, finding).map(drop)
}

/// On a writer-compatible store, persistent damage also creates a unique
/// advisory repair request. It is never acknowledged before a full collector
/// has published a new manifest, and cannot be confused with pack damage.
/// Returns whether a repair request was published.
pub fn scrub_index_with_repair(store: &Store, writable: bool, finding: &mut dyn FnMut(String)) -> Result<bool> {
    if !scan_index(store, finding)? || !writable {
        return Ok(false);
    }
    let key = format!("{REPAIR_PREFIX}{:032x}", store.random()?);
    storage::swap_sure(&*store.values, Space::Index, &key, None, &[1])?;
    Ok(true)
}

fn scan_index(store: &Store, finding: &mut dyn FnMut(String)) -> Result<bool> {
    let mut repair = false;
    let keys = store.again(|| store.values.list(Space::Index, MANIFEST_PREFIX, None, 1))?;
    if let Some((key, _)) = keys.into_iter().next() {
        if let Some((bytes, version)) = store.get(Space::Index, &key)? {
            if Manifest::is_unknown_version(&bytes) {
                return Ok(false);
            }
            if parse_manifest_key(&key).is_none() {
                finding(format!("store index: malformed manifest key {key}; investigate the index key"));
            } else if let Some(manifest) = Manifest::from_bytes(&bytes) {
                for name in manifest.objects() {
                    if let Err(e) = verify(store, name)
                        && store.get(Space::Index, &key)?.is_some_and(|(_, v)| v == version)
                    {
                        repair |= matches!(e.kind, ErrorKind::NotFound | ErrorKind::Corrupt);
                        finding(object_finding(name, &e));
                    }
                }
            } else if store.get(Space::Index, &key)?.is_some_and(|(_, v)| v == version) {
                repair = true;
                finding(format!("store index: malformed manifest {key}; run slicefs gc --rebuild-index"));
            }
        }
    }
    // Deltas are immutable create-once keys. Check each page in turn; a delta
    // published after the current cursor belongs to a subsequent scrub.
    store.keys(Space::Index, DELTA_PREFIX, &mut |key, _| {
        match parse_delta_key(&key) {
            Some(name) => {
                if let Err(e) = verify(store, name)
                    && store.get(Space::Index, &key)?.is_some()
                {
                    repair |= matches!(e.kind, ErrorKind::NotFound | ErrorKind::Corrupt);
                    finding(object_finding(name, &e));
                }
            }
            None if store.get(Space::Index, &key)?.is_some() => {
                // GC does not understand malformed keys; do not give the
                // operator a false promise that the rebuild removes them.
                finding(format!("store index: malformed delta key {key}; investigate the index key"));
            }
            None => {}
        }
        Ok(())
    })?;
    Ok(repair)
}

fn object_finding(name: SnapName, e: &StoreError) -> String {
    if matches!(e.kind, ErrorKind::NotFound | ErrorKind::Corrupt) {
        format!("store index: damaged or missing object {name}: {e}; run slicefs gc --rebuild-index")
    } else {
        format!("store index: could not verify object {name}: {e}; retry scrub after resolving the I/O error")
    }
}

fn verify(store: &Store, name: SnapName) -> storage::Result<()> {
    let read = || store.again(|| {
        let mut digest = store.hasher.stream();
        let mut end = 0u64;
        let bad = || StoreError::new(ErrorKind::Corrupt, "store-index content hash");
        store.packs.snap_copy(name, &mut |off, bytes| {
            if off == 0 {
                digest = store.hasher.stream();
                end = 0;
            }
            if off != end || end.checked_add(bytes.len() as u64).is_none_or(|n| n > name.len) {
                return Err(bad());
            }
            digest.update(bytes);
            end += bytes.len() as u64;
            Ok(())
        })?;
        if end != name.len || digest.finish().0 != name.key.0 {
            return Err(bad());
        }
        Ok(())
    });
    // As with pack tables, distinguish a wrong read from persistent damage.
    match read() {
        Err(e) if e.kind == ErrorKind::Corrupt => read(),
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Loc, WriterId};
    use crate::snapshot::Origin;
    use crate::store_index::{delta_key, manifest_key, write_delta};
    use std::sync::Arc;
    use storage::{PackKey, PackName, mem_shared::MemShared, swap_sure};

    #[test]
    fn a_missing_delta_is_reported_but_foreign_index_versions_are_not_read() {
        let memory = Arc::new(MemShared::new());
        let scratch = tempfile::tempdir().unwrap();
        let store = Store::new(memory.clone(), memory, scratch.path().to_path_buf());
        let id = store.hasher.id(b"object");
        let pack = PackName { key: PackKey(store.hasher.id(b"pack").0), len: 1024 };
        let loc = Loc { pack: 0, off: 0, stored: 6, raw: 6, kind: 0 };
        let name = write_delta(&store, Origin { writer: WriterId(9), num: 1 }, [(id, pack, loc)]).unwrap().unwrap();
        let scan = || {
            let mut findings = Vec::new();
            scrub_index(&store, &mut |line| findings.push(line)).unwrap();
            findings
        };
        assert!(scan().is_empty());
        store.packs.snap_remove(&[name]).unwrap();
        let findings = scan();
        assert_eq!(findings.len(), 1);
        assert!(findings[0].contains(&name.to_string()) && findings[0].contains("--rebuild-index"));

        let foreign = manifest_key(2);
        swap_sure(&*store.values, Space::Index, &foreign, None, &[2]).unwrap();
        assert!(scan().is_empty(), "an unsupported manifest version is not damage");
        store.values.remove(Space::Index, &foreign).unwrap();
        store.values.remove(Space::Index, &delta_key(name)).unwrap();
        assert!(scan().is_empty(), "a retired delta is not damage");
    }
}
