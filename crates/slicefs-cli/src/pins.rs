//! The `pin` commands: add, list and remove pins (PIN-01).
//!
//! A pin is an engine tag named `pin/<uuid>` at a commit (`metadata::names`).
//! The engine keeps every object of the commit until the pin is deleted.
//! `pin add` and `pin rm` make or delete one engine name, so they need no store
//! lock and no mount. `pin list` reads the engine names.
//!
//! A pin ends at an absolute time (`expires` in its note, Unix seconds). The
//! expiry pass deletes a pin that ended (PIN-02, `crate::expiry`).

use std::error::Error;
use std::path::Path;

use metadata::names::{parse_ttl, RefInfo, RefKind, RefMap};
use serde::{Deserialize, Serialize};
use slicefs_traits::key::ObjectKey;

use crate::cli::PinCmd;
use crate::content;
use crate::roots::{changing, check_name, print_line, print_refs, printable, Now};

/// The JSON of `pin add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pinned {
    id: String,
    target: String,
    expires_at: Option<u64>,
}

/// The JSON of `pin rm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Removed {
    removed: String,
    commit: String,
}

/// The ref whose history has the commit `target`: the first branch, tag or pin
/// (in the order of their IDs) that holds it. Each history is walked from its
/// head, one commit at a time, until the commit is found or the chain ends.
fn holder_of(refs: &RefMap, target: &ObjectKey) -> Result<RefInfo, Box<dyn Error>> {
    for info in refs.list(&[RefKind::Branch, RefKind::Tag, RefKind::Pin])? {
        let mut found = false;
        let walked = refs.log(&info, &mut |item| {
            if let metadata::names::LogItem::Commit(key, _) = &item
                && key == target
            {
                found = true;
            }
            Ok(!found)
        });
        // A history that does not read is not the holder: the next one may be.
        if walked.is_ok() && found {
            return Ok(info);
        }
    }
    Err(format!("no branch, tag or pin has the commit {} in its history; give the ref with --ref", target.to_hex()).into())
}

/// PIN-01: make a pin at a commit and print its ID. The commit is a full hash
/// (the 66 hex digits of a key, never a prefix) or the last commit that `--ref`
/// names. With a hash and no `--ref`, the pin is made from the first ref whose
/// history has the commit; with both, the history of that ref must have it. The
/// engine checks the commit before the name is made (a hold of the source keeps
/// its packs, and the tree of the commit must read), so a pin of a commit
/// that is not whole is refused and nothing is made.
///
/// `--ttl` is stored as the absolute end time `now + ttl` in the note of the
/// pin, never as a duration.
fn run_add(store: &Path, hash: Option<&str>, from_ref: Option<&str>, name: Option<&str>, ttl: Option<&str>, json: bool) -> Result<(), Box<dyn Error>> {
    // Every input is checked before the store is opened.
    let given = match (hash, from_ref) {
        (Some(h), _) => Some(ObjectKey::from_hex(h).ok_or_else(|| {
            format!(
                "{} is not a commit hash: a commit hash is 66 hex digits; `slicefs root log --json` shows full hashes, or use --ref",
                printable(h)
            )
        })?),
        (None, Some(_)) => None,
        (None, None) => return Err("give a commit hash or --ref".into()),
    };
    if let Some(n) = name {
        check_name(n)?;
    }
    let now = Now::read();
    let expires = match ttl {
        Some(t) => {
            let secs = parse_ttl(t).map_err(|e| format!("the TTL {} is refused: {e}", printable(t)))?;
            Some(now.secs.checked_add(secs).ok_or("the end time of the pin does not fit in 64 bits")?)
        }
        None => None,
    };
    let refs = changing(store, now)?;
    let (target, from) = match (given, from_ref) {
        (Some(target), Some(sel)) => (target, refs.resolve(sel, |_| true)?),
        (Some(target), None) => (target, holder_of(&refs, &target)?),
        (None, Some(sel)) => {
            let from = refs.resolve(sel, |_| true)?;
            (from.commit_key(), from)
        }
        (None, None) => unreachable!("refused above"),
    };
    let pin = refs.pin(target, &from, name, expires, now.fresh()?)?;
    let pinned = Pinned { id: pin.id.to_string(), target: target.to_hex(), expires_at: expires };
    if json {
        print_line(format_args!("{}", serde_json::to_string(&pinned)?))?;
    } else {
        print_line(format_args!("{}", pinned.id))?;
    }
    Ok(())
}

/// PIN-01: delete the pin that `sel` names and print its commit. Only a pin is
/// taken (`root delete` takes any kind). The command frees no object: the next
/// collector run does.
fn run_rm(store: &Path, sel: &str, json: bool) -> Result<(), Box<dyn Error>> {
    let now = Now::read();
    let refs = changing(store, now)?;
    let pin = refs.resolve(sel, |k| k == RefKind::Pin)?;
    refs.delete(&pin)?;
    let removed = Removed { removed: pin.id.to_string(), commit: pin.commit_key().to_hex() };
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
            let refs = content::ref_map(&store)?;
            let infos = refs.list_all()?;
            print_refs(&refs, &infos, |e| e.kind == RefKind::Pin, json)
        }
        PinCmd::Rm { store, target } => run_rm(&store, &target, json),
    }
}
