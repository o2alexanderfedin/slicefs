//! Test helpers only: each helper runs the full test flow `store create`,
//! `seed --name`, `root clone` in one call.
//!
//! This module is built for the tests of this crate and for a crate that
//! turns on the feature `test-support` in its `[dev-dependencies]`. It is not
//! part of the library API: a program that embeds SliceFS calls the three
//! steps itself (see `examples/embed.rs`). The seed itself never makes a
//! branch; the helper clones the tag to the branch of this host.
//!
//! The steps of [`create_seed_clone_full`]:
//!
//! 1. `store create` with the given settings, when the path has no store or
//!    a setting is given. A setting that is not the setting of the store is
//!    refused with the text of `store create`, and nothing is written. `None`
//!    asks for the default of a new store (as `store create` does), not for
//!    the setting of the store.
//! 2. The seed of `source` into the tag `name` (the #623 rules).
//! 3. `root clone` of the tag to the branch of this host (`app.branch()`),
//!    when that branch is not there.
//!
//! The `app` gives the opens, the hashers and the branch of this host; the
//! helpers keep no state of their own.

use std::path::Path;

use chunk_store::ChunkProfile;
use metadata::names::RefKind;

use crate::content::SaltOpt;
use crate::seed::{SeedOptions, SeedResult};
use crate::store_create::{Probe, Request};
use crate::{Hashers, HostPlaces, StoreOpener};

/// The test flow with the default settings and the write hash `hash`
/// (`None`: blake3-256). See the module text.
pub fn create_seed_clone(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, source: &Path, name: &str, hash: Option<&str>) -> SeedResult<()> {
    create_seed_clone_with(app, store, source, name, hash, None)
}

/// [`create_seed_clone`] with the chunk profile `profile` (`None`: 4/8/32 KiB).
pub fn create_seed_clone_with(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, source: &Path, name: &str, hash: Option<&str>, profile: Option<ChunkProfile>) -> SeedResult<()> {
    create_seed_clone_with_salt(app, store, source, name, hash, profile, None)
}

/// [`create_seed_clone_with`] with the boundary salt `salt` (`None`: no salt).
pub fn create_seed_clone_with_salt(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    source: &Path,
    name: &str,
    hash: Option<&str>,
    profile: Option<ChunkProfile>,
    salt: Option<SaltOpt>,
) -> SeedResult<()> {
    create_seed_clone_full(app, store, source, name, hash, profile, salt, &[])
}

/// [`create_seed_clone_with_salt`] with `lines`, the header lines of a new
/// store (the hidden `--format-line` of `store create`). See the module text.
#[allow(clippy::too_many_arguments, reason = "the test flow takes every store setting")]
pub fn create_seed_clone_full(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    source: &Path,
    name: &str,
    hash: Option<&str>,
    profile: Option<ChunkProfile>,
    salt: Option<SaltOpt>,
    lines: &[String],
) -> SeedResult<()> {
    let new = matches!(crate::store_create::probe(app, store)?, Probe::New);
    if new || hash.is_some() || profile.is_some() || salt.is_some() {
        // `Created` and `Exists` go on; a refusal is the error.
        crate::store_create::create(app, store, &Request { hash, profile, salt, lines })?;
    }
    crate::seed::run_seed_opts(app, store, source, &SeedOptions { name: name.to_owned(), ..SeedOptions::default() })?;
    let branch = app.branch()?;
    let has_branch = crate::open::ref_map(app, store)?.list(&[RefKind::Branch])?.iter().any(|b| b.engine_name == branch);
    if !has_branch {
        crate::roots::clone(app, store, name, Some(&branch), RefKind::Branch, false)?;
    }
    Ok(())
}
