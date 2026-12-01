//! The `pin` commands: add, list and remove pins (PIN-01).
//!
//! A pin is a ref of kind `pin` at a commit. GC keeps every object of a pin's
//! commit until the pin is removed. The commands run on the driver of
//! [`crate::roots`]: `pin add` and `pin rm` choose with `crate::ctl::mode`.
//! With a free store lock, they take it and refuse every bad input before
//! the store is opened; on a mounted store they stop and write nothing; `pin list` takes no
//! lock, and it asks the mount when one runs (`crate::roots::list_registry`).
//!
//! A pin ends at an absolute time (the `expires` property, Unix seconds). The
//! removal of a pin that ended is a later plan (PIN-02).

use std::error::Error;
use std::path::Path;

use metadata::registry::{parse_ttl, validate_name, RefEntry, RefId, RefKind, PROP_EXPIRES};
use serde::Serialize;
use slicefs_traits::key::ObjectKey;

use crate::cli::PinCmd;
use crate::content;
use crate::roots::{list_registry, print_line, print_refs, printable, run_locked, RootLock};

/// The JSON of `pin add`.
#[derive(Serialize)]
struct Pinned {
    id: String,
    target: String,
    expires_at: Option<u64>,
}

/// The JSON of `pin rm`.
#[derive(Serialize)]
struct Removed {
    removed: String,
    commit: String,
}

/// What `decide` of `pin add` hands to `act`.
struct AddPlan {
    target: ObjectKey,
    name: Option<String>,
    created_at: u64,
    now_ms: u64,
    expires: Option<u64>,
}

/// PIN-01: make a pin at a commit and print its ID. The commit is a full hash
/// (the 66 hex digits of a key, never a prefix) or the commit that `--ref` names
/// now. Every input is checked in `decide`, before the store is opened, so a
/// refused command writes nothing. The target is checked by `put_ref`: it must
/// be a commit, and a hash that no ref names is verified whole (protocol C;
/// offline no GC runs). `put_ref` writes nothing when it refuses, and its text
/// names the pin.
///
/// `--ttl` is stored as the absolute end time `now + ttl` in the `expires`
/// property, never as a duration.
fn run_add(store: &Path, hash: Option<&str>, from_ref: Option<&str>, name: Option<&str>, ttl: Option<&str>, json: bool) -> Result<(), Box<dyn Error>> {
    let crate::ctl::Mode::Offline(lock) = crate::ctl::mode(store)? else {
        return Err(crate::ctl::not_online_yet(store, "pin add"));
    };
    let (id, plan) = run_locked(
        store,
        &lock,
        |view| {
            let target = match (hash, from_ref) {
                (Some(h), None) => ObjectKey::from_hex(h).ok_or_else(|| {
                    format!(
                        "{} is not a commit hash: a commit hash is 66 hex digits; `slicefs root log --json` shows full hashes, or use --ref",
                        printable(h)
                    )
                })?,
                (None, Some(sel)) => view.registry.resolve(sel, |_| true)?.target,
                _ => return Err("give a commit hash or --ref, and not both".into()),
            };
            if let Some(n) = name {
                validate_name(n).map_err(|e| format!("the name {} is refused: {e}", printable(n)))?;
            }
            let expires = match ttl {
                Some(t) => {
                    let secs = parse_ttl(t).map_err(|e| format!("the TTL {} is refused: {e}", printable(t)))?;
                    Some(view.now.secs.checked_add(secs).ok_or("the end time of the pin does not fit in 64 bits")?)
                }
                None => None,
            };
            Ok(AddPlan { target, name: name.map(str::to_owned), created_at: view.now.secs, now_ms: view.now.ms, expires })
        },
        |off, plan| {
            let id = RefId::new_v7(plan.now_ms, content::random_bytes::<10>()?);
            let mut props: std::collections::BTreeMap<String, String> = plan.name.iter().map(|n| ("name".to_owned(), n.clone())).collect();
            if let Some(e) = plan.expires {
                props.insert(PROP_EXPIRES.to_owned(), e.to_string());
            }
            off.meta.put_ref(RefEntry { id, kind: RefKind::Pin, target: plan.target, created_at: plan.created_at, parent: None, props })?;
            Ok((id, plan))
        },
    )?;
    if json {
        print_line(format_args!("{}", serde_json::to_string(&Pinned { id: id.to_string(), target: plan.target.to_hex(), expires_at: plan.expires })?))?;
    } else {
        print_line(format_args!("{id}"))?;
    }
    Ok(())
}

/// PIN-01, MNT-02: remove the pin that `sel` names and print its commit. Only a
/// pin is taken (`root delete` takes any kind). The lock of the pin is tried
/// first, as for `root delete`: a held lock is a mount and the command writes
/// nothing. The command frees no object: the next GC does.
fn run_rm(store: &Path, sel: &str, json: bool) -> Result<(), Box<dyn Error>> {
    let crate::ctl::Mode::Offline(lock) = crate::ctl::mode(store)? else {
        return Err(crate::ctl::not_online_yet(store, "pin rm"));
    };
    let entry = run_locked(
        store,
        &lock,
        |view| {
            let entry = view.registry.resolve(sel, |k| k == RefKind::Pin)?.clone();
            // This look writes nothing; `act` takes the lock itself, so a mount
            // that starts now is still refused.
            if RootLock::is_held(store, &entry.id) {
                return Err(format!("ref {} is mounted; unmount it first", entry.id).into());
            }
            Ok(entry)
        },
        |off, entry| {
            let id = entry.id;
            let lock = RootLock::try_acquire(store, &id, false)?.ok_or_else(|| format!("ref {id} is mounted; unmount it first"))?;
            off.meta.del_ref(&id)?;
            lock.remove();
            Ok(entry)
        },
    )?;
    if json {
        print_line(format_args!("{}", serde_json::to_string(&Removed { removed: entry.id.to_string(), commit: entry.target.to_hex() })?))?;
    } else {
        print_line(format_args!("removed pin {}; commit {}", entry.id, entry.target.to_hex()))?;
    }
    Ok(())
}

/// Run one `slicefs pin` command.
pub fn run_pin(cmd: PinCmd, json: bool) -> Result<(), Box<dyn Error>> {
    match cmd {
        PinCmd::Add { store, hash, from_ref, name, ttl } => run_add(&store, hash.as_deref(), from_ref.as_deref(), name.as_deref(), ttl.as_deref(), json),
        PinCmd::List { store } => {
            let registry = list_registry(&store)?;
            print_refs(&store, &registry, |e| e.kind == RefKind::Pin, json)
        }
        PinCmd::Rm { store, target } => run_rm(&store, &target, json),
    }
}
