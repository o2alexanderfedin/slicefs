//! The `root` commands: `list`, `create`, `set`, `unset`, `clone`, `delete`,
//! `log`, `commit` and `tar` of the refs of a store.
//!
//! A SliceFS branch is an engine branch and a SliceFS tag is an engine tag; a
//! pin is the engine tag `pin/<uuid>` (`metadata::names`). A ref change is one
//! swap of the engine, so these commands need no store lock and no mount:
//! they run beside a mount and a second machine sees the change at once.
//! `root list` reads the engine names, and shows a branch that a writer holds
//! (a mount) as `mounted`, with the writer from the lease of the branch (`-`
//! when the branch is free): `RefMap::writer` reads `Store::branch_writer`.
//!
//! The properties of a ref are written once, when the ref is made, into the
//! note of its commit. `root set`, `root unset` and a change of `default` are
//! refused ([`SET_REFUSAL`]).
//!
//! `root commit` is the one command that needs the mount: the mount holds the
//! writer of its branch, so a commit of that branch goes through the request
//! spool of the mount (`crate::ctl`).

use std::collections::BTreeMap;
use std::error::Error;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use metadata::commit::MAX_MESSAGE;
use metadata::names::{check_user_name, short_prefix_lens, Fresh, LogItem, RefInfo, RefKind, RefMap};
use serde::{Deserialize, Serialize};
use crate::{Hashers, HostPlaces, StoreOpener};

use crate::content;
use crate::expiry;
use crate::header::{self, Want};

/// The version of the JSON that `root list` and `pin list` print.
const JSON_SCHEMA: u32 = 2;

/// The length of the writer id in the table of `root list` (the JSON has the
/// whole id).
const WRITER_SHORT: usize = 12;

/// What `root set`, `root unset` and a change of `default` say: the properties
/// of a ref are written once, in the note of its commit, when the ref is made.
pub(crate) const SET_REFUSAL: &str = "not supported on this store: properties are written once, when the ref is made";

/// What `root log` prints at a parent commit that the collector removed.
pub(crate) const GONE_LINE: &str = "older commits were removed by the collector";

// ── Output ────────────────────────────────────────────────────────────────────

/// Write `text` and a newline to stdout, and flush. A closed stdout (`root
/// list | head -1`) is an `io::Error` of kind `BrokenPipe` that the caller
/// returns; `main` ends such a command with exit code 0. `println!` would
/// panic (exit code 101) instead.
pub(crate) fn print_line(text: std::fmt::Arguments<'_>) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_fmt(text)?;
    out.write_all(b"\n")?;
    out.flush()
}

/// True when `e` is a write to a closed stdout (see [`print_line`]).
pub fn is_broken_pipe(e: &(dyn Error + 'static)) -> bool {
    e.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
}

/// `YYYY-MM-DDTHH:MM:SSZ` for Unix seconds (UTC, proleptic Gregorian).
pub(crate) fn utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rem / 3_600, rem % 3_600 / 60, rem % 60)
}

/// `s` with each control character written as an escape (`\u{1b}`), so a
/// name or a value cannot drive the terminal. Other text is unchanged.
pub(crate) fn printable(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// One ref in the JSON of `root list`.
#[derive(Serialize)]
struct RefRow<'a> {
    id: String,
    id_short: String,
    kind: &'static str,
    name: Option<&'a str>,
    engine_name: &'a str,
    target: String,
    parent: Option<String>,
    created_at: u64,
    expires_at: Option<u64>,
    mounted: bool,
    /// The mounts of the ref on this machine (E2 of Phase 61): also of a tag,
    /// a pin and a `--read-only` mount; empty when none.
    mounts: Vec<MountRow>,
    /// The writer that holds the lease of the branch (none: free).
    writer: Option<String>,
    damaged: Option<&'a str>,
    props: &'a BTreeMap<String, String>,
}

/// One mount of a ref on this machine, in the JSON of `root list`.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
struct MountRow {
    /// The mount point, in its printable form ([`printable`]).
    mountpoint: String,
    /// `read-write`, `read-only`, or `unknown` (a link of another release).
    access: &'static str,
}

/// The mounts of `store` on this machine ([`crate::ctl::live_mounts`]), for
/// the `MOUNT` column of `root list` and `pin list`. A `ctl/` that cannot be
/// read gives no mounts and a note on stderr: the list itself does not fail.
pub(crate) fn mounts_here(places: &impl HostPlaces, store: &Path) -> Vec<crate::ctl::MountHere> {
    match crate::ctl::live_mounts(places, store) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("note: the MOUNT column is empty: the mounts of this machine cannot be read: {e}");
            Vec::new()
        }
    }
}

/// The mounts in `here` of the ref `e`, sorted by mount point: a link with
/// a ref ID matches by the ID, a link with none by the engine name. A mount
/// with no mount point or no link is not shown.
fn mounts_of(e: &RefInfo, here: &[crate::ctl::MountHere]) -> Vec<MountRow> {
    let id = e.id.to_string();
    let mut rows: Vec<MountRow> = here
        .iter()
        .filter_map(|m| {
            let link = m.link.as_ref()?;
            let matches = match &link.ref_id {
                Some(r) => *r == id,
                None => link.engine_name.as_deref() == Some(e.engine_name.as_str()),
            };
            let at = m.mountpoint.as_ref().filter(|_| matches)?;
            let access = match link.access {
                Some(crate::ctl::AccessWord::ReadWrite) => "read-write",
                Some(crate::ctl::AccessWord::ReadOnly) => "read-only",
                None => "unknown",
            };
            Some(MountRow { mountpoint: printable(&at.to_string_lossy()), access })
        })
        .collect();
    rows.sort_by(|a, b| a.mountpoint.cmp(&b.mountpoint));
    rows
}

#[derive(Serialize)]
struct RefList<'a> {
    schema: u32,
    refs: Vec<RefRow<'a>>,
}

/// Print the refs of `infos` (sorted by ID) for which `keep` is true. The
/// shortest prefix is over ALL refs, before the filter, so a prefix that is
/// shown always picks one ref.
pub(crate) fn print_refs(refs: &RefMap, infos: &[RefInfo], keep: impl Fn(&RefInfo) -> bool, here: &[crate::ctl::MountHere], json: bool) -> Result<(), Box<dyn Error>> {
    for line in ref_lines(refs, infos, keep, here, json)? {
        print_line(format_args!("{line}"))?;
    }
    Ok(())
}

/// The lines of [`print_refs`]: the JSON, or the table. `here` is the list
/// of the mounts of this machine ([`mounts_here`]).
fn ref_lines(refs: &RefMap, infos: &[RefInfo], keep: impl Fn(&RefInfo) -> bool, here: &[crate::ctl::MountHere], json: bool) -> Result<Vec<String>, Box<dyn Error>> {
    let lens = short_prefix_lens(infos);
    let shown: Vec<(&RefInfo, usize)> = infos.iter().zip(lens).filter(|(e, _)| keep(e)).collect();
    let writers: Vec<Option<storage_engine::WriterId>> = shown.iter().map(|(e, _)| refs.writer(e)).collect();
    let mounted: Vec<bool> = shown.iter().map(|(e, _)| refs.is_leased(e)).collect::<Result<_, _>>()?;

    if json {
        let rows = shown
            .iter()
            .zip(mounted.iter().zip(&writers))
            .map(|((e, len), (&mounted, writer))| RefRow {
                id: e.id.to_string(),
                id_short: e.id.hex()[..*len].to_owned(),
                kind: e.kind.name(),
                name: e.props.name.as_deref(),
                engine_name: &e.engine_name,
                target: e.commit_key().to_hex(),
                parent: e.props.parent.map(|p| p.to_string()),
                created_at: e.props.created_at,
                expires_at: e.props.expires,
                mounted,
                mounts: mounts_of(e, here),
                writer: writer.map(|w| w.to_string()),
                damaged: e.damaged.as_deref(),
                props: &e.props.user,
            })
            .collect();
        return Ok(vec![serde_json::to_string_pretty(&RefList { schema: JSON_SCHEMA, refs: rows })?]);
    }

    // E2 of Phase 61: MOUNT between FLAGS and PROPS (PROPS is free text, so
    // it stays last).
    let mut rows: Vec<[String; 11]> = vec![["ID", "KIND", "NAME", "TARGET", "PARENT", "CREATED", "EXPIRES", "WRITER", "FLAGS", "MOUNT", "PROPS"].map(str::to_owned)];
    for (((e, len), &mounted), writer) in shown.iter().zip(&mounted).zip(&writers) {
        let mut flags = Vec::new();
        if mounted {
            flags.push("mounted");
        }
        if e.damaged.is_some() {
            flags.push("damaged");
        }
        let props: Vec<String> = e.props.user.iter().map(|(k, v)| format!("{}={}", printable(k), printable(v))).collect();
        let dash = |s: String| if s.is_empty() { "-".to_owned() } else { s };
        let mounts: Vec<String> = mounts_of(e, here).into_iter().map(|m| m.mountpoint).collect();
        rows.push([
            e.id.hex()[..*len].to_owned(),
            e.kind.name().to_owned(),
            e.props.name.as_deref().map_or_else(|| "-".to_owned(), printable),
            e.commit_key().to_hex()[2..14].to_owned(),
            e.props.parent.map_or_else(|| "-".to_owned(), |p| p.hex()[..12].to_owned()),
            utc(e.props.created_at),
            e.props.expires.map_or_else(|| "-".to_owned(), utc),
            writer.map_or_else(|| "-".to_owned(), |w| w.to_string()[..WRITER_SHORT].to_owned()),
            dash(flags.join(" ")),
            dash(mounts.join(", ")),
            dash(props.join(" ")),
        ]);
    }
    let mut widths = [0usize; 11];
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let mut lines = Vec::new();
    for row in &rows {
        let mut line = String::new();
        for (i, cell) in row.iter().enumerate() {
            line.push_str(cell);
            if i + 1 < row.len() {
                let pad = widths[i] - cell.chars().count() + 2;
                line.extend(std::iter::repeat_n(' ', pad));
            }
        }
        lines.push(line);
    }
    Ok(lines)
}

// ── The clock and the open of the refs ────────────────────────────────────────

/// The clock of one command: read once, so every record of the command
/// carries the same time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Now {
    pub ms: u64,
    pub secs: u64,
}

impl Now {
    /// The system clock now (a clock before 1970 reads as 0).
    pub(crate) fn read() -> Now {
        let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        Now { ms, secs: ms / 1000 }
    }

    /// The ID and the clock of a command that makes a ref.
    pub(crate) fn fresh(self) -> Result<Fresh, Box<dyn Error>> {
        Ok(Fresh { ms: self.ms, rand: content::random_bytes::<10>()? })
    }
}

/// The refs of `store` for a command that makes or deletes a ref: the header
/// allows a write, and the expiry pass ran first (PIN-02), with its notes on
/// stderr. The caller reads the clock once and gives it as `now`.
pub(crate) fn changing(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, now: Now) -> Result<RefMap, Box<dyn Error>> {
    changing_with_in(app, store, now, |note| eprintln!("{note}"), true)
}


/// [`changing`] with the notes of the expiry pass given to `sink`, and with
/// `write` false: the refs only to read (no expiry pass, no write check).
pub(crate) fn changing_with_in(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    now: Now,
    mut sink: impl FnMut(&str),
    write: bool,
) -> Result<RefMap, Box<dyn Error>> {
    if !write {
        return Ok(crate::open::ref_map(app, store)?);
    }
    let refs = crate::open::ref_map_for_write(app, store)?;
    let report = expiry::sweep(&refs, now.secs)?;
    for note in expiry::notes(&report) {
        sink(note);
    }
    Ok(refs)
}

/// The text of a refused name (the rules of `metadata::names`).
pub(crate) fn check_name(name: &str) -> Result<(), Box<dyn Error>> {
    check_user_name(name).map_err(|e| format!("the name {} is refused: {e}", printable(name)).into())
}

// ── root create ───────────────────────────────────────────────────────────────

/// The JSON of `root create` and `root clone`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Created {
    pub id: String,
    pub target: String,
    /// The tag of the name was there with the same tree, and nothing was made
    /// (D-6 of Phase 49). In the JSON only when it is true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub existed: bool,
}

/// Print the output of `root create` and `root clone`: the ID, or with
/// `json` the JSON line.
fn print_created(c: &Created, json: bool) -> Result<(), Box<dyn Error>> {
    if json {
        print_line(format_args!("{}", serde_json::to_string(c)?))?;
    } else {
        print_line(format_args!("{}", c.id))?;
    }
    Ok(())
}

/// ROOT-01: make a branch at a new commit of an empty tree and print its ID.
/// The branch is an engine branch of that name (or of the ID text), made by one
/// create-once swap, with its properties in the note of its first commit. A
/// name that is taken, also a deleted one that the collector has not freed,
/// is refused. The ref is durable when this returns.
pub fn create(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, name: Option<&str>, json: bool) -> Result<(), Box<dyn Error>> {
    if let Some(n) = name {
        check_name(n)?;
    }
    let now = Now::read();
    let refs = changing(app, store, now)?;
    let info = refs.create_branch(name, BTreeMap::new(), None, now.fresh()?)?;
    print_created(&Created { id: info.id.to_string(), target: info.commit_key().to_hex(), existed: false }, json)
}

// ── root set, root unset ──────────────────────────────────────────────────────

/// `root set`, `root unset` and a change of `default`: refused. The properties
/// of a ref are written once, when the ref is made.
pub fn refuse_set() -> Result<(), Box<dyn Error>> {
    Err(SET_REFUSAL.into())
}

// ── root clone ────────────────────────────────────────────────────────────────

/// ROOT-04: make a ref at the last commit of another ref, in O(1). The new
/// ref has the commit of the source as its first head and the source as its
/// parent. No object is copied: a held reader of the source keeps its packs
/// until the new name has them (`Writer::open_branch_from`). `kind` is the
/// kind of the new ref: a branch or a tag.
///
/// A tag gets a snapshot object (#525). A tag name that a tag of the same
/// tree has already is a success (D-6 of Phase 49): it prints the ID of that
/// tag and a note, and makes nothing.
pub fn clone(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, source: &str, name: Option<&str>, kind: RefKind, json: bool) -> Result<(), Box<dyn Error>> {
    if let Some(n) = name {
        check_name(n)?;
    }
    let now = Now::read();
    let refs = changing(app, store, now)?;
    let src = refs.resolve(source, |_| true)?;
    let fresh = now.fresh()?;
    let info = refs.clone_ref(&src, kind, name, fresh)?;
    let existed = info.id != fresh.id();
    if existed {
        eprintln!("{}", existed_note(&info));
    }
    print_created(&Created { id: info.id.to_string(), target: info.commit_key().to_hex(), existed }, json)
}

/// The note of a tag name that a tag of the same tree has already (D-6), or
/// of the root of the same tree that an unnamed seed found (#621): a tag or a
/// branch.
pub(crate) fn existed_note(info: &RefInfo) -> String {
    format!("note: the {} {} exists with the same tree; nothing was made", info.kind.name(), printable(&info.engine_name))
}

// ── root keep ─────────────────────────────────────────────────────────────────

/// Keep a temporary branch: make a branch at its last commit (a fork of the
/// held commit, no object is copied), then delete the temporary branch. A
/// temporary branch that a writer holds is refused before anything is made.
///
/// A crash of the temp mount on this machine can leave acknowledged (synced)
/// requests in the write log of the temporary branch. No mount opens a
/// temporary branch again, so keep replays that log onto the head of the
/// temporary branch and commits it first, as a mount start does for its own
/// branch (`recover_pending_log`): the kept branch has every acknowledged
/// write. A log that does not replay stops the keep, with nothing made.
pub fn keep(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, sel: &str, name: Option<&str>, json: bool) -> Result<(), Box<dyn Error>> {
    if let Some(n) = name {
        check_name(n)?;
    }
    let now = Now::read();
    let refs = changing(app, store, now)?;
    let mut temp = refs.resolve(sel, |k| k == RefKind::Temp)?;
    if !refs.end_dead(&[&temp])?[0] {
        return Err(format!("{} is held by a writer (a mount): unmount it first", printable(&temp.engine_name)).into());
    }
    let pending = crate::branch_read::read_branch(app, store, &temp.engine_name).map_err(|e| format!("the write log of {} cannot be read: {e}", printable(&temp.engine_name)))?.pending;
    if pending > 0 {
        let opened = header::check(app, store, Want::Write)?;
        let dirty = crate::filesystem::DirtyConfig::default();
        let opts = crate::mount_target::RecoverOpts::of_app(app, &dirty, opened.header.as_ref(), None);
        let recovered = crate::mount_target::recover_pending_log(app, store, &temp.engine_name, &opts).map_err(|e| keep_replay_failed(&temp.engine_name, e))?;
        if let Some(recovered) = recovered {
            eprintln!("{}", recovered.line);
        }
        temp = refs.resolve(&temp.id.to_string(), |k| k == RefKind::Temp)?;
    }
    let info = refs.clone_ref(&temp, RefKind::Branch, name, now.fresh()?)?;
    refs.delete(&temp).map_err(|e| format!("the branch {} was made, but the temporary branch {} was not deleted: {e}", info.id, temp.id))?;
    print_created(&Created { id: info.id.to_string(), target: info.commit_key().to_hex(), existed: false }, json)
}

/// The error of `root keep` when the write log of the temporary branch
/// `name` did not replay: the text names the branch, and the error of the
/// recovery is its source, so a give-up on a busy store stays visible to
/// the exit code of the CLI (owner answer Q2 of Phase 71: 75).
fn keep_replay_failed(name: &str, e: Box<dyn Error>) -> Caused {
    Caused { text: format!("the write log of {} did not replay, so nothing was kept: {e}", printable(name)), source: e }
}

/// An error with a text of its own and the error that caused it as its
/// source. A busy store error stays in the chain, so the CLI exits 75 for
/// it (owner answer Q2 of Phase 71).
#[derive(Debug)]
pub(crate) struct Caused {
    text: String,
    source: Box<dyn Error>,
}

/// The [`Caused`] error with the text `text` and the source `e`.
pub(crate) fn caused(text: String, e: impl Into<Box<dyn Error>>) -> Box<dyn Error> {
    Box::new(Caused { text, source: e.into() })
}

impl std::fmt::Display for Caused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl Error for Caused {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&*self.source)
    }
}

// ── root delete ───────────────────────────────────────────────────────────────

/// The JSON of `root delete`.
#[derive(Serialize)]
struct Deleted {
    deleted: String,
    last_commit: String,
}

/// ROOT-05: delete a ref and print its last commit. A branch that a writer
/// holds (a mount) is refused, also with `--force`: the engine says so. The
/// last branch of the store needs `--force`. The engine leaves a tombstone: the
/// name is taken until a collector run frees it after its grace time.
pub fn delete(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, sel: &str, force: bool, json: bool) -> Result<(), Box<dyn Error>> {
    let now = Now::read();
    let refs = changing(app, store, now)?;
    let info = refs.resolve(sel, |_| true)?;
    // A branch that a writer holds is refused first, also with `--force`.
    if !refs.end_dead(&[&info])?[0] {
        return Err(format!("{} is held by a writer (a mount): unmount it first", printable(&info.engine_name)).into());
    }
    if info.kind == RefKind::Branch && !force {
        let branches = refs.list(&[RefKind::Branch])?;
        if branches.len() == 1 {
            return Err(format!("ref {} is the last branch of the store; delete it with --force", info.id).into());
        }
    }
    refs.delete(&info)?;
    let last = info.commit_key().to_hex();
    if json {
        print_line(format_args!("{}", serde_json::to_string(&Deleted { deleted: info.id.to_string(), last_commit: last })?))?;
    } else {
        match &info.props.name {
            Some(n) => print_line(format_args!("deleted {} ({}); last commit {last}", info.id, printable(n)))?,
            None => print_line(format_args!("deleted {}; last commit {last}", info.id))?,
        }
    }
    Ok(())
}

// ── root log ──────────────────────────────────────────────────────────────────

/// The short hash of a commit: hex digits 2..14 (the first two are the tag).
fn short_hash(key: &slicefs_traits::key::ObjectKey) -> String {
    key.to_hex()[2..14].to_owned()
}

/// ROOT-07: print the first-parent chain of the ref that `sel` names, newest
/// first. Each line is written when the commit is read, so the memory does not
/// depend on the length of the chain. A parent that the collector removed ends
/// the chain with [`GONE_LINE`], and the command succeeds (parents are weak
/// links).
pub fn log(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, sel: &str, json: bool) -> Result<(), Box<dyn Error>> {
    let refs = crate::open::ref_map(app, store)?;
    let info = refs.resolve(sel, |_| true)?;
    write_log(&mut io::stdout().lock(), &refs, &info, json)
}

/// The output of `root log` for `info`, written to `out` as the walk goes.
fn write_log(out: &mut impl Write, refs: &RefMap, info: &RefInfo, json: bool) -> Result<(), Box<dyn Error>> {
    let mut count = 0usize;
    let mut gone: Option<slicefs_traits::key::ObjectKey> = None;
    // The error of a write to `out` is kept as it is (a closed stdout is an
    // `io::Error` of kind `BrokenPipe` that `main` ends with exit code 0).
    let mut held: Option<Box<dyn Error>> = None;
    let walked = refs.log(info, &mut |item| {
        let step = (|| -> Result<(), Box<dyn Error>> {
            match item {
                LogItem::Commit(key, c) => {
                    if json {
                        // The head of the object is written with the first
                        // commit, so an error before it leaves stdout empty.
                        if count == 0 {
                            write!(out, "{{\"schema\":{JSON_SCHEMA},\"ref\":{},\"commits\":[", serde_json::to_string(&info.id.to_string())?)?;
                        } else {
                            write!(out, ",")?;
                        }
                        let node: String = c.node.iter().map(|b| format!("{b:02x}")).collect();
                        let row = serde_json::json!({ "commit": key.to_hex(), "time": c.time, "node": node, "message": c.message });
                        write!(out, "{}", serde_json::to_string(&row)?)?;
                    } else {
                        let node: String = c.node[..4].iter().map(|b| format!("{b:02x}")).collect();
                        let msg = c.message.as_deref().map_or_else(|| "-".to_owned(), printable);
                        writeln!(out, "{}  {}  {node}  {msg}", short_hash(&key), utc(c.time))?;
                    }
                    count += 1;
                }
                LogItem::Gone(key) => {
                    if !json {
                        writeln!(out, "{GONE_LINE}")?;
                    }
                    gone = Some(key);
                }
            }
            Ok(())
        })();
        step.map(|()| true).map_err(|e| {
            let text = e.to_string();
            held = Some(e);
            metadata::names::RefError::Failed(text)
        })
    });
    if let Err(e) = walked {
        // JSON whose head is out: close the object with the error, so stdout
        // stays one JSON object (IN-06). The command still fails.
        let error: Box<dyn Error> = held.take().unwrap_or_else(|| e.into());
        if json && count > 0 && !is_broken_pipe(&*error) {
            let _ = writeln!(out, "],\"gone\":null,\"error\":{}}}", serde_json::to_string(&error.to_string())?);
            let _ = out.flush();
        }
        return Err(error);
    }
    if json {
        let tail = gone.map_or_else(|| "null".to_owned(), |k| format!("\"{}\"", k.to_hex()));
        writeln!(out, "],\"gone\":{tail}}}")?;
    }
    out.flush()?;
    Ok(())
}

// ── root commit ───────────────────────────────────────────────────────────────

/// The JSON of `root commit`.
#[derive(Serialize)]
struct Committed {
    #[serde(rename = "ref")]
    id: String,
    commit: String,
    /// True when this command wrote a commit object for the ref.
    new: bool,
    /// The ID of the tag of `--snapshot` (none without it).
    tag: Option<String>,
    /// The tag of the name was there with the same tree, and nothing was made
    /// (D-6 of Phase 49). In the JSON only when it is true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    existed: bool,
}

/// The checks of the arguments of `root commit`, before any write: the
/// length of `message` (the encoder asserts the limit) and the name rules of
/// `name`. The client runs them, and the request server of a mount runs them
/// again (it trusts no client).
pub(crate) fn check_commit_args(message: Option<&str>, name: Option<&str>) -> Result<(), Box<dyn Error>> {
    if let Some(m) = message
        && m.len() > MAX_MESSAGE
    {
        return Err(format!("the message is {} bytes; a commit message is at most {MAX_MESSAGE} bytes", m.len()).into());
    }
    if let Some(n) = name {
        check_name(n)?;
    }
    Ok(())
}

/// The kind rule of `root commit`: a branch or a temporary branch.
pub(crate) fn committable(info: &RefInfo) -> Result<(), Box<dyn Error>> {
    if matches!(info.kind, RefKind::Branch | RefKind::Temp) {
        return Ok(());
    }
    Err(format!(
        "ref {} is a {}: a tag or a pin names a fixed commit and takes no commit; commit a branch or a temporary branch",
        info.id,
        info.kind.name()
    )
    .into())
}

/// The output of `root commit`, offline and online: the no-change note on
/// stderr when a message was given and no commit object was written, then
/// the hash (and the tag ID of `--snapshot`), or one JSON line.
fn print_committed(c: &Committed, message_given: bool, json: bool) -> Result<(), Box<dyn Error>> {
    if message_given && !c.new {
        eprintln!("note: ref {} has no change since commit {}; the message is not stored", c.id, c.commit);
    }
    if json {
        print_line(format_args!("{}", serde_json::to_string(c)?))?;
    } else {
        print_line(format_args!("{}", c.commit))?;
        if let Some(tag) = &c.tag {
            print_line(format_args!("{tag}"))?;
        }
    }
    Ok(())
}

/// ROOT-06: commit the ref that `sel` names (default: the branch of this
/// host) and print its commit hash.
///
/// On a mounted store (`ctl::Mode::Online`) the mount runs the command
/// (`ctl::Op::Commit`): it commits the mounted branch with the commit of the
/// commit timer and the unmount, and it replies after the sync. The client
/// prints the notes of the reply on stderr, then the same output as offline.
///
/// Offline, on a store that no mount holds, an unmounted branch has no
/// uncommitted state except a write log that a crash left: the recovery of a
/// mount start (`recover_pending_log`) replays it onto the head and commits it,
/// with `message` only when the log belongs to the selected ref. The branch is
/// opened (its lease and its journal) only when a request is pending: a
/// command with nothing to do writes no file of the store. The hash is printed
/// after the commit is synced.
///
/// `snapshot` (CONTEXT [--snapshot]): after the replay, a tag at the commit of
/// the ref (the expiry pass runs first, as for each command that makes a ref);
/// the tag ID is printed after the hash. The name is checked before the replay.
pub fn commit(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    sel: Option<&str>,
    message: Option<&str>,
    snapshot: bool,
    name: Option<&str>,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    check_commit_args(message, name)?;
    let message = message.filter(|m| !m.is_empty());
    match crate::ctl::mode(app, store)? {
        crate::ctl::Mode::Offline => {}
        crate::ctl::Mode::Online => {
            let op = crate::ctl::Op::Commit { sel: sel.map(str::to_owned), message: message.map(str::to_owned), snapshot, name: name.map(str::to_owned) };
            let (reply, notes) = crate::ctl::send(app, store, op)?;
            for note in notes {
                eprintln!("{note}");
            }
            let crate::ctl::Reply::Committed { r#ref, commit, new, tag, existed } = reply else {
                return Err("the mount answered the commit request with a reply of another kind".into());
            };
            return print_committed(&Committed { id: r#ref, commit, new, tag, existed }, message.is_some(), json);
        }
    }
    // The header for the recovery (`ctl::mode` checked it for a write).
    let opened = header::check(app, store, Want::Read)?;
    let host = app.branch()?;
    let now = Now::read();
    // The expiry pass runs at the start of each command that changes refs:
    // with no ended ref it writes nothing.
    let refs = changing(app, store, now)?;
    let resolve = |refs: &RefMap| -> Result<RefInfo, Box<dyn Error>> {
        let info = match sel {
            Some(sel) => refs.resolve(sel, |_| true)?,
            None => refs.resolve(&host, |k| k == RefKind::Branch).map_err(|_| format!("the branch {} of this host is not in the store; give the ref: slicefs root commit {} <ref>", printable(&host), store.display()))?,
        };
        committable(&info)?;
        Ok(info)
    };
    let mut info = resolve(&refs)?;
    let mine = info.engine_name == host;

    // A write log that a crash left on the branch of this host: replay it onto
    // its head and commit it.
    let mut new = false;
    let pending = crate::branch_read::read(app, store).map_err(|e| format!("failed to load the branch: {e}"))?.pending;
    if pending > 0 {
        let dirty = crate::filesystem::DirtyConfig::default();
        let opts = crate::mount_target::RecoverOpts::of_app(app, &dirty, opened.header.as_ref(), if mine { message } else { None });
        if let Some(recovered) = crate::mount_target::recover_pending_log(app, store, &host, &opts)? {
            eprintln!("{}", recovered.line);
            if mine {
                new = recovered.outcome.new;
            } else if message.is_some() {
                eprintln!("note: the write log of the branch {} was replayed and committed with no message", printable(&host));
            }
            info = resolve(&refs)?;
        }
    }

    let mut existed = false;
    let tag = if snapshot {
        let fresh = now.fresh()?;
        let tag = refs.tag(name, info.commit_key(), &info, fresh)?;
        existed = tag.id != fresh.id();
        if existed {
            eprintln!("{}", existed_note(&tag));
        }
        Some(tag.id.to_string())
    } else {
        None
    };
    print_committed(&Committed { id: info.id.to_string(), commit: info.commit_key().to_hex(), new, tag, existed }, message.is_some(), json)
}

// ── root tar ──────────────────────────────────────────────────────────────────

/// Where the bytes of `root tar` came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TarFrom {
    /// The stored tar view of the commit.
    View,
    /// A canonical stream of the tree of the commit.
    Stream,
}

/// The size of the output buffer of `root tar`: its RAM does not grow with
/// the size of the tar.
const TAR_OUT_BUF: usize = 64 * 1024;

/// OBJ-07: `root tar`. Writes the canonical tar of the commit of the ref that
/// `sel` names to the file `out`, or to stdout (no `out`, or `-`). See
/// [`write_tar`]. On an error the output file is removed: it holds a part of
/// an archive. A closed stdout (`| head -c 512`) is the `io::Error` of kind
/// `BrokenPipe`, which `main` ends with exit code 0.
pub fn tar(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, sel: &str, out: Option<&Path>) -> Result<(), Box<dyn Error>> {
    match out {
        Some(path) if path != Path::new("-") => {
            // The file is made at the first byte of the tar: a ref that does
            // not resolve or open leaves a file of that name as it was.
            let mut w = OutWriter::new(LazyFile { path, file: None });
            let made = write_tar(app, store, sel, &mut w).and_then(|_| w.finish().map_err(Into::into));
            if let Err(e) = made {
                let made_file = w.w.get_ref().file.is_some();
                drop(w);
                if made_file {
                    let _ = std::fs::remove_file(path);
                }
                return Err(e);
            }
            Ok(())
        }
        _ => {
            let mut w = OutWriter::new(io::stdout().lock());
            match write_tar(app, store, sel, &mut w).and_then(|_| w.finish().map_err(Into::into)) {
                Ok(()) => Ok(()),
                Err(e) => Err(w.broken_pipe().map_or(e, Into::into)),
            }
        }
    }
}

/// The output file of `root tar -o FILE`, made (or truncated) at the first
/// write.
struct LazyFile<'a> {
    path: &'a Path,
    file: Option<std::fs::File>,
}

impl Write for LazyFile<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let file = match &mut self.file {
            Some(f) => f,
            None => {
                let f = std::fs::File::create(self.path).map_err(|e| io::Error::new(e.kind(), format!("root tar: {}: {e}", self.path.display())))?;
                self.file.insert(f)
            }
        };
        file.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), Write::flush)
    }
}

/// The output of `root tar` through a fixed buffer. It keeps the kind of the
/// first write error, so a closed stdout stays a `BrokenPipe` error also when
/// a tar error wraps it.
struct OutWriter<W: Write> {
    w: io::BufWriter<W>,
    failed: Option<io::ErrorKind>,
}

impl<W: Write> OutWriter<W> {
    fn new(w: W) -> Self {
        OutWriter { w: io::BufWriter::with_capacity(TAR_OUT_BUF, w), failed: None }
    }

    /// Writes the buffered bytes out.
    fn finish(&mut self) -> io::Result<()> {
        let r = self.w.flush();
        self.note(r)
    }

    /// A `BrokenPipe` error when a write found the reader gone.
    fn broken_pipe(&self) -> Option<io::Error> {
        (self.failed == Some(io::ErrorKind::BrokenPipe)).then(|| io::Error::from(io::ErrorKind::BrokenPipe))
    }

    fn note<T>(&mut self, r: io::Result<T>) -> io::Result<T> {
        if let Err(e) = &r {
            self.failed.get_or_insert(e.kind());
        }
        r
    }
}

impl<W: Write> Write for OutWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let r = self.w.write(buf);
        self.note(r)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.finish()
    }
}

/// The bytes of `root tar` into `out`: the commit that the ref `sel` names
/// now (a branch, a temporary branch, a tag or a pin), with a hold, so a
/// collector on any machine keeps it while the command reads, also when the
/// ref is deleted. A commit with a tar view (D-1 of Phase 49) gives the bytes
/// of the view; any other commit gives the canonical stream of its tree
/// (OBJ-07). The two are the same bytes for the same tree. The scratch files
/// of the walk (the hard-link map past its RAM budget) go into a folder of
/// their own in the temp folder, which goes at the end.
///
/// On a tag, the open is one GET of the snapshot object and no read of a
/// pack table (D-7): the view and the tree are read from the packs that the
/// snapshot object lists.
pub fn write_tar(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, sel: &str, out: &mut dyn Write) -> Result<TarFrom, Box<dyn Error>> {
    let refs = crate::open::ref_map(app, store)?;
    let info = refs.resolve(sel, |_| true)?;
    let branch = matches!(info.kind, RefKind::Branch | RefKind::Temp);
    let (io, engine) = crate::open::store_io_read_ref(app, store, &info.engine_name, branch, true)
        .map_err(|e| format!("root tar: the commit of {} cannot be opened: {e}", printable(sel)))?;
    let cs = std::sync::Arc::clone(io.store());
    let renew = crate::lease::RenewThread::start_hold(std::sync::Arc::clone(&cs), info.engine_name.clone(), crate::lease::stderr_sink());
    let made = tar_of_commit(io, &engine, out);
    // The hold ends: the renew thread first, then the front gives it back.
    drop(renew);
    let closed = cs.close();
    let from = made?;
    closed?;
    Ok(from)
}

/// [`write_tar`] of the engine commit `engine`, read through `io`.
fn tar_of_commit(io: metadata::store_io::StoreIo, engine: &storage_engine::Commit, out: &mut dyn Write) -> Result<TarFrom, Box<dyn Error>> {
    use crate::tar::{tree, view};
    let cs = std::sync::Arc::clone(io.store());
    let head = metadata::commit::read_head(&cs, engine)?;
    let bytes = metadata::store_io::get_object(&cs, &head.commit).map_err(|e| format!("root tar: the commit object cannot be read: {e}"))?;
    let commit = metadata::commit::Commit::decode(&bytes)?;
    if let Some(v) = commit.view.filter(|v| v.kind == metadata::commit::VIEW_TAR_V1) {
        view::read_view(&cs, &v.root, out)?;
        return Ok(TarFrom::View);
    }
    let meta = metadata::store::DictMetadataStore::load_from_root(std::sync::Arc::new(std::sync::Mutex::new(io)), &commit.tree)?;
    let scratch = tempfile::Builder::new().prefix("slicefs-tar-").tempdir().map_err(|e| format!("root tar: scratch folder: {e}"))?;
    let opts = tree::WalkOptions { scratch: scratch.path().to_path_buf(), ..tree::WalkOptions::default() };
    let mut sink = tree::StreamSink::new(out, &cs);
    tree::walk_tree_with(&meta, &cs, &mut sink, &opts)?;
    sink.into_inner()?;
    Ok(TarFrom::Stream)
}

// ── root list ─────────────────────────────────────────────────────────────────

/// ROOT-02: print the refs of the store, all of them or only those of `kind`.
pub fn list(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, kind: Option<RefKind>, json: bool) -> Result<(), Box<dyn Error>> {
    let refs = crate::open::ref_map(app, store)?;
    let infos = refs.list_all()?;
    print_refs(&refs, &infos, |e| kind.is_none_or(|k| e.kind == k), &mounts_here(app, store), json)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Owner answer Q2: a `root keep` whose replay gave up on a busy store
    /// keeps the busy error as the source of its error (exit code 75), with
    /// the text of before; another failure is not busy.
    #[test]
    fn a_keep_whose_replay_gave_up_on_a_busy_store_keeps_the_busy_source() {
        let busy: Box<dyn Error> = Box::new(slicefs_traits::metadata::MetaError::busy(Some(std::time::Duration::from_secs(7)), None));
        let e = keep_replay_failed("t-1", busy);
        assert!(e.to_string().starts_with("the write log of t-1 did not replay, so nothing was kept: the store is busy: it made no progress for 7 s"), "{e}");
        assert!(crate::is_busy_error(&e), "the busy source is lost: {e:?}");
        let e = keep_replay_failed("t-1", "write log record 3 (write) did not replay: errno 5".into());
        assert_eq!(e.to_string(), "the write log of t-1 did not replay, so nothing was kept: write log record 3 (write) did not replay: errno 5");
        assert!(!crate::is_busy_error(&e), "a failure that is not busy");
    }

    #[test]
    fn utc_text() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc(1_700_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn printable_escapes_control_chars() {
        assert_eq!(printable("plain é"), "plain é");
        assert_eq!(printable("a\u{1b}[31mb"), "a\\u{1b}[31mb");
        assert_eq!(printable("a\nb"), "a\\nb");
    }

    #[test]
    fn commit_arguments_are_checked_before_any_write() {
        assert!(check_commit_args(Some("m"), Some("v1")).is_ok());
        assert!(check_commit_args(None, None).is_ok());
        let long = "x".repeat(MAX_MESSAGE + 1);
        assert!(check_commit_args(Some(&long), None).unwrap_err().to_string().contains("at most"));
        for bad in ["", "-x", "pin/x", "tmp/x", "sys/x"] {
            assert!(check_commit_args(None, Some(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn set_and_unset_are_refused_with_the_text_of_the_owner_decision() {
        let e = refuse_set().unwrap_err().to_string();
        assert_eq!(e, "not supported on this store: properties are written once, when the ref is made");
    }

    /// The services on a manual clock that nobody moves.
    fn app() -> crate::App {
        crate::App::builder(crate::Config::default()).clock(storage_engine::ManualClock::new()).build().unwrap()
    }

    /// A seeded store (tag `base`, branches `a` and `b`, the pin `p1` of
    /// `base`) in a new folder.
    fn seeded(app: &crate::App) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (src, store) = (dir.path().join("src"), dir.path().join("store"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("seed.txt"), b"seed").unwrap();
        crate::test_flow::create_seed_clone(app, &store, &src, "base", None).unwrap();
        for name in ["a", "b"] {
            clone(app, &store, "base", Some(name), RefKind::Branch, false).unwrap();
        }
        crate::pins::add(app, &store, None, Some("base"), Some("p1"), None, false).unwrap();
        (dir, store)
    }

    /// A live mount of the ref `name` at `mp` (a lock that the test holds,
    /// with its ref link), as a mount of this machine writes it.
    fn mount_here(app: &crate::App, store: &Path, n: char, mp: &str, name: &str, kind: crate::ctl::RefKindWord, access: crate::ctl::AccessWord) -> crate::ctl::MountLock {
        crate::ctl::ensure_dir(app, store).unwrap();
        let refs = crate::open::ref_map(app, store).unwrap();
        let info = refs.resolve(name, |_| true).unwrap();
        let lock = crate::ctl::take_mount_lock(app, store, &n.to_string().repeat(32), Path::new(mp)).unwrap();
        lock.write_link(&crate::ctl::RefLink { schema: crate::ctl::REF_SCHEMA, ref_id: Some(info.id.to_string()), engine_name: info.engine_name, kind, access }).unwrap();
        lock
    }

    /// The table of `root list` (all kinds) with the mounts of this machine.
    fn table(app: &crate::App, store: &Path, keep: impl Fn(&RefInfo) -> bool) -> Vec<String> {
        let refs = crate::open::ref_map(app, store).unwrap();
        ref_lines(&refs, &refs.list_all().unwrap(), keep, &mounts_here(app, store), false).unwrap()
    }

    /// The JSON of `root list` with the mounts of this machine.
    fn json(app: &crate::App, store: &Path, keep: impl Fn(&RefInfo) -> bool) -> serde_json::Value {
        let refs = crate::open::ref_map(app, store).unwrap();
        let lines = ref_lines(&refs, &refs.list_all().unwrap(), keep, &mounts_here(app, store), true).unwrap();
        serde_json::from_str(&lines.concat()).unwrap()
    }

    /// The cell of the column `col` in the row whose NAME is `name`: the
    /// text from the start of the header word to the start of the next one.
    fn cell(lines: &[String], name: &str, col: &str) -> String {
        let h = &lines[0];
        let start = h.find(&format!("  {col}")).unwrap() + 2;
        let next = h[start + col.len()..].find(|c: char| c != ' ').map(|i| start + col.len() + i);
        let row = lines.iter().skip(1).find(|l| l.split_whitespace().nth(2) == Some(name)).unwrap();
        row.get(start..next.unwrap_or(row.len()).min(row.len())).unwrap_or("").trim().to_owned()
    }

    /// E2 of Phase 61 (MULTI-07): `root list` has the column MOUNT between
    /// FLAGS and PROPS with the mount points of each ref on this machine
    /// (also of a tag, a pin and a read-only mount), `-` for none, and the
    /// JSON key `mounts` with the mount point and the access; `schema` stays
    /// 2. A link whose lock is free is not shown; a control character in a
    /// mount point is shown in its printable form. `pin list` has the same
    /// column and key.
    #[test]
    fn the_mount_column_shows_the_mount_points_of_this_machine() {
        use crate::ctl::{AccessWord, RefKindWord};
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = mount_here(&app, &store, '1', "/m/a", "a", RefKindWord::Branch, AccessWord::ReadWrite);
        let ro = mount_here(&app, &store, '2', "/m/ro", "a", RefKindWord::Branch, AccessWord::ReadOnly);
        let tag = mount_here(&app, &store, '3', "/m/t\u{1b}x", "base", RefKindWord::Tag, AccessWord::ReadOnly);
        let pin = mount_here(&app, &store, '4', "/m/p", "p1", RefKindWord::Pin, AccessWord::ReadOnly);
        // A mount of b whose process ended with no release: its lock is free.
        drop(mount_here(&app, &store, '5', "/m/gone", "b", RefKindWord::Branch, AccessWord::ReadWrite));
        let lines = table(&app, &store, |_| true);
        let words = |line: &str| line.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(words(&lines[0]), ["ID", "KIND", "NAME", "TARGET", "PARENT", "CREATED", "EXPIRES", "WRITER", "FLAGS", "MOUNT", "PROPS"]);
        assert_eq!(cell(&lines, "a", "MOUNT"), "/m/a, /m/ro");
        assert_eq!(cell(&lines, "base", "MOUNT"), "/m/t\\u{1b}x");
        assert_eq!(cell(&lines, "base", "FLAGS"), "-", "a tag mount is not `mounted`");
        assert_eq!(cell(&lines, "b", "MOUNT"), "-");
        let v = json(&app, &store, |_| true);
        assert_eq!(v["schema"], 2);
        let row = |name: &str| v["refs"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
        assert_eq!(row("a")["mounts"], serde_json::json!([{"mountpoint": "/m/a", "access": "read-write"}, {"mountpoint": "/m/ro", "access": "read-only"}]));
        assert_eq!(row("base")["mounts"], serde_json::json!([{"mountpoint": "/m/t\\u{1b}x", "access": "read-only"}]));
        assert_eq!(row("b")["mounts"], serde_json::json!([]));
        assert_eq!(row("a")["mounted"], false, "no writer holds the lease of a: `mounted` is the lease, not the MOUNT column");
        // `pin list`: the same column and key.
        let pins = table(&app, &store, |e| e.kind == RefKind::Pin);
        assert_eq!(words(&pins[0]), words(&lines[0]), "the columns of root list");
        assert_eq!(cell(&pins, "p1", "MOUNT"), "/m/p");
        let pv = json(&app, &store, |e| e.kind == RefKind::Pin);
        assert_eq!(pv["refs"][0]["mounts"], serde_json::json!([{"mountpoint": "/m/p", "access": "read-only"}]));
        for lock in [a, ro, tag, pin] {
            lock.release();
        }
        assert_eq!(cell(&table(&app, &store, |_| true), "a", "MOUNT"), "-", "after the end of the mounts");
    }

    /// Pitfall 6 of Phase 61: a leased branch with no mount on this machine
    /// (a writer of another machine, or of another `--local-dir`) shows
    /// `mounted` and MOUNT `-`.
    #[test]
    fn a_lease_with_no_local_mount_shows_no_mount_point() {
        let app = app();
        let (_dir, store) = seeded(&app);
        // A writer of b with no mount lock in `ctl/` of this machine.
        let s = crate::mount::start(&app, &store, &crate::mount::StartArgs { branch: Some("b".into()), ..crate::mount::StartArgs::default() }, None).unwrap();
        let lines = table(&app, &store, |_| true);
        assert_eq!(cell(&lines, "b", "FLAGS"), "mounted");
        assert_eq!(cell(&lines, "b", "MOUNT"), "-");
        let v = json(&app, &store, |_| true);
        let b = v["refs"].as_array().unwrap().iter().find(|r| r["name"] == "b").unwrap().clone();
        assert_eq!((b["mounted"].clone(), b["mounts"].clone()), (serde_json::json!(true), serde_json::json!([])));
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(std::sync::Arc::clone(&s.fs), None));
        s.stop();
    }
}
