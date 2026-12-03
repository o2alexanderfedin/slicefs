//! The rules of the faults.
//!
//! A rule counts only the calls that its fault can change:
//! - 412 and 409: a call with a condition. 404: a call with `IfMatch` (or a
//!   `cas` that expects a version).
//! - LostResponse: a call that worked.
//! - CorruptRead: a read that gives at least one byte. `read` of the log is
//!   one call; its first record with bytes is changed.
//! - TornWrite: a write of at least one byte.
//! - ListSkips: a page with an item. ListRepeats: the same, when the caller
//!   takes two items or more.
//!
//! Of two rules that could change the same call in the same way, the older
//! one does.

use crate::extents::past_end;
use crate::{FaultWorld, State, Value};
use lab_facade::{ErrorKind, Fault, FaultRule, Faults, PutCond, Result, RuleId, Space, StoreError};
use std::sync::Arc;

/// The condition of a call.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cond {
    /// No condition.
    None,
    /// The name must be free.
    Free,
    /// The version must match.
    Match,
}

impl Cond {
    pub fn of(c: PutCond<'_>) -> Cond {
        match c {
            PutCond::Always => Cond::None,
            PutCond::IfAbsent => Cond::Free,
            PutCond::IfMatch(_) => Cond::Match,
        }
    }
}

/// The calls of a space that count and that a switch can name.
fn ops(space: Space) -> &'static [&'static str] {
    match space {
        Space::Blob => &[
            "put",
            "head",
            "get_range",
            "delete",
            "list",
            "upload_begin",
            "upload_part",
            "upload_copy_part",
            "upload_complete",
            "upload_abort",
            "uploads",
            "sync",
        ],
        Space::Ref => &["get", "cas", "sync"],
        Space::Log => &["append", "sync", "read", "drop_before"],
        Space::Local => &[
            "create", "write_at", "read_at", "len", "set_len", "sync", "rename", "remove", "punch",
            "list", "sync_dir",
        ],
        Space::Device => &[
            "activate",
            "zone_append",
            "zone_read",
            "zone_reset",
            "flush",
            "slm_write",
            "slm_read",
            "copy_zone_to_slm",
            "copy_slm_to_zone",
            "make_range_set",
            "drop_range_set",
            "submit",
            "poll",
        ],
        Space::Kv => &["store", "retrieve", "exist", "delete", "list", "flush"],
    }
}

/// True when the fault has a meaning for the call.
fn fits(space: Space, op: &str, fault: Fault) -> bool {
    match fault {
        // `poll` gives no error.
        Fault::Transient | Fault::TimedOut => op != "poll",
        Fault::Precondition412 | Fault::Conflict409 | Fault::Missing404 => matches!(
            (space, op),
            (Space::Blob, "put" | "upload_complete") | (Space::Ref, "cas")
        ),
        Fault::LostResponse => match space {
            Space::Blob => op == "put" || op == "delete" || op.starts_with("upload_"),
            Space::Ref => op == "cas",
            Space::Kv => matches!(op, "store" | "delete"),
            _ => false,
        },
        Fault::TornWrite => matches!(
            (space, op),
            (Space::Blob, "put") | (Space::Log, "append") | (Space::Local, "write_at")
        ),
        Fault::CorruptRead => matches!(
            (space, op),
            (Space::Blob, "get_range")
                | (Space::Ref, "get")
                | (Space::Log, "read")
                | (Space::Local, "read_at")
                | (Space::Device, "zone_read" | "slm_read")
                | (Space::Kv, "retrieve")
        ),
        Fault::NoSpace => matches!(
            (space, op),
            (
                Space::Blob,
                "put" | "upload_part" | "upload_copy_part" | "upload_complete"
            ) | (Space::Ref, "cas")
                | (Space::Log, "append")
                | (Space::Local, "create" | "write_at" | "set_len")
                | (Space::Device, "zone_append" | "copy_slm_to_zone")
                | (Space::Kv, "store")
        ),
        // The world cannot make the flush of a device or of a key-value
        // store fail in this way.
        Fault::SyncFails => matches!(
            (space, op),
            (Space::Blob | Space::Ref | Space::Log | Space::Local, "sync")
                | (Space::Local, "sync_dir")
        ),
        Fault::ListSkips | Fault::ListRepeats => {
            matches!((space, op), (Space::Blob | Space::Kv, "list"))
        }
    }
}

/// The error that a fault gives before the call does anything.
fn error_of(fault: Fault, cond: Cond) -> Option<ErrorKind> {
    match fault {
        Fault::Transient => Some(ErrorKind::Transient),
        Fault::TimedOut => Some(ErrorKind::TimedOut),
        Fault::NoSpace => Some(ErrorKind::NoSpace),
        Fault::Conflict409 if cond != Cond::None => Some(ErrorKind::CasConflict),
        Fault::Missing404 if cond == Cond::Match => Some(ErrorKind::CasConflict),
        Fault::Precondition412 => match cond {
            Cond::None => None,
            Cond::Free => Some(ErrorKind::AlreadyExists),
            Cond::Match => Some(ErrorKind::CasConflict),
        },
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Rule {
    rule: FaultRule,
    id: u64,
}

impl State {
    /// The first rule of this call that is due and that `want` takes.
    fn due<T>(
        &mut self,
        space: Space,
        op: &'static str,
        want: impl Fn(Fault) -> Option<T>,
    ) -> Option<T> {
        for Rule { rule: r, id } in &mut self.rules {
            if r.times == 0 || r.space != space || r.op != op {
                continue;
            }
            let Some(t) = want(r.fault) else { continue };
            if r.skip > 0 {
                r.skip -= 1;
                continue;
            }
            r.times -= 1;
            *self.fired.entry(*id).or_default() += 1;
            return Some(t);
        }
        None
    }

    /// True when this fault changes this call.
    pub(crate) fn take(&mut self, space: Space, op: &'static str, fault: Fault) -> bool {
        self.due(space, op, |f| (f == fault).then_some(()))
            .is_some()
    }

    /// The faults that stop a call before it does anything.
    pub(crate) fn fail(&mut self, space: Space, op: &'static str, cond: Cond) -> Result<()> {
        match self.due(space, op, |f| {
            error_of(f, cond).map(|k| match (space, k) {
                // A ref has no AlreadyExists.
                (Space::Ref, ErrorKind::AlreadyExists) => ErrorKind::CasConflict,
                _ => k,
            })
        }) {
            Some(kind) => Err(StoreError::with(kind, op, "injected")),
            None => Ok(()),
        }
    }

    /// The end of a call that worked: the answer can get lost.
    pub(crate) fn lost(&mut self, space: Space, op: &'static str) -> Result<()> {
        if self.take(space, op, Fault::LostResponse) {
            return Err(StoreError::with(ErrorKind::Ambiguous, op, "injected"));
        }
        Ok(())
    }

    /// Changes one byte of a read when a rule says so.
    pub(crate) fn corrupt(&mut self, space: Space, op: &'static str, buf: &mut [u8]) -> bool {
        let hit = !buf.is_empty() && self.take(space, op, Fault::CorruptRead);
        if hit {
            let at = self.rng.below(buf.len() as u64) as usize;
            buf[at] ^= 0xff;
        }
        hit
    }

    /// Leaves items out of a page or gives them twice. True when the page
    /// now ends earlier: the next page starts after its last item.
    pub(crate) fn distort<T: Clone>(
        &mut self,
        space: Space,
        op: &'static str,
        items: &mut Vec<T>,
        limit: usize,
    ) -> bool {
        if !items.is_empty() && self.take(space, op, Fault::ListSkips) {
            let out = self.rng.below(items.len() as u64) as usize;
            let rng = &mut self.rng;
            let mut at = 0;
            items.retain(|_| {
                at += 1;
                at - 1 != out && rng.below(2) == 0
            });
        }
        if items.is_empty() || limit < 2 || !self.take(space, op, Fault::ListRepeats) {
            return false;
        }
        let mut out: Vec<T> = Vec::new();
        let mut used = 0;
        for item in items.iter() {
            if out.len() == limit {
                break;
            }
            out.push(item.clone());
            if out.len() < limit && (used == 0 || self.rng.below(2) == 0) {
                out.push(item.clone());
            }
            used += 1;
        }
        let shorter = used < items.len();
        *items = out;
        shorter
    }
}

impl FaultWorld {
    /// True when the space is there and the call is one of it.
    fn knows(&self, space: Space, op: &str) -> bool {
        let there = match space {
            Space::Device => self.device.is_some(),
            Space::Kv => self.kv.is_some(),
            _ => true,
        };
        there && ops(space).contains(&op)
    }
}

impl Faults for FaultWorld {
    fn supports(&self, space: Space, fault: Fault) -> bool {
        ops(space)
            .iter()
            .any(|op| self.knows(space, op) && fits(space, op, fault))
    }

    /// A fault that has no meaning for this call is Unsupported too.
    fn inject(&self, rule: FaultRule) -> Result<RuleId> {
        if !self.knows(rule.space, rule.op) || !fits(rule.space, rule.op, rule.fault) {
            return Err(StoreError::new(ErrorKind::Unsupported, "inject"));
        }
        let mut s = self.state();
        let id = s.last_rule + 1;
        s.last_rule = id;
        s.rules.push(Rule { rule, id });
        Ok(RuleId(id))
    }

    /// The count stays after `clear`.
    fn fired(&self, rule: RuleId) -> u64 {
        self.state().fired.get(&rule.0).copied().unwrap_or(0)
    }

    fn ops_seen(&self) -> Vec<(Space, &'static str, u64)> {
        let s = self.state();
        s.ops.iter().map(|((sp, op), n)| (*sp, *op, *n)).collect()
    }

    fn clear(&self) {
        let mut s = self.state();
        s.rules.clear();
        s.list_page = None;
        s.space_left = None;
        drop(s);
        self.end_holds();
    }

    fn steps(&self) -> u64 {
        self.state().steps
    }

    fn crash_at_step(&self, step: Option<u64>) {
        self.state().crash_at = step;
    }

    /// A hold ends after 10 s at the latest. A caller that was parked when
    /// the world crashed gets Crashed.
    fn hold(&self, space: Space, op: &'static str, on: bool) -> Result<()> {
        if !self.knows(space, op) {
            return Err(StoreError::new(ErrorKind::Unsupported, "hold"));
        }
        self.set_hold(space, op, on);
        Ok(())
    }

    fn parked(&self, space: Space, op: &'static str) -> usize {
        self.state().holds.parked(space, op)
    }

    /// Counts the bytes of blob puts, parts, refs and log records, and the
    /// growth of local files. A removal gives nothing back. A device and a
    /// key-value store have limits of their own.
    fn set_space_left(&self, bytes: Option<u64>) -> Result<()> {
        self.state().space_left = bytes;
        Ok(())
    }

    /// For the lists of blobs, of uploads and of local files. Zero counts
    /// as one.
    fn set_list_page(&self, items: usize) -> Result<()> {
        self.state().list_page = Some(items.max(1));
        Ok(())
    }

    /// An offset past the end is an error of kind Io.
    fn damage(&self, space: Space, name: &str, off: u64) -> Result<()> {
        let op = "damage";
        let mut s = self.state();
        let State {
            payload,
            blobs,
            refs,
            log,
            local,
            ..
        } = &mut *s;
        let not_found = || StoreError::new(ErrorKind::NotFound, op);
        let inside = |len: u64| if off < len { Ok(()) } else { Err(past_end(op)) };
        match space {
            Space::Blob | Space::Ref => {
                let table = match space {
                    Space::Blob => &mut blobs.table,
                    _ => refs,
                };
                inside(table.get(name).ok_or_else(not_found)?.data.len())?;
                table.change(name, |v| -> Result<Value> {
                    Ok(Value {
                        data: Arc::new(payload.flip(&v.data, off)?),
                        version: v.version,
                    })
                })?;
            }
            Space::Log => {
                let at: u64 = name.parse().map_err(|_| not_found())?;
                let rec = log.records.get_mut(&at).ok_or_else(not_found)?;
                inside(rec.len())?;
                *rec = Arc::new(payload.flip(rec, off)?);
            }
            Space::Local => {
                let file = local.names.get(name).ok_or_else(not_found)?;
                let mut f = file.lock().unwrap();
                inside(f.now.len())?;
                f.now = payload.flip(&f.now, off)?;
                f.durable = payload.flip(&f.durable, off)?;
            }
            Space::Device | Space::Kv => {
                return Err(StoreError::new(ErrorKind::Unsupported, op));
            }
        }
        Ok(())
    }

    /// A log record has its position as its name. A device and a key-value
    /// store have no names here.
    fn names(&self, space: Space) -> Vec<String> {
        use std::ops::Bound::Unbounded;
        let s = self.state();
        match space {
            Space::Blob => s
                .blobs
                .table
                .range(Unbounded)
                .map(|(k, _)| k.clone())
                .collect(),
            Space::Ref => s.refs.range(Unbounded).map(|(k, _)| k.clone()).collect(),
            Space::Log => s
                .log
                .records
                .keys()
                .map(|at| crate::log::name(*at))
                .collect(),
            Space::Local => s
                .local
                .names
                .range(Unbounded)
                .map(|(k, _)| k.clone())
                .collect(),
            Space::Device | Space::Kv => Vec::new(),
        }
    }
}
