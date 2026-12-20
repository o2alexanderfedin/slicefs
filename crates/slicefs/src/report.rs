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
        /// The helper that a mount would use: `fusermount3`, `fusermount`,
        /// `env` (`FUSERMOUNT_PATH` is set; its value is never read into the
        /// report) or `none`.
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

/// The FUSE helpers that fuser tries first, in its order.
const HELPERS: [&str; 2] = ["fusermount3", "fusermount"];

/// The real [`SystemProbe`]: it runs the system tools.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostProbe {
    /// `FUSERMOUNT_PATH` is set: a mount runs that helper. The probe gets
    /// only this fact, never the value.
    pub fusermount_env: bool,
}

impl HostProbe {
    /// The probe; `fusermount_env` tells that `FUSERMOUNT_PATH` is set.
    pub fn new(fusermount_env: bool) -> Self {
        HostProbe { fusermount_env }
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
        for name in HELPERS {
            if let Ok(out) = Command::new(name).arg("--version").stdin(std::process::Stdio::null()).output() {
                let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.push('\n');
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                return (name, parse_helper_version(&text));
            }
        }
        ("none", None)
    }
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
            tool_token("sw_vers", &["-productVersion"])
        } else if cfg!(target_os = "linux") {
            self.os_release().1
        } else {
            UNKNOWN.to_owned()
        }
    }

    fn os_build(&self) -> Option<String> {
        cfg!(target_os = "macos").then(|| tool_token("sw_vers", &["-buildVersion"]))
    }

    fn os_distro(&self) -> Option<String> {
        cfg!(target_os = "linux").then(|| self.os_release().0)
    }

    fn kernel_name(&self) -> String {
        tool_token("uname", &["-s"])
    }

    fn kernel_release(&self) -> String {
        tool_token("uname", &["-r"])
    }

    fn kernel_arch(&self) -> String {
        tool_token("uname", &["-m"])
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
pub fn build_report(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, build: &BuildInfo, probe: &dyn SystemProbe, env: &EnvFacts) -> Report {
    let mut r = Report::default();
    r.put("report", REPORT_FORMAT.to_string());
    r.put("slicefs.version", token(build.version));
    r.put("slicefs.commit", token(build.commit));
    r.put("slicefs.target", token(build.target));
    r.put("slicefs.profile", token(build.profile));
    r.put("slicefs.features", word_list(build.features.iter().map(|f| token(f))));
    system_lines(&mut r, probe, env);
    store_lines(app, store, &mut r);
    r.put("mounts", if crate::ctl::mount_live(app, store) { "1" } else { "0" });
    r
}

/// The lines of the OS, the kernel, FUSE and the variables.
fn system_lines(r: &mut Report, probe: &dyn SystemProbe, env: &EnvFacts) {
    r.put("os.name", probe.os_name());
    if let Some(distro) = probe.os_distro() {
        r.put("os.distro", distro);
    }
    r.put("os.version", probe.os_version());
    if let Some(build) = probe.os_build() {
        r.put("os.build", build);
    }
    r.put("kernel.name", probe.kernel_name());
    r.put("kernel.release", probe.kernel_release());
    r.put("kernel.arch", probe.kernel_arch());
    match probe.fuse() {
        FuseFacts::Linux { version, helper, helper_version, device } => {
            r.put("fuse.library", "fuser");
            r.put("fuse.version", token(&version));
            r.put("fuse.helper", helper);
            if let Some(v) = helper_version {
                r.put("fuse.helper_version", token(&v));
            }
            r.put("fuse.device", if device { "present" } else { "absent" });
        }
        FuseFacts::Macos { version, fskit } => {
            r.put("fuse.library", "fuse-t");
            r.put("fuse.version", version.as_deref().map_or_else(|| "none".to_owned(), token));
            r.put("fuse.backend", "fskit");
            r.put("fuse.fskit", if fskit { "available" } else { "not-available" });
        }
        FuseFacts::Other => {
            r.put("fuse.library", UNKNOWN);
            r.put("fuse.version", UNKNOWN);
        }
    }
    r.put("env.set", word_list(env.set.iter().map(|n| token(n))));
    r.put("env.other", env.other.to_string());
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
pub fn run_report(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, build: &BuildInfo, probe: &dyn SystemProbe, env: &EnvFacts) -> Result<(), ReportError> {
    let report = build_report(app, store, build, probe, env);
    print!("{}", render_text(&report));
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
    fn system_text(probe: &dyn SystemProbe, env: &EnvFacts) -> String {
        let mut r = Report::default();
        system_lines(&mut r, probe, env);
        render_text(&r)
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
        assert_eq!(parse_helper_version("fusermount3 version: /home/x"), None);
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
        let text = system_text(&linux("none", None), &EnvFacts::default());
        assert!(text.contains("fuse.library: fuser\n"), "{text}");
        assert!(text.contains("fuse.helper: none\n"), "{text}");
        assert!(!text.contains("fuse.helper_version"), "{text}");
        assert!(text.contains("fuse.device: present\n"), "{text}");
        assert!(text.contains("os.distro: debian\n"), "{text}");
        assert!(!text.contains("os.build"), "{text}");
    }

    #[test]
    fn fusermount_path_renders_env() {
        let text = system_text(&linux("env", None), &EnvFacts::default());
        assert!(text.contains("fuse.helper: env\n"), "{text}");
        let text = system_text(&linux("fusermount3", Some("3.14.0")), &EnvFacts::default());
        assert!(text.contains("fuse.helper: fusermount3\nfuse.helper_version: 3.14.0\n"), "{text}");
    }

    #[test]
    fn macos_renders_fuse_t_and_fskit() {
        let probe = FakeProbe { fuse: FuseFacts::Macos { version: Some("1.2.0".to_owned()), fskit: false } };
        let text = system_text(&probe, &EnvFacts::default());
        assert!(text.contains("fuse.library: fuse-t\nfuse.version: 1.2.0\nfuse.backend: fskit\nfuse.fskit: not-available\n"), "{text}");
    }

    #[test]
    fn env_names_gives_names_and_a_count_never_a_value() {
        let vars = ["SLICEFS_MOUNT_WORKERS", "SLICEFS_FUSE_TRACE", "SLICEFS_SECRET_PROJECT", "HOME"].map(std::ffi::OsString::from);
        let env = env_names(&["SLICEFS_MOUNT_WORKERS", "SLICEFS_FUSE_TRACE", "FUSERMOUNT_PATH"], vars.into_iter());
        assert_eq!(env.set, ["SLICEFS_FUSE_TRACE", "SLICEFS_MOUNT_WORKERS"]);
        assert_eq!(env.other, 1);
        let text = system_text(&linux("none", None), &env);
        assert!(text.contains("env.set: SLICEFS_FUSE_TRACE,SLICEFS_MOUNT_WORKERS\nenv.other: 1\n"), "{text}");
        assert!(!text.contains("SECRET") && !text.contains("HOME"), "{text}");
    }

    #[test]
    fn fuser_version_is_the_vendored_one() {
        let toml = include_str!("../../../vendor/fuser/Cargo.toml");
        let line = toml.lines().find(|l| l.starts_with("version = \"")).expect("a version line");
        assert_eq!(line, format!("version = \"{FUSER_VERSION}\""));
    }
}
