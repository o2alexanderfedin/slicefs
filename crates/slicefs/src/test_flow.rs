//! Test helpers only (not built yet).

use std::path::Path;

use chunk_store::ChunkProfile;

use crate::content::SaltOpt;
use crate::seed::SeedResult;
use crate::{Hashers, HostPlaces, StoreOpener};

/// Not built yet.
pub fn create_seed_clone(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, source: &Path, name: &str, hash: Option<&str>) -> SeedResult<()> {
    create_seed_clone_with(app, store, source, name, hash, None)
}

/// Not built yet.
pub fn create_seed_clone_with(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, source: &Path, name: &str, hash: Option<&str>, profile: Option<ChunkProfile>) -> SeedResult<()> {
    create_seed_clone_with_salt(app, store, source, name, hash, profile, None)
}

/// Not built yet.
pub fn create_seed_clone_with_salt(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, source: &Path, name: &str, hash: Option<&str>, profile: Option<ChunkProfile>, salt: Option<SaltOpt>) -> SeedResult<()> {
    create_seed_clone_full(app, store, source, name, hash, profile, salt, &[])
}

/// Not built yet.
#[allow(clippy::too_many_arguments, reason = "the test flow takes every store setting")]
pub fn create_seed_clone_full(_app: &(impl StoreOpener + HostPlaces + Hashers), _store: &Path, _source: &Path, _name: &str, _hash: Option<&str>, _profile: Option<ChunkProfile>, _salt: Option<SaltOpt>, _lines: &[String]) -> SeedResult<()> {
    Err("create_seed_clone_full is not built yet".into())
}
