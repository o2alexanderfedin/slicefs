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
//! The allowlist filters characters, not sources (review IN-01): a token
//! such as `alice-macbook` passes. So each source must not be private. Most
//! values are fixed by SliceFS (the FUSE options of a mount, the record
//! words), but a few come from outside: `uname -r` (a custom kernel name), the
//! `ID` and `VERSION_ID` of the OS release file, the flag names and the hash
//! name of the store header, and the `k=v` FUSE option words. A new fact must
//! come from a source that holds no private name.
//!
//! The report only prints: it sends nothing. The stats part holds a hold
//! lease while it walks, as `slicefs stats` does (lease records only).
//!
//! The facts of the system come through a [`SystemProbe`]; [`HostProbe`] is
//! the real one. The command layer builds [`BuildInfo`] and the probe and
//! gives them in, as it gives the `App`.

use std::path::Path;
use std::process::Command;

use serde::Serialize;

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
    /// `macos`, `linux`, or `unknown`.
    fn os_name(&self) -> String;
    /// The version of the OS: the macOS product version, or `VERSION_ID` of
    /// the Linux OS release file.
    fn os_version(&self) -> String;
    /// The build of macOS (`None` on other systems).
    fn os_build(&self) -> Option<String>;
    /// The `ID` of the Linux OS release file (`None` on other systems).
    fn os_distro(&self) -> Option<String>;
    /// The name of the kernel (`uname -s`).
    fn kernel_name(&self) -> String;
    /// The release of the kernel (`uname -r`).
    fn kernel_release(&self) -> String;
    /// The machine of the kernel (`uname -m`).
    fn kernel_arch(&self) -> String;
    /// The FUSE library and what a mount would use.
    fn fuse(&self) -> FuseFacts;
}

/// The FUSE facts of the machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FuseFacts {
    /// Linux: SliceFS links no libfuse; the vendored fuser mounts through the
    /// `fusermount3` or `fusermount` helper.
    Linux {
        /// The fuser version ([`FUSER_VERSION`]).
        version: String,
        /// The helper that a mount would use, by its file name:
        /// `fusermount3`, `fusermount`, `mount_fusefs` (or `other`); `env`
        /// (`FUSERMOUNT_PATH` is set; its value is never read into the
        /// report); or `none`.
        helper: &'static str,
        /// The version of the helper, when its `--version` gives one.
        helper_version: Option<String>,
        /// `/dev/fuse` is there.
        device: bool,
    },
    /// macOS: FUSE-T with its FSKit backend (the only backend).
    Macos {
        /// The FUSE-T version `a.b.c`, or `None` when FUSE-T is not there.
        version: Option<String>,
        /// FSKit is available.
        fskit: bool,
    },
    /// Another system.
    Other,
}

/// The version of the vendored fuser crate (`vendor/fuser/Cargo.toml`).
pub const FUSER_VERSION: &str = "0.19.0";

/// The FUSE helpers that fuser tries, in its order: the names through
/// `PATH`, then in `/sbin` and `/bin` (`detect_fusermount_bin` of
/// `vendor/fuser/src/mnt/fuse_pure.rs`; a test compares the two lists).
pub const HELPERS: [&str; 8] = [
    "fusermount3",
    "fusermount",
    "mount_fusefs",
    "/sbin/fusermount3",
    "/sbin/fusermount",
    "/sbin/mount_fusefs",
    "/bin/fusermount3",
    "/bin/fusermount",
];

/// The time limit of each tool that the probe runs (`uname`, `sw_vers`, a
/// FUSE helper): after it, the probe kills the tool and the fact is
/// `unknown` (review WR-07).
pub const TOOL_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The pause between two checks of a tool that runs.
const TOOL_POLL: std::time::Duration = std::time::Duration::from_millis(10);

/// The most bytes of each output stream of a tool that the probe keeps.
const TOOL_OUTPUT: usize = 4 << 10;

/// The real [`SystemProbe`]: it runs the system tools, each with the time
/// limit `limit` of `clock`.
#[derive(Clone)]
pub struct HostProbe {
    /// `FUSERMOUNT_PATH` is set: a mount runs that helper. The probe gets
    /// only this fact, never the value.
    pub fusermount_env: bool,
    /// The clock of the time limit of a tool (the clock of the `App`).
    pub clock: std::sync::Arc<dyn crate::Clock>,
    /// The time limit of each tool ([`TOOL_LIMIT`]).
    pub limit: std::time::Duration,
}

impl std::fmt::Debug for HostProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostProbe").field("fusermount_env", &self.fusermount_env).field("limit", &self.limit).finish_non_exhaustive()
    }
}

impl HostProbe {
    /// The probe; `fusermount_env` tells that `FUSERMOUNT_PATH` is set, and
    /// each tool has [`TOOL_LIMIT`] of `clock`.
    pub fn new(fusermount_env: bool, clock: std::sync::Arc<dyn crate::Clock>) -> Self {
        HostProbe { fusermount_env, clock, limit: TOOL_LIMIT }
    }

    /// The trimmed stdout of `program args` through [`token`]; `unknown`
    /// when the tool does not start, fails, or passes the time limit.
    fn tool_token(&self, program: &str, args: &[&str]) -> String {
        match run_tool(&self.clock, self.limit, program, args) {
            ToolRun::Ended { ok: true, stdout, .. } => token(stdout.trim()),
            _ => UNKNOWN.to_owned(),
        }
    }

    /// The text of the Linux OS release file; `None` when it is not there or
    /// cannot be read.
    fn os_release_text(&self) -> Option<String> {
        std::fs::read_to_string("/etc/os-release").ok()
    }

    /// `/dev/fuse` is there.
    fn fuse_device_present(&self) -> bool {
        Path::new("/dev/fuse").exists()
    }

    /// The `ID` and the `VERSION_ID` of the Linux OS release file.
    fn os_release(&self) -> (String, String) {
        match self.os_release_text() {
            Some(text) => parse_os_release(&text),
            None => (UNKNOWN.to_owned(), UNKNOWN.to_owned()),
        }
    }

    /// The helper of a Linux mount and its version.
    fn helper(&self) -> (&'static str, Option<String>) {
        if self.fusermount_env {
            return ("env", None);
        }
        find_helper(&HELPERS, &self.clock, self.limit)
    }
}

/// The first helper of `candidates` that starts, as fuser picks it, and its
/// version from `--version` (`None` when the helper gives none or passes the
/// time limit). The helper is its file name (`fusermount3`, `fusermount`,
/// `mount_fusefs`, else `other`), never its folder; `none` when no
/// candidate starts.
pub fn find_helper(candidates: &[&str], clock: &std::sync::Arc<dyn crate::Clock>, limit: std::time::Duration) -> (&'static str, Option<String>) {
    for candidate in candidates {
        let word = helper_word(candidate);
        match run_tool(clock, limit, candidate, &["--version"]) {
            ToolRun::NotStarted => continue,
            ToolRun::TimedOut => return (word, None),
            ToolRun::Ended { stdout, stderr, .. } => return (word, parse_helper_version(&format!("{stdout}\n{stderr}"))),
        }
    }
    ("none", None)
}

/// The word of a helper path: its file name when fuser knows it, else
/// `other`.
fn helper_word(candidate: &str) -> &'static str {
    match Path::new(candidate).file_name().and_then(|n| n.to_str()) {
        Some("fusermount3") => "fusermount3",
        Some("fusermount") => "fusermount",
        Some("mount_fusefs") => "mount_fusefs",
        _ => "other",
    }
}

/// What [`run_tool`] got from one tool.
#[derive(Debug, PartialEq, Eq)]
enum ToolRun {
    /// The tool did not start (for example it is not there).
    NotStarted,
    /// The tool did not end within the limit: it was killed.
    TimedOut,
    /// The tool ended; `ok` is its exit status 0. Each stream is at most
    /// [`TOOL_OUTPUT`] bytes, as text.
    Ended { ok: bool, stdout: String, stderr: String },
}

/// The kept output of the streams of a tool, and the signal that both
/// streams ended.
struct ToolOutput {
    bytes: std::sync::Mutex<[Vec<u8>; 2]>,
    ended: std::sync::Arc<crate::stop::StopSignal>,
}

/// Run `program args` with no shell and no stdin, and wait at most `limit`
/// of `clock` (review WR-07). A tool that passes the limit is killed and
/// reaped, and its output is not used. A thread reads both streams (at most
/// [`TOOL_OUTPUT`] bytes of each is kept, the rest is read and dropped, so the
/// tool never blocks on a full pipe).
fn run_tool(clock: &std::sync::Arc<dyn crate::Clock>, limit: std::time::Duration, program: &str, args: &[&str]) -> ToolRun {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::{Arc, PoisonError};
    let spawned = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let Ok(mut child) = spawned else { return ToolRun::NotStarted };
    let output = Arc::new(ToolOutput { bytes: std::sync::Mutex::new([Vec::new(), Vec::new()]), ended: crate::stop::StopSignal::with_clock(Arc::clone(clock)) });
    let streams: [Option<Box<dyn std::io::Read + Send>>; 2] = [child.stdout.take().map(|p| Box::new(p) as _), child.stderr.take().map(|p| Box::new(p) as _)];
    let reader = Arc::clone(&output);
    let read = std::thread::Builder::new().name("report-tool".into()).spawn(move || {
        for (i, stream) in streams.into_iter().enumerate() {
            let Some(mut stream) = stream else { continue };
            let mut buf = [0u8; 1024];
            while let Ok(n @ 1..) = stream.read(&mut buf) {
                let mut kept = reader.bytes.lock().unwrap_or_else(PoisonError::into_inner);
                let room = TOOL_OUTPUT.saturating_sub(kept[i].len());
                kept[i].extend_from_slice(&buf[..n.min(room)]);
            }
        }
        reader.ended.stop();
    });
    let deadline = clock.now().saturating_add(limit);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if read.is_ok() && clock.now() < deadline => clock.sleep(TOOL_POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let Some(status) = status else { return ToolRun::TimedOut };
    // The tool ended: its streams end too, unless a child of it holds them.
    // Wait for the reader within the rest of the limit, then take what it has.
    output.ended.wait(deadline.saturating_sub(clock.now()));
    let kept = output.bytes.lock().unwrap_or_else(PoisonError::into_inner);
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    ToolRun::Ended { ok: status.success(), stdout: text(&kept[0]), stderr: text(&kept[1]) }
}

impl SystemProbe for HostProbe {
    fn os_name(&self) -> String {
        if cfg!(target_os = "macos") {
            "macos".to_owned()
        } else if cfg!(target_os = "linux") {
            "linux".to_owned()
        } else {
            UNKNOWN.to_owned()
        }
    }

    fn os_version(&self) -> String {
        if cfg!(target_os = "macos") {
            self.tool_token("sw_vers", &["-productVersion"])
        } else if cfg!(target_os = "linux") {
            self.os_release().1
        } else {
            UNKNOWN.to_owned()
        }
    }

    fn os_build(&self) -> Option<String> {
        cfg!(target_os = "macos").then(|| self.tool_token("sw_vers", &["-buildVersion"]))
    }

    fn os_distro(&self) -> Option<String> {
        cfg!(target_os = "linux").then(|| self.os_release().0)
    }

    fn kernel_name(&self) -> String {
        self.tool_token("uname", &["-s"])
    }

    fn kernel_release(&self) -> String {
        self.tool_token("uname", &["-r"])
    }

    fn kernel_arch(&self) -> String {
        self.tool_token("uname", &["-m"])
    }

    fn fuse(&self) -> FuseFacts {
        if cfg!(target_os = "macos") {
            let version = crate::fuset_backend::detect_fuse_t_version().map(|(a, b, c)| format!("{a}.{b}.{c}"));
            FuseFacts::Macos { version, fskit: crate::fuset_backend::is_fskit_available() }
        } else if cfg!(target_os = "linux") {
            let (helper, helper_version) = self.helper();
            FuseFacts::Linux { version: FUSER_VERSION.to_owned(), helper, helper_version, device: self.fuse_device_present() }
        } else {
            FuseFacts::Other
        }
    }
}

/// The version of a FUSE helper from the text of its `--version`, for example
/// `3.14.0` from `fusermount3 version: 3.14.0`. Only digits and dots, with a
/// digit first; else `None`.
pub fn parse_helper_version(text: &str) -> Option<String> {
    let rest = text.lines().find_map(|l| l.split_once("version:").map(|(_, v)| v))?;
    let word = rest.split_whitespace().next()?;
    let ok = word.len() <= MAX_TOKEN && word.starts_with(|c: char| c.is_ascii_digit()) && word.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    ok.then(|| word.to_owned())
}

/// The `ID` and the `VERSION_ID` of the text of an OS release file, each
/// through [`token`] with its quotes removed; `unknown` when a line is not
/// there. `PRETTY_NAME` and the other lines are never used.
pub fn parse_os_release(text: &str) -> (String, String) {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| token(v.trim().trim_matches(|c| c == '"' || c == '\'')))
            .unwrap_or_else(|| UNKNOWN.to_owned())
    };
    (field("ID"), field("VERSION_ID"))
}

/// The names of the `SLICEFS_*` variables (and the other variables that
/// SliceFS reads) that are set. Never a value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvFacts {
    /// The names of `known` that are set, sorted.
    pub set: Vec<String>,
    /// The count of the other `SLICEFS_*` names that are set.
    pub other: usize,
}

/// The [`EnvFacts`] of the variable names `vars`: the names of `known` that
/// are set, and the count of the other `SLICEFS_*` names. It takes names
/// only, never a value.
pub fn env_names(known: &[&str], vars: impl Iterator<Item = std::ffi::OsString>) -> EnvFacts {
    let mut facts = EnvFacts::default();
    for name in vars {
        let Some(name) = name.to_str() else {
            // A name that is not UTF-8 is not one that SliceFS reads.
            facts.other += usize::from(name.as_encoded_bytes().starts_with(b"SLICEFS_"));
            continue;
        };
        if known.contains(&name) {
            facts.set.push(name.to_owned());
        } else if name.starts_with("SLICEFS_") {
            facts.other += 1;
        }
    }
    facts.set.sort();
    facts.set.dedup();
    facts
}

/// The word of a fact that is not known.
const UNKNOWN: &str = "unknown";

/// `s` when it has 1 to 64 characters and each one is `A-Z a-z 0-9 . _ + -`;
/// else `unknown`. Every text that comes from the system goes through it.
pub fn token(s: &str) -> String {
    let ok = !s.is_empty() && s.len() <= MAX_TOKEN && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'));
    if ok { s.to_owned() } else { UNKNOWN.to_owned() }
}

/// The report: the facts of each part. [`render_text`] writes them as
/// `key: value` lines in the fixed order of the key table; [`render_json`]
/// writes the same facts as one JSON object. A fact that does not apply is
/// `None` and is left out of both forms.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    /// The format number of the report ([`REPORT_FORMAT`]).
    pub report: u32,
    pub slicefs: SlicefsPart,
    pub os: OsPart,
    pub kernel: KernelPart,
    pub fuse: FusePart,
    pub env: EnvPart,
    pub config: ConfigPart,
    pub store: StorePart,
    pub stats: StatsPart,
    /// The mounts of the store on this machine: each mount whose
    /// `ctl/mount-<id>.lock` is held, and a record with no lock file while
    /// `ctl/mounted.lock` is held (R2 of Phase 61); `None` when the locks
    /// cannot be read (text `mounts: unknown`, JSON `null`).
    pub mounts: Option<Vec<MountEntry>>,
    /// Which mounts the list can show: always [`MOUNTS_SCOPE`] (text
    /// `mounts.scope`).
    pub mounts_scope: &'static str,
    /// `true` when the path is not a store ([`ReportError::NoStore`]).
    #[serde(skip)]
    no_store: bool,
}

/// The value of `mounts.scope`: the list has only the mounts that hold a
/// lock in `ctl/` of the store: the first mount, each joined mount and a
/// `--read-only` mount alone (its own `mount-<id>.lock`). A mount of a store
/// that this release can only read takes no lock, so the list cannot show
/// it. On a file system with no `flock` the lock probe finds no mount either
/// (review IN-06).
pub const MOUNTS_SCOPE: &str = "locked-only";

/// The `slicefs.*` facts: the build of the binary.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SlicefsPart {
    pub version: String,
    pub commit: String,
    pub target: String,
    pub profile: String,
    pub features: Vec<String>,
}

/// The `os.*` facts.
#[derive(Clone, Debug, Default, Serialize)]
pub struct OsPart {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distro: Option<String>,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

/// The `kernel.*` facts.
#[derive(Clone, Debug, Default, Serialize)]
pub struct KernelPart {
    pub name: String,
    pub release: String,
    pub arch: String,
}

/// The `fuse.*` facts: the Linux keys or the macOS keys.
#[derive(Clone, Debug, Default, Serialize)]
pub struct FusePart {
    pub library: &'static str,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub helper: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub helper_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fskit: Option<&'static str>,
}

/// The `env.*` facts: names and a count, never a value.
#[derive(Clone, Debug, Default, Serialize)]
pub struct EnvPart {
    pub set: Vec<String>,
    pub other: usize,
}

/// The `config.*` facts: the state of the config load, never a value or a
/// path (review WR-01).
#[derive(Clone, Debug, Default, Serialize)]
pub struct ConfigPart {
    /// `ok`; `invalid` (a key of the config file or a variable has a bad
    /// value, and the report ran without it); or `unreadable` (the file of
    /// `--config` cannot be read or parsed, and the report ran without it).
    pub status: &'static str,
}

/// The `store.*` facts.
#[derive(Clone, Debug, Default, Serialize)]
pub struct StorePart {
    /// `ok`; `no-store` (the path is not there or has no store); `unreadable`
    /// (the store or its header cannot be read: for example a network error
    /// of S3 or a symlink loop); or `access-denied` (no permission). Never
    /// the text of the error.
    pub status: &'static str,
    /// `dir` or `s3`; left out when the path is not a store.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<&'static str>,
    /// The facts of the header; left out when the header cannot be read.
    #[serde(flatten)]
    pub header: Option<HeaderFacts>,
}

/// The facts of the store header and of the open decision.
#[derive(Clone, Debug, Serialize)]
pub struct HeaderFacts {
    /// The format number; `None` when the store has no header yet (text
    /// `none`, JSON `null`).
    pub format: Option<u32>,
    /// The settings; left out for a store that has data and no header.
    #[serde(flatten)]
    pub settings: Option<Settings>,
    /// `read-write`, `read-only` or `refused`.
    pub access: &'static str,
    /// Why the store is refused: `incompat-flag`, `rehash-copy`,
    /// `no-header` or `other`; only when `access` is `refused`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<&'static str>,
}

/// The settings of the header: the write hash, the chunk sizes and the flags.
#[derive(Clone, Debug, Serialize)]
pub struct Settings {
    pub hash: String,
    pub chunk_min: u32,
    pub chunk_avg: u32,
    pub chunk_max: u32,
    pub flags: Flags,
}

/// The flag names of the header by class, and the names that this build
/// does not know. A name that is not a token is `unknown-flag`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Flags {
    pub compat: Vec<String>,
    pub ro_compat: Vec<String>,
    pub incompat: Vec<String>,
    pub unknown: Vec<String>,
}

/// The `stats.*` facts.
#[derive(Clone, Debug, Default, Serialize)]
pub struct StatsPart {
    /// `ok`, `skipped`, `error`, or `timeout` (the walk did not end within
    /// [`STATS_LIMIT`]).
    pub status: &'static str,
    /// The kind of the error in kebab case (for example `not-found`),
    /// `panic`, or `other`; only with `error`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The numbers; only with `ok`.
    #[serde(flatten)]
    pub numbers: Option<StatsNumbers>,
}

/// The numbers of `slicefs stats`, and which branch was read (never its
/// name).
#[derive(Clone, Debug, Serialize)]
pub struct StatsNumbers {
    /// `host` (the branch of this machine) or `named` (a branch that the
    /// user gave).
    pub branch: &'static str,
    /// The branch has a commit (text `yes` or `no`).
    pub branch_commit: bool,
    pub logical_bytes: u64,
    pub unique_content_bytes: u64,
    pub cas_bytes: u64,
    pub packs: u64,
    /// Rounded to 2 decimals.
    pub file_dedup_ratio: f64,
    /// Rounded to 2 decimals.
    pub overall_ratio: f64,
    pub contents_unique: usize,
    pub contents_shared_2: usize,
    pub contents_shared_3plus: usize,
    /// The store was mounted (text `yes` or `no`).
    pub mounted: bool,
    /// The lines of the hold lease during the walk (a renew that failed, a
    /// hold that was lost). Their text names the branch: the report counts
    /// them and prints no text (review WR-02).
    pub lease_warnings: usize,
}

/// One mount of the store on this machine.
#[derive(Clone, Debug, Serialize)]
pub struct MountEntry {
    /// `yes`; `none` (a mount holds the lock and has no record: a mount that
    /// is starting or ending, a release before the record, or a record write
    /// that failed); `unreadable`; or `unknown-schema`.
    pub recorded: &'static str,
    /// The options of the record (only with `yes`), by the names of
    /// [`MOUNT_KEYS`]; each value is a number, a flag, or a checked word.
    #[serde(flatten)]
    pub options: serde_json::Map<String, serde_json::Value>,
}

/// The option keys of a mount (`mount.<i>.<key>`), in the order of the
/// output. A key that the record does not have is left out.
pub const MOUNT_KEYS: &[&str] = &[
    "slicefs_version",
    "role",
    "ref_kind",
    "access",
    "fuse_options",
    "allow_other",
    "workers",
    "workers_from",
    "wal_strategy",
    "commit_interval_secs",
    "gc_interval_secs",
    "zstd_level",
    "dirty_budget_bytes",
    "dirty_limit_bytes",
    "dirty_idle_secs",
    "dirty_expire_secs",
    "meta_cache_bytes",
    "tar",
    "temp",
    "force_takeover",
    "branch",
    "local_dir",
    "pools",
    "backend",
    "fuse_t_version",
];

impl MountEntry {
    /// An entry with no record facts.
    fn bare(recorded: &'static str) -> Self {
        MountEntry { recorded, options: serde_json::Map::new() }
    }

    /// The entry of what the reader found in one record file. Only the keys
    /// of [`MOUNT_KEYS`] are kept; a key that the record does not have (an
    /// older release) or that the report does not know (a newer release) is
    /// left out; each value is checked by [`record_value`] (review WR-05).
    fn of(read: crate::ctl::RecordRead) -> Self {
        use crate::ctl::RecordRead;
        let mut all = match read {
            RecordRead::Recorded(record) => record,
            RecordRead::Unreadable => return MountEntry::bare("unreadable"),
            RecordRead::UnknownSchema => return MountEntry::bare("unknown-schema"),
        };
        // R2 of Phase 61: a record with no role (of an older build) has the
        // role `unknown`.
        all.entry("role").or_insert_with(|| serde_json::Value::String(UNKNOWN.to_owned()));
        let mut options = serde_json::Map::new();
        for key in MOUNT_KEYS {
            match all.remove(*key) {
                None | Some(serde_json::Value::Null) => {}
                Some(v) => {
                    options.insert((*key).to_owned(), record_value(key, v));
                }
            }
        }
        MountEntry { recorded: "yes", options }
    }
}

/// The value of the key `key` of a mount record for the report: a word of
/// the closed list of the key (the serde words of its enum), a token for a
/// version, a number, a flag, or the FUSE option words ([`fuse_word`]). A
/// value that does not fit, for example a word of a newer release, is
/// `unknown` (review WR-05).
fn record_value(key: &str, v: serde_json::Value) -> serde_json::Value {
    use crate::ctl::{AccessWord, BackendWord, BranchFrom, LocalDirFrom, PoolsWord, RefKindWord, RoleWord, WalWord, WorkersFrom};
    use serde_json::Value;
    /// `v` when it is a word of the enum `T`.
    fn word<T: serde::de::DeserializeOwned>(v: Value) -> Option<Value> {
        (v.is_string() && serde_json::from_value::<T>(v.clone()).is_ok()).then_some(v)
    }
    let kept = match key {
        "role" => word::<RoleWord>(v),
        "ref_kind" => word::<RefKindWord>(v),
        "access" => word::<AccessWord>(v),
        "workers_from" => word::<WorkersFrom>(v),
        "wal_strategy" => word::<WalWord>(v),
        "branch" => word::<BranchFrom>(v),
        "local_dir" => word::<LocalDirFrom>(v),
        "pools" => word::<PoolsWord>(v),
        "backend" => word::<BackendWord>(v),
        "slicefs_version" | "fuse_t_version" => v.as_str().map(|w| Value::String(token(w))),
        "fuse_options" => v.as_array().map(|list| list.iter().map(|w| Value::String(w.as_str().map_or_else(|| "custom".to_owned(), fuse_word))).collect()),
        "allow_other" | "tar" | "temp" | "force_takeover" => v.is_boolean().then_some(v),
        "workers" | "commit_interval_secs" | "gc_interval_secs" | "zstd_level" | "dirty_budget_bytes" | "dirty_limit_bytes" | "dirty_idle_secs" | "dirty_expire_secs" | "meta_cache_bytes" => {
            (v.is_u64() || v.is_i64()).then_some(v)
        }
        _ => None,
    };
    kept.unwrap_or_else(|| Value::String(UNKNOWN.to_owned()))
}

/// A FUSE option word for the report and the mount record: the word when it
/// is a token ([`token`]), `k=v` when each side is a token, else `custom`.
pub fn fuse_word(w: &str) -> String {
    let ok = |s: &str| token(s) == s;
    let keep = match w.split_once('=') {
        Some((k, v)) => ok(k) && ok(v),
        None => ok(w),
    };
    if keep { w.to_owned() } else { "custom".to_owned() }
}

/// The inputs of a report that do not come from the store: the build, the
/// machine, the variable names, and whether the user named a branch.
pub struct Inputs<'a> {
    pub build: &'a BuildInfo,
    pub probe: &'a dyn SystemProbe,
    pub env: &'a EnvFacts,
    /// The user gave a branch (`--branch`, the variable or the config file):
    /// `stats.branch` is then `named`, else `host`. Never the name.
    pub branch_given: bool,
    /// The word of the config load: `ok`, `invalid` or `unreadable`.
    pub config_status: &'static str,
    /// The clock of the time limit of the stats walk (the clock of the
    /// `App`; a test gives one that it moves).
    pub clock: std::sync::Arc<dyn crate::Clock>,
    /// The time limit of the stats walk ([`STATS_LIMIT`]).
    pub stats_limit: std::time::Duration,
}

/// The time limit of the stats walk of a report: after it, the report
/// prints `stats.status: timeout` and the other parts.
pub const STATS_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// The report of `store`: the build, the machine, the store and its stats,
/// and the mounts. A part that fails gives a fixed word; it never stops the
/// other parts.
pub fn build_report<A>(app: &A, store: &Path, inputs: &Inputs<'_>) -> Report
where
    A: StoreOpener + HostPlaces + Hashers + Clone + Send + 'static,
{
    let b = inputs.build;
    let mut r = Report {
        report: REPORT_FORMAT,
        slicefs: SlicefsPart {
            version: token(b.version),
            commit: token(b.commit),
            target: token(b.target),
            profile: token(b.profile),
            features: b.features.iter().map(|f| token(f)).collect(),
        },
        mounts_scope: MOUNTS_SCOPE,
        ..Report::default()
    };
    system_parts(&mut r, inputs.probe, inputs.env);
    r.config = ConfigPart { status: config_word(inputs.config_status) };
    r.store = store_part(app, store);
    r.no_store = r.store.status == "no-store";
    r.stats = stats_part(app, store, &r.store, inputs.branch_given, &inputs.clock, inputs.stats_limit);
    r.mounts = if r.no_store { Some(Vec::new()) } else { mounts_part(app, store) };
    r
}

/// `word` when it is a word of `config.status`, else `unknown`.
fn config_word(word: &str) -> &'static str {
    ["ok", "invalid", "unreadable"].into_iter().find(|w| *w == word).unwrap_or(UNKNOWN)
}

/// The OS, kernel, FUSE and variable parts.
fn system_parts(r: &mut Report, probe: &dyn SystemProbe, env: &EnvFacts) {
    r.os = OsPart { name: probe.os_name(), distro: probe.os_distro(), version: probe.os_version(), build: probe.os_build() };
    r.kernel = KernelPart { name: probe.kernel_name(), release: probe.kernel_release(), arch: probe.kernel_arch() };
    r.fuse = match probe.fuse() {
        FuseFacts::Linux { version, helper, helper_version, device } => FusePart {
            library: "fuser",
            version: token(&version),
            helper: Some(helper),
            helper_version: helper_version.map(|v| token(&v)),
            device: Some(if device { "present" } else { "absent" }),
            ..FusePart::default()
        },
        FuseFacts::Macos { version, fskit } => FusePart {
            library: "fuse-t",
            version: version.as_deref().map_or_else(|| "none".to_owned(), token),
            backend: Some("fskit"),
            fskit: Some(if fskit { "available" } else { "not-available" }),
            ..FusePart::default()
        },
        FuseFacts::Other => FusePart { library: UNKNOWN, version: UNKNOWN.to_owned(), ..FusePart::default() },
    };
    r.env = EnvPart { set: env.set.iter().map(|n| token(n)).collect(), other: env.other };
}

/// The store part. It reads and parses the header itself, so a store that
/// this build refuses still shows its format and flags; the open decision
/// gives only the access word. The errors here name the store path, so each
/// one maps to a fixed word.
fn store_part(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path) -> StorePart {
    let s3 = crate::store_spec::StoreSpec::is_s3(store);
    let location = Some(if s3 { "s3" } else { "dir" });
    // Review WR-04: only a clean "not there" is `no-store`. A check that
    // fails (no permission, a network or credential error of S3, a symlink
    // loop) gives a fixed word, never the error text.
    let found = if s3 { crate::header::has_data(app, store) } else { crate::backend::dir::probe_store(store) };
    match found {
        Ok(true) => {}
        Ok(false) => return StorePart { status: "no-store", ..StorePart::default() },
        Err(e) => return StorePart { status: access_word(&e), location, header: None },
    }
    let unreadable = StorePart { status: "unreadable", location, header: None };
    let header = match crate::header::read(app, store) {
        Ok(None) => None,
        Ok(Some(text)) => match crate::header::parse(store, &text) {
            Ok(h) => Some(h),
            Err(_) => return unreadable,
        },
        Err(_) => return unreadable,
    };
    let facts = match header {
        Some(h) => {
            let (access, refused) = match crate::header::decide(app, store, &h, crate::header::Want::Read) {
                Ok(a) if a.is_read_write() => ("read-write", None),
                Ok(_) => ("read-only", None),
                Err(_) => ("refused", Some(refused_word(app, &h))),
            };
            HeaderFacts { format: Some(h.format), settings: Some(settings(app, Some(&h))), access, refused }
        }
        None => match crate::header::has_data(app, store) {
            Ok(true) => HeaderFacts { format: None, settings: None, access: "refused", refused: Some("no-header") },
            Ok(false) => HeaderFacts { format: None, settings: Some(settings(app, None)), access: "read-write", refused: None },
            Err(_) => return unreadable,
        },
    };
    StorePart { status: "ok", location, header: Some(facts) }
}

/// The `store.status` word of a store check that failed: `access-denied`
/// for a permission error, else `unreadable`.
fn access_word(e: &std::io::Error) -> &'static str {
    if e.kind() == std::io::ErrorKind::PermissionDenied { "access-denied" } else { "unreadable" }
}

/// A flag of the header that this build does not know: not in
/// [`crate::header::KNOWN_FLAGS`] and not known to `app`.
fn flag_unknown(app: &impl StoreOpener, f: &crate::header::Flag) -> bool {
    !crate::header::KNOWN_FLAGS.contains(&f.name.as_str()) && !app.knows_flag(&f.name)
}

/// Why the store with the header `h` is refused, from the facts and never
/// from the text of the error: an unknown incompat flag, else a rehash copy,
/// else `other`.
fn refused_word(app: &impl StoreOpener, h: &crate::header::Header) -> &'static str {
    if h.flags().any(|f| f.class == crate::header::Class::Incompat && flag_unknown(app, f)) {
        "incompat-flag"
    } else if h.rehash_of().is_some() {
        "rehash-copy"
    } else {
        "other"
    }
}

/// The name of a flag for the report: the name when it is a token, else
/// `unknown-flag`.
fn flag_word(name: &str) -> String {
    if token(name) == name { name.to_owned() } else { "unknown-flag".to_owned() }
}

/// The settings of the header `h` (`None`: no header yet, the defaults of a
/// new store).
fn settings(app: &impl StoreOpener, h: Option<&crate::header::Header>) -> Settings {
    use crate::header::Class;
    let profile = crate::content::profile_of(h);
    let mut flags = Flags::default();
    for f in h.into_iter().flat_map(|h| h.flags()) {
        let word = flag_word(&f.name);
        if flag_unknown(app, f) {
            flags.unknown.push(word.clone());
        }
        match f.class {
            Class::Compat => flags.compat.push(word),
            Class::RoCompat => flags.ro_compat.push(word),
            Class::Incompat => flags.incompat.push(word),
        }
    }
    let hash = h.and_then(crate::header::Header::hash).unwrap_or(chunk_store::DEFAULT_HASHER.name());
    Settings { hash: token(hash), chunk_min: profile.min(), chunk_avg: profile.avg(), chunk_max: profile.max(), flags }
}

/// The stats part: the numbers of `slicefs stats`, only when the store
/// opens (not refused, not unreadable, a store). The walk runs on its own
/// thread with the time limit `limit` of `clock` (review WR-03).
fn stats_part<A>(app: &A, store: &Path, part: &StorePart, branch_given: bool, clock: &std::sync::Arc<dyn crate::Clock>, limit: std::time::Duration) -> StatsPart
where
    A: StoreOpener + HostPlaces + Hashers + Clone + Send + 'static,
{
    if part.header.as_ref().is_none_or(|h| h.access == "refused") {
        return StatsPart { status: "skipped", ..StatsPart::default() };
    }
    let (app, store) = (app.clone(), store.to_path_buf());
    stats_walk(branch_given, clock, limit, move |sink| crate::stats::store_stats_with(&app, &store, sink, &mut || {}))
}

/// The end of the stats walk, from its thread.
enum WalkEnd {
    /// Boxed: `StoreStats` has grown (EVID-01 live section) and clippy `large_enum_variant` fails otherwise.
    Done(Box<crate::stats::StoreStats>),
    /// The word of the error ([`error_word`]).
    Failed(String),
    Panicked,
}

thread_local! {
    /// True on the thread of the stats walk: the panic hook of the report
    /// prints nothing there (the text of a panic can name a path).
    static QUIET_PANIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Install, once, a panic hook that prints nothing on a thread with
/// [`QUIET_PANIC`] and calls the hook before it on every other thread.
fn quiet_panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !QUIET_PANIC.with(std::cell::Cell::get) {
                before(info);
            }
        }));
    });
}

/// The stats part of one run of `walk`. `walk` gets the lease sink of the
/// report: a sink that counts the lines and drops their text, so no lease
/// line reaches stderr (review WR-02). It runs on the thread `report-stats`
/// (review WR-03): a panic there gives `stats.status: error` and
/// `stats.error: panic`, with no panic text; a walk that has not ended after
/// `limit` of `clock` gives `stats.status: timeout`, and the report goes on
/// (the walk thread ends with the process).
fn stats_walk<W>(branch_given: bool, clock: &std::sync::Arc<dyn crate::Clock>, limit: std::time::Duration, walk: W) -> StatsPart
where
    W: FnOnce(crate::lease::Sink) -> Result<crate::stats::StoreStats, Box<dyn std::error::Error>> + Send + 'static,
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    let sink: crate::lease::Sink = Arc::new(move |_line: &str| {
        seen.fetch_add(1, Ordering::Relaxed);
    });
    quiet_panic_hook();
    let ended = crate::stop::StopSignal::with_clock(Arc::clone(clock));
    let slot = Arc::new(Mutex::new(None::<WalkEnd>));
    let (signal, out) = (Arc::clone(&ended), Arc::clone(&slot));
    let spawned = std::thread::Builder::new().name("report-stats".into()).spawn(move || {
        QUIET_PANIC.with(|q| q.set(true));
        let end = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| walk(sink))) {
            Ok(Ok(s)) => WalkEnd::Done(Box::new(s)),
            Ok(Err(e)) => WalkEnd::Failed(error_word(e.as_ref())),
            Err(_) => WalkEnd::Panicked,
        };
        *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(end);
        signal.stop();
    });
    if spawned.is_err() {
        return StatsPart { status: "error", error: Some("other".to_owned()), numbers: None };
    }
    if !ended.wait(limit) {
        return StatsPart { status: "timeout", ..StatsPart::default() };
    }
    let end = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    match end {
        Some(WalkEnd::Done(s)) => StatsPart {
            status: "ok",
            error: None,
            numbers: Some(StatsNumbers {
                branch: if branch_given { "named" } else { "host" },
                // `no_commit` holds the branch name: only the fact is used.
                branch_commit: s.no_commit.is_none(),
                logical_bytes: s.logical_bytes,
                unique_content_bytes: s.unique_content_bytes,
                cas_bytes: s.physical_bytes,
                packs: s.packs,
                file_dedup_ratio: round2(s.file_dedup_ratio),
                overall_ratio: round2(s.overall_ratio),
                contents_unique: s.refcount_distribution.unique,
                contents_shared_2: s.refcount_distribution.shared_2x,
                contents_shared_3plus: s.refcount_distribution.shared_3plus,
                mounted: s.mounted,
                lease_warnings: count.load(Ordering::Relaxed),
            }),
        },
        Some(WalkEnd::Failed(word)) => StatsPart { status: "error", error: Some(word), numbers: None },
        Some(WalkEnd::Panicked) | None => StatsPart { status: "error", error: Some("panic".to_owned()), numbers: None },
    }
}

/// The kind of an error in kebab case (`NotFound` gives `not-found`) when it
/// is an io error, else `other`. Never the text of the error.
fn error_word(e: &(dyn std::error::Error + 'static)) -> String {
    let Some(io) = e.downcast_ref::<std::io::Error>() else { return "other".to_owned() };
    let mut word = String::new();
    for (i, c) in format!("{:?}", io.kind()).chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            word.push('-');
        }
        word.push(c.to_ascii_lowercase());
    }
    token(&word)
}

/// `x` rounded to 2 decimals.
fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// The mounts part (R2 of Phase 61): the probes of `ctl/mounted.lock` and
/// of the `ctl/mount-<id>.lock` files (one shared try each, no wait), the
/// records of `ctl/`, then the probes again. A mount is listed when its own
/// lock is held (the first mount, a joined mount, a `--read-only` mount
/// alone), or when its record has no lock file while `mounted.lock` is held
/// (a bare start of a program that embeds SliceFS). A held lock with no
/// record is one mount with `recorded: none` (starting, ending, an older
/// release, or a failed record write). `None` when a lock or the folder
/// cannot be read. The report never waits on a mount, and never reads a lock
/// body or a ref link (no path, no ref name).
fn mounts_part(places: &impl HostPlaces, store: &Path) -> Option<Vec<MountEntry>> {
    mounts_part_with(places, store, &mut || {})
}

/// [`mounts_part`] with `between` called after the first probe, before the
/// listing (a test ends a mount there).
fn mounts_part_with(places: &impl HostPlaces, store: &Path, between: &mut dyn FnMut()) -> Option<Vec<MountEntry>> {
    use crate::ctl::Server;
    // A probe: `Some(true)` live, `Some(false)` no store process, `None` unknown.
    let live = || match crate::ctl::mount_probe(places, store) {
        Server::Live => Some(true),
        Server::Absent => Some(false),
        Server::Unknown(_) => None,
    };
    let own = || crate::ctl::live_mount_locks(places, store).ok();
    if !live()? && own()?.is_empty() {
        return Some(Vec::new());
    }
    between();
    let records = crate::ctl::mount_records_by_id(places, store).ok()?;
    let lock_files = crate::ctl::mount_lock_ids(places, store).ok()?;
    // Review WR-06: nothing holds the locks between the probe and the
    // listing. A stop removes its record, then frees its lock: a mount that
    // ended in between shows no record or a free lock now, so it is no
    // mount, not a mount with no record.
    let (process, mut held) = (live()?, own()?);
    held.sort();
    let recorded: Vec<String> = records.iter().map(|(id, _)| id.clone()).collect();
    let mut entries: Vec<MountEntry> = records
        .into_iter()
        .filter(|(id, _)| held.contains(id) || (process && !lock_files.contains(id)))
        .map(|(_, read)| MountEntry::of(read))
        .collect();
    // A held lock of a mount with no record.
    entries.extend(held.iter().filter(|id| !recorded.contains(id)).map(|_| MountEntry::bare("none")));
    if entries.is_empty() && process {
        entries.push(MountEntry::bare("none"));
    }
    Some(entries)
}

/// The text lines of a report.
#[derive(Default)]
struct Text(String);

impl Text {
    fn put(&mut self, key: &str, value: impl std::fmt::Display) {
        use std::fmt::Write;
        let _ = writeln!(self.0, "{key}: {value}");
    }

    fn opt(&mut self, key: &str, value: Option<impl std::fmt::Display>) {
        if let Some(v) = value {
            self.put(key, v);
        }
    }
}

/// `yes` or `no`.
fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

/// The words of `words` joined with `,`, or `none` when there is none.
fn word_list(words: &[String]) -> String {
    if words.is_empty() { "none".to_owned() } else { words.join(",") }
}

/// The text of `report`: one `key: value` line for each fact, in the order
/// of the key table.
pub fn render_text(report: &Report) -> String {
    let mut t = Text::default();
    t.put("report", report.report);
    let s = &report.slicefs;
    t.put("slicefs.version", &s.version);
    t.put("slicefs.commit", &s.commit);
    t.put("slicefs.target", &s.target);
    t.put("slicefs.profile", &s.profile);
    t.put("slicefs.features", word_list(&s.features));
    system_text(&mut t, report);
    store_text(&mut t, &report.store);
    stats_text(&mut t, &report.stats);
    mounts_text(&mut t, report);
    t.0
}

/// The OS, kernel, FUSE and variable lines.
fn system_text(t: &mut Text, r: &Report) {
    t.put("os.name", &r.os.name);
    t.opt("os.distro", r.os.distro.as_ref());
    t.put("os.version", &r.os.version);
    t.opt("os.build", r.os.build.as_ref());
    t.put("kernel.name", &r.kernel.name);
    t.put("kernel.release", &r.kernel.release);
    t.put("kernel.arch", &r.kernel.arch);
    let f = &r.fuse;
    t.put("fuse.library", f.library);
    t.put("fuse.version", &f.version);
    t.opt("fuse.helper", f.helper);
    t.opt("fuse.helper_version", f.helper_version.as_ref());
    t.opt("fuse.device", f.device);
    t.opt("fuse.backend", f.backend);
    t.opt("fuse.fskit", f.fskit);
    t.put("env.set", word_list(&r.env.set));
    t.put("env.other", r.env.other);
    t.put("config.status", r.config.status);
}

/// The store lines.
fn store_text(t: &mut Text, s: &StorePart) {
    t.put("store.status", s.status);
    t.opt("store.location", s.location);
    let Some(h) = &s.header else { return };
    t.put("store.format", h.format.map_or_else(|| "none".to_owned(), |n| n.to_string()));
    if let Some(set) = &h.settings {
        t.put("store.hash", &set.hash);
        t.put("store.chunk_min", set.chunk_min);
        t.put("store.chunk_avg", set.chunk_avg);
        t.put("store.chunk_max", set.chunk_max);
        t.put("store.flags.compat", word_list(&set.flags.compat));
        t.put("store.flags.ro_compat", word_list(&set.flags.ro_compat));
        t.put("store.flags.incompat", word_list(&set.flags.incompat));
        t.put("store.flags.unknown", word_list(&set.flags.unknown));
    }
    t.put("store.access", h.access);
    t.opt("store.refused", h.refused);
}

/// The stats lines.
fn stats_text(t: &mut Text, s: &StatsPart) {
    t.put("stats.status", s.status);
    t.opt("stats.error", s.error.as_ref());
    let Some(n) = &s.numbers else { return };
    t.put("stats.branch", n.branch);
    t.put("stats.branch_commit", yes_no(n.branch_commit));
    t.put("stats.logical_bytes", n.logical_bytes);
    t.put("stats.unique_content_bytes", n.unique_content_bytes);
    t.put("stats.cas_bytes", n.cas_bytes);
    t.put("stats.packs", n.packs);
    t.put("stats.file_dedup_ratio", format!("{:.2}", n.file_dedup_ratio));
    t.put("stats.overall_ratio", format!("{:.2}", n.overall_ratio));
    t.put("stats.contents_unique", n.contents_unique);
    t.put("stats.contents_shared_2", n.contents_shared_2);
    t.put("stats.contents_shared_3plus", n.contents_shared_3plus);
    t.put("stats.mounted", yes_no(n.mounted));
    t.put("stats.lease_warnings", n.lease_warnings);
}

/// The mounts lines: `mounts`, `mounts.scope`, then `mount.<i>.*` for each
/// mount (`<i>` counts from 1).
fn mounts_text(t: &mut Text, r: &Report) {
    match &r.mounts {
        None => t.put("mounts", UNKNOWN),
        Some(list) => t.put("mounts", list.len()),
    }
    t.put("mounts.scope", r.mounts_scope);
    for (i, m) in r.mounts.iter().flatten().enumerate() {
        t.put(&format!("mount.{}.recorded", i + 1), m.recorded);
        for (key, v) in MOUNT_KEYS.iter().filter_map(|k| Some((k, m.options.get(*k)?))) {
            let text = match v {
                serde_json::Value::Bool(b) => yes_no(*b).to_owned(),
                serde_json::Value::String(w) => w.clone(),
                serde_json::Value::Array(list) => word_list(&list.iter().map(|w| w.as_str().unwrap_or_default().to_owned()).collect::<Vec<_>>()),
                other => other.to_string(),
            };
            t.put(&format!("mount.{}.{key}", i + 1), text);
        }
    }
}

/// The JSON of `report`: one object with the same facts as the text.
pub fn render_json(report: &Report) -> String {
    // The parts are plain structs of strings, numbers and lists: the
    // serialization cannot fail.
    serde_json::to_string(report).unwrap_or_default()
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

/// Prints the report of `store` to stdout, as text or (`json`) as one JSON
/// object. The parts that work are printed first; a path that is not a store
/// then gives [`ReportError::NoStore`].
///
/// # Errors
///
/// [`ReportError::NoStore`] when `store` is not a SliceFS store.
pub fn run_report<A>(app: &A, store: &Path, inputs: &Inputs<'_>, json: bool) -> Result<(), ReportError>
where
    A: StoreOpener + HostPlaces + Hashers + Clone + Send + 'static,
{
    let report = build_report(app, store, inputs);
    if json {
        println!("{}", render_json(&report));
    } else {
        print!("{}", render_text(&report));
    }
    if report.no_store { Err(ReportError::NoStore) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A probe with fixed facts and the FUSE facts `fuse`.
    struct FakeProbe {
        fuse: FuseFacts,
    }

    impl SystemProbe for FakeProbe {
        fn os_name(&self) -> String {
            "linux".to_owned()
        }
        fn os_version(&self) -> String {
            "12".to_owned()
        }
        fn os_build(&self) -> Option<String> {
            None
        }
        fn os_distro(&self) -> Option<String> {
            Some("debian".to_owned())
        }
        fn kernel_name(&self) -> String {
            "Linux".to_owned()
        }
        fn kernel_release(&self) -> String {
            "6.12.5-orbstack".to_owned()
        }
        fn kernel_arch(&self) -> String {
            "aarch64".to_owned()
        }
        fn fuse(&self) -> FuseFacts {
            self.fuse.clone()
        }
    }

    /// The text of the system lines of `probe` and `env`.
    fn sys_text(probe: &dyn SystemProbe, env: &EnvFacts) -> String {
        let mut r = Report::default();
        system_parts(&mut r, probe, env);
        let mut t = Text::default();
        system_text(&mut t, &r);
        t.0
    }

    fn linux(helper: &'static str, helper_version: Option<&str>) -> FakeProbe {
        FakeProbe { fuse: FuseFacts::Linux { version: FUSER_VERSION.to_owned(), helper, helper_version: helper_version.map(str::to_owned), device: true } }
    }

    #[test]
    fn token_keeps_a_system_word_and_refuses_the_rest() {
        assert_eq!(token("6.12.5-orbstack"), "6.12.5-orbstack");
        assert_eq!(token(""), "unknown");
        assert_eq!(token("a b"), "unknown");
        assert_eq!(token("x/y"), "unknown");
        assert_eq!(token(&"a".repeat(64)), "a".repeat(64));
        assert_eq!(token(&"a".repeat(65)), "unknown");
    }

    #[test]
    fn parse_helper_version_takes_only_a_version() {
        assert_eq!(parse_helper_version("fusermount3 version: 3.14.0\n").as_deref(), Some("3.14.0"));
        assert_eq!(parse_helper_version("fusermount version: 2.9.9").as_deref(), Some("2.9.9"));
        assert_eq!(parse_helper_version("garbage"), None);
        assert_eq!(parse_helper_version("fusermount3 version: /opt/x"), None);
    }

    #[test]
    fn parse_os_release_takes_id_and_version_id() {
        let text = "ID=debian\nVERSION_ID=\"12\"\nPRETTY_NAME=\"Debian GNU/Linux 12\"\n";
        assert_eq!(parse_os_release(text), ("debian".to_owned(), "12".to_owned()));
        assert_eq!(parse_os_release("ID='alpine'\n"), ("alpine".to_owned(), "unknown".to_owned()));
        assert_eq!(parse_os_release("PRETTY_NAME=\"Debian\"\n"), ("unknown".to_owned(), "unknown".to_owned()));
    }

    #[test]
    fn no_helper_renders_none_and_no_helper_version() {
        let text = sys_text(&linux("none", None), &EnvFacts::default());
        assert!(text.contains("fuse.library: fuser\n"), "{text}");
        assert!(text.contains("fuse.helper: none\n"), "{text}");
        assert!(!text.contains("fuse.helper_version"), "{text}");
        assert!(text.contains("fuse.device: present\n"), "{text}");
        assert!(text.contains("os.distro: debian\n"), "{text}");
        assert!(!text.contains("os.build"), "{text}");
    }

    #[test]
    fn fusermount_path_renders_env() {
        let text = sys_text(&linux("env", None), &EnvFacts::default());
        assert!(text.contains("fuse.helper: env\n"), "{text}");
        let text = sys_text(&linux("fusermount3", Some("3.14.0")), &EnvFacts::default());
        assert!(text.contains("fuse.helper: fusermount3\nfuse.helper_version: 3.14.0\n"), "{text}");
    }

    #[test]
    fn macos_renders_fuse_t_and_fskit() {
        let probe = FakeProbe { fuse: FuseFacts::Macos { version: Some("1.2.0".to_owned()), fskit: false } };
        let text = sys_text(&probe, &EnvFacts::default());
        assert!(text.contains("fuse.library: fuse-t\nfuse.version: 1.2.0\nfuse.backend: fskit\nfuse.fskit: not-available\n"), "{text}");
    }

    #[test]
    fn env_names_gives_names_and_a_count_never_a_value() {
        let vars = ["SLICEFS_MOUNT_WORKERS", "SLICEFS_FUSE_TRACE", "SLICEFS_SECRET_PROJECT", "HOME"].map(std::ffi::OsString::from);
        let env = env_names(&["SLICEFS_MOUNT_WORKERS", "SLICEFS_FUSE_TRACE", "FUSERMOUNT_PATH"], vars.into_iter());
        assert_eq!(env.set, ["SLICEFS_FUSE_TRACE", "SLICEFS_MOUNT_WORKERS"]);
        assert_eq!(env.other, 1);
        let text = sys_text(&linux("none", None), &env);
        assert!(text.contains("env.set: SLICEFS_FUSE_TRACE,SLICEFS_MOUNT_WORKERS\nenv.other: 1\n"), "{text}");
        assert!(!text.contains("SECRET") && !text.contains("HOME"), "{text}");
    }

    /// The services of a test: the defaults.
    fn app() -> crate::App {
        crate::App::new(crate::Config::default()).unwrap()
    }

    /// The text and the JSON of the mounts part of `mounts`.
    fn mounts_forms(mounts: Option<Vec<MountEntry>>) -> (String, serde_json::Value) {
        let r = Report { mounts, mounts_scope: MOUNTS_SCOPE, ..Report::default() };
        let mut t = Text::default();
        mounts_text(&mut t, &r);
        let json: serde_json::Value = serde_json::from_str(&render_json(&r)).unwrap();
        (t.0, json)
    }

    /// Checker fix W1: the mounts part probes `ctl/mounted.lock`. No lock
    /// file: no mount; a held lock: one mount with no record; a lock that
    /// cannot be read (here `ctl` is a file, so the open fails for every
    /// user, also root): `mounts: unknown` and JSON `null`, never `0`.
    #[test]
    fn the_mounts_part_keeps_an_unreadable_lock_apart() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert!(mounts_part(&app(), tmp.path()).is_some_and(|m| m.is_empty()), "no ctl folder: no mount");
        let prepared = crate::ctl::prepare(&app(), tmp.path()).unwrap();
        let live = mounts_part(&app(), tmp.path()).expect("a held lock reads");
        assert_eq!(live.iter().map(|m| m.recorded).collect::<Vec<_>>(), ["none"], "a held lock with no record");
        drop(prepared);
        assert!(mounts_part(&app(), tmp.path()).is_some_and(|m| m.is_empty()), "a free lock: no mount");
        let bad = tempfile::TempDir::new().unwrap();
        std::fs::write(bad.path().join("ctl"), b"not a folder").unwrap();
        assert!(mounts_part(&app(), bad.path()).is_none(), "an unreadable lock is unknown");
        // Checker fix W1 with a record: a `mounted.lock` that cannot be
        // opened (a symlink to itself) is unknown, also when a record is there.
        let looped = tempfile::TempDir::new().unwrap();
        let ctl = looped.path().join("ctl");
        std::fs::create_dir(&ctl).unwrap();
        std::fs::write(ctl.join(format!("mount-{}.json", "1".repeat(32))), serde_json::to_vec(&crate::ctl::MountRecord::sample()).unwrap()).unwrap();
        std::os::unix::fs::symlink("mounted.lock", ctl.join("mounted.lock")).unwrap();
        assert!(mounts_part(&app(), looped.path()).is_none(), "an unreadable lock with a record is unknown");
        let (text, json) = mounts_forms(None);
        assert_eq!(text, "mounts: unknown\nmounts.scope: locked-only\n");
        assert_eq!(json["mounts"], serde_json::Value::Null);
        assert_eq!(json["mounts_scope"], "locked-only");
        let (text, json) = mounts_forms(Some(vec![MountEntry::bare("none")]));
        assert_eq!(text, "mounts: 1\nmounts.scope: locked-only\nmount.1.recorded: none\n");
        assert_eq!(json["mounts"], serde_json::json!([{ "recorded": "none" }]));
    }

    /// Review WR-06: a mount that ends between the probe and the listing
    /// (its stop removes the record, then frees the lock; or it had no
    /// record) is no mount, not `recorded: none`.
    #[test]
    fn a_mount_that_ends_during_the_listing_is_no_mount() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut held = Some(crate::ctl::prepare(&app(), tmp.path()).unwrap());
        assert!(mounts_part_with(&app(), tmp.path(), &mut || drop(held.take())).is_some_and(|m| m.is_empty()), "the lock went free with no record");
        let prepared = crate::ctl::prepare(&app(), tmp.path()).unwrap();
        let record = crate::ctl::write_mount_record(prepared.dir(), &crate::ctl::MountRecord::sample()).unwrap();
        let mut held = Some(prepared);
        let mut stop = || {
            crate::ctl::remove_mount_record(&record);
            drop(held.take());
        };
        assert!(mounts_part_with(&app(), tmp.path(), &mut stop).is_some_and(|m| m.is_empty()), "the stop order of a mount");
        // A mount that still runs keeps its entry.
        let prepared = crate::ctl::prepare(&app(), tmp.path()).unwrap();
        crate::ctl::write_mount_record(prepared.dir(), &crate::ctl::MountRecord::sample()).unwrap();
        let live = mounts_part_with(&app(), tmp.path(), &mut || {}).expect("a held lock reads");
        assert_eq!(live.iter().map(|m| m.recorded).collect::<Vec<_>>(), ["yes"]);
        drop(prepared);
    }

    /// The text of the mounts part of the store `store`.
    fn mounts_text_of(store: &Path) -> String {
        let r = Report { mounts: mounts_part(&app(), store), mounts_scope: MOUNTS_SCOPE, ..Report::default() };
        let mut t = Text::default();
        mounts_text(&mut t, &r);
        t.0
    }

    /// The record `rec` of the mount `id` in the `ctl/` folder `dir`.
    fn record_as(dir: &Path, n: char, rec: &crate::ctl::MountRecord) -> String {
        let id = n.to_string().repeat(32);
        crate::ctl::write_mount_record_as(dir, &id, rec).unwrap();
        id
    }

    /// R2 of Phase 61 (MULTI-08): the list has each record whose own
    /// `mount-<id>.lock` is held, also with no `mounted.lock` (a read-only
    /// mount alone, role `alone`); a record whose lock is free is not listed;
    /// a record with no lock file counts only while `mounted.lock` is held (a
    /// bare start, role `first`). A joined record has its role and its run
    /// facts. A role word of another build, or no role, is `unknown`.
    #[test]
    fn each_mount_with_a_live_lock_is_listed_with_its_role() {
        use crate::ctl::{MountRecord, RoleWord, WorkersFrom};
        let tmp = tempfile::TempDir::new().unwrap();
        let store = tmp.path();
        let dir = crate::ctl::ensure_dir(&app(), store).unwrap();
        // A read-only mount alone (no store process) and a mount whose
        // process ended with no release (a free lock).
        let alone = MountRecord { role: RoleWord::Alone, access: crate::ctl::AccessWord::ReadOnly, ..MountRecord::sample() };
        let a = record_as(&dir, '1', &alone);
        let lock_a = crate::ctl::take_mount_lock(&app(), store, &a, Path::new("/m/ro")).unwrap();
        let gone = record_as(&dir, '2', &MountRecord { role: RoleWord::Joined, ..MountRecord::sample() });
        drop(crate::ctl::take_mount_lock(&app(), store, &gone, Path::new("/m/gone")).unwrap());
        let text = mounts_text_of(store);
        assert!(text.starts_with("mounts: 1\nmounts.scope: locked-only\nmount.1.recorded: yes\n"), "{text}");
        assert!(text.lines().any(|l| l == "mount.1.role: alone"), "{text}");
        // A store process: its first mount, a joined mount with the run
        // facts, and a bare start (a record with no lock file).
        let (_, _server, mounted) = crate::ctl::prepare(&app(), store).unwrap().into_parts();
        let first = record_as(&dir, '3', &MountRecord::sample());
        let lock_first = crate::ctl::take_mount_lock(&app(), store, &first, Path::new("/m/a")).unwrap();
        let joined = MountRecord { role: RoleWord::Joined, workers: Some(4), workers_from: Some(WorkersFrom::Default), ..MountRecord::sample() };
        let j = record_as(&dir, '4', &joined);
        let lock_j = crate::ctl::take_mount_lock(&app(), store, &j, Path::new("/m/b")).unwrap();
        record_as(&dir, '5', &MountRecord::sample());
        let text = mounts_text_of(store);
        let roles: Vec<&str> = text.lines().filter(|l| l.ends_with("role: first") || l.ends_with("role: joined") || l.ends_with("role: alone")).collect();
        assert_eq!(roles, ["mount.1.role: alone", "mount.2.role: first", "mount.3.role: joined", "mount.4.role: first"], "{text}");
        assert!(text.lines().any(|l| l == "mounts: 4") && text.lines().any(|l| l == "mount.3.workers: 4"), "{text}");
        // The order of a stop: the record, then the lock. A mount that ends
        // between the probe and the listing is no mount.
        let mut lock_j = Some(lock_j);
        let mut stop = || {
            crate::ctl::remove_mount_record(&dir.join(format!("mount-{j}.json")));
            lock_j.take().unwrap().release();
        };
        let list = mounts_part_with(&app(), store, &mut stop).unwrap();
        assert_eq!(list.len(), 3, "the joined mount ended during the listing");
        // A role word of another build, and a record with no role.
        let mut odd = serde_json::to_value(MountRecord::sample()).unwrap();
        odd["role"] = serde_json::json!("helper");
        std::fs::write(dir.join(format!("mount-{}.json", "6".repeat(32))), serde_json::to_vec(&odd).unwrap()).unwrap();
        odd.as_object_mut().unwrap().remove("role");
        std::fs::write(dir.join(format!("mount-{}.json", "7".repeat(32))), serde_json::to_vec(&odd).unwrap()).unwrap();
        let text = mounts_text_of(store);
        assert!(text.lines().any(|l| l == "mount.4.role: unknown") && text.lines().any(|l| l == "mount.5.role: unknown"), "{text}");
        // No path in the text or the JSON.
        assert!(!text.contains("/m/"), "{text}");
        let json = render_json(&Report { mounts: mounts_part(&app(), store), mounts_scope: MOUNTS_SCOPE, ..Report::default() });
        assert!(!json.contains("/m/"), "{json}");
        lock_first.release();
        lock_a.release();
        drop(mounted);
    }

    /// PD-05 list form (Phases 60 and 61): two records under a held lock
    /// give `mounts: 2` with every key of each, in the order of
    /// [`MOUNT_KEYS`]; the same files with a free lock are stale and give
    /// `mounts: 0`; a bad record keeps its place as `unreadable`.
    #[test]
    fn two_records_render_as_two_mounts_and_stale_ones_as_none() {
        use crate::ctl::{BackendWord, MountRecord, WorkersFrom};
        let tmp = tempfile::TempDir::new().unwrap();
        let prepared = crate::ctl::prepare(&app(), tmp.path()).unwrap();
        let dir = prepared.dir().to_path_buf();
        let full = MountRecord { workers: Some(4), workers_from: Some(WorkersFrom::Set), backend: Some(BackendWord::Fskit), fuse_t_version: Some("1.2.9".to_owned()), ..MountRecord::sample() };
        std::fs::write(dir.join(format!("mount-{}.json", "1".repeat(32))), serde_json::to_vec(&full).unwrap()).unwrap();
        std::fs::write(dir.join(format!("mount-{}.json", "2".repeat(32))), serde_json::to_vec(&MountRecord::sample()).unwrap()).unwrap();
        let two = Report { mounts: mounts_part(&app(), tmp.path()), mounts_scope: MOUNTS_SCOPE, ..Report::default() };
        let mut t = Text::default();
        mounts_text(&mut t, &two);
        assert!(t.0.starts_with("mounts: 2\nmounts.scope: locked-only\nmount.1.recorded: yes\n"), "{}", t.0);
        assert!(t.0.lines().any(|l| l == "mount.2.recorded: yes"), "{}", t.0);
        std::fs::write(dir.join(format!("mount-{}.json", "3".repeat(32))), b"not json").unwrap();
        let r = Report { mounts: mounts_part(&app(), tmp.path()), mounts_scope: MOUNTS_SCOPE, ..Report::default() };
        let mut t = Text::default();
        mounts_text(&mut t, &r);
        let keys: Vec<&str> = t.0.lines().map(|l| l.split_once(": ").unwrap().0).collect();
        let mut want = vec!["mounts".to_owned(), "mounts.scope".to_owned(), "mount.1.recorded".to_owned()];
        want.extend(MOUNT_KEYS.iter().map(|k| format!("mount.1.{k}")));
        want.push("mount.2.recorded".to_owned());
        want.extend(MOUNT_KEYS.iter().filter(|k| !matches!(**k, "workers" | "workers_from" | "backend" | "fuse_t_version")).map(|k| format!("mount.2.{k}")));
        want.push("mount.3.recorded".to_owned());
        assert_eq!(keys, want, "{}", t.0);
        assert_eq!(MOUNT_KEYS.len(), 25, "the mount key list of the plans (61-09 added role)");
        for line in ["mounts: 3", "mount.1.workers: 4", "mount.1.workers_from: set", "mount.1.backend: fskit", "mount.1.fuse_t_version: 1.2.9", "mount.1.ref_kind: branch", "mount.1.access: read-write", "mount.1.fuse_options: fsname=slicefs,default_permissions", "mount.1.allow_other: no", "mount.1.wal_strategy: per-op", "mount.1.zstd_level: 3", "mount.1.branch: given", "mount.1.local_dir: default", "mount.1.pools: default", "mount.3.recorded: unreadable"] {
            assert!(t.0.lines().any(|l| l == line), "no {line:?} in:\n{}", t.0);
        }
        let json: serde_json::Value = serde_json::from_str(&render_json(&r)).unwrap();
        assert_eq!(json["mounts"][0]["workers"], 4);
        assert_eq!(json["mounts"][0]["allow_other"], false);
        assert_eq!(json["mounts"][0]["fuse_options"], serde_json::json!(["fsname=slicefs", "default_permissions"]));
        assert!(json["mounts"][1].get("workers").is_none(), "a field with no value is left out");
        drop(prepared);
        assert!(mounts_part(&app(), tmp.path()).is_some_and(|m| m.is_empty()), "records under a free lock are stale");
    }

    /// Review WR-02: the hold of the stats walk is lost during the walk (its
    /// lease record goes away and the renew runs). The line of the lease,
    /// which names the branch, goes to the sink of the report: it is counted
    /// in `stats.lease_warnings` and its text is in no output.
    #[test]
    fn a_lease_line_of_the_stats_walk_is_counted_not_printed() {
        let branch = "branch-canary-W2L7";
        let tmp = tempfile::TempDir::new().unwrap();
        let (src, store) = (tmp.path().join("src"), tmp.path().join("store"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("f.txt"), b"data of the walk").unwrap();
        let config = || crate::Config::builder().branch(branch).build().unwrap();
        crate::test_flow::create_seed_clone(&crate::App::new(config()).unwrap(), &store, &src, "t1", None).unwrap();
        let clock = storage_engine::ManualClock::new();
        let app = crate::App::builder(config()).clock(clock.clone()).build().unwrap();
        let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let walk_clock: std::sync::Arc<dyn crate::Clock> = clock.clone();
        let (walk_lines, walk_store) = (std::sync::Arc::clone(&lines), store.clone());
        let part = stats_walk(true, &walk_clock, std::time::Duration::MAX, move |sink| {
            let (lines, store) = (walk_lines, walk_store);
            // The sink of the report, and a copy of each line for the check.
            let log = std::sync::Arc::clone(&lines);
            let tee: crate::lease::Sink = std::sync::Arc::new(move |l: &str| {
                log.lock().unwrap().push(l.to_owned());
                sink(l);
            });
            crate::stats::store_stats_with(&app, &store, tee, &mut || {
                for e in std::fs::read_dir(store.join("lease")).unwrap() {
                    std::fs::remove_file(e.unwrap().path()).unwrap();
                }
                let every = storage_engine::Tuning::default().hold_renew_every();
                clock.advance_until(every, every * 4, || !lines.lock().unwrap().is_empty());
            })
        });
        let seen = lines.lock().unwrap().clone();
        assert_eq!(seen, [crate::lease::hold_lost_text(branch)], "the line names the branch, so it must not reach stderr");
        assert_eq!(part.status, "ok", "{part:?}");
        assert_eq!(part.numbers.as_ref().map(|n| n.lease_warnings), Some(1), "{part:?}");
        let mut t = Text::default();
        stats_text(&mut t, &part);
        assert!(t.0.contains("stats.lease_warnings: 1\n") && !t.0.contains(branch), "{}", t.0);
    }

    /// Review WR-03: a walk that panics gives `stats.status: error` and
    /// `stats.error: panic`; a walk that does not end within the limit of
    /// the injected clock gives `stats.status: timeout`, and the report goes
    /// on. No real time passes: the limit is zero, or a `ManualClock` moves.
    #[test]
    fn a_stats_walk_that_panics_or_hangs_gives_a_word() {
        let system: std::sync::Arc<dyn crate::Clock> = std::sync::Arc::new(crate::SystemClock::default());
        let part = stats_walk(false, &system, std::time::Duration::MAX, |_| panic!("/private/path-canary"));
        assert_eq!((part.status, part.error.as_deref()), ("error", Some("panic")), "{part:?}");
        let mut t = Text::default();
        stats_text(&mut t, &part);
        assert_eq!(t.0, "stats.status: error\nstats.error: panic\n");
        let part = stats_walk(false, &system, std::time::Duration::MAX, |_| Err(std::io::Error::new(std::io::ErrorKind::NotFound, "/private/path-canary").into()));
        assert_eq!((part.status, part.error.as_deref()), ("error", Some("not-found")), "{part:?}");
        // A walk that hangs until the test lets it go.
        let hang = || {
            let (go, wait) = std::sync::mpsc::channel::<()>();
            let walk = move |_: crate::lease::Sink| -> Result<crate::stats::StoreStats, Box<dyn std::error::Error>> {
                let _ = wait.recv();
                Err("let go".into())
            };
            (go, walk)
        };
        let (go, walk) = hang();
        let part = stats_walk(false, &system, std::time::Duration::ZERO, walk);
        assert_eq!((part.status, part.error.as_deref(), part.numbers.is_none()), ("timeout", None, true), "{part:?}");
        let mut t = Text::default();
        stats_text(&mut t, &part);
        assert_eq!(t.0, "stats.status: timeout\n");
        drop(go);
        // The limit is on the injected clock: 30 s of a ManualClock pass.
        let manual = storage_engine::ManualClock::new();
        let clock: std::sync::Arc<dyn crate::Clock> = manual.clone();
        let (go, walk) = hang();
        let (tx, rx) = std::sync::mpsc::channel();
        let runner = std::thread::spawn(move || tx.send(stats_walk(false, &clock, std::time::Duration::from_secs(30), walk).status).unwrap());
        // Move the clock only once the report waits on it (its deadline shows).
        while manual.next_deadline().is_none() {
            std::thread::yield_now();
        }
        // Past the limit: the wait of the report sees the clock when its
        // slice of real time ends, and gives up.
        manual.advance(std::time::Duration::from_secs(31));
        assert_eq!(rx.recv().unwrap(), "timeout");
        runner.join().unwrap();
        drop(go);
    }

    /// Review WR-04: a check of the store that fails is not `no-store`: a
    /// symlink loop gives `unreadable`, a permission error `access-denied`,
    /// with the location and no stats.
    #[test]
    fn a_store_that_cannot_be_checked_is_not_no_store() {
        let tmp = tempfile::TempDir::new().unwrap();
        let looped = tmp.path().join("loop");
        std::os::unix::fs::symlink("loop", &looped).unwrap();
        let part = store_part(&app(), &looped);
        assert_eq!((part.status, part.location), ("unreadable", Some("dir")));
        assert_eq!(store_part(&app(), &tmp.path().join("missing")).status, "no-store");
        assert_eq!(access_word(&std::io::Error::from(std::io::ErrorKind::PermissionDenied)), "access-denied");
        assert_eq!(access_word(&std::io::Error::other("/private/path-canary")), "unreadable");
        let mut t = Text::default();
        store_text(&mut t, &part);
        assert_eq!(t.0, "store.status: unreadable\nstore.location: dir\n");
    }

    /// A record as the reader gives it.
    fn recorded(v: serde_json::Value) -> crate::ctl::RecordRead {
        match v {
            serde_json::Value::Object(m) => crate::ctl::RecordRead::Recorded(m),
            other => panic!("not an object: {other}"),
        }
    }

    /// Review WR-05: a record of an older release (fewer fields) and of a
    /// newer release (more fields, a new word, a value of another type) with
    /// the same schema reads: `recorded: yes`, the known values, `unknown`
    /// for each value that does not fit, and no unknown field.
    #[test]
    fn an_older_and_a_newer_record_read_field_by_field() {
        // Older: the fields of a first release only.
        let older = serde_json::json!({ "schema": 1, "slicefs_version": "2.7.0", "ref_kind": "branch", "access": "read-write", "allow_other": false });
        let e = MountEntry::of(recorded(older));
        assert_eq!(e.recorded, "yes");
        // R2 of Phase 61: a record with no role has the role `unknown`.
        assert_eq!(serde_json::Value::Object(e.options), serde_json::json!({ "slicefs_version": "2.7.0", "role": "unknown", "ref_kind": "branch", "access": "read-write", "allow_other": false }));
        // Newer: an unknown field, new words, a value of another type.
        let mut newer = serde_json::to_value(crate::ctl::MountRecord::sample()).unwrap();
        newer["wal_strategy"] = "group-commit".into();
        newer["ref_kind"] = "snapshot".into();
        newer["workers"] = "many".into();
        newer["allow_other"] = 1.into();
        newer["fuse_options"] = serde_json::json!(["ro", 7]);
        newer["a_field_of_a_newer_release"] = "/private/path-canary".into();
        let e = MountEntry::of(recorded(newer));
        assert_eq!(e.recorded, "yes");
        for (key, want) in [("wal_strategy", "unknown"), ("ref_kind", "unknown"), ("workers", "unknown"), ("allow_other", "unknown"), ("access", "read-write"), ("pools", "default"), ("branch", "given")] {
            assert_eq!(e.options[key], want, "{key}");
        }
        assert_eq!(e.options["fuse_options"], serde_json::json!(["ro", "custom"]));
        assert_eq!(e.options["zstd_level"], 3);
        assert!(!e.options.contains_key("a_field_of_a_newer_release"));
        let mut t = Text::default();
        mounts_text(&mut t, &Report { mounts: Some(vec![e]), mounts_scope: MOUNTS_SCOPE, ..Report::default() });
        assert!(t.0.contains("mount.1.wal_strategy: unknown\n") && !t.0.contains("canary"), "{}", t.0);
        // Every word of each enum reads as itself.
        for (key, w) in [("wal_strategy", "flush-on-fsync"), ("ref_kind", "temp"), ("workers_from", "set"), ("local_dir", "given"), ("pools", "off"), ("backend", "fskit"), ("branch", "host"), ("access", "read-only")] {
            assert_eq!(record_value(key, w.into()), w, "{key}");
        }
        assert_eq!(record_value("not_a_key", 1.into()), "unknown");
    }

    #[test]
    fn a_fuse_word_keeps_tokens_and_key_values_only() {
        assert_eq!(fuse_word("fsname=slicefs"), "fsname=slicefs");
        assert_eq!(fuse_word("backend=fskit"), "backend=fskit");
        assert_eq!(fuse_word("ro"), "ro");
        assert_eq!(fuse_word("fsname=/private/path"), "custom");
        assert_eq!(fuse_word("a b"), "custom");
        assert_eq!(fuse_word("a=b=c"), "custom");
        let rec = crate::ctl::MountRecord { slicefs_version: "x/y".to_owned(), fuse_options: vec!["k=/v".to_owned()], ..crate::ctl::MountRecord::sample() };
        let e = MountEntry::of(recorded(serde_json::to_value(rec).unwrap()));
        assert_eq!(e.options["slicefs_version"], "unknown", "a hostile record value is filtered at read");
        assert_eq!(e.options["fuse_options"], serde_json::json!(["custom"]));
        assert_eq!(MountEntry::of(crate::ctl::RecordRead::UnknownSchema).recorded, "unknown-schema");
    }

    #[test]
    fn an_error_maps_to_its_kind_never_its_text() {
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "/private/path-canary");
        assert_eq!(error_word(&io), "not-found");
        assert_eq!(error_word(&std::io::Error::other("x")), "other");
        let text: Box<dyn std::error::Error> = "/private/path-canary failed".into();
        assert_eq!(error_word(text.as_ref()), "other");
    }

    #[test]
    fn a_flag_name_that_is_not_a_token_is_unknown_flag() {
        assert_eq!(flag_word("future-canaryflag"), "future-canaryflag");
        assert_eq!(flag_word("a/b"), "unknown-flag");
        assert_eq!(flag_word(""), "unknown-flag");
        assert_eq!(round2(10.296), 10.3);
        assert_eq!(round2(0.0), 0.0);
    }

    /// Review WR-07: [`HELPERS`] is the candidate list of fuser, in its
    /// order (`detect_fusermount_bin` of the vendored fuser).
    #[test]
    fn helpers_are_the_candidates_of_fuser() {
        let src = include_str!("../../../vendor/fuser/src/mnt/fuse_pure.rs");
        let consts: Vec<(String, String)> = src
            .lines()
            .filter_map(|l| {
                let rest = l.trim().strip_prefix("const ")?;
                let (name, value) = rest.split_once(": &str = ")?;
                Some((name.to_owned(), value.trim_end_matches(';').trim_matches('"').to_owned()))
            })
            .collect();
        let block = src.split_once("let candidates = [").expect("the candidate list of fuser").1.split_once("];").unwrap().0;
        let fuser: Vec<String> = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| {
                let mut l = l.trim_end_matches(',').replace(".to_string()", "").replace("format!(\"", "").replace("\")", "");
                for (name, value) in &consts {
                    l = l.replace(&format!("{{{name}}}"), value);
                    if l == *name {
                        l = value.clone();
                    }
                }
                l
            })
            .collect();
        assert_eq!(fuser, HELPERS, "the helper list of the report is the one of fuser");
        assert_eq!(HELPERS.map(helper_word), ["fusermount3", "fusermount", "mount_fusefs", "fusermount3", "fusermount", "mount_fusefs", "fusermount3", "fusermount"]);
        assert_eq!(helper_word("/x/evil-canary"), "other");
    }

    /// A fake tool `name` in `dir` with the shell text `body`. A shell child
    /// writes it, so no write handle of this process is open when a test
    /// starts the tool.
    fn fake_tool(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        let made = Command::new("/bin/sh").args(["-c", "printf '#!/bin/sh\\n%s\\n' \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"]).arg(&path).arg(body).status().unwrap();
        assert!(made.success());
        path
    }

    /// Review WR-07: the helper probe takes the first candidate that starts
    /// (a missing one is skipped), parses its version, keeps at most
    /// [`TOOL_OUTPUT`] bytes of a stream with no block of the tool, and
    /// kills a tool that passes the injected limit: the helper then shows
    /// with no version. The fake helper sleeps; the limit of the test is
    /// short.
    #[test]
    fn the_helper_probe_has_the_order_of_fuser_and_a_time_limit() {
        let clock: std::sync::Arc<dyn crate::Clock> = std::sync::Arc::new(crate::SystemClock::default());
        let tmp = tempfile::TempDir::new().unwrap();
        let missing = tmp.path().join("missing").join("fusermount3");
        let missing = missing.to_str().unwrap();
        let quick = tmp.path().join("quick");
        std::fs::create_dir(&quick).unwrap();
        let quick = fake_tool(&quick, "fusermount3", "echo 'fusermount3 version: 9.8.7'");
        let limit = std::time::Duration::from_secs(20);
        assert_eq!(find_helper(&[missing, quick.to_str().unwrap()], &clock, limit), ("fusermount3", Some("9.8.7".to_owned())));
        assert_eq!(find_helper(&[missing], &clock, limit), ("none", None));
        let hang = fake_tool(tmp.path(), "fusermount", "exec sleep 30");
        let short = std::time::Duration::from_millis(300);
        assert_eq!(run_tool(&clock, short, hang.to_str().unwrap(), &["--version"]), ToolRun::TimedOut);
        assert_eq!(find_helper(&[missing, hang.to_str().unwrap(), quick.to_str().unwrap()], &clock, short), ("fusermount", None), "the first that starts, also when it hangs");
        let loud = fake_tool(tmp.path(), "loud", "head -c 200000 /dev/zero | tr '\\000' a; echo x >&2");
        match run_tool(&clock, limit, loud.to_str().unwrap(), &[]) {
            ToolRun::Ended { ok: true, stdout, stderr } => assert_eq!((stdout.len(), stderr.as_str()), (TOOL_OUTPUT, "x\n")),
            other => panic!("{other:?}"),
        }
        let probe = HostProbe { limit: short, ..HostProbe::new(false, std::sync::Arc::clone(&clock)) };
        assert_eq!(probe.tool_token(hang.to_str().unwrap(), &[]), "unknown");
        assert_eq!(probe.tool_token(missing, &[]), "unknown");
        // A real tool gets the long limit: on a busy machine `uname` can
        // need more than the short limit of the hang case.
        let probe = HostProbe { limit, ..HostProbe::new(false, clock) };
        assert_ne!(probe.tool_token("uname", &["-s"]), "unknown");
    }

    #[test]
    fn fuser_version_is_the_vendored_one() {
        let toml = include_str!("../../../vendor/fuser/Cargo.toml");
        let line = toml.lines().find(|l| l.starts_with("version = \"")).expect("a version line");
        assert_eq!(line, format!("version = \"{FUSER_VERSION}\""));
    }
}
