//! The ref actor of the crash rounds and its oracle (Phase 36, OPS-02).
//!
//! `crash_load refs` runs the ref and pin commands of `slicefs` against the
//! store of a live mount while the file load runs: `root create`, `root
//! clone` (a branch or `--kind tag`), `root delete`, `root commit -m` (half of
//! them with `--snapshot --name`), `pin add --ref <main>`, `pin add <hash>` (a
//! hash that a ref names) and `pin rm`. `<main>` is the branch that the mount
//! writes (`--main`; the name of the host). A ref command is one swap of the
//! engine, so it runs in the client beside the mount; only `root commit` goes
//! through the `ctl/` spool of the mount. The actor makes no `root set`,
//! `root unset` or default change (the store refuses them). The journal of
//! the actor is a text file outside the mount, one record per line, each
//! record synced:
//!
//! - `S <k> <op> <args>`: before command k ([`RefOp::text`])
//! - `D <k> <out>...`: after command k ended with exit 0, the printed values
//!   ([`RefOp::outputs`]: the ID and the target of a new ref, the removed
//!   ID, the commit hash, and the tag ID of a snapshot)
//! - `E <k> <status> <text>`: command k failed (the exit status and the
//!   error text on one line); it is the last record
//!
//! A last record with no line end counts as absent, as in the file journal.
//!
//! The model of the actor (`refs.model`) has one line `<ref id> <name>
//! <kind> <target>` for each ref of the actor that a check found, and one
//! line `maybe <kind> <name>` for each tag or pin of a command in flight at
//! an earlier crash that no check found yet ([`Maybe`]). The names
//! of the actor are `r<R>-<k>` (round R, command k), and `c<R>-<k>` for the
//! tag of a snapshot, so a name tells where a ref came from.
//!
//! `crash_load refs-check` is the oracle after a crash ([`check`]).
//! `crash_load watch` and `crash_load live` read the requests in `ctl/`
//! ([`op_label`]): the kill on sight and the `live=` field of a round.

use crate::content::Rng;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The most refs of its own that the actor keeps. At the bound it only
/// removes (Pitfall P6: no growth of the registry over many rounds).
pub const BOUND: usize = 16;

/// The texts of the two `Gone` errors of `ctl::send` (crates/slicefs-cli/src/ctl.rs).
/// With one of them the command may or may not have run.
pub const GONE_TEXTS: [&str; 2] = ["ended before it answered request", "are gone with no answer"];

/// The command classes that a kill on sight looks for, one per round
/// ([`want_of`]). Only a commit goes through the `ctl/` spool of the mount
/// (the other ref commands are single swaps of the engine that run in the
/// client, so no request of theirs can be seen live).
pub const CLASSES: [&str; 2] = ["commit", "snapshot"];

/// A command of the actor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefOp {
    /// `root create --name <name>`.
    Create { name: String },
    /// `root clone <source> --name <name>`, with `--kind tag` when `tag`.
    Clone { name: String, tag: bool, source: String },
    /// `root delete <id>` of a branch or a tag of the actor.
    Delete { id: String },
    /// `root commit -m r<R>-<k>` of the mounted ref (main). `before` is the
    /// target of main that `root log` read before the command (`-` when it
    /// did not read).
    Commit { before: String },
    /// `root commit -m r<R>-<k> --snapshot --name <name>`.
    Snapshot { name: String, before: String },
    /// `pin add --ref main --name <name>`.
    PinRef { name: String },
    /// `pin add <hash> --name <name>`: the target of `t0` or of a tag of the
    /// actor.
    PinHash { name: String, hash: String },
    /// `pin rm <id>` of a pin of the actor.
    PinRm { id: String },
}

impl RefOp {
    /// The label of the command: the word of its `S` record, and the label
    /// of its request in `ctl/` ([`op_label`]).
    pub fn label(&self) -> &'static str {
        match self {
            RefOp::Create { .. } => "create",
            RefOp::Clone { tag: false, .. } => "clone",
            RefOp::Clone { tag: true, .. } => "clone-tag",
            RefOp::Delete { .. } => "delete",
            RefOp::Commit { .. } => "commit",
            RefOp::Snapshot { .. } => "snapshot",
            RefOp::PinRef { .. } => "pin-ref",
            RefOp::PinHash { .. } => "pin-hash",
            RefOp::PinRm { .. } => "pin-rm",
        }
    }

    /// The text of the `S` record after the number.
    pub fn text(&self) -> String {
        let args = match self {
            RefOp::Create { name } | RefOp::PinRef { name } => name.clone(),
            RefOp::Clone { name, source, .. } => format!("{name} {source}"),
            RefOp::Delete { id } | RefOp::PinRm { id } => id.clone(),
            RefOp::Commit { before } => before.clone(),
            RefOp::Snapshot { name, before } => format!("{name} {before}"),
            RefOp::PinHash { name, hash } => format!("{name} {hash}"),
        };
        format!("{} {args}", self.label())
    }

    /// Parses the text of an `S` record after the number.
    pub fn parse(s: &str) -> Option<RefOp> {
        let w: Vec<&str> = s.split(' ').collect();
        if w.iter().any(|x| x.is_empty()) {
            return None;
        }
        let o = |x: &str| x.to_string();
        Some(match w.as_slice() {
            ["create", n] => RefOp::Create { name: o(n) },
            ["clone", n, src] => RefOp::Clone { name: o(n), tag: false, source: o(src) },
            ["clone-tag", n, src] => RefOp::Clone { name: o(n), tag: true, source: o(src) },
            ["delete", id] => RefOp::Delete { id: o(id) },
            ["commit", b] => RefOp::Commit { before: o(b) },
            ["snapshot", n, b] => RefOp::Snapshot { name: o(n), before: o(b) },
            ["pin-ref", n] => RefOp::PinRef { name: o(n) },
            ["pin-hash", n, h] => RefOp::PinHash { name: o(n), hash: o(h) },
            ["pin-rm", id] => RefOp::PinRm { id: o(id) },
            _ => return None,
        })
    }

    /// The count of values in the `D` record of the command.
    pub fn outputs(&self) -> usize {
        match self {
            RefOp::Delete { .. } | RefOp::PinRm { .. } | RefOp::Commit { .. } => 1,
            _ => 2,
        }
    }

    /// The ref that the command makes: its name and kind.
    fn made(&self) -> Option<(&str, &'static str)> {
        match self {
            RefOp::Create { name } | RefOp::Clone { name, tag: false, .. } => Some((name, "branch")),
            RefOp::Clone { name, tag: true, .. } | RefOp::Snapshot { name, .. } => Some((name, "tag")),
            RefOp::PinRef { name } | RefOp::PinHash { name, .. } => Some((name, "pin")),
            _ => None,
        }
    }

    /// The ref that the command removes.
    fn removed(&self) -> Option<&str> {
        match self {
            RefOp::Delete { id } | RefOp::PinRm { id } => Some(id),
            _ => None,
        }
    }
}

/// The class of a label ([`CLASSES`], or the label itself): both kinds of
/// clone are `clone`, both kinds of pin add are `pin-add`.
pub fn class_of(label: &str) -> &str {
    match label {
        "clone-tag" => "clone",
        "pin-ref" | "pin-hash" => "pin-add",
        l => l,
    }
}

/// The class that a kill on sight looks for, from `sight_before`, the count
/// of kill-on-sight rounds of the run before this round: the sight rounds
/// of a run take the classes in turn.
pub fn want_of(sight_before: u64) -> &'static str {
    CLASSES[(sight_before % CLASSES.len() as u64) as usize]
}

/// How a command of the journal ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// No `D` or `E` record: the command was in flight at the crash.
    Open,
    /// `D <k> <out>...`.
    Done(Vec<String>),
    /// `E <k> <status> <text>`.
    Failed(i32, String),
}

/// One command of a parsed journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub op: RefOp,
    pub end: End,
}

/// The journal writer: each record in one write call, then a data sync
/// (Pitfall P5: a `D` that is not synced can be lost).
pub struct Writer {
    f: File,
}

impl Writer {
    pub fn create(path: &Path) -> io::Result<Self> {
        let f = OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
        Ok(Writer { f })
    }

    fn line(&mut self, s: &str) -> io::Result<()> {
        self.f.write_all(format!("{s}\n").as_bytes())?;
        self.f.sync_data()
    }

    pub fn start(&mut self, k: u64, op: &RefOp) -> io::Result<()> {
        self.line(&format!("S {k} {}", op.text()))
    }

    pub fn done(&mut self, k: u64, out: &[String]) -> io::Result<()> {
        self.line(&format!("D {k} {}", out.join(" ")))
    }

    pub fn failed(&mut self, k: u64, status: i32, text: &str) -> io::Result<()> {
        self.line(&format!("E {k} {status} {}", one_line(text)))
    }
}

/// The text on one line: line ends become ` | `, and leading and trailing
/// white space goes.
pub fn one_line(s: &str) -> String {
    s.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" | ")
}

/// Parses a journal of the actor. Command k is `steps[k - 1]`. A last
/// record with no line end is dropped; any other bad record is an error.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let text = if text.is_empty() || text.ends_with('\n') { text } else { &text[..text.rfind('\n').map_or(0, |i| i + 1)] };
    let mut steps: Vec<Step> = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        if matches!(steps.last(), Some(Step { end: End::Failed(..), .. })) {
            return Err(format!("line {n}: a record after the E record"));
        }
        let mut w = l.splitn(3, ' ');
        let (kind, knum, rest) = (w.next().unwrap_or(""), w.next().unwrap_or(""), w.next().unwrap_or(""));
        let k: usize = knum.parse().map_err(|e| format!("line {n}: bad number in {l:?}: {e}"))?;
        match kind {
            "S" => {
                if k != steps.len() + 1 {
                    return Err(format!("line {n}: S {k} after S {}", steps.len()));
                }
                if steps.last().is_some_and(|s| s.end == End::Open) {
                    return Err(format!("line {n}: S {k} while command {} has no end", steps.len()));
                }
                let op = RefOp::parse(rest).ok_or_else(|| format!("line {n}: bad command: {l}"))?;
                steps.push(Step { op, end: End::Open });
            }
            "D" | "E" => {
                let count = steps.len();
                let Some(last) = steps.last_mut().filter(|s| k == count && s.end == End::Open) else {
                    return Err(format!("line {n}: {kind} {k} is not the end of the last open command"));
                };
                last.end = if kind == "D" {
                    let out: Vec<String> = rest.split(' ').map(str::to_string).collect();
                    if out.len() != last.op.outputs() || out.iter().any(String::is_empty) {
                        return Err(format!("line {n}: bad D record for {}: {l}", last.op.label()));
                    }
                    End::Done(out)
                } else {
                    let (st, t) = rest.split_once(' ').unwrap_or((rest, ""));
                    End::Failed(st.parse().map_err(|e| format!("line {n}: bad status in {l:?}: {e}"))?, t.to_string())
                };
            }
            _ => return Err(format!("line {n}: bad record: {l}")),
        }
    }
    Ok(steps)
}

/// A ref of `slicefs --json root list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub name: Option<String>,
    pub kind: String,
    pub target: String,
}

/// Parses the output of `slicefs --json root list`.
pub fn parse_listing(json: &str) -> Result<Vec<Listed>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("root list: {e}"))?;
    let refs = v.get("refs").and_then(|r| r.as_array()).ok_or("root list: no refs array")?;
    refs.iter()
        .map(|r| {
            let s = |key: &str| r.get(key).and_then(|x| x.as_str()).map(str::to_string);
            Ok(Listed {
                id: s("id").ok_or("root list: a ref with no id")?,
                name: s("name"),
                kind: s("kind").ok_or("root list: a ref with no kind")?,
                target: s("target").ok_or("root list: a ref with no target")?,
            })
        })
        .collect()
}

/// The first-parent chain of a ref, from `slicefs --json root log`: the
/// commit hashes, newest first, and the pruned parent at which the walk
/// ended, if any.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Chain {
    pub commits: Vec<String>,
    pub gone: Option<String>,
}

/// The parent links of the commits of the mounts: commit hash to the hash of
/// its first parent, from the `[commit-cut]` lines of the mount log.
pub type Links = HashMap<String, String>;

/// Parses the links of a mount log: each line with `[commit-cut]` and the
/// fields `commit=<hash> parent=<hash>` (filesystem.rs `commit_cut_line`)
/// gives one link. A line with `parent=-` (no new commit object) and every
/// other line give none. The log is read line by line.
pub fn parse_links(r: impl BufRead) -> io::Result<Links> {
    let mut links = Links::new();
    for line in r.split(b'\n') {
        let line = line?;
        let line = String::from_utf8_lossy(&line);
        if !line.contains("[commit-cut]") {
            continue;
        }
        let field = |name: &str| line.split(' ').find_map(|w| w.strip_prefix(name)).filter(|v| !v.is_empty());
        if let (Some(c), Some(p)) = (field("commit="), field("parent="))
            && p != "-"
        {
            links.insert(c.to_string(), p.to_string());
        }
    }
    Ok(links)
}

/// Parses the output of `slicefs --json root log`.
pub fn parse_chain(json: &str) -> Result<Chain, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("root log: {e}"))?;
    let commits = v.get("commits").and_then(|c| c.as_array()).ok_or("root log: no commits array")?;
    let commits = commits
        .iter()
        .map(|c| c.get("commit").and_then(|h| h.as_str()).map(str::to_string).ok_or("root log: a commit with no hash"))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Chain { commits, gone: v.get("gone").and_then(|p| p.as_str()).map(str::to_string) })
}

/// A ref of the actor in its model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Own {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub target: String,
}

/// A tag or a pin that a command in flight at an earlier crash may still
/// make. A writer of a tag or a pin saves the tag in `committing` of its
/// lease before the create-once swap; when the writer dies between the two,
/// a later end of its dead lease makes the tag (`finish_tag` of the engine:
/// a collector, also the offline gc after the ref check). So the ref can
/// come in any later round, with the name and the kind of that command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Maybe {
    pub name: String,
    pub kind: String,
}

/// The first word of a [`Maybe`] line. The name is the last word, not the
/// third: `crash.sh` takes the first word of each line whose third word is
/// `tag` or `pin` as the ID of a ref to mount.
const MAYBE: &str = "maybe";

/// Parses a model of the actor: one line `<ref id> <name> <kind> <target>`
/// per ref. The [`Maybe`] lines are not refs ([`parse_maybe`]).
pub fn parse_model(text: &str) -> Result<Vec<Own>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| l.split(' ').next() != Some(MAYBE))
        .map(|(i, l)| match l.split(' ').collect::<Vec<_>>().as_slice() {
            [id, name, kind, target] if [id, name, kind, target].iter().all(|x| !x.is_empty()) => {
                Ok(Own { id: id.to_string(), name: name.to_string(), kind: kind.to_string(), target: target.to_string() })
            }
            _ => Err(format!("model line {}: not `<ref id> <name> <kind> <target>`: {l}", i + 1)),
        })
        .collect()
}

/// The text of a model.
pub fn model_text(m: &[Own]) -> String {
    m.iter().map(|o| format!("{} {} {} {}\n", o.id, o.name, o.kind, o.target)).collect()
}

/// Parses the [`Maybe`] lines of a model: `maybe <kind> <name>`, the kind
/// `tag` or `pin`.
pub fn parse_maybe(text: &str) -> Result<Vec<Maybe>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| l.split(' ').next() == Some(MAYBE))
        .map(|(i, l)| match l.split(' ').collect::<Vec<_>>().as_slice() {
            [_, kind @ ("tag" | "pin"), name] if is_actor_name(name) => Ok(Maybe { name: name.to_string(), kind: kind.to_string() }),
            _ => Err(format!("model line {}: not `{MAYBE} <tag|pin> <name>`: {l}", i + 1)),
        })
        .collect()
}

/// The text of the [`Maybe`] lines of a model.
pub fn maybe_text(m: &[Maybe]) -> String {
    m.iter().map(|x| format!("{MAYBE} {} {}\n", x.kind, x.name)).collect()
}

/// A name of the actor: `r<digits>-<digits>` or `c<digits>-<digits>`.
pub fn is_actor_name(name: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix('r')
        .or_else(|| name.strip_prefix('c'))
        .and_then(|t| t.split_once('-'))
        .is_some_and(|(a, b)| digits(a) && digits(b))
}

/// The result of [`check`].
#[derive(Debug, Default)]
pub struct Outcome {
    /// Each rule that did not hold; empty when the check passes.
    pub reasons: Vec<String>,
    /// The refs of the actor in the listing, in listing order.
    pub model_out: Vec<Own>,
    /// The tags and pins that may still come ([`Maybe`]): those of the
    /// model in that are not listed, and the one of the command in flight
    /// when it is not listed.
    pub maybe_out: Vec<Maybe>,
    /// The `D` count.
    pub d: usize,
    /// The `S` count.
    pub s: usize,
    /// The label of the command in flight at the crash, if any: an `S` with
    /// no `D` or `E`, or an `E` with a `Gone` text.
    pub inflight: Option<&'static str>,
    /// The acknowledged commits that passed through the links of the mount
    /// log, past a pruned parent ([`commit_rule`], [`CommitPass::Linked`]).
    pub linked: usize,
}

impl Outcome {
    pub fn pass(&self) -> bool {
        self.reasons.is_empty()
    }
}

/// How an acknowledged commit `h` passed [`commit_rule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitPass {
    /// `h` is the target of main, in its chain, or the pruned parent at the
    /// end of the chain: the store shows the link.
    InChain,
    /// The parent links of the mount log lead from the pruned parent at the
    /// end of the chain to `h`.
    Linked,
}

/// CONTEXT [Oracle] 4: the commit `h` that `root commit` printed, against
/// the chain of main in the crashed store and the parent links of the mount
/// log. `before` is the target of main before the request (`-` when
/// unknown). The rule passes only when it shows that `h` is the target of
/// main or an ancestor of it:
/// - `h` is in the chain, or is the pruned parent at its end;
/// - or, past the pruned parent, the links of the log lead to `h`.
///
/// A parent is weak: a GC frees a commit that main moved past, so the walk
/// in the store ends at the first pruned parent. Each commit of a mount logs
/// its link (`[commit-cut] ... commit=<hash> parent=<hash>`), so the log
/// carries the chain on. The rule fails when `before` is in the chain or on
/// the links before `h` (main is at the commit before the request or
/// behind it: the acknowledged commit is lost), and when the chain or the
/// links end before `h`.
pub fn commit_rule(h: &str, before: &str, chain: &Chain, links: &Links) -> Result<CommitPass, String> {
    let lost = || format!("main is at {before}, the commit before the request, or behind it: the acknowledged commit {h} is lost");
    if chain.commits.iter().any(|c| c == h) {
        return Ok(CommitPass::InChain);
    }
    if chain.commits.iter().any(|c| c == before) {
        return Err(lost());
    }
    let Some(pruned) = &chain.gone else {
        return Err(format!("the acknowledged commit {h} is not in the chain of main ({} commits, to the first commit)", chain.commits.len()));
    };
    if pruned == h {
        return Ok(CommitPass::InChain);
    }
    // Each step takes a link of the log, so a walk longer than the log loops.
    let mut x = pruned;
    for _ in 0..=links.len() {
        if x == before {
            return Err(lost());
        }
        x = links.get(x).ok_or_else(|| {
            format!(
                "the acknowledged commit {h} is not in the chain of main ({} commits, then the pruned {pruned}), and the mount log names no parent of {x}",
                chain.commits.len()
            )
        })?;
        if x == h {
            return Ok(CommitPass::Linked);
        }
    }
    Err(format!("the parent links of the mount log loop after {pruned}; the acknowledged commit {h} is not reached"))
}

/// The oracle of the refs after a crash (CONTEXT [Oracle] 1 to 5):
/// - a create, clone, snapshot or pin add with a `D` gives a ref with the
///   printed ID, the name of the `S` record, its kind and the printed
///   target, when no later command of the journal removes it;
/// - a `pin add <hash>` printed the asked hash as its target;
/// - a delete or pin rm with a `D` printed the asked ID and leaves no ref
///   of that ID;
/// - each commit with a `D` passes [`commit_rule`] on `chain`, the chain of
///   main in a copy of the crashed store, and `links`, the parent links of
///   the mount log;
/// - the one command in flight (an `S` with no `D` or `E`, or an `E` with a
///   `Gone` text) may have run or not; a tag or a pin that it makes and that
///   is not listed may still come later, so it goes to `maybe_out`
///   ([`Maybe`]) until a check lists it;
/// - an `E` with another text is a fault;
/// - a ref of the model in (earlier rounds) that this journal did not
///   remove is still there, with its kind and target;
/// - no ref of the actor is there that the actor did not make: each listed
///   actor name is in the model in, has a `D`, is the name of the
///   command in flight, or is a [`Maybe`] of `maybe_in` with its kind.
pub fn check(steps: &[Step], listing: &[Listed], model_in: &[Own], maybe_in: &[Maybe], chain: Option<&Chain>, links: &Links) -> Outcome {
    let mut o = Outcome { s: steps.len(), ..Outcome::default() };
    let listed = |id: &str| listing.iter().find(|l| l.id == id);
    // The refs that this journal made or removed for certain, its
    // acknowledged commits, and the command in flight.
    struct Made<'a> {
        id: &'a str,
        name: &'a str,
        kind: &'static str,
        target: &'a str,
        k: usize,
    }
    let mut made: Vec<Made> = Vec::new();
    let mut removed: Vec<&str> = Vec::new();
    let mut commits: Vec<(usize, &str, &str)> = Vec::new();
    let mut inflight: Option<&RefOp> = None;
    for (i, st) in steps.iter().enumerate() {
        let k = i + 1;
        match &st.end {
            End::Done(out) => {
                o.d += 1;
                if let Some(id) = st.op.removed() {
                    if out[0] != id {
                        o.reasons.push(format!("command {k} ({}) printed the ID {}", st.op.text(), out[0]));
                    }
                    removed.push(id);
                    if listed(id).is_some() {
                        o.reasons.push(format!("removed ref {id} is back (command {k})"));
                    }
                }
                if let RefOp::Commit { before } | RefOp::Snapshot { before, .. } = &st.op {
                    commits.push((k, &out[0], before));
                }
                if let RefOp::PinHash { hash, .. } = &st.op
                    && out[1] != *hash
                {
                    o.reasons.push(format!("command {k} ({}) pinned {}, not the asked {hash}", st.op.text(), out[1]));
                }
                if let Some((name, kind)) = st.op.made() {
                    let (id, target) = match &st.op {
                        RefOp::Snapshot { .. } => (&out[1], &out[0]),
                        _ => (&out[0], &out[1]),
                    };
                    made.push(Made { id, name, kind, target, k });
                }
            }
            End::Open => inflight = Some(&st.op),
            End::Failed(status, text) => {
                if GONE_TEXTS.iter().any(|g| text.contains(g)) {
                    inflight = Some(&st.op);
                } else {
                    o.reasons.push(format!("command {k} ({}) failed with status {status}: {text}", st.op.text()));
                }
            }
        }
    }
    o.inflight = inflight.map(RefOp::label);
    let inflight_removal = inflight.and_then(RefOp::removed);
    let gone_now = |id: &str| removed.contains(&id) || inflight_removal == Some(id);
    // A later removal of this journal decides for a ref that it made.
    for m in &made {
        if gone_now(m.id) {
            continue;
        }
        let what = format!("acknowledged ref {}", m.id);
        match listed(m.id) {
            None => o.reasons.push(format!("{what} is gone (command {}: {} {})", m.k, m.kind, m.name)),
            Some(l) if l.name.as_deref() != Some(m.name) => {
                o.reasons.push(format!("{what} has the name {}, not {}", l.name.as_deref().unwrap_or("(none)"), m.name));
            }
            Some(l) if l.kind != m.kind => o.reasons.push(format!("{what} is a {}, not a {}", l.kind, m.kind)),
            Some(l) if l.target != m.target => o.reasons.push(format!("{what} has the target {}, not {}", l.target, m.target)),
            Some(_) => {}
        }
    }
    for m in model_in {
        if gone_now(&m.id) {
            continue;
        }
        match listed(&m.id) {
            None => o.reasons.push(format!("ref {} ({}) of an earlier round is gone", m.id, m.name)),
            Some(l) if l.kind != m.kind || l.target != m.target => o.reasons.push(format!(
                "ref {} ({}) of an earlier round is a {} at {}, not a {} at {}",
                m.id, m.name, l.kind, l.target, m.kind, m.target
            )),
            Some(_) => {}
        }
    }
    let inflight_name = inflight.and_then(RefOp::made).map(|(n, _)| n);
    for l in listing {
        let Some(name) = l.name.as_deref().filter(|n| is_actor_name(n)) else { continue };
        let known = model_in.iter().any(|m| m.id == l.id)
            || made.iter().any(|m| m.id == l.id)
            || inflight_name == Some(name)
            || maybe_in.iter().any(|m| m.name == name && m.kind == l.kind);
        if !known {
            o.reasons.push(format!("ref {} ({name}) was not made by the actor", l.id));
        }
        o.model_out.push(Own { id: l.id.clone(), name: name.to_string(), kind: l.kind.clone(), target: l.target.clone() });
    }
    // A branch is made in one swap; a tag or a pin of a dead writer can come
    // after this check (see [`Maybe`]).
    let not_listed = |name: &str| !listing.iter().any(|l| l.name.as_deref() == Some(name));
    o.maybe_out = maybe_in.iter().filter(|m| not_listed(&m.name)).cloned().collect();
    if let Some((name, kind)) = inflight.and_then(RefOp::made)
        && matches!(kind, "tag" | "pin")
        && not_listed(name)
    {
        o.maybe_out.push(Maybe { name: name.to_string(), kind: kind.to_string() });
    }
    for (k, h, before) in commits {
        match chain.map(|c| commit_rule(h, before, c, links)) {
            None => o.reasons.push(format!("command {k} (commit {h}): no chain of main from a crashed copy")),
            Some(Ok(CommitPass::InChain)) => {}
            Some(Ok(CommitPass::Linked)) => o.linked += 1,
            Some(Err(e)) => o.reasons.push(format!("command {k}: {e}")),
        }
    }
    o
}

/// The text of the model that the next round reads, from a check that passed.
pub fn next_model(o: &Outcome) -> String {
    model_text(&o.model_out) + &maybe_text(&o.maybe_out)
}

/// The setup tag (31-REVIEW IN-06): exactly one ref has the name `name`;
/// it is a tag, and its target is `target`.
pub fn check_tag(listing: &[Listed], name: &str, target: &str) -> Result<(), String> {
    let found: Vec<&Listed> = listing.iter().filter(|l| l.name.as_deref() == Some(name)).collect();
    match found.as_slice() {
        [] => Err(format!("no ref named {name}")),
        [l] if l.kind != "tag" => Err(format!("ref {} ({name}) is a {}, not a tag", l.id, l.kind)),
        [l] if l.target != target => Err(format!("tag {name} has the target {}, not {target}", l.target)),
        [_] => Ok(()),
        _ => Err(format!("{} refs are named {name}", found.len())),
    }
}

/// The next command. The classes are create, clone, delete, commit,
/// snapshot, pin add and pin rm, each with the same weight among the
/// classes that are allowed now: delete needs a branch or a tag of the
/// actor, pin rm a pin of the actor; at the bound only delete and pin rm
/// are allowed, below it every other class. A clone is a branch or a tag
/// (half and half) of `main`, `t0` or a ref of the actor; a pin add is
/// `--ref main` or the hash of `t0` (`t0_target`) or of a tag of the actor
/// (half and half). The `before` of a commit is empty: the actor reads it
/// just before the command.
pub fn draw(rng: &mut Rng, own: &[Own], main: &str, t0_target: &str, round: u64, k: u64) -> RefOp {
    let name = format!("r{round}-{k}");
    let refs: Vec<&Own> = own.iter().filter(|o| o.kind != "pin").collect();
    let pins: Vec<&Own> = own.iter().filter(|o| o.kind == "pin").collect();
    let full = own.len() >= BOUND;
    let classes: Vec<&str> = ["create", "clone", "delete", "commit", "snapshot", "pin-add", "pin-rm"]
        .into_iter()
        .filter(|c| match *c {
            "delete" => !refs.is_empty(),
            "pin-rm" => !pins.is_empty(),
            _ => !full,
        })
        .collect();
    let pick = |rng: &mut Rng, n: usize| rng.below(n as u64) as usize;
    match classes[pick(rng, classes.len())] {
        "create" => RefOp::Create { name },
        "clone" => {
            let tag = rng.below(2) == 0;
            let i = pick(rng, own.len() + 2);
            let source = match i {
                0 => main.to_string(),
                1 => "t0".to_string(),
                _ => own[i - 2].id.clone(),
            };
            RefOp::Clone { name, tag, source }
        }
        "delete" => RefOp::Delete { id: refs[pick(rng, refs.len())].id.clone() },
        "commit" => RefOp::Commit { before: String::new() },
        "snapshot" => RefOp::Snapshot { name: format!("c{round}-{k}"), before: String::new() },
        "pin-add" if rng.below(2) == 0 => RefOp::PinRef { name },
        "pin-add" => {
            let tags: Vec<&str> = std::iter::once(t0_target).chain(own.iter().filter(|o| o.kind == "tag").map(|o| o.target.as_str())).collect();
            RefOp::PinHash { name, hash: tags[pick(rng, tags.len())].to_string() }
        }
        _ => RefOp::PinRm { id: pins[pick(rng, pins.len())].id.clone() },
    }
}

/// The label of a request body in `ctl/` (the JSON of `ctl::Request`): the
/// labels of [`RefOp::label`], or the name of another op (`list`, `set`).
pub fn op_label(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let op = v.get("op")?;
    if let Some(unit) = op.as_str() {
        return Some(unit.to_string());
    }
    let (key, x) = op.as_object()?.iter().next()?;
    let s = |f: &str| x.get(f).and_then(|y| y.as_str());
    Some(
        match key.as_str() {
            "clone" if s("kind") == Some("tag") => "clone-tag",
            "commit" if x.get("snapshot").and_then(|b| b.as_bool()) == Some(true) => "snapshot",
            "pin_add" if s("hash").is_some() => "pin-hash",
            "pin_add" => "pin-ref",
            "pin_rm" => "pin-rm",
            other => other,
        }
        .to_string(),
    )
}

/// The labels of the requests that run now: the `<id>.running` files of
/// `ctl`, in name order. A file that is gone before it reads is left out;
/// a body that does not parse is `unknown`.
pub fn running_labels(ctl: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(ctl) else { return Vec::new() };
    let mut names: Vec<std::path::PathBuf> =
        entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "running")).collect();
    names.sort();
    names
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .map(|body| op_label(&body).unwrap_or_else(|| "unknown".to_string()))
        .collect()
}

/// Polls `ctl` every 200 microseconds until a request of the class `want`
/// (or of any class, with `any`) runs, and gives its label; `None` at the
/// limit.
pub fn watch(ctl: &Path, want: &str, limit: Duration) -> Option<String> {
    let t = Instant::now();
    loop {
        if let Some(l) = running_labels(ctl).into_iter().find(|l| want == "any" || class_of(l) == want) {
            return Some(l);
        }
        if t.elapsed() >= limit {
            return None;
        }
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// The state of a process from the text of `/proc/<pid>/stat`: true when it
/// is a zombie (`Z`) or dead (`X`, `x`). A daemon that `kill -9` ended is a
/// zombie until the driver reaps it, and `kill -0` still finds a zombie.
pub fn stat_is_gone(stat: &str) -> bool {
    let state = stat.rfind(')').and_then(|i| stat[i + 1..].split_whitespace().next());
    !matches!(state, Some(s) if !matches!(s, "Z" | "X" | "x"))
}

/// The daemon still runs: on Linux from `/proc/<pid>/stat` (a zombie is
/// gone); with no `/proc` (a test host), from `kill -0`.
fn daemon_alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => !stat_is_gone(&stat),
        Err(_) if Path::new("/proc/self/stat").exists() => false,
        Err(_) => Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().is_ok_and(|s| s.success()),
    }
}

/// The arguments of `crash_load refs`.
pub struct ActorArgs<'a> {
    pub bin: &'a Path,
    pub store: &'a Path,
    pub seed: u64,
    pub round: u64,
    pub journal: &'a Path,
    pub model_in: &'a Path,
    /// The name of the mounted branch (the name of the host; the actor calls it main).
    pub main: &'a str,
    pub daemon_pid: u32,
    /// The target of the setup tag `t0`, for `pin add <hash>`.
    pub tag_target: &'a str,
}

/// The arguments of the command line of `op` (after `slicefs --json`).
pub fn command_args(op: &RefOp, store: &Path, main: &str, round: u64, k: u64) -> Vec<std::ffi::OsString> {
    let (group, verb) = match op {
        RefOp::Create { .. } => ("root", "create"),
        RefOp::Clone { .. } => ("root", "clone"),
        RefOp::Delete { .. } => ("root", "delete"),
        RefOp::Commit { .. } | RefOp::Snapshot { .. } => ("root", "commit"),
        RefOp::PinRef { .. } | RefOp::PinHash { .. } => ("pin", "add"),
        RefOp::PinRm { .. } => ("pin", "rm"),
    };
    let mut a: Vec<std::ffi::OsString> = vec![group.into(), verb.into(), store.into()];
    let mut add = |xs: &[&str]| a.extend(xs.iter().map(std::ffi::OsString::from));
    let msg = format!("r{round}-{k}");
    match op {
        RefOp::Create { name } => add(&["--name", name]),
        RefOp::Clone { name, tag, source } => {
            add(&[source, "--name", name]);
            if *tag {
                add(&["--kind", "tag"]);
            }
        }
        RefOp::Delete { id } | RefOp::PinRm { id } => add(&[id]),
        RefOp::Commit { .. } => add(&["-m", &msg]),
        RefOp::Snapshot { name, .. } => add(&["-m", &msg, "--snapshot", "--name", name]),
        RefOp::PinRef { name } => add(&["--ref", main, "--name", name]),
        RefOp::PinHash { name, hash } => add(&[hash, "--name", name]),
    }
    a
}

/// The values of the `D` record from the JSON output of a command that
/// ended with exit 0 ([`RefOp::outputs`]).
pub fn printed(op: &RefOp, stdout: &str) -> Option<Vec<String>> {
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).ok()?;
    let keys: &[&str] = match op {
        RefOp::Delete { .. } => &["deleted"],
        RefOp::PinRm { .. } => &["removed"],
        RefOp::Commit { .. } => &["commit"],
        RefOp::Snapshot { .. } => &["commit", "tag"],
        _ => &["id", "target"],
    };
    keys.iter().map(|k| v.get(*k).and_then(|x| x.as_str()).map(str::to_string)).collect()
}

/// The target of main now, from `root log` (no lock, no ctl request), or
/// `-` when it does not read.
fn main_target(bin: &Path, store: &Path, main: &str) -> String {
    slicefs(bin, &["--json".as_ref(), "root".as_ref(), "log".as_ref(), store.as_os_str(), main.as_ref()])
        .and_then(|out| parse_chain(&out))
        .ok()
        .and_then(|c| c.commits.into_iter().next())
        .unwrap_or_else(|| "-".to_string())
}

/// Runs the actor until the driver kills it, the daemon is gone (exit 3) or
/// a command fails (exit 3 for a `Gone` text, 1 for any other text). In the
/// kill mode the driver freezes the process group of the actor (SIGSTOP)
/// before it kills the daemon, and kills the group later, so no command of
/// the actor starts after the kill and runs offline beside the copy and the
/// remount (Pitfall P4, review WR-02). The check of the daemon before each
/// command alone cannot do that: a kill can come between the check and the
/// start of the command.
pub fn run_actor(a: &ActorArgs) -> Result<u8, String> {
    let text = std::fs::read_to_string(a.model_in).map_err(|e| format!("{}: {e}", a.model_in.display()))?;
    let mut own = parse_model(&text).map_err(|e| format!("{}: {e}", a.model_in.display()))?;
    let mut w = Writer::create(a.journal).map_err(|e| format!("{}: {e}", a.journal.display()))?;
    let jerr = |e: io::Error| format!("{}: {e}", a.journal.display());
    let mut rng = Rng::new(a.seed ^ 0x0052_4546_5341_4354);
    let mut k = 0;
    loop {
        k += 1;
        let mut op = draw(&mut rng, &own, a.main, a.tag_target, a.round, k);
        if let RefOp::Commit { before } | RefOp::Snapshot { before, .. } = &mut op {
            *before = main_target(a.bin, a.store, a.main);
        }
        // The check comes last, just before the command (the `root log` of
        // a commit takes time). It ends the actor when the daemon ended
        // before the freeze of the driver (`crash.sh` `freeze_actor`).
        if !daemon_alive(a.daemon_pid) {
            return Ok(3);
        }
        w.start(k, &op).map_err(jerr)?;
        let out = Command::new(a.bin)
            .arg("--json")
            .args(command_args(&op, a.store, a.main, a.round, k))
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("{}: {e}", a.bin.display()))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let status = out.status.code().unwrap_or(-1);
        match printed(&op, &stdout).filter(|_| out.status.success()) {
            Some(vals) => {
                w.done(k, &vals).map_err(jerr)?;
                if let Some(id) = op.removed() {
                    own.retain(|o| o.id != id);
                } else if let Some((name, kind)) = op.made() {
                    let (id, target) = match op {
                        RefOp::Snapshot { .. } => (vals[1].clone(), vals[0].clone()),
                        _ => (vals[0].clone(), vals[1].clone()),
                    };
                    own.push(Own { id, name: name.to_string(), kind: kind.to_string(), target });
                }
            }
            None => {
                let text = if out.status.success() { format!("exit 0 with no value in the output: {stdout}") } else { stderr.to_string() };
                w.failed(k, status, &text).map_err(jerr)?;
                return Ok(if GONE_TEXTS.iter().any(|g| text.contains(g)) { 3 } else { 1 });
            }
        }
        std::thread::sleep(Duration::from_millis(rng.range(200, 1000)));
    }
}

/// The arguments of `crash_load refs-check`.
pub struct CheckArgs<'a> {
    pub bin: &'a Path,
    pub store: &'a Path,
    pub journal: &'a Path,
    pub model_in: &'a Path,
    pub model_out: &'a Path,
    pub tag_name: &'a str,
    pub tag_target: &'a str,
    /// The name of the mounted branch.
    pub main: &'a str,
    /// A scratch copy of the crashed store, made before the remount: the
    /// chain of main for [`commit_rule`].
    pub crashed: Option<&'a Path>,
    /// The log of the mounts: the parent links for [`commit_rule`] ([`parse_links`]).
    pub mount_log: Option<&'a Path>,
}

/// Runs the binary and gives its stdout, or the error with its exit status
/// and stderr.
fn slicefs(bin: &Path, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let out = Command::new(bin).args(args).stdin(Stdio::null()).output().map_err(|e| format!("{}: {e}", bin.display()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("status {}: {}", out.status.code().unwrap_or(-1), one_line(&String::from_utf8_lossy(&out.stderr))))
    }
}

/// The oracle on an unmounted store: [`check`] over `root list` (and the
/// chain of main in the crashed copy with the links of the mount log), then `root log` of every listed ref
/// (CONTEXT [Oracle] 6) and the setup tag ([Oracle] 9). A journal that is
/// not there (a round with no actor) is an empty one.
/// Exit 0 pass (the model out is written), 1 fail.
pub fn run_check(a: &CheckArgs) -> Result<u8, String> {
    let steps = match std::fs::read_to_string(a.journal) {
        Ok(t) => parse(&t).map_err(|e| format!("{}: {e}", a.journal.display()))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("{}: {e}", a.journal.display())),
    };
    let text = std::fs::read_to_string(a.model_in).map_err(|e| format!("{}: {e}", a.model_in.display()))?;
    let model_in = parse_model(&text).map_err(|e| format!("{}: {e}", a.model_in.display()))?;
    let maybe_in = parse_maybe(&text).map_err(|e| format!("{}: {e}", a.model_in.display()))?;
    let list = slicefs(a.bin, &["--json".as_ref(), "root".as_ref(), "list".as_ref(), a.store.as_os_str()]).map_err(|e| format!("root list: {e}"))?;
    let listing = parse_listing(&list)?;
    let mut early = Vec::new();
    let chain = match a.crashed {
        None => None,
        Some(dir) => match slicefs(a.bin, &["--json".as_ref(), "root".as_ref(), "log".as_ref(), dir.as_os_str(), a.main.as_ref()])
            .and_then(|out| parse_chain(&out))
        {
            Ok(c) => Some(c),
            Err(e) => {
                early.push(format!("root log of main in the crashed copy does not read: {e}"));
                None
            }
        },
    };
    let links = match a.mount_log {
        None => Links::new(),
        Some(p) => File::open(p).and_then(|f| parse_links(io::BufReader::new(f))).map_err(|e| format!("{}: {e}", p.display()))?,
    };
    let mut o = check(&steps, &listing, &model_in, &maybe_in, chain.as_ref(), &links);
    o.reasons.extend(early);
    for l in &listing {
        if let Err(e) = slicefs(a.bin, &["root".as_ref(), "log".as_ref(), a.store.as_os_str(), l.id.as_ref()]) {
            o.reasons.push(format!("root log of ref {} does not read: {e}", l.id));
        }
    }
    if let Err(e) = check_tag(&listing, a.tag_name, a.tag_target) {
        o.reasons.push(format!("the setup tag: {e}"));
    }
    if !o.pass() {
        for r in &o.reasons {
            println!("refs-check: FAIL {r}");
        }
        return Ok(1);
    }
    std::fs::write(a.model_out, next_model(&o)).map_err(|e| format!("{}: {e}", a.model_out.display()))?;
    println!(
        "refs-check: pass d={} s={} inflight={} refs={} linked={} maybe={}",
        o.d,
        o.s,
        o.inflight.unwrap_or("-"),
        listing.len(),
        o.linked,
        o.maybe_out.len()
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0190aaaa-0000-7000-8000-000000000001";
    const B: &str = "0190aaaa-0000-7000-8000-000000000002";
    const C: &str = "0190aaaa-0000-7000-8000-000000000003";
    const MAIN: &str = "0190aaaa-0000-7000-8000-0000000000ff";
    const T0: &str = "0190aaaa-0000-7000-8000-0000000000fe";
    const GONE: &str = "slicefs root error: the mount of /work/run/store ended before it answered request /work/run/store/ctl/x.req; the request may or may not have run; root list shows the refs now";
    const GONE2: &str = "slicefs root error: the files of request /s/ctl/x.req are gone with no answer: a new mount start removed them";

    /// A `root list --json` text with the main branch, the tag t0 and the
    /// given refs `(id, name, kind, target)`.
    fn listing4(refs: &[(&str, &str, &str, &str)]) -> String {
        let mut rows = vec![
            format!(r#"{{"id":"{MAIN}","kind":"branch","name":"main","target":"aa"}}"#),
            format!(r#"{{"id":"{T0}","kind":"tag","name":"t0","target":"a0"}}"#),
        ];
        for (id, name, kind, target) in refs {
            rows.push(format!(r#"{{"id":"{id}","kind":"{kind}","name":"{name}","target":"{target}"}}"#));
        }
        format!(r#"{{"schema":1,"refs":[{}]}}"#, rows.join(","))
    }

    /// The same with branches at target `bb`.
    fn listing(refs: &[(&str, &str)]) -> String {
        listing4(&refs.iter().map(|(id, name)| (*id, *name, "branch", "bb")).collect::<Vec<_>>())
    }

    fn run(journal: &str, refs: &[(&str, &str)], model_in: &str) -> Outcome {
        check(&parse(journal).unwrap(), &parse_listing(&listing(refs)).unwrap(), &parse_model(model_in).unwrap(), &parse_maybe(model_in).unwrap(), None, &Links::new())
    }

    fn run4(journal: &str, refs: &[(&str, &str, &str, &str)], model_in: &str, chain: Option<&Chain>) -> Outcome {
        run5(journal, refs, model_in, chain, &Links::new())
    }

    fn run5(journal: &str, refs: &[(&str, &str, &str, &str)], model_in: &str, chain: Option<&Chain>, links: &Links) -> Outcome {
        check(&parse(journal).unwrap(), &parse_listing(&listing4(refs)).unwrap(), &parse_model(model_in).unwrap(), &parse_maybe(model_in).unwrap(), chain, links)
    }

    fn has(o: &Outcome, part: &str) -> bool {
        o.reasons.iter().any(|r| r.contains(part))
    }

    fn chain(commits: &[&str], pruned: Option<&str>) -> Chain {
        Chain { commits: commits.iter().map(|c| c.to_string()).collect(), gone: pruned.map(str::to_string) }
    }

    /// The links of a mount log: `(commit, parent)`.
    fn links(pairs: &[(&str, &str)]) -> Links {
        pairs.iter().map(|(c, p)| (c.to_string(), p.to_string())).collect()
    }

    #[test]
    fn the_journal_records_parse() {
        let steps = parse(&format!("S 1 create r1-1\nD 1 {A} bb\nS 2 delete {A}\nD 2 {A}\nS 3 create r1-3\nE 3 1 {GONE}\n")).unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0], Step { op: RefOp::Create { name: "r1-1".into() }, end: End::Done(vec![A.into(), "bb".into()]) });
        assert_eq!(steps[1], Step { op: RefOp::Delete { id: A.into() }, end: End::Done(vec![A.into()]) });
        assert_eq!(steps[2].end, End::Failed(1, GONE.into()));
        assert!(parse("").unwrap().is_empty());
    }

    /// Each command text round trips through its `S` record.
    #[test]
    fn every_command_text_round_trips() {
        let ops = [
            RefOp::Create { name: "r1-1".into() },
            RefOp::Clone { name: "r1-2".into(), tag: false, source: "main".into() },
            RefOp::Clone { name: "r1-3".into(), tag: true, source: A.into() },
            RefOp::Delete { id: A.into() },
            RefOp::Commit { before: "01aa".into() },
            RefOp::Snapshot { name: "c1-6".into(), before: "-".into() },
            RefOp::PinRef { name: "r1-7".into() },
            RefOp::PinHash { name: "r1-8".into(), hash: "01bb".into() },
            RefOp::PinRm { id: B.into() },
        ];
        for op in ops {
            assert_eq!(RefOp::parse(&op.text()), Some(op.clone()), "{}", op.text());
        }
        for bad in ["rename x", "create", "create a b", "clone x", "commit", "snapshot c1-1", "pin-hash r1-1", "create  x"] {
            assert_eq!(RefOp::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_bad_journal_is_refused() {
        assert!(parse("S 2 create r1-2\n").is_err(), "a gap");
        assert!(parse("D 1 x\n").is_err(), "a D with no S");
        assert!(parse("S 1 create r1-1\nD 1 x y\nD 1 x y\n").is_err(), "two ends");
        assert!(parse("S 1 create r1-1\nE 1 1 t\nS 2 create r1-2\n").is_err(), "a record after E");
        assert!(parse("S 1 rename x\n").is_err(), "an unknown command");
        assert!(parse("S 1 create r1-1\nD 1\n").is_err(), "a D with no output");
        assert!(parse("S 1 create r1-1\nD 1 x\n").is_err(), "a create D with no target");
        assert!(parse("S 1 commit -\nD 1 h t\n").is_err(), "a plain commit D with two values");
        assert!(parse("S 1 snapshot c1-1 -\nD 1 h\n").is_err(), "a snapshot D with no tag");
        assert!(parse("S 1 create r1-1\nE 1 x t\n").is_err(), "a bad status");
    }

    #[test]
    fn a_cut_last_line_counts_as_absent() {
        let steps = parse(&format!("S 1 create r1-1\nD 1 {A} bb\nS 2 create r1-2")).unwrap();
        assert_eq!(steps.len(), 1, "a cut S: the command did not start");
        let steps = parse(&format!("S 1 create r1-1\nD 1 {}", &A[..10])).unwrap();
        assert_eq!(steps[0].end, End::Open, "a cut D: the command is in flight");
        let o = check(&steps, &parse_listing(&listing(&[])).unwrap(), &[], &[], None, &Links::new());
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!(o.inflight, Some("create"));
    }

    #[test]
    fn an_acknowledged_create_must_be_listed() {
        let j = format!("S 1 create r1-1\nD 1 {A} bb\n");
        let o = run(&j, &[(A, "r1-1")], "");
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!((o.d, o.s, o.inflight), (1, 1, None));
        assert_eq!(o.model_out, parse_model(&format!("{A} r1-1 branch bb\n")).unwrap());
        let o = run(&j, &[], "");
        assert!(has(&o, &format!("acknowledged ref {A} is gone")), "{:?}", o.reasons);
        let o = run(&j, &[(A, "r1-9")], "");
        assert!(has(&o, "has the name r1-9, not r1-1"), "{:?}", o.reasons);
        // The printed target must be the listed one.
        let o = run(&format!("S 1 create r1-1\nD 1 {A} cc\n"), &[(A, "r1-1")], "");
        assert!(has(&o, &format!("acknowledged ref {A} has the target bb, not cc")), "{:?}", o.reasons);
    }

    /// A clone (a branch or a tag) and a pin add are like a create: listed
    /// with the printed ID, the name, the kind and the target.
    #[test]
    fn an_acknowledged_clone_or_pin_must_be_listed() {
        for (s, kind) in [
            ("clone r1-1 main", "branch"),
            ("clone-tag r1-1 t0", "tag"),
            ("pin-ref r1-1", "pin"),
            ("pin-hash r1-1 a0", "pin"),
        ] {
            let target = if s.starts_with("pin-hash") { "a0" } else { "cc" };
            let j = format!("S 1 {s}\nD 1 {A} {target}\n");
            let o = run4(&j, &[(A, "r1-1", kind, target)], "", None);
            assert!(o.pass(), "{s}: {:?}", o.reasons);
            assert_eq!(o.model_out[0].kind, kind);
            let o = run4(&j, &[], "", None);
            assert!(has(&o, &format!("acknowledged ref {A} is gone")), "{s}: {:?}", o.reasons);
            let other = if kind == "tag" { "branch" } else { "tag" };
            let o = run4(&j, &[(A, "r1-1", other, target)], "", None);
            assert!(has(&o, &format!("acknowledged ref {A} is a {other}, not a {kind}")), "{s}: {:?}", o.reasons);
        }
        // A pin of a hash must name that hash.
        let o = run4(&format!("S 1 pin-hash r1-1 a0\nD 1 {A} dd\n"), &[(A, "r1-1", "pin", "dd")], "", None);
        assert!(has(&o, "pinned dd, not the asked a0"), "{:?}", o.reasons);
    }

    #[test]
    fn an_acknowledged_delete_must_not_be_listed() {
        let model = format!("{A} r0-1 branch bb\n");
        let j = format!("S 1 delete {A}\nD 1 {A}\n");
        let o = run(&j, &[], &model);
        assert!(o.pass(), "{:?}", o.reasons);
        assert!(o.model_out.is_empty());
        let o = run(&j, &[(A, "r0-1")], &model);
        assert!(has(&o, &format!("removed ref {A} is back")), "{:?}", o.reasons);
        // A delete that printed another ID than the one it was asked for.
        let o = run(&format!("S 1 delete {A}\nD 1 {B}\n"), &[], &model);
        assert!(has(&o, &format!("command 1 (delete {A}) printed the ID {B}")), "{:?}", o.reasons);
    }

    #[test]
    fn an_acknowledged_pin_rm_must_not_be_listed() {
        let model = format!("{A} r0-1 pin a0\n");
        let j = format!("S 1 pin-rm {A}\nD 1 {A}\n");
        assert!(run4(&j, &[], &model, None).pass());
        let o = run4(&j, &[(A, "r0-1", "pin", "a0")], &model, None);
        assert!(has(&o, &format!("removed ref {A} is back")), "{:?}", o.reasons);
        // A pin rm in flight: the pin is there or not.
        for refs in [vec![], vec![(A, "r0-1", "pin", "a0")]] {
            let o = run4(&format!("S 1 pin-rm {A}\n"), &refs, &model, None);
            assert!(o.pass(), "{:?}", o.reasons);
            assert_eq!(o.inflight, Some("pin-rm"));
        }
    }

    /// A ref that this round made and then deleted is not there, and a ref
    /// that this round made and then started to delete may be there or not.
    #[test]
    fn a_create_then_a_delete_in_one_round() {
        let j = format!("S 1 create r1-1\nD 1 {A} bb\nS 2 delete {A}\nD 2 {A}\n");
        assert!(run(&j, &[], "").pass());
        assert!(has(&run(&j, &[(A, "r1-1")], ""), &format!("removed ref {A} is back")));
        let j = format!("S 1 create r1-1\nD 1 {A} bb\nS 2 delete {A}\n");
        for refs in [vec![], vec![(A, "r1-1")]] {
            let o = run(&j, &refs, "");
            assert!(o.pass(), "{:?}", o.reasons);
            assert_eq!(o.inflight, Some("delete"));
        }
    }

    #[test]
    fn the_command_in_flight_may_have_run_or_not() {
        // A create in flight: the ref with its name is there or not.
        let j = format!("S 1 create r1-1\nD 1 {A} bb\nS 2 create r1-2\n");
        for refs in [vec![(A, "r1-1")], vec![(A, "r1-1"), (B, "r1-2")]] {
            let o = run(&j, &refs, "");
            assert!(o.pass(), "{:?}", o.reasons);
            assert_eq!(o.inflight, Some("create"));
            assert_eq!(o.model_out.len(), refs.len(), "the model out is the listed refs of the actor");
        }
        // A delete in flight: the ref is there or not.
        let model = format!("{A} r0-1 branch bb\n");
        let j = format!("S 1 delete {A}\n");
        for refs in [vec![], vec![(A, "r0-1")]] {
            let o = run(&j, &refs, &model);
            assert!(o.pass(), "{:?}", o.reasons);
            assert_eq!(o.inflight, Some("delete"));
        }
        // A clone, a pin add or a snapshot in flight: its ref is there or not.
        for (s, name, kind) in [("clone-tag r1-1 main", "r1-1", "tag"), ("pin-ref r1-1", "r1-1", "pin"), ("snapshot c1-1 aa", "c1-1", "tag")] {
            for refs in [vec![], vec![(B, name, kind, "aa")]] {
                let o = run4(&format!("S 1 {s}\n"), &refs, "", Some(&chain(&["aa"], None)));
                assert!(o.pass(), "{s}: {:?}", o.reasons);
                assert_eq!(o.model_out.len(), refs.len());
            }
        }
    }

    #[test]
    fn only_the_gone_texts_are_a_correct_error() {
        for text in [GONE, GONE2] {
            let o = run(&format!("S 1 create r1-1\nE 1 1 {text}\n"), &[(A, "r1-1")], "");
            assert!(o.pass(), "{:?}", o.reasons);
            assert_eq!(o.inflight, Some("create"));
            let o = run(&format!("S 1 create r1-1\nE 1 1 {text}\n"), &[], "");
            assert!(o.pass(), "{:?}", o.reasons);
        }
        let o = run("S 1 create r1-1\nE 1 1 slicefs root error: the name r1-1 is refused\n", &[], "");
        assert!(has(&o, "command 1 (create r1-1) failed with status 1"), "{:?}", o.reasons);
        assert_eq!(o.inflight, None);
    }

    #[test]
    fn a_ref_of_an_earlier_round_must_stay() {
        let model = format!("{A} r0-1 branch bb\n{B} r0-2 branch bb\n");
        let o = run(&format!("S 1 delete {A}\nD 1 {A}\n"), &[(B, "r0-2")], &model);
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!(o.model_out, parse_model(&format!("{B} r0-2 branch bb\n")).unwrap());
        let o = run(&format!("S 1 delete {A}\nD 1 {A}\n"), &[], &model);
        assert!(has(&o, &format!("ref {B} (r0-2) of an earlier round is gone")), "{:?}", o.reasons);
        // No journal (a mode with no actor): every ref of the model stays.
        let o = run("", &[(A, "r0-1"), (B, "r0-2")], &model);
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!((o.d, o.s, o.inflight), (0, 0, None));
        // With its kind and its target.
        let o = run4("", &[(A, "r0-1", "tag", "bb"), (B, "r0-2", "branch", "cc")], &model, None);
        assert!(has(&o, &format!("ref {A} (r0-1) of an earlier round is a tag at bb, not a branch at bb")), "{:?}", o.reasons);
        assert!(has(&o, &format!("ref {B} (r0-2) of an earlier round is a branch at cc, not a branch at bb")), "{:?}", o.reasons);
    }

    #[test]
    fn a_ref_that_the_actor_did_not_make_fails() {
        let o = run(&format!("S 1 create r1-1\nD 1 {A} bb\n"), &[(A, "r1-1"), (C, "r1-7")], "");
        assert!(has(&o, &format!("ref {C} (r1-7) was not made by the actor")), "{:?}", o.reasons);
        let o = run("", &[(C, "c1-7")], "");
        assert!(has(&o, &format!("ref {C} (c1-7) was not made by the actor")), "{:?}", o.reasons);
        // A ref with another name (main, t0, a user ref) is not the actor's.
        let o = run("", &[(B, "dev")], "");
        assert!(o.pass(), "{:?}", o.reasons);
        assert!(o.model_out.is_empty());
    }

    /// Crash run 48462605597, rounds 19 and 20: a snapshot, a tag clone or a
    /// pin add in flight at a kill can make its ref after the check of its
    /// round. Its writer saved the tag in `committing` of its lease before the
    /// create-once swap, and a later end of that dead lease (`finish_tag`; in
    /// the crash run, the offline gc after the ref check) makes the tag. A
    /// later round accepts a ref with that name and kind.
    #[test]
    fn a_tag_or_pin_in_flight_at_a_crash_may_come_in_a_later_round() {
        for (s, name, kind) in [
            ("snapshot c19-62 aa", "c19-62", "tag"),
            ("clone-tag r19-62 main", "r19-62", "tag"),
            ("pin-ref r19-62", "r19-62", "pin"),
            ("pin-hash r19-62 a0", "r19-62", "pin"),
        ] {
            // Round 19: the command is in flight, and its ref is not there.
            let r19 = run4(&format!("S 1 {s}\n"), &[], "", Some(&chain(&["aa"], None)));
            assert!(r19.pass(), "{s}: {:?}", r19.reasons);
            let m20 = next_model(&r19);
            // Round 20 (no command of the actor): the ref is there now.
            let r20 = run4("", &[(A, name, kind, "h1")], &m20, None);
            assert!(r20.pass(), "{s}: {:?}", r20.reasons);
            assert_eq!(r20.model_out, parse_model(&format!("{A} {name} {kind} h1\n")).unwrap());
            // From then on it is a ref of the model, which must stay.
            let r21 = run4("", &[], &next_model(&r20), None);
            assert!(has(&r21, &format!("ref {A} ({name}) of an earlier round is gone")), "{s}: {:?}", r21.reasons);
            // The ref can also come only in round 21.
            let r20 = run4("", &[], &m20, None);
            assert!(r20.pass(), "{s}: {:?}", r20.reasons);
            let r21 = run4("", &[(A, name, kind, "h1")], &next_model(&r20), None);
            assert!(r21.pass(), "{s}: {:?}", r21.reasons);
            // A ref of that name and another kind is not the ref of the command.
            let other = if kind == "tag" { "pin" } else { "tag" };
            let o = run4("", &[(A, name, other, "h1")], &m20, None);
            assert!(has(&o, &format!("ref {A} ({name}) was not made by the actor")), "{s}: {:?}", o.reasons);
        }
        // A name that no command had in flight still fails.
        let r19 = run4("S 1 snapshot c19-62 aa\n", &[], "", Some(&chain(&["aa"], None)));
        let o = run4("", &[(A, "c19-61", "tag", "h1")], &next_model(&r19), None);
        assert!(has(&o, &format!("ref {A} (c19-61) was not made by the actor")), "{:?}", o.reasons);
        // A branch is made in one swap: a create in flight with no ref at
        // the check makes no ref later.
        let r19 = run("S 1 create r19-62\n", &[], "");
        assert!(r19.pass(), "{:?}", r19.reasons);
        let o = run("", &[(A, "r19-62")], &next_model(&r19));
        assert!(has(&o, &format!("ref {A} (r19-62) was not made by the actor")), "{:?}", o.reasons);
    }

    /// CONTEXT [Oracle] 4, the snapshot: its tag is listed at the printed
    /// commit, and the commit passes the commit rule.
    #[test]
    fn an_acknowledged_snapshot_gives_its_tag() {
        let j = format!("S 1 snapshot c1-1 aa\nD 1 h1 {A}\n");
        let ch = chain(&["h2", "h1", "aa"], None);
        let o = run4(&j, &[(A, "c1-1", "tag", "h1")], "", Some(&ch));
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!(o.model_out, parse_model(&format!("{A} c1-1 tag h1\n")).unwrap());
        let o = run4(&j, &[], "", Some(&ch));
        assert!(has(&o, &format!("acknowledged ref {A} is gone")), "{:?}", o.reasons);
        let o = run4(&j, &[(A, "c1-1", "tag", "h0")], "", Some(&ch));
        assert!(has(&o, &format!("acknowledged ref {A} has the target h0, not h1")), "{:?}", o.reasons);
        let o = run4(&j, &[(A, "c1-1", "tag", "h1")], "", Some(&chain(&["aa"], None)));
        assert!(has(&o, "the acknowledged commit h1 is lost"), "{:?}", o.reasons);
    }

    /// CONTEXT [Oracle] 4, the plain commit.
    #[test]
    fn an_acknowledged_commit_is_in_the_chain_of_main() {
        let j = "S 1 commit aa\nD 1 h1\n";
        // The target of main, a commit of its chain, or the pruned parent at
        // the end of the chain: the store itself shows the link.
        for ch in [chain(&["h1", "aa"], None), chain(&["h3", "h2", "h1"], Some("aa")), chain(&["h3", "h2"], Some("h1"))] {
            let o = run4(j, &[], "", Some(&ch));
            assert!(o.pass(), "{:?}", o.reasons);
            assert_eq!(o.linked, 0);
        }
        // Past a pruned parent, the links of the mount log reach h1.
        let ch = chain(&["h3"], Some("t2"));
        let o = run5(j, &[], "", Some(&ch), &links(&[("t2", "t1"), ("t1", "h1"), ("h1", "aa")]));
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!(o.linked, 1);
        // With no link there, the commit is not proven: a fail.
        let o = run4(j, &[], "", Some(&ch));
        assert!(has(&o, "the mount log names no parent of t2"), "{:?}", o.reasons);
        // Main at the commit before the request, or behind it: lost.
        for ch in [chain(&["aa", "a9"], None), chain(&["aa"], Some("a9")), chain(&["h9", "aa"], Some("a8"))] {
            let o = run4(j, &[], "", Some(&ch));
            assert!(has(&o, "the acknowledged commit h1 is lost"), "{ch:?}: {:?}", o.reasons);
        }
        // The links reach the commit before the request first: lost too.
        let o = run5(j, &[], "", Some(&chain(&["t2"], Some("t1"))), &links(&[("t1", "aa"), ("aa", "a9")]));
        assert!(has(&o, "the acknowledged commit h1 is lost"), "{:?}", o.reasons);
        // A whole chain with neither commit.
        let o = run4(j, &[], "", Some(&chain(&["h3"], None)));
        assert!(has(&o, "the acknowledged commit h1 is not in the chain of main"), "{:?}", o.reasons);
        // No crashed copy: the rule cannot run.
        let o = run4(j, &[], "", None);
        assert!(has(&o, "no chain of main"), "{:?}", o.reasons);
        // A commit in flight needs nothing.
        assert!(run4("S 1 commit aa\n", &[], "", None).pass());
    }

    /// Phase 36 review WR-01: the old rule passed any chain that ended at a
    /// pruned parent. Main went back to m0, behind the timer commit h0 that
    /// the actor read as `before` and the acknowledged h1: lost.
    #[test]
    fn a_rollback_behind_a_pruned_parent_fails() {
        let log = links(&[("h1", "h0"), ("h0", "m0"), ("m0", "mp")]);
        let e = commit_rule("h1", "h0", &chain(&["m0"], Some("mp")), &log).unwrap_err();
        assert!(e.contains("names no parent of mp"), "{e}");
        assert!(commit_rule("h1", "-", &chain(&["m0"], Some("mp")), &log).is_err(), "no before");
        assert!(commit_rule("h1", "aa", &chain(&["a9"], Some("a8")), &links(&[("a8", "a7")])).is_err());
        // Main moved on from h1, and a GC freed h1 and h2: the log links it.
        let log = links(&[("h3", "h2"), ("h2", "h1"), ("h1", "h0")]);
        assert_eq!(commit_rule("h1", "h0", &chain(&["h3"], Some("h2")), &log), Ok(CommitPass::Linked));
    }

    #[test]
    fn the_commit_rule() {
        let none = Links::new();
        assert_eq!(commit_rule("h", "b", &chain(&["h"], None), &none), Ok(CommitPass::InChain));
        assert_eq!(commit_rule("h", "-", &chain(&["x", "h", "b"], None), &none), Ok(CommitPass::InChain));
        assert!(commit_rule("h", "-", &chain(&["x"], Some("p")), &none).is_err(), "a pruned end proves nothing");
        assert!(commit_rule("h", "b", &chain(&["b"], Some("p")), &none).is_err());
        assert!(commit_rule("h", "-", &chain(&["x"], None), &none).is_err());
        // A commit with no change prints the target that main had.
        assert_eq!(commit_rule("b", "b", &chain(&["b"], None), &none), Ok(CommitPass::InChain));
        // `[x, (pruned h)]` with h == before: x was made on top of h.
        assert_eq!(commit_rule("b", "b", &chain(&["x"], Some("b")), &none), Ok(CommitPass::InChain));
        // Links that loop end the walk with an error.
        let e = commit_rule("h", "-", &chain(&["x"], Some("p")), &links(&[("p", "q"), ("q", "p")])).unwrap_err();
        assert!(e.contains("loop"), "{e}");
    }

    /// The links of the `[commit-cut]` lines of a mount log
    /// (filesystem.rs `commit_cut_line`); a commit with no new object
    /// (`parent=-`) and other lines add none.
    #[test]
    fn the_links_of_a_mount_log() {
        let log = "[t=1][commit-cut] finish_ms=3 commit=c1 parent=c0\n\
                   [t=2][commit-timer] committed: gate_wait_ms=0\n\
                   [t=3][commit-cut] finish_ms=0 commit=c1 parent=-\n\
                   other commit=zz parent=yy\n\
                   [t=4][commit-cut] finish_ms=1 commit=c2 parent=c1\n\
                   [t=5][commit-cut] finish_ms=1\n\
                   [t=6][commit-cut] finish_ms=1 commit=c3 par";
        let l = parse_links(log.as_bytes()).unwrap();
        assert_eq!(l, links(&[("c1", "c0"), ("c2", "c1")]));
    }

    #[test]
    fn the_listing_and_the_chain_parse() {
        let l = parse_listing(&listing(&[(A, "r1-1")])).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l[2], Listed { id: A.into(), name: Some("r1-1".into()), kind: "branch".into(), target: "bb".into() });
        let l = parse_listing(r#"{"schema":1,"refs":[{"id":"x","kind":"tag","name":null,"target":"cc"}]}"#).unwrap();
        assert_eq!(l[0].name, None);
        assert!(parse_listing("not json").is_err());
        assert!(parse_listing(r#"{"schema":1}"#).is_err());
        let c = parse_chain(r#"{"schema":1,"ref":"x","commits":[{"commit":"h2","time":1,"node":"00","message":null},{"commit":"h1","time":1,"node":"00","message":"m"}],"gone":"h0"}"#).unwrap();
        assert_eq!(c, chain(&["h2", "h1"], Some("h0")));
        let c = parse_chain(r#"{"schema":1,"ref":"x","commits":[{"commit":"h1","time":1,"node":"00","message":null}],"gone":null}"#).unwrap();
        assert_eq!(c, chain(&["h1"], None));
        assert!(parse_chain(r#"],"gone":"h0"}"#).is_err());
        assert!(parse_chain(r#"{"commits":[{"time":1}],"gone":null}"#).is_err());
    }

    #[test]
    fn the_model_round_trips() {
        let m = parse_model(&format!("{A} r1-1 branch bb\n{B} c2-5 tag cc\n")).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(parse_model(&model_text(&m)).unwrap(), m);
        assert!(parse_model("").unwrap().is_empty());
        assert!(parse_model("only-an-id\n").is_err());
        assert!(parse_model(&format!("{A} r1-1\n")).is_err(), "the 36-03 form");
        // The maybe lines: not refs, and with the name last (crash.sh reads
        // the third word of a line as the kind of a ref to mount).
        let text = format!("{A} r1-1 branch bb\nmaybe tag c19-62\nmaybe pin r19-7\n");
        assert_eq!(parse_model(&text).unwrap().len(), 1);
        let maybe = parse_maybe(&text).unwrap();
        assert_eq!(maybe, vec![Maybe { name: "c19-62".into(), kind: "tag".into() }, Maybe { name: "r19-7".into(), kind: "pin".into() }]);
        assert_eq!(maybe_text(&maybe), "maybe tag c19-62\nmaybe pin r19-7\n");
        for bad in ["maybe branch r1-1", "maybe tag main", "maybe tag", "maybe c19-62 tag"] {
            assert!(parse_maybe(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn actor_names() {
        assert!(is_actor_name("r1-1") && is_actor_name("r50-123") && is_actor_name("c3-9"));
        for n in ["main", "t0", "r1", "r-1", "r1-", "x1-1", "r1-1a", "r1-1-2", "c1", "cr1-1"] {
            assert!(!is_actor_name(n), "{n}");
        }
    }

    #[test]
    fn the_setup_tag_must_name_its_first_target() {
        let tag = |target: &str| format!(r#"{{"schema":1,"refs":[{{"id":"{A}","kind":"tag","name":"t0","target":"{target}"}}]}}"#);
        assert!(check_tag(&parse_listing(&tag("cc")).unwrap(), "t0", "cc").is_ok());
        assert!(check_tag(&parse_listing(&tag("dd")).unwrap(), "t0", "cc").unwrap_err().contains("target dd, not cc"));
        let none = r#"{"schema":1,"refs":[]}"#;
        assert!(check_tag(&parse_listing(none).unwrap(), "t0", "cc").unwrap_err().contains("no ref named t0"));
        let branch = format!(r#"{{"schema":1,"refs":[{{"id":"{B}","kind":"branch","name":"t0","target":"bb"}}]}}"#);
        assert!(check_tag(&parse_listing(&branch).unwrap(), "t0", "bb").unwrap_err().contains("a branch, not a tag"));
        let two = format!(
            r#"{{"schema":1,"refs":[{{"id":"{A}","kind":"tag","name":"t0","target":"cc"}},{{"id":"{B}","kind":"tag","name":"t0","target":"cc"}}]}}"#
        );
        assert!(check_tag(&parse_listing(&two).unwrap(), "t0", "cc").unwrap_err().contains("2 refs are named t0"));
    }

    fn own(n: usize, kinds: &[&str]) -> Vec<Own> {
        (0..n)
            .map(|i| Own { id: format!("id{i}"), name: format!("r1-{i}"), kind: kinds[i % kinds.len()].to_string(), target: format!("t{i}") })
            .collect()
    }

    /// The draw never names main or t0 for a delete, never pins a hash that
    /// no ref names, never commits a named ref (a tag or a pin), and keeps
    /// the bound.
    #[test]
    fn the_draw_asks_only_what_a_mount_accepts() {
        for seed in 0..200u64 {
            let mut rng2 = Rng::new(seed);
            let mut mine: Vec<Own> = Vec::new();
            for k in 1..200 {
                let full = mine.len() >= BOUND;
                let op = draw(&mut rng2, &mine, "main", "a0", 3, k);
                match &op {
                    RefOp::Delete { id } => assert!(mine.iter().any(|o| o.id == *id && o.kind != "pin"), "{op:?}"),
                    RefOp::PinRm { id } => assert!(mine.iter().any(|o| o.id == *id && o.kind == "pin"), "{op:?}"),
                    RefOp::PinHash { hash, .. } => {
                        assert!(!full);
                        assert!(hash == "a0" || mine.iter().any(|o| o.kind == "tag" && o.target == *hash), "{op:?}");
                    }
                    RefOp::Clone { source, .. } => {
                        assert!(!full);
                        assert!(source == "main" || source == "t0" || mine.iter().any(|o| o.id == *source), "{op:?}");
                    }
                    RefOp::Commit { before } | RefOp::Snapshot { before, .. } => {
                        assert!(!full);
                        assert!(before.is_empty());
                    }
                    _ => assert!(!full, "{op:?} at the bound"),
                }
                let args: Vec<String> = command_args(&op, Path::new("/s"), "main", 3, k).iter().map(|a| a.to_string_lossy().into_owned()).collect();
                assert!(!(args[1] == "delete" && (args[3] == "main" || args[3] == "t0")), "{args:?}");
                if args[1] == "commit" {
                    // No REF argument: the mounted ref (main), never a tag or a pin.
                    assert_eq!(&args[..5], ["root", "commit", "/s", "-m", &format!("r3-{k}")]);
                    assert!(args[5..].iter().all(|a| a.starts_with("--") || a.starts_with('c')), "{args:?}");
                }
                // Apply the command as if it ran.
                let id = format!("n{seed}-{k}");
                if let Some(rid) = op.removed() {
                    mine.retain(|o| o.id != rid);
                } else if let Some((name, kind)) = op.made() {
                    mine.push(Own { id, name: name.to_string(), kind: kind.to_string(), target: format!("h{k}") });
                }
                assert!(mine.len() <= BOUND);
            }
        }
    }

    /// Each class has a fair share of the draws, so that a kill on sight of
    /// any class finds one in a round (CONTEXT [Kill during a live request]).
    #[test]
    fn each_class_has_a_fair_share_of_the_draws() {
        let mut rng = Rng::new(11);
        let mut mine: Vec<Own> = Vec::new();
        let mut count = std::collections::BTreeMap::<&str, usize>::new();
        let n = 20_000;
        for k in 1..=n {
            let op = draw(&mut rng, &mine, "main", "a0", 1, k);
            *count.entry(class_of(op.label())).or_default() += 1;
            if let Some(rid) = op.removed() {
                mine.retain(|o| o.id != rid);
            } else if let Some((name, kind)) = op.made() {
                mine.push(Own { id: format!("id{k}"), name: name.to_string(), kind: kind.to_string(), target: format!("h{k}") });
            }
        }
        for c in CLASSES.iter().chain(&["create", "delete"]) {
            let share = count.get(c).copied().unwrap_or(0) as f64 / n as f64;
            assert!(share >= 0.05, "{c}: {share} of {count:?}");
        }
        // Both kinds of clone and of pin add.
        let mut rng = Rng::new(5);
        let some = own(4, &["branch", "tag"]);
        let labels: Vec<&str> = (0..2000).map(|k| draw(&mut rng, &some, "main", "a0", 1, k).label()).collect();
        for l in ["clone", "clone-tag", "pin-ref", "pin-hash", "snapshot", "commit"] {
            assert!(labels.contains(&l), "{l}");
        }
    }

    #[test]
    fn the_command_lines() {
        let s = Path::new("/s");
        let line = |op: RefOp| command_args(&op, s, "main", 2, 5).iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
        assert_eq!(line(RefOp::Create { name: "r2-5".into() }), "root create /s --name r2-5");
        assert_eq!(line(RefOp::Clone { name: "r2-5".into(), tag: false, source: "main".into() }), "root clone /s main --name r2-5");
        assert_eq!(line(RefOp::Clone { name: "r2-5".into(), tag: true, source: A.into() }), format!("root clone /s {A} --name r2-5 --kind tag"));
        assert_eq!(line(RefOp::Delete { id: A.into() }), format!("root delete /s {A}"));
        assert_eq!(line(RefOp::Commit { before: "aa".into() }), "root commit /s -m r2-5");
        assert_eq!(line(RefOp::Snapshot { name: "c2-5".into(), before: "aa".into() }), "root commit /s -m r2-5 --snapshot --name c2-5");
        assert_eq!(line(RefOp::PinRef { name: "r2-5".into() }), "pin add /s --ref main --name r2-5");
        assert_eq!(line(RefOp::PinHash { name: "r2-5".into(), hash: "a0".into() }), "pin add /s a0 --name r2-5");
        assert_eq!(line(RefOp::PinRm { id: A.into() }), format!("pin rm /s {A}"));
    }

    /// The JSON lines of the commands (roots.rs `Created`, `Deleted`,
    /// `Committed`; pins.rs `Pinned`, `Removed`).
    #[test]
    fn the_printed_values() {
        let create = RefOp::Create { name: "r1-1".into() };
        assert_eq!(printed(&create, &format!(r#"{{"id":"{A}","target":"bb"}}"#)), Some(vec![A.into(), "bb".into()]));
        assert_eq!(printed(&create, "not json"), None);
        let del = RefOp::Delete { id: A.into() };
        assert_eq!(printed(&del, &format!(r#"{{"deleted":"{A}","last_commit":"bb"}}"#)), Some(vec![A.into()]));
        let commit = RefOp::Commit { before: "aa".into() };
        assert_eq!(printed(&commit, &format!(r#"{{"ref":"{MAIN}","commit":"h1","new":true,"tag":null}}"#)), Some(vec!["h1".into()]));
        let snap = RefOp::Snapshot { name: "c1-1".into(), before: "aa".into() };
        assert_eq!(printed(&snap, &format!(r#"{{"ref":"{MAIN}","commit":"h1","new":false,"tag":"{A}"}}"#)), Some(vec!["h1".into(), A.into()]));
        assert_eq!(printed(&snap, &format!(r#"{{"ref":"{MAIN}","commit":"h1","new":true,"tag":null}}"#)), None, "a snapshot with no tag");
        let pin = RefOp::PinHash { name: "r1-1".into(), hash: "a0".into() };
        assert_eq!(printed(&pin, &format!(r#"{{"id":"{A}","target":"a0","expires_at":null}}"#)), Some(vec![A.into(), "a0".into()]));
        let rm = RefOp::PinRm { id: A.into() };
        assert_eq!(printed(&rm, &format!(r#"{{"removed":"{A}","commit":"a0"}}"#)), Some(vec![A.into()]));
    }

    /// The labels of the request bodies of `ctl::Request` (serde, snake_case).
    #[test]
    fn the_labels_of_the_requests() {
        let req = |op: &str| format!(r#"{{"schema":1,"id":"{A}","op":{op}}}"#);
        let cases = [
            (r#"{"create":{"name":"r1-1"}}"#, "create"),
            (r#"{"clone":{"source":"main","name":"r1-1","kind":"branch"}}"#, "clone"),
            (r#"{"clone":{"source":"main","name":"r1-1","kind":"tag"}}"#, "clone-tag"),
            (r#"{"delete":{"sel":"x","force":false}}"#, "delete"),
            (r#"{"commit":{"sel":null,"message":"r1-1","snapshot":false,"name":null}}"#, "commit"),
            (r#"{"commit":{"sel":null,"message":"r1-1","snapshot":true,"name":"c1-1"}}"#, "snapshot"),
            (r#"{"pin_add":{"hash":null,"from_ref":"main","name":"r1-1","ttl":null}}"#, "pin-ref"),
            (r#"{"pin_add":{"hash":"a0","from_ref":null,"name":"r1-1","ttl":null}}"#, "pin-hash"),
            (r#"{"pin_rm":{"sel":"x"}}"#, "pin-rm"),
            (r#""list""#, "list"),
        ];
        for (op, label) in cases {
            assert_eq!(op_label(&req(op)).as_deref(), Some(label), "{op}");
        }
        assert_eq!(op_label("not json"), None);
        assert_eq!(class_of("clone-tag"), "clone");
        assert_eq!(class_of("pin-hash"), "pin-add");
        assert_eq!(class_of("pin-ref"), "pin-add");
        assert_eq!(class_of("snapshot"), "snapshot");
        // Only a commit goes through the spool of the mount: both its labels have a class of CLASSES.
        for label in ["commit", "snapshot"] {
            assert!(CLASSES.contains(&class_of(label)), "{label}");
        }
    }

    #[test]
    fn the_class_of_a_round() {
        assert_eq!(want_of(0), "commit");
        assert_eq!(want_of(1), "snapshot");
        assert_eq!(want_of(2), "commit");
        let mut seen: Vec<&str> = (0..2).map(want_of).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), CLASSES.len());
    }

    #[test]
    fn watch_finds_a_request_of_its_class() {
        let dir = tempfile::tempdir().unwrap();
        let ctl = dir.path();
        assert!(running_labels(ctl).is_empty());
        assert_eq!(watch(ctl, "pin-add", Duration::from_millis(20)), None);
        std::fs::write(ctl.join("server.lock"), "").unwrap();
        std::fs::write(ctl.join(format!("{B}.req")), r#"{"schema":1,"id":"b","op":{"pin_rm":{"sel":"x"}}}"#).unwrap();
        std::fs::write(ctl.join(format!("{A}.running")), r#"{"schema":1,"id":"a","op":{"pin_add":{"hash":"a0","from_ref":null,"name":"r1-1","ttl":null}}}"#)
            .unwrap();
        assert_eq!(running_labels(ctl), vec!["pin-hash".to_string()]);
        assert_eq!(watch(ctl, "pin-add", Duration::from_millis(20)).as_deref(), Some("pin-hash"));
        assert_eq!(watch(ctl, "any", Duration::from_millis(20)).as_deref(), Some("pin-hash"));
        assert_eq!(watch(ctl, "pin-rm", Duration::from_millis(20)), None, "a request that waits does not run");
        std::fs::write(ctl.join(format!("{C}.running")), "cut").unwrap();
        assert_eq!(running_labels(ctl), vec!["pin-hash".to_string(), "unknown".to_string()]);
        assert!(running_labels(&ctl.join("none")).is_empty());
    }

    #[test]
    fn a_zombie_is_gone() {
        assert!(!stat_is_gone("123 (slicefs) S 1 123 123 0 -1"));
        assert!(!stat_is_gone("123 (slicefs) R 1"));
        assert!(stat_is_gone("123 (slicefs) Z 1 123"));
        assert!(stat_is_gone("123 (a) b) X 1"), "the name can hold a ')'");
        assert!(stat_is_gone(""));
    }

    #[test]
    fn one_line_joins_the_lines() {
        assert_eq!(one_line("note: x\n\nslicefs root error: y\n"), "note: x | slicefs root error: y");
    }
}
