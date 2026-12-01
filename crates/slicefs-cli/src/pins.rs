//! The `pin` commands: add, list and remove pins (PIN-01).
//!
//! A pin is a ref of kind `pin` at a commit. GC keeps every object of a pin's
//! commit until the pin is removed. `pin add` and `pin rm` choose with
//! `crate::ctl::mode`. With a free store lock, they take it and run on the
//! offline driver of [`crate::roots`], and every bad input is refused before
//! the store is opened. On a mounted store the mount runs them
//! (`ctl::Op::PinAdd`, `ctl::Op::PinRm`) with the same `decide` and `act`.
//! `pin list` takes no lock, and it asks the mount when one runs
//! (`crate::roots::list_registry`).
//!
//! A pin ends at an absolute time (the `expires` property, Unix seconds). The
//! expiry pass removes a pin that ended (PIN-02).

use std::error::Error;
use std::path::Path;

use metadata::registry::{parse_ttl, validate_name, RefEntry, RefId, RefKind, PROP_EXPIRES};
use metadata::store::DictMetadataStore;
use serde::{Deserialize, Serialize};
use slicefs_traits::key::ObjectKey;

use crate::cli::PinCmd;
use crate::content;
use crate::roots::{list_registry, print_line, print_refs, printable, run_locked, Ctx, RootLock, View};

/// The JSON of `pin add`. The reply of the mount, too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pinned {
    id: String,
    target: String,
    expires_at: Option<u64>,
}

/// The JSON of `pin rm`. The reply of the mount, too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Removed {
    removed: String,
    commit: String,
}

/// What `decide` of `pin add` hands to `act`.
pub(crate) struct AddPlan {
    target: ObjectKey,
    name: Option<String>,
    created_at: u64,
    now_ms: u64,
    expires: Option<u64>,
}

/// The `decide` of `pin add`, offline and on the mount: the target (a full
/// hash, or the target of the ref `from_ref`), the name rules, and `ttl` to
/// an absolute end time.
pub(crate) fn decide_add(view: &View, hash: Option<&str>, from_ref: Option<&str>, name: Option<&str>, ttl: Option<&str>) -> Result<AddPlan, Box<dyn Error>> {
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
}

/// The `act` of `pin add`, offline and on the mount: one synced `RefPut` of
/// the pin through `put_ref` (protocol C). A target that the head or a ref
/// names is made at once. Any other target is verified whole; while a GC of
/// a mount runs, it is refused with `GcRunning`.
pub(crate) fn act_add(meta: &DictMetadataStore, plan: AddPlan) -> Result<Pinned, Box<dyn Error>> {
    let id = RefId::new_v7(plan.now_ms, content::random_bytes::<10>()?);
    let mut props: std::collections::BTreeMap<String, String> = plan.name.iter().map(|n| ("name".to_owned(), n.clone())).collect();
    if let Some(e) = plan.expires {
        props.insert(PROP_EXPIRES.to_owned(), e.to_string());
    }
    meta.put_ref(RefEntry { id, kind: RefKind::Pin, target: plan.target, created_at: plan.created_at, parent: None, props })?;
    Ok(Pinned { id: id.to_string(), target: plan.target.to_hex(), expires_at: plan.expires })
}

/// PIN-01: make a pin at a commit and print its ID. The commit is a full hash
/// (the 66 hex digits of a key, never a prefix) or the commit that `--ref` names
/// now. Every input is checked in `decide`, before the store is opened, so a
/// refused command writes nothing. The target is checked by `put_ref`: it must
/// be a commit, and a hash that no ref names is verified whole (protocol C;
/// offline no GC runs, on a mounted store a GC of the mount refuses it).
/// `put_ref` writes nothing when it refuses, and its text names the pin. On a
/// mounted store the mount runs the command (`ctl::Op::PinAdd`).
///
/// `--ttl` is stored as the absolute end time `now + ttl` in the `expires`
/// property, never as a duration.
fn run_add(store: &Path, hash: Option<&str>, from_ref: Option<&str>, name: Option<&str>, ttl: Option<&str>, json: bool) -> Result<(), Box<dyn Error>> {
    let pinned = match crate::ctl::mode(store)? {
        crate::ctl::Mode::Offline(lock) => {
            run_locked(store, &lock, |view| decide_add(view, hash, from_ref, name, ttl), |off, plan| act_add(&off.meta, plan))?
        }
        crate::ctl::Mode::Online => {
            let op = crate::ctl::Op::PinAdd {
                hash: hash.map(str::to_owned),
                from_ref: from_ref.map(str::to_owned),
                name: name.map(str::to_owned),
                ttl: ttl.map(str::to_owned),
            };
            let crate::ctl::Reply::Pinned(pinned) = crate::roots::ask(store, op)? else {
                return Err("the mount gave a reply that is not a pin".into());
            };
            pinned
        }
    };
    if json {
        print_line(format_args!("{}", serde_json::to_string(&pinned)?))?;
    } else {
        print_line(format_args!("{}", pinned.id))?;
    }
    Ok(())
}

/// The `decide` of `pin rm`, offline and on the mount: the pin that `sel`
/// names (only a pin), and the look at its lock. This look writes nothing;
/// `act` takes the lock itself, so a mount that starts now is still refused.
pub(crate) fn decide_rm(view: &View, store: &Path, sel: &str) -> Result<RefEntry, Box<dyn Error>> {
    let entry = view.registry.resolve(sel, |k| k == RefKind::Pin)?.clone();
    if RootLock::is_held(store, &entry.id) {
        return Err(format!("ref {} is mounted; unmount it first", entry.id).into());
    }
    Ok(entry)
}

/// The `act` of `pin rm`, offline and on the mount: the lock of the pin
/// (held: refused), the removal record, then the lock file is removed.
pub(crate) fn act_rm(ctx: &Ctx, entry: RefEntry) -> Result<Removed, Box<dyn Error>> {
    let id = entry.id;
    let lock = RootLock::try_acquire(ctx.store, &id, false)?.ok_or_else(|| format!("ref {id} is mounted; unmount it first"))?;
    ctx.meta.del_ref(&id)?;
    lock.remove();
    Ok(Removed { removed: id.to_string(), commit: entry.target.to_hex() })
}

/// PIN-01, MNT-02: remove the pin that `sel` names and print its commit. Only a
/// pin is taken (`root delete` takes any kind). The lock of the pin is tried
/// first, as for `root delete`: a held lock is a mount and the command writes
/// nothing. The command frees no object: the next GC does. On a mounted store
/// the mount runs the command (`ctl::Op::PinRm`).
fn run_rm(store: &Path, sel: &str, json: bool) -> Result<(), Box<dyn Error>> {
    let removed = match crate::ctl::mode(store)? {
        crate::ctl::Mode::Offline(lock) => run_locked(store, &lock, |view| decide_rm(view, store, sel), |off, entry| act_rm(&off.ctx(store), entry))?,
        crate::ctl::Mode::Online => {
            let crate::ctl::Reply::Removed(removed) = crate::roots::ask(store, crate::ctl::Op::PinRm { sel: sel.to_owned() })? else {
                return Err("the mount gave a reply that is not a removed pin".into());
            };
            removed
        }
    };
    if json {
        print_line(format_args!("{}", serde_json::to_string(&removed)?))?;
    } else {
        print_line(format_args!("removed pin {}; commit {}", removed.removed, removed.commit))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `pin add` and `pin rm` on a mounted store refuse a reply of the
    /// wrong kind from the mount, with the text that names the kind they
    /// waited for.
    #[test]
    fn a_reply_of_the_wrong_kind_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::roots::tests::seeded_store(dir.path());
        let _server = crate::ctl::WrongServer::start(&store);
        let text = |r: Result<(), Box<dyn Error>>| r.unwrap_err().to_string();
        assert_eq!(text(run_add(&store, None, Some("main"), None, None, false)), "the mount gave a reply that is not a pin");
        assert_eq!(text(run_rm(&store, "p", false)), "the mount gave a reply that is not a removed pin");
    }
}
