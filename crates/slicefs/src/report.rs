//! `slicefs report <store>`: the facts that a bug report needs, and no
//! private data.
//!
//! The output is text lines `key: value`, one fact on each line, in a fixed
//! order; the first line is `report: 1` (the format number of the report).
//! The keys match `[a-z0-9_.]+`, and no value has a `/`.
//!
//! Privacy is an allowlist, not a redaction pass: each value is a number, a
//! fixed word, or a system token that passes [`token`]. The report never
//! prints a path, a file or directory name, file data, a ref name, the host
//! name, the user name, the value of a variable, or the text of an error. A
//! part that fails prints a fixed word, never the error message (the errors
//! of SliceFS name the store path and the branch).
//!
//! The report only prints: it sends nothing. The stats part holds a hold
//! lease while it walks, as `slicefs stats` does (lease records only).
//!
//! The facts of the system come through a [`SystemProbe`]; [`HostProbe`] is
//! the real one. The command layer builds [`BuildInfo`] and the probe and
//! gives them in, as it gives the `App`.

use std::path::Path;
use std::process::Command;

use crate::{Hashers, HostPlaces, StoreOpener};

/// The format number of the report: the first line, `report: 1`.
pub const REPORT_FORMAT: u32 = 1;

/// The longest system token that the report prints ([`token`]).
const MAX_TOKEN: usize = 64;

/// The facts of the build of the binary. The CLI fills them from its
/// compile-time variables.
#[derive(Clone, Debug)]
pub struct BuildInfo {
    /// The version of the package, for example `2.7.0`.
    pub version: &'static str,
    /// The git commit of the build (hex digits), or `unknown`.
    pub commit: &'static str,
    /// The Rust target of the build, for example `aarch64-apple-darwin`.
    pub target: &'static str,
    /// The cargo profile of the build: `debug` or `release`.
    pub profile: &'static str,
    /// The cargo features of the build that change what it can do, for
    /// example `s3`.
    pub features: Vec<&'static str>,
}

/// The facts of the machine that the report prints. Each value is already a
/// token ([`token`]) or a fixed word.
pub trait SystemProbe {
    /// The release of the kernel (`uname -r`).
    fn kernel_release(&self) -> String;
}

/// The real [`SystemProbe`]: it runs the system tools.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostProbe;

impl SystemProbe for HostProbe {
    fn kernel_release(&self) -> String {
        tool_token("uname", &["-r"])
    }
}

/// The trimmed stdout of `program args` through [`token`]; `unknown` when
/// the tool does not run or fails.
fn tool_token(program: &str, args: &[&str]) -> String {
    match Command::new(program).args(args).stdin(std::process::Stdio::null()).output() {
        Ok(out) if out.status.success() => token(String::from_utf8_lossy(&out.stdout).trim()),
        _ => UNKNOWN.to_owned(),
    }
}

/// The word of a fact that is not known.
const UNKNOWN: &str = "unknown";

/// `s` when it has 1 to 64 characters and each one is `A-Z a-z 0-9 . _ + -`;
/// else `unknown`. Every text that comes from the system goes through it.
pub fn token(s: &str) -> String {
    let ok = !s.is_empty() && s.len() <= MAX_TOKEN && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'));
    if ok { s.to_owned() } else { UNKNOWN.to_owned() }
}

/// The report: its lines `key: value` in the order of the output.
#[derive(Clone, Debug, Default)]
pub struct Report {
    lines: Vec<(&'static str, String)>,
    /// `true` when the path is not a store ([`ReportError::NoStore`]).
    no_store: bool,
}

impl Report {
    fn put(&mut self, key: &'static str, value: impl Into<String>) {
        self.lines.push((key, value.into()));
    }

    /// The lines `(key, value)` in the order of the output.
    pub fn lines(&self) -> &[(&'static str, String)] {
        &self.lines
    }
}

/// The report of `store`: the build, the machine, the store and its stats,
/// and the mounts. A part that fails gives a fixed word; it never stops the
/// other parts.
pub fn build_report(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, build: &BuildInfo, probe: &dyn SystemProbe) -> Report {
    let mut r = Report::default();
    r.put("report", REPORT_FORMAT.to_string());
    r.put("slicefs.version", token(build.version));
    r.put("slicefs.commit", token(build.commit));
    r.put("slicefs.target", token(build.target));
    r.put("slicefs.profile", token(build.profile));
    r.put("slicefs.features", word_list(build.features.iter().map(|f| token(f))));
    r.put("kernel.release", probe.kernel_release());
    store_lines(app, store, &mut r);
    r.put("mounts", if crate::ctl::mount_live(app, store) { "1" } else { "0" });
    r
}

/// The store and stats lines. The errors here name the store path or the
/// branch, so each one maps to a fixed word.
fn store_lines(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, r: &mut Report) {
    if crate::content::require_store(app, store).is_err() {
        r.no_store = true;
        r.put("store.status", "no-store");
        r.put("stats.status", "skipped");
        return;
    }
    let format = match crate::header::read(app, store) {
        Ok(None) => Ok("none".to_owned()),
        Ok(Some(text)) => crate::header::parse(store, &text).map(|h| h.format.to_string()),
        Err(e) => Err(e),
    };
    match format {
        Ok(format) => {
            r.put("store.status", "ok");
            r.put("store.format", format);
        }
        Err(_) => r.put("store.status", "unreadable"),
    }
    match crate::stats::store_stats(app, store) {
        Ok(stats) => {
            r.put("stats.status", "ok");
            r.put("stats.logical_bytes", stats.logical_bytes.to_string());
        }
        Err(_) => r.put("stats.status", "error"),
    }
}

/// The words of `words` joined with `,`, or `none` when there is none.
fn word_list(words: impl Iterator<Item = String>) -> String {
    let words: Vec<String> = words.collect();
    if words.is_empty() { "none".to_owned() } else { words.join(",") }
}

/// The text of `report`: one `key: value` line for each fact.
pub fn render_text(report: &Report) -> String {
    let mut out = String::new();
    for (key, value) in &report.lines {
        out.push_str(key);
        out.push_str(": ");
        out.push_str(value);
        out.push('\n');
    }
    out
}

/// The error of [`run_report`]. Its text names no path.
#[derive(Debug, PartialEq, Eq)]
pub enum ReportError {
    /// The path is not a SliceFS store.
    NoStore,
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReportError::NoStore => f.write_str("no SliceFS store at the given path"),
        }
    }
}

impl std::error::Error for ReportError {}

/// Prints the report of `store` to stdout. The parts that work are printed
/// first; a path that is not a store then gives [`ReportError::NoStore`].
///
/// # Errors
///
/// [`ReportError::NoStore`] when `store` is not a SliceFS store.
pub fn run_report(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, build: &BuildInfo, probe: &dyn SystemProbe) -> Result<(), ReportError> {
    let report = build_report(app, store, build, probe);
    print!("{}", render_text(&report));
    if report.no_store { Err(ReportError::NoStore) } else { Ok(()) }
}
