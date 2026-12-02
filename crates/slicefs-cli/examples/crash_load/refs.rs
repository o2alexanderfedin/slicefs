//! The ref actor of the crash rounds and its oracle (Phase 36, OPS-02).
//!
//! `crash_load refs` runs `slicefs root create` and `slicefs root delete`
//! against the store of a live mount while the file load runs. The mount
//! holds the store lock, so each command goes through the `ctl/` spool of
//! the mount. The journal of the actor is a text file outside the mount, one
//! record per line, each record synced:
//!
//! - `S <k> create <name>` or `S <k> delete <ref id>`: before command k
//! - `D <k> <ref id>`: after command k ended with exit 0 (the new ID of a
//!   create, the deleted ID of a delete)
//! - `E <k> <status> <text>`: command k failed (the exit status and the
//!   error text on one line); it is the last record
//!
//! A last record with no line end counts as absent, as in the file journal.
//!
//! The model of the actor (`refs.model`) has one line `<ref id> <name>` for
//! each ref of the actor that a check found. The names of the actor are
//! `r<R>-<k>` (round R, command k), so a name tells where a ref came from.
//!
//! `crash_load refs-check` is the oracle after a crash ([`check`]).

use crate::content::Rng;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// The most refs of its own that the actor keeps. At the bound it only
/// deletes (Pitfall P6: no growth of the registry over many rounds).
pub const BOUND: usize = 16;

/// The texts of the two `Gone` errors of `ctl::send` (crates/slicefs-cli/src/ctl.rs).
/// With one of them the command may or may not have run.
pub const GONE_TEXTS: [&str; 2] = ["ended before it answered request", "are gone with no answer"];

/// A command of the actor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefOp {
    Create { name: String },
    Delete { id: String },
}

impl RefOp {
    pub fn text(&self) -> String {
        match self {
            RefOp::Create { name } => format!("create {name}"),
            RefOp::Delete { id } => format!("delete {id}"),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            RefOp::Create { .. } => "create",
            RefOp::Delete { .. } => "delete",
        }
    }
}

/// How a command of the journal ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// No `D` or `E` record: the command was in flight at the crash.
    Open,
    /// `D <k> <out>`.
    Done(String),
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

    pub fn done(&mut self, k: u64, out: &str) -> io::Result<()> {
        self.line(&format!("D {k} {out}"))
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
                let op = match rest.split_once(' ') {
                    Some(("create", name)) if !name.is_empty() => RefOp::Create { name: name.to_string() },
                    Some(("delete", id)) if !id.is_empty() => RefOp::Delete { id: id.to_string() },
                    _ => return Err(format!("line {n}: bad command: {l}")),
                };
                steps.push(Step { op, end: End::Open });
            }
            "D" | "E" => {
                let count = steps.len();
                let Some(last) = steps.last_mut().filter(|s| k == count && s.end == End::Open) else {
                    return Err(format!("line {n}: {kind} {k} is not the end of the last open command"));
                };
                last.end = if kind == "D" {
                    if rest.is_empty() || rest.contains(' ') {
                        return Err(format!("line {n}: bad D record: {l}"));
                    }
                    End::Done(rest.to_string())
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

/// Parses a model of the actor: one line `<ref id> <name>` per ref.
pub fn parse_model(text: &str) -> Result<Vec<(String, String)>, String> {
    text.lines()
        .enumerate()
        .map(|(i, l)| match l.split_once(' ') {
            Some((id, name)) if !id.is_empty() && !name.is_empty() => Ok((id.to_string(), name.to_string())),
            _ => Err(format!("model line {}: not `<ref id> <name>`: {l}", i + 1)),
        })
        .collect()
}

/// The text of a model.
pub fn model_text(m: &[(String, String)]) -> String {
    m.iter().map(|(id, name)| format!("{id} {name}\n")).collect()
}

/// A name of the actor: `r<digits>-<digits>`.
pub fn is_actor_name(name: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix('r').and_then(|t| t.split_once('-')).is_some_and(|(a, b)| digits(a) && digits(b))
}

/// The result of [`check`].
#[derive(Debug, Default)]
pub struct Outcome {
    /// Each rule that did not hold; empty when the check passes.
    pub reasons: Vec<String>,
    /// The refs of the actor in the listing, in listing order.
    pub model_out: Vec<(String, String)>,
    /// The `D` count.
    pub d: usize,
    /// The `S` count.
    pub s: usize,
    /// The kind of the command in flight at the crash, if any: an `S` with
    /// no `D` or `E`, or an `E` with a `Gone` text.
    pub inflight: Option<&'static str>,
}

impl Outcome {
    pub fn pass(&self) -> bool {
        self.reasons.is_empty()
    }
}

/// The oracle of the refs after a crash (CONTEXT [Oracle] 1, 2, 3, 5):
/// - a create with a `D` gives a ref with the printed ID and the name of
///   the `S` record, when no later command of the journal deletes it;
/// - a delete with a `D` leaves no ref of that ID;
/// - the one command in flight (an `S` with no `D` or `E`, or an `E` with a
///   `Gone` text) may have run or not;
/// - an `E` with another text is a fault;
/// - a ref of the model in (earlier rounds) that this journal did not
///   delete is still there;
/// - no ref of the actor is there that the actor did not make: each listed
///   actor name is in the model in, has a `D`, or is the create in flight.
pub fn check(steps: &[Step], listing: &[Listed], model_in: &[(String, String)]) -> Outcome {
    let mut o = Outcome { s: steps.len(), ..Outcome::default() };
    let listed = |id: &str| listing.iter().find(|l| l.id == id);
    // The refs that this journal made or deleted for certain, and the
    // command in flight.
    let mut made: Vec<(&str, &str, usize)> = Vec::new();
    let mut deleted: Vec<&str> = Vec::new();
    let mut inflight: Option<&RefOp> = None;
    for (i, st) in steps.iter().enumerate() {
        let k = i + 1;
        match &st.end {
            End::Done(out) => {
                o.d += 1;
                match &st.op {
                    RefOp::Create { name } => made.push((out, name, k)),
                    RefOp::Delete { id } => {
                        if out != id {
                            o.reasons.push(format!("command {k} (delete {id}) printed the ID {out}"));
                        }
                        deleted.push(id);
                        if listed(id).is_some() {
                            o.reasons.push(format!("deleted ref {id} is back (command {k})"));
                        }
                    }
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
    o.inflight = inflight.map(RefOp::kind);
    let inflight_delete = match inflight {
        Some(RefOp::Delete { id }) => Some(id.as_str()),
        _ => None,
    };
    // A later delete of this journal decides for a ref that it made.
    for &(id, name, k) in &made {
        if deleted.contains(&id) || inflight_delete == Some(id) {
            continue;
        }
        match listed(id) {
            None => o.reasons.push(format!("acknowledged ref {id} is gone (command {k}: create {name})")),
            Some(l) if l.name.as_deref() != Some(name) => {
                o.reasons.push(format!("acknowledged ref {id} has the name {}, not {name}", l.name.as_deref().unwrap_or("(none)")));
            }
            Some(_) => {}
        }
    }
    for (id, name) in model_in {
        if listed(id).is_none() && !deleted.contains(&id.as_str()) && inflight_delete != Some(id.as_str()) {
            o.reasons.push(format!("ref {id} ({name}) of an earlier round is gone"));
        }
    }
    for l in listing {
        let Some(name) = l.name.as_deref().filter(|n| is_actor_name(n)) else { continue };
        let known = model_in.iter().any(|(id, _)| *id == l.id)
            || made.iter().any(|(id, _, _)| *id == l.id)
            || matches!(inflight, Some(RefOp::Create { name: n }) if n == name);
        if !known {
            o.reasons.push(format!("ref {} ({name}) was not made by the actor", l.id));
        }
        o.model_out.push((l.id.clone(), name.to_string()));
    }
    o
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

/// The next command: a create when the actor has no ref, a delete at the
/// bound, else either one (half and half). A delete names a ref of `own`.
pub fn draw(rng: &mut Rng, own: &[(String, String)], round: u64, k: u64) -> RefOp {
    if own.is_empty() || (own.len() < BOUND && rng.below(2) == 0) {
        RefOp::Create { name: format!("r{round}-{k}") }
    } else {
        RefOp::Delete { id: own[rng.below(own.len() as u64) as usize].0.clone() }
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
    pub daemon_pid: u32,
}

/// The ID in the JSON output of a command that ended with exit 0: `id` of
/// `root create`, `deleted` of `root delete`.
fn printed_id(op: &RefOp, stdout: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).ok()?;
    let key = match op {
        RefOp::Create { .. } => "id",
        RefOp::Delete { .. } => "deleted",
    };
    v.get(key)?.as_str().map(str::to_string)
}

/// Runs the actor until the daemon is gone (exit 3) or a command fails
/// (exit 3 for a `Gone` text, 1 for any other text). Before each command it
/// checks that the daemon runs, so it does not run offline commands beside
/// the remount (Pitfall P4).
pub fn run_actor(a: &ActorArgs) -> Result<u8, String> {
    let text = std::fs::read_to_string(a.model_in).map_err(|e| format!("{}: {e}", a.model_in.display()))?;
    let mut own = parse_model(&text).map_err(|e| format!("{}: {e}", a.model_in.display()))?;
    let mut w = Writer::create(a.journal).map_err(|e| format!("{}: {e}", a.journal.display()))?;
    let jerr = |e: io::Error| format!("{}: {e}", a.journal.display());
    let mut rng = Rng::new(a.seed ^ 0x0052_4546_5341_4354);
    let mut k = 0;
    loop {
        k += 1;
        if !daemon_alive(a.daemon_pid) {
            return Ok(3);
        }
        let op = draw(&mut rng, &own, a.round, k);
        w.start(k, &op).map_err(jerr)?;
        let mut cmd = Command::new(a.bin);
        cmd.args(["--json", "root"]);
        match &op {
            RefOp::Create { name } => cmd.arg("create").arg(a.store).args(["--name", name]),
            RefOp::Delete { id } => cmd.arg("delete").arg(a.store).arg(id),
        };
        let out = cmd.stdin(Stdio::null()).output().map_err(|e| format!("{}: {e}", a.bin.display()))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let status = out.status.code().unwrap_or(-1);
        match printed_id(&op, &stdout).filter(|_| out.status.success()) {
            Some(id) => {
                w.done(k, &id).map_err(jerr)?;
                match op {
                    RefOp::Create { name } => own.push((id, name)),
                    RefOp::Delete { id } => own.retain(|(i, _)| *i != id),
                }
            }
            None => {
                let text = if out.status.success() { format!("exit 0 with no ID in the output: {stdout}") } else { stderr.to_string() };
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

/// The oracle on an unmounted store: [`check`] over `root list`, then
/// `root log` of every listed ref (CONTEXT [Oracle] 6) and the setup tag
/// ([Oracle] 9). A journal that is not there (a round with no
/// actor) is an empty one.
/// Exit 0 pass (the model out is written), 1 fail.
pub fn run_check(a: &CheckArgs) -> Result<u8, String> {
    let steps = match std::fs::read_to_string(a.journal) {
        Ok(t) => parse(&t).map_err(|e| format!("{}: {e}", a.journal.display()))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("{}: {e}", a.journal.display())),
    };
    let text = std::fs::read_to_string(a.model_in).map_err(|e| format!("{}: {e}", a.model_in.display()))?;
    let model_in = parse_model(&text).map_err(|e| format!("{}: {e}", a.model_in.display()))?;
    let list = slicefs(a.bin, &["--json".as_ref(), "root".as_ref(), "list".as_ref(), a.store.as_os_str()]).map_err(|e| format!("root list: {e}"))?;
    let listing = parse_listing(&list)?;
    let mut o = check(&steps, &listing, &model_in);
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
    std::fs::write(a.model_out, model_text(&o.model_out)).map_err(|e| format!("{}: {e}", a.model_out.display()))?;
    println!("refs-check: pass d={} s={} inflight={} refs={}", o.d, o.s, o.inflight.unwrap_or("-"), listing.len());
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A:&str = "0190aaaa-0000-7000-8000-000000000001";
    const B: &str = "0190aaaa-0000-7000-8000-000000000002";
    const C: &str = "0190aaaa-0000-7000-8000-000000000003";
    const MAIN: &str = "0190aaaa-0000-7000-8000-0000000000ff";
    const GONE: &str = "slicefs root error: the mount of /work/run/store ended before it answered request /work/run/store/ctl/x.req; the request may or may not have run; root list shows the refs now";
    const GONE2: &str = "slicefs root error: the files of request /s/ctl/x.req are gone with no answer: a new mount start removed them";

    /// A `root list --json` text with the main branch and the given refs
    /// (each one a branch with a name).
    fn listing(refs: &[(&str, &str)]) -> String {
        let mut rows = vec![format!(r#"{{"id":"{MAIN}","kind":"branch","name":"main","target":"aa","default":true}}"#)];
        for (id, name) in refs {
            rows.push(format!(r#"{{"id":"{id}","kind":"branch","name":"{name}","target":"bb","default":false}}"#));
        }
        format!(r#"{{"schema":1,"refs":[{}]}}"#, rows.join(","))
    }

    fn run(journal: &str, refs: &[(&str, &str)], model_in: &str) -> Outcome {
        check(&parse(journal).unwrap(), &parse_listing(&listing(refs)).unwrap(), &parse_model(model_in).unwrap())
    }

    fn has(o: &Outcome, part: &str) -> bool {
        o.reasons.iter().any(|r| r.contains(part))
    }

    #[test]
    fn the_journal_records_parse() {
        let steps = parse(&format!("S 1 create r1-1\nD 1 {A}\nS 2 delete {A}\nD 2 {A}\nS 3 create r1-3\nE 3 1 {GONE}\n")).unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0], Step { op: RefOp::Create { name: "r1-1".into() }, end: End::Done(A.into()) });
        assert_eq!(steps[1], Step { op: RefOp::Delete { id: A.into() }, end: End::Done(A.into()) });
        assert_eq!(steps[2].end, End::Failed(1, GONE.into()));
        assert!(parse("").unwrap().is_empty());
    }

    #[test]
    fn a_bad_journal_is_refused() {
        assert!(parse("S 2 create r1-2\n").is_err(), "a gap");
        assert!(parse("D 1 x\n").is_err(), "a D with no S");
        assert!(parse("S 1 create r1-1\nD 1 x\nD 1 x\n").is_err(), "two ends");
        assert!(parse("S 1 create r1-1\nE 1 1 t\nS 2 create r1-2\n").is_err(), "a record after E");
        assert!(parse("S 1 rename x\n").is_err(), "an unknown command");
        assert!(parse("S 1 create r1-1\nD 1\n").is_err(), "a D with no output");
        assert!(parse("S 1 create r1-1\nE 1 x t\n").is_err(), "a bad status");
    }

    #[test]
    fn a_cut_last_line_counts_as_absent() {
        let steps = parse(&format!("S 1 create r1-1\nD 1 {A}\nS 2 create r1-2")).unwrap();
        assert_eq!(steps.len(), 1, "a cut S: the command did not start");
        let steps = parse(&format!("S 1 create r1-1\nD 1 {}", &A[..10])).unwrap();
        assert_eq!(steps[0].end, End::Open, "a cut D: the command is in flight");
        let o = check(&steps, &parse_listing(&listing(&[])).unwrap(), &[]);
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!(o.inflight, Some("create"));
    }

    #[test]
    fn an_acknowledged_create_must_be_listed() {
        let j = format!("S 1 create r1-1\nD 1 {A}\n");
        let o = run(&j, &[(A, "r1-1")], "");
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!((o.d, o.s, o.inflight), (1, 1, None));
        assert_eq!(o.model_out, vec![(A.to_string(), "r1-1".to_string())]);
        let o = run(&j, &[], "");
        assert!(has(&o, &format!("acknowledged ref {A} is gone")), "{:?}", o.reasons);
        let o = run(&j, &[(A, "r1-9")], "");
        assert!(has(&o, "has the name r1-9, not r1-1"), "{:?}", o.reasons);
    }

    #[test]
    fn an_acknowledged_delete_must_not_be_listed() {
        let model = format!("{A} r0-1\n");
        let j = format!("S 1 delete {A}\nD 1 {A}\n");
        let o = run(&j, &[], &model);
        assert!(o.pass(), "{:?}", o.reasons);
        assert!(o.model_out.is_empty());
        let o = run(&j, &[(A, "r0-1")], &model);
        assert!(has(&o, &format!("deleted ref {A} is back")), "{:?}", o.reasons);
        // A delete that printed another ID than the one it was asked for.
        let o = run(&format!("S 1 delete {A}\nD 1 {B}\n"), &[], &model);
        assert!(has(&o, &format!("command 1 (delete {A}) printed the ID {B}")), "{:?}", o.reasons);
    }

    /// A ref that this round made and then deleted is not there, and a ref
    /// that this round made and then started to delete may be there or not.
    #[test]
    fn a_create_then_a_delete_in_one_round() {
        let j = format!("S 1 create r1-1\nD 1 {A}\nS 2 delete {A}\nD 2 {A}\n");
        assert!(run(&j, &[], "").pass());
        assert!(has(&run(&j, &[(A, "r1-1")], ""), &format!("deleted ref {A} is back")));
        let j = format!("S 1 create r1-1\nD 1 {A}\nS 2 delete {A}\n");
        for refs in [vec![], vec![(A, "r1-1")]] {
            let o = run(&j, &refs, "");
            assert!(o.pass(), "{:?}", o.reasons);
            assert_eq!(o.inflight, Some("delete"));
        }
    }

    #[test]
    fn the_command_in_flight_may_have_run_or_not() {
        // A create in flight: the ref with its name is there or not.
        let j = format!("S 1 create r1-1\nD 1 {A}\nS 2 create r1-2\n");
        for refs in [vec![(A, "r1-1")], vec![(A, "r1-1"), (B, "r1-2")]] {
            let o = run(&j, &refs, "");
            assert!(o.pass(), "{:?}", o.reasons);
            assert_eq!(o.inflight, Some("create"));
            assert_eq!(o.model_out.len(), refs.len(), "the model out is the listed refs of the actor");
        }
        // A delete in flight: the ref is there or not.
        let model = format!("{A} r0-1\n");
        let j = format!("S 1 delete {A}\n");
        for refs in [vec![], vec![(A, "r0-1")]] {
            let o = run(&j, &refs, &model);
            assert!(o.pass(), "{:?}", o.reasons);
            assert_eq!(o.inflight, Some("delete"));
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
        let model = format!("{A} r0-1\n{B} r0-2\n");
        let o = run(&format!("S 1 delete {A}\nD 1 {A}\n"), &[(B, "r0-2")], &model);
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!(o.model_out, vec![(B.to_string(), "r0-2".to_string())]);
        let o = run(&format!("S 1 delete {A}\nD 1 {A}\n"), &[], &model);
        assert!(has(&o, &format!("ref {B} (r0-2) of an earlier round is gone")), "{:?}", o.reasons);
        // No journal (a mode with no actor): every ref of the model stays.
        let o = run("", &[(A, "r0-1"), (B, "r0-2")], &model);
        assert!(o.pass(), "{:?}", o.reasons);
        assert_eq!((o.d, o.s, o.inflight), (0, 0, None));
    }

    #[test]
    fn a_ref_that_the_actor_did_not_make_fails() {
        let o = run(&format!("S 1 create r1-1\nD 1 {A}\n"), &[(A, "r1-1"), (C, "r1-7")], "");
        assert!(has(&o, &format!("ref {C} (r1-7) was not made by the actor")), "{:?}", o.reasons);
        // A ref with another name (main, t0, a user ref) is not the actor's.
        let o = run("", &[(C, "t0"), (B, "dev")], "");
        assert!(o.pass(), "{:?}", o.reasons);
        assert!(o.model_out.is_empty());
    }

    #[test]
    fn the_listing_parses() {
        let l = parse_listing(&listing(&[(A, "r1-1")])).unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[1], Listed { id: A.into(), name: Some("r1-1".into()), kind: "branch".into(), target: "bb".into() });
        let l = parse_listing(r#"{"schema":1,"refs":[{"id":"x","kind":"tag","name":null,"target":"cc"}]}"#).unwrap();
        assert_eq!(l[0].name, None);
        assert!(parse_listing("not json").is_err());
        assert!(parse_listing(r#"{"schema":1}"#).is_err());
    }

    #[test]
    fn the_model_round_trips() {
        let m = vec![(A.to_string(), "r1-1".to_string()), (B.to_string(), "r2-5".to_string())];
        assert_eq!(parse_model(&model_text(&m)).unwrap(), m);
        assert!(parse_model("").unwrap().is_empty());
        assert!(parse_model("only-an-id\n").is_err());
    }

    #[test]
    fn actor_names() {
        assert!(is_actor_name("r1-1") && is_actor_name("r50-123"));
        for n in ["main", "t0", "r1", "r-1", "r1-", "x1-1", "r1-1a", "r1-1-2"] {
            assert!(!is_actor_name(n), "{n}");
        }
    }

    #[test]
    fn the_setup_tag_must_name_its_first_target() {
        let tag = |target: &str| format!(r#"{{"schema":1,"refs":[{{"id":"{A}","kind":"tag","name":"t0","target":"{target}"}}]}}"#);
        assert!(check_tag(&parse_listing(&tag("cc")).unwrap(), "t0", "cc").is_ok());
        assert!(check_tag(&parse_listing(&tag("dd")).unwrap(), "t0", "cc").unwrap_err().contains("target dd, not cc"));
        assert!(check_tag(&parse_listing(&listing(&[])).unwrap(), "t0", "cc").unwrap_err().contains("no ref named t0"));
        assert!(check_tag(&parse_listing(&listing(&[(B, "t0")])).unwrap(), "t0", "bb").unwrap_err().contains("a branch, not a tag"));
        let two = format!(
            r#"{{"schema":1,"refs":[{{"id":"{A}","kind":"tag","name":"t0","target":"cc"}},{{"id":"{B}","kind":"tag","name":"t0","target":"cc"}}]}}"#
        );
        assert!(check_tag(&parse_listing(&two).unwrap(), "t0", "cc").unwrap_err().contains("2 refs are named t0"));
    }

    #[test]
    fn the_draw_keeps_the_bound() {
        let mut rng = Rng::new(7);
        assert_eq!(draw(&mut rng, &[], 3, 1), RefOp::Create { name: "r3-1".into() });
        let full: Vec<(String, String)> = (0..BOUND).map(|i| (format!("id{i}"), format!("r1-{i}"))).collect();
        for k in 0..100 {
            match draw(&mut rng, &full, 2, k) {
                RefOp::Delete { id } => assert!(full.iter().any(|(i, _)| *i == id)),
                op => panic!("a draw at the bound: {op:?}"),
            }
        }
        let some = &full[..4];
        let creates = (0..1000).filter(|&k| matches!(draw(&mut rng, some, 2, k), RefOp::Create { .. })).count();
        assert!((400..=600).contains(&creates), "{creates}");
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
