//! The `root` commands: list, and (in later plans) create, change, clone,
//! delete and log the refs of a store.
//!
//! Read-only commands take no lock: they replay the committed segments the
//! way `stats` does, so they run while a mount holds the store. A mount may
//! remove or start a segment while the scan runs, and the scan is retried a
//! few times for that (see [`scan_with_retry`]).
//!
//! "Mounted" is decided by one thing only: the `flock` on
//! `roots/<id>.lock` (MNT-02, D11). A lock file that nobody holds, and a
//! crash marker (`mount.lock`) left by a crash, never say mounted.

use std::error::Error;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use metadata::registry::{RefEntry, RefId, Registry};
use metadata::segment::{scan_store, SegmentError, StoreState};
use serde::Serialize;

use crate::cli::RootCmd;
use crate::content;
use crate::header::{self, Want};

/// How long a lock that another process holds is polled before it counts as
/// held (see `header::try_store_lock`: a child process of this process can
/// hold a copy of the handle for a short time).
const LOCK_RETRY: Duration = Duration::from_millis(250);
const LOCK_POLL: Duration = Duration::from_millis(10);

/// The version of the JSON that `root list` and `pin list` print.
const JSON_SCHEMA: u32 = 1;

// ── The per-root lock ─────────────────────────────────────────────────────────

/// A `flock` on `roots/<id>.lock`, held until the drop. A mount holds the
/// lock of the ref it mounts for its whole life; a command that deletes a
/// ref takes it first and refuses when it is held.
#[derive(Debug)]
pub struct RootLock {
    /// `None` when the file system has no `flock` (no lock, as for the store
    /// lock).
    _file: Option<File>,
    path: PathBuf,
}

/// Try a lock of `file` until it is free or `LOCK_RETRY` has passed.
fn try_with_retry(file: &File, shared: bool) -> Result<(), std::fs::TryLockError> {
    let start = Instant::now();
    loop {
        let r = if shared { file.try_lock_shared() } else { file.try_lock() };
        match r {
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_RETRY => std::thread::sleep(LOCK_POLL),
            r => return r,
        }
    }
}

impl RootLock {
    /// `<store>/roots/<id>.lock`. The name comes from the parsed ID, never
    /// from user text.
    pub fn path(store: &Path, id: &RefId) -> PathBuf {
        store.join("roots").join(format!("{id}.lock"))
    }

    /// Take the lock of `id`, shared or exclusive, without blocking: makes
    /// `roots/` and the file when they are missing. `Ok(None)` when another
    /// holder keeps it for more than a short retry.
    pub fn try_acquire(store: &Path, id: &RefId, shared: bool) -> io::Result<Option<RootLock>> {
        std::fs::create_dir_all(store.join("roots"))?;
        let path = Self::path(store, id);
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
        match try_with_retry(&file, shared) {
            Ok(()) => Ok(Some(RootLock { _file: Some(file), path })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => Ok(Some(RootLock { _file: None, path })),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// True when a process holds the lock of `id` now. Opens the existing
    /// file and never makes it: no file means no mount. Takes the lock and
    /// drops it at once.
    pub fn is_held(store: &Path, id: &RefId) -> bool {
        let Ok(file) = File::open(Self::path(store, id)) else {
            return false;
        };
        matches!(try_with_retry(&file, false), Err(std::fs::TryLockError::WouldBlock))
    }

    /// Remove the lock file (best effort) while the lock is held, then
    /// release it.
    pub fn remove(self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

// ── Reading the registry ──────────────────────────────────────────────────────

/// The committed state of `store`: the header check, then the replay of the
/// segments, retried when a segment moves under the scan. Takes no lock.
pub fn read_registry(store: &Path) -> Result<StoreState, Box<dyn Error>> {
    content::require_store(store)?;
    header::check(store, Want::Read)?;
    let segments = store.join("segments");
    Ok(scan_with_retry(|| scan_store(&segments))?)
}

/// Run `f` up to 3 times, 50 ms apart, while it fails because a segment
/// vanished between the listing and the open (`NotFound`), or a new segment
/// has no header yet (`UnexpectedEof`, `InvalidData`). Any other error is
/// returned at once: a retry cannot fix it.
fn scan_with_retry<T>(mut f: impl FnMut() -> Result<T, SegmentError>) -> Result<T, SegmentError> {
    const TRIES: usize = 3;
    const PAUSE: Duration = Duration::from_millis(50);
    let mut tries = 0;
    loop {
        tries += 1;
        match f() {
            Err(SegmentError::Io(e))
                if tries < TRIES && matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData) =>
            {
                std::thread::sleep(PAUSE);
            }
            r => return r,
        }
    }
}

// ── Output ────────────────────────────────────────────────────────────────────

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
    target: String,
    parent: Option<String>,
    created_at: u64,
    expires_at: Option<u64>,
    default: bool,
    mounted: bool,
    props: &'a std::collections::BTreeMap<String, String>,
}

#[derive(Serialize)]
struct RefList<'a> {
    schema: u32,
    refs: Vec<RefRow<'a>>,
}

/// Print the refs of `registry` for which `keep` is true, in ID order. The
/// shortest prefix is over ALL refs, before the filter, so a prefix that is
/// shown always picks one ref.
pub(crate) fn print_refs(store: &Path, registry: &Registry, keep: impl Fn(&RefEntry) -> bool, json: bool) -> Result<(), Box<dyn Error>> {
    let lens = registry.short_prefix_lens();
    let default = registry.default_ref();
    let shown: Vec<(&RefEntry, usize)> = registry.iter().zip(lens).filter(|(e, _)| keep(e)).collect();
    let mounted: Vec<bool> = shown.iter().map(|(e, _)| RootLock::is_held(store, &e.id)).collect();

    if json {
        let refs = shown
            .iter()
            .zip(&mounted)
            .map(|((e, len), &mounted)| RefRow {
                id: e.id.to_string(),
                id_short: e.id.hex()[..*len].to_owned(),
                kind: e.kind.name(),
                name: e.props.get("name").map(String::as_str),
                target: e.target.to_hex(),
                parent: e.parent.map(|p| p.to_hex()),
                created_at: e.created_at,
                expires_at: e.expires_at(),
                default: default == Some(e.id),
                mounted,
                props: &e.props,
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&RefList { schema: JSON_SCHEMA, refs })?);
        return Ok(());
    }

    let mut rows: Vec<[String; 9]> = vec![["ID", "KIND", "NAME", "TARGET", "PARENT", "CREATED", "EXPIRES", "FLAGS", "PROPS"].map(str::to_owned)];
    for ((e, len), &mounted) in shown.iter().zip(&mounted) {
        let mut flags = Vec::new();
        if default == Some(e.id) {
            flags.push("default");
        }
        if mounted {
            flags.push("mounted");
        }
        let props: Vec<String> = e.props.iter().filter(|(k, _)| k.as_str() != "name").map(|(k, v)| format!("{}={}", printable(k), printable(v))).collect();
        let dash = |s: String| if s.is_empty() { "-".to_owned() } else { s };
        rows.push([
            e.id.hex()[..*len].to_owned(),
            e.kind.name().to_owned(),
            e.props.get("name").map_or_else(|| "-".to_owned(), |n| printable(n)),
            e.target.to_hex()[2..14].to_owned(),
            e.parent.map_or_else(|| "-".to_owned(), |p| p.to_hex()[2..14].to_owned()),
            utc(e.created_at),
            e.expires_at().map_or_else(|| "-".to_owned(), utc),
            dash(flags.join(" ")),
            dash(props.join(" ")),
        ]);
    }
    let mut widths = [0usize; 9];
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    for row in &rows {
        let mut line = String::new();
        for (i, cell) in row.iter().enumerate() {
            line.push_str(cell);
            if i + 1 < row.len() {
                let pad = widths[i] - cell.chars().count() + 2;
                line.extend(std::iter::repeat_n(' ', pad));
            }
        }
        println!("{line}");
    }
    Ok(())
}

// ── Commands ──────────────────────────────────────────────────────────────────

/// Run one `slicefs root` command.
pub fn run_root(cmd: RootCmd, json: bool) -> Result<(), Box<dyn Error>> {
    match cmd {
        RootCmd::List { store, kind } => {
            let state = read_registry(&store)?;
            let kind = kind.map(|k| k.kind());
            print_refs(&store, &state.registry, |e| kind.is_none_or(|k| e.kind == k), json)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_text() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(utc(4_102_444_800), "2100-01-01T00:00:00Z");
    }

    #[test]
    fn printable_escapes_control_chars() {
        let p = printable("a\u{1b}[2Jb");
        assert!(!p.contains('\u{1b}'), "{p:?}");
        assert!(p.contains('a') && p.contains('b'), "{p:?}");
        assert!(!printable("a\nb\r\u{7}").chars().any(char::is_control));
        assert_eq!(printable("Grüße"), "Grüße");
    }

    fn io_err(kind: io::ErrorKind) -> SegmentError {
        SegmentError::Io(io::Error::from(kind))
    }

    #[test]
    fn scan_retry_is_bounded() {
        // A segment that vanishes, then a header that is not written yet,
        // then success: three calls.
        let mut calls = 0;
        let r = scan_with_retry(|| {
            calls += 1;
            match calls {
                1 => Err(io_err(io::ErrorKind::NotFound)),
                2 => Err(io_err(io::ErrorKind::UnexpectedEof)),
                _ => Ok(calls),
            }
        });
        assert_eq!((r.unwrap(), calls), (3, 3));

        // A cause that stays: exactly three calls, then the error.
        let mut calls = 0;
        let r = scan_with_retry::<()>(|| {
            calls += 1;
            Err(io_err(io::ErrorKind::InvalidData))
        });
        assert!(matches!(r, Err(SegmentError::Io(_))));
        assert_eq!(calls, 3);

        // A damaged store, or an error that a retry cannot fix: one call.
        let mut calls = 0;
        let r = scan_with_retry::<()>(|| {
            calls += 1;
            Err(SegmentError::Corrupt("bad".to_owned()))
        });
        assert!(matches!(r, Err(SegmentError::Corrupt(_))));
        assert_eq!(calls, 1);
        let mut calls = 0;
        let r = scan_with_retry::<()>(|| {
            calls += 1;
            Err(io_err(io::ErrorKind::PermissionDenied))
        });
        assert!(r.is_err());
        assert_eq!(calls, 1);
    }
}
