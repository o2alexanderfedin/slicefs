//! The configuration of the CLI from its three sources: the flags, the
//! variables `SLICEFS_*` and a TOML file (`--config FILE`).
//!
//! The precedence is flag > variable > file > default (ADR 0002, "The
//! configuration keys"). [`KEYS`] is the one table of the keys. A key is a
//! default of its flag: its value goes through the parse function of the flag.
//! A flag wins only when the user gave it
//! (`ArgMatches::value_source == CommandLine`): a value that clap set from
//! `default_value_t` does not override the file.
//!
//! The store format options (`--hash`, `--chunk-profile`, `--boundary-salt`),
//! the options of one run and the lease times are not keys.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use clap::ArgMatches;
use clap::parser::ValueSource;
use slicefs::{Config, ConfigBuilder};
use crate::cli::{Cli, parse_pools, parse_secs, parse_secs_nonzero, parse_stall_limit, parse_step_fallback, parse_wal_strategy, parse_workers};
use crate::content::{parse_compression, parse_dirty_bytes, parse_meta_cache_bytes};

/// One configuration key.
pub struct Key {
    /// The name in the file, for example `mount.commit_interval`.
    pub name: &'static str,
    /// The variable: `SLICEFS_` and the name in upper case, `_` for `.`.
    pub env: &'static str,
    /// The subcommand that has the flag (`None`: a global option).
    pub sub: Option<&'static str>,
    /// The clap id of the flag ([`NO_FLAG`]: the key has no flag).
    pub arg: &'static str,
    /// Parses the value with the parse function of the flag and sets the key.
    pub set: fn(&mut ConfigBuilder, &OsStr) -> Result<(), String>,
}

/// The `arg` of a key with no flag (only the file and the variable).
pub const NO_FLAG: &str = "";

/// The value as text (all keys but the paths need text).
fn text(v: &OsStr) -> Result<&str, String> {
    v.to_str().ok_or_else(|| "the value is not UTF-8 text".to_string())
}

/// `true` or `false`.
fn parse_bool(s: &str) -> Result<bool, String> {
    match s {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("invalid value {s:?}; use true or false")),
    }
}

/// The value of the key `run_dir`: an absolute path (WR-04 of the Phase 61
/// review, [`slicefs::config::check_run_dir`]).
fn absolute_run_dir(v: &OsStr) -> Result<PathBuf, String> {
    let dir = PathBuf::from(v);
    slicefs::config::check_run_dir(&dir).map(|()| dir)
}

/// Sets the parsed value `v` with the setter `f` of the builder.
fn put<T>(b: &mut ConfigBuilder, v: Result<T, String>, f: fn(ConfigBuilder, T) -> ConfigBuilder) -> Result<(), String> {
    let v = v?;
    *b = f(std::mem::take(b), v);
    Ok(())
}

/// All the keys (ADR 0002). The order is the order of the user page.
pub static KEYS: &[Key] = &[
    Key { name: "branch", env: "SLICEFS_BRANCH", sub: None, arg: "branch", set: |b, v| put(b, text(v).map(str::to_owned), ConfigBuilder::branch) },
    Key { name: "local_dir", env: "SLICEFS_LOCAL_DIR", sub: None, arg: "local_dir", set: |b, v| put(b, Ok(PathBuf::from(v)), ConfigBuilder::local_dir) },
    Key { name: "machine_id_file", env: "SLICEFS_MACHINE_ID_FILE", sub: None, arg: "machine_id_file", set: |b, v| put(b, Ok(PathBuf::from(v)), ConfigBuilder::machine_id_file) },
    Key { name: "run_dir", env: "SLICEFS_RUN_DIR", sub: None, arg: NO_FLAG, set: |b, v| put(b, absolute_run_dir(v), ConfigBuilder::run_dir) },
    Key { name: "pools", env: "SLICEFS_POOLS", sub: None, arg: "pools", set: |b, v| put(b, text(v).and_then(parse_pools), ConfigBuilder::pools) },
    Key { name: "s3.endpoint", env: "SLICEFS_S3_ENDPOINT", sub: None, arg: "s3_endpoint", set: |b, v| put(b, text(v).map(str::to_owned), ConfigBuilder::s3_endpoint) },
    Key { name: "s3.region", env: "SLICEFS_S3_REGION", sub: None, arg: "s3_region", set: |b, v| put(b, text(v).map(str::to_owned), ConfigBuilder::s3_region) },
    Key { name: "s3.path_style", env: "SLICEFS_S3_PATH_STYLE", sub: None, arg: "s3_path_style", set: |b, v| put(b, text(v).and_then(parse_bool), ConfigBuilder::s3_path_style) },
    Key { name: "s3.allow_http", env: "SLICEFS_S3_ALLOW_HTTP", sub: None, arg: "s3_allow_http", set: |b, v| put(b, text(v).and_then(parse_bool), ConfigBuilder::s3_allow_http) },
    Key { name: "s3.ca_file", env: "SLICEFS_S3_CA_FILE", sub: None, arg: "s3_ca_file", set: |b, v| put(b, Ok(PathBuf::from(v)), ConfigBuilder::s3_ca_file) },
    Key { name: "mount.noatime", env: "SLICEFS_MOUNT_NOATIME", sub: Some("mount"), arg: "noatime", set: |b, v| put(b, text(v).and_then(parse_bool), ConfigBuilder::mount_noatime) },
    Key { name: "mount.allow_other", env: "SLICEFS_MOUNT_ALLOW_OTHER", sub: Some("mount"), arg: "allow_other", set: |b, v| put(b, text(v).and_then(parse_bool), ConfigBuilder::mount_allow_other) },
    Key { name: "mount.wal_strategy", env: "SLICEFS_MOUNT_WAL_STRATEGY", sub: Some("mount"), arg: "wal_strategy", set: |b, v| put(b, text(v).and_then(parse_wal_strategy), ConfigBuilder::mount_wal_strategy) },
    Key { name: "mount.backend", env: "SLICEFS_MOUNT_BACKEND", sub: Some("mount"), arg: "backend", set: |b, v| put(b, text(v).map(str::to_owned), ConfigBuilder::mount_backend) },
    Key { name: "mount.commit_interval", env: "SLICEFS_MOUNT_COMMIT_INTERVAL", sub: Some("mount"), arg: "commit_interval", set: |b, v| put(b, text(v).and_then(parse_secs), ConfigBuilder::mount_commit_interval) },
    Key { name: "mount.gc_interval", env: "SLICEFS_MOUNT_GC_INTERVAL", sub: Some("mount"), arg: "gc_interval", set: |b, v| put(b, text(v).and_then(parse_secs), ConfigBuilder::mount_gc_interval) },
    Key { name: "mount.compression", env: "SLICEFS_MOUNT_COMPRESSION", sub: Some("mount"), arg: "compression", set: |b, v| put(b, text(v).and_then(parse_compression), ConfigBuilder::mount_compression) },
    Key { name: "mount.dirty_budget", env: "SLICEFS_MOUNT_DIRTY_BUDGET", sub: Some("mount"), arg: "dirty_budget", set: |b, v| put(b, text(v).and_then(parse_dirty_bytes), ConfigBuilder::mount_dirty_budget) },
    Key { name: "mount.dirty_limit", env: "SLICEFS_MOUNT_DIRTY_LIMIT", sub: Some("mount"), arg: "dirty_limit", set: |b, v| put(b, text(v).and_then(parse_dirty_bytes), ConfigBuilder::mount_dirty_limit) },
    Key { name: "mount.dirty_idle", env: "SLICEFS_MOUNT_DIRTY_IDLE", sub: Some("mount"), arg: "dirty_idle", set: |b, v| put(b, text(v).and_then(parse_secs_nonzero), ConfigBuilder::mount_dirty_idle) },
    Key { name: "mount.dirty_expire", env: "SLICEFS_MOUNT_DIRTY_EXPIRE", sub: Some("mount"), arg: "dirty_expire", set: |b, v| put(b, text(v).and_then(parse_secs_nonzero), ConfigBuilder::mount_dirty_expire) },
    Key { name: "mount.meta_cache_size", env: "SLICEFS_MOUNT_META_CACHE_SIZE", sub: Some("mount"), arg: "meta_cache_size", set: |b, v| put(b, text(v).and_then(parse_meta_cache_bytes), ConfigBuilder::mount_meta_cache_size) },
    Key { name: "mount.workers", env: "SLICEFS_MOUNT_WORKERS", sub: Some("mount"), arg: "workers", set: |b, v| put(b, text(v).and_then(parse_workers), ConfigBuilder::mount_workers) },
    Key { name: "mount.follow_interval", env: "SLICEFS_MOUNT_FOLLOW_INTERVAL", sub: Some("mount"), arg: "follow_interval", set: |b, v| put(b, text(v).and_then(parse_secs), ConfigBuilder::mount_follow_interval) },
    Key { name: "mount.unmount_limit", env: "SLICEFS_MOUNT_UNMOUNT_LIMIT", sub: Some("mount"), arg: NO_FLAG, set: |b, v| put(b, text(v).and_then(parse_secs_nonzero), ConfigBuilder::mount_unmount_limit) },
    Key { name: "mount.stall_limit", env: "SLICEFS_MOUNT_STALL_LIMIT", sub: Some("mount"), arg: "stall_limit", set: |b, v| put(b, text(v).and_then(parse_stall_limit), ConfigBuilder::mount_stall_limit) },
    Key { name: "write.step_fallback", env: "SLICEFS_WRITE_STEP_FALLBACK", sub: Some("mount"), arg: "step_fallback", set: |b, v| put(b, text(v).and_then(parse_step_fallback), ConfigBuilder::write_step_fallback) },
    Key { name: "gc.grace", env: "SLICEFS_GC_GRACE", sub: Some("gc"), arg: "grace", set: |b, v| put(b, text(v).and_then(parse_secs), ConfigBuilder::gc_grace) },
    Key { name: "gc.name_grace", env: "SLICEFS_GC_NAME_GRACE", sub: Some("gc"), arg: "name_grace", set: |b, v| put(b, text(v).and_then(parse_secs), ConfigBuilder::gc_name_grace) },
];

/// The variables that SliceFS reads: the variable of each key of [`KEYS`],
/// `SLICEFS_FUSE_TRACE` (the FUSE trace of a mount) and `FUSERMOUNT_PATH`
/// (the FUSE helper of a Linux mount). `slicefs report` prints the names of
/// the ones that are set, never a value.
pub fn env_names() -> Vec<&'static str> {
    KEYS.iter().map(|k| k.env).chain(["SLICEFS_FUSE_TRACE", "FUSERMOUNT_PATH"]).collect()
}

/// The key of `name`.
fn find(name: &str) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.name == name)
}

/// The one `Config` of a run: the defaults, then the file of `--config`, then
/// the variables of [`KEYS`] in `env`, then the flags that the user gave. An
/// error names the file and the key, the variable, or the flag, and gives the
/// reason; it never repeats an S3 endpoint with user info. A variable with an
/// empty value is no value. Other `SLICEFS_*` variables are not read.
pub fn load(matches: &ArgMatches, cli: &Cli, env: impl IntoIterator<Item = (OsString, OsString)>) -> Result<Config, String> {
    load_with(matches, cli, env, false).map(|(config, _)| config)
}

/// The state of the config of `slicefs report`: a fixed word, never a value
/// or a path. The order is the order of badness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConfigStatus {
    /// Each source loaded.
    Ok,
    /// A key of the file or a variable has a bad value, or the file has an
    /// unknown key: the report runs without it. (A flag with a bad value is
    /// a usage error of clap before the load.)
    Invalid,
    /// The file of `--config` cannot be read or is not TOML: the report runs
    /// without the file.
    Unreadable,
}

impl ConfigStatus {
    /// The word of `config.status`.
    pub fn word(self) -> &'static str {
        match self {
            ConfigStatus::Ok => "ok",
            ConfigStatus::Invalid => "invalid",
            ConfigStatus::Unreadable => "unreadable",
        }
    }
}

/// The `Config` of `slicefs report` (review WR-01): [`load`], but a source
/// that fails is left out, not an error, so a bad variable or a broken
/// `--config` file still gives a report. The status tells that a source was
/// left out; the text of the error (which names the value or the file) is
/// dropped. The keys that load keep their values, so a valid `--branch` or
/// `--local-dir` still applies.
pub fn load_report(matches: &ArgMatches, cli: &Cli, env: impl IntoIterator<Item = (OsString, OsString)>) -> (Config, ConfigStatus) {
    // The lenient load gives no error; the default is a guard only.
    load_with(matches, cli, env, true).unwrap_or((Config::default(), ConfigStatus::Invalid))
}

/// Sets `key` to `value`. A lenient load also checks the whole config with
/// the new value, and keeps the builder as it was when the check fails.
fn set_key(b: &mut ConfigBuilder, key: &Key, value: &OsStr, lenient: bool) -> Result<(), String> {
    if !lenient {
        return (key.set)(b, value);
    }
    let mut next = b.clone();
    (key.set)(&mut next, value)?;
    next.clone().build().map_err(|e| e.to_string())?;
    *b = next;
    Ok(())
}

/// [`load`] (`lenient` false: the first failure is the error) or
/// [`load_report`] (`lenient`: a failure leaves its source out and sets the
/// status).
fn load_with(matches: &ArgMatches, cli: &Cli, env: impl IntoIterator<Item = (OsString, OsString)>, lenient: bool) -> Result<(Config, ConfigStatus), String> {
    let mut b = Config::builder();
    let mut status = ConfigStatus::Ok;
    let mut fault = |kind: ConfigStatus, why: String| -> Result<(), String> {
        if lenient {
            status = status.max(kind);
            Ok(())
        } else {
            Err(why)
        }
    };
    if let Some(path) = &cli.config {
        let in_file = |why: String| format!("the config file {}: {why}", path.display());
        match read_file(path) {
            Err(why) => fault(ConfigStatus::Unreadable, why)?,
            Ok(entries) => {
                for (name, value) in entries {
                    let Some(key) = find(&name) else {
                        fault(ConfigStatus::Invalid, in_file(format!("unknown key {name}")))?;
                        continue;
                    };
                    if let Err(why) = set_key(&mut b, key, OsStr::new(&value), lenient) {
                        fault(ConfigStatus::Invalid, in_file(format!("the key {name}: {why}")))?;
                    }
                }
            }
        }
    }
    let vars: HashMap<OsString, OsString> = env.into_iter().filter(|(name, _)| KEYS.iter().any(|k| name == k.env) || RUN_DIR_BASES.contains(&name.to_str().unwrap_or(""))).collect();
    for key in KEYS {
        if let Some(value) = vars.get(OsStr::new(key.env)).filter(|v| !v.is_empty())
            && let Err(why) = set_key(&mut b, key, value, lenient)
        {
            fault(ConfigStatus::Invalid, format!("the variable {}: {why}", key.env))?;
        }
    }
    for key in KEYS.iter().filter(|k| k.arg != NO_FLAG) {
        let level = match key.sub {
            None => Some(matches),
            Some(sub) => matches.subcommand_matches(sub),
        };
        let Some(m) = level else { continue };
        if m.value_source(key.arg) != Some(ValueSource::CommandLine) {
            continue;
        }
        if let Some(value) = m.get_raw(key.arg).and_then(|mut values| values.next())
            && let Err(why) = set_key(&mut b, key, value, lenient)
        {
            fault(ConfigStatus::Invalid, format!("the option of the key {}: {why}", key.name))?;
        }
    }
    let mut config = match b.build() {
        Ok(c) => c,
        Err(e) => {
            fault(ConfigStatus::Invalid, e.to_string())?;
            Config::default()
        }
    };
    if config.host.run_dir.is_none() {
        config.host.run_dir = default_run_dir(&vars);
    }
    Ok((config, status))
}

/// The variables of the default of `run_dir`.
const RUN_DIR_BASES: [&str; 2] = ["XDG_STATE_HOME", "HOME"];

/// The default of the key `run_dir` (R8 of Phase 61): `$XDG_STATE_HOME/slicefs`,
/// else `$HOME/.local/state/slicefs`; `None` with neither (a variable with an
/// empty value is no value), so `ctl/` of a store at a URL stays in its
/// journal folder in `--local-dir`. The state folder of the user, not a temp
/// folder: the system cleans no file there by age, so the lock files of a long
/// mount stay. A relative value of a variable is no value (WR-04 of the Phase
/// 61 review; the XDG rule for XDG_STATE_HOME): the run folder must not
/// depend on the current folder.
fn default_run_dir(vars: &HashMap<OsString, OsString>) -> Option<PathBuf> {
    let var = |name: &str| vars.get(OsStr::new(name)).filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute());
    var("XDG_STATE_HOME").map(|state| state.join("slicefs")).or_else(|| var("HOME").map(|home| home.join(".local/state/slicefs")))
}

/// The keys and values of the TOML file `path`, each value as text. A table
/// adds its name and a dot to the keys in it. An error does not repeat a line
/// of the file (a line can hold an S3 endpoint with user info).
fn read_file(path: &Path) -> Result<Vec<(String, String)>, String> {
    let in_file = |why: String| format!("the config file {}: {why}", path.display());
    let text = std::fs::read_to_string(path).map_err(|e| in_file(e.to_string()))?;
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
        let at = e.span().map(|span| {
            let before = &text[..span.start.min(text.len())];
            let line = before.matches('\n').count() + 1;
            let column = before.len() - before.rfind('\n').map_or(0, |i| i + 1) + 1;
            format!("line {line}, column {column}: ")
        });
        in_file(format!("{}{}", at.unwrap_or_default(), e.message().trim_end()))
    })?;
    let mut out = Vec::new();
    flatten("", &table, &mut out).map_err(in_file)?;
    Ok(out)
}

/// The keys of `table` below `prefix`, with their values as text.
fn flatten(prefix: &str, table: &toml::Table, out: &mut Vec<(String, String)>) -> Result<(), String> {
    for (k, v) in table {
        let name = format!("{prefix}{k}");
        let value = match v {
            toml::Value::String(s) => s.clone(),
            toml::Value::Integer(i) => i.to_string(),
            toml::Value::Boolean(b) => b.to_string(),
            toml::Value::Table(t) => {
                flatten(&format!("{name}."), t, out)?;
                continue;
            }
            _ => return Err(format!("the key {name}: use a string, a whole number, true or false")),
        };
        out.push((name, value));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, FromArgMatches};
    use tempfile::TempDir;

    /// The `Config` of `slicefs ARGS` with the variables `env`.
    fn run(args: &[&str], env: &[(&str, &str)]) -> Result<Config, String> {
        run_os(args, env.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect())
    }

    fn run_os(args: &[&str], env: Vec<(OsString, OsString)>) -> Result<Config, String> {
        let argv: Vec<&str> = std::iter::once("slicefs").chain(args.iter().copied()).collect();
        let matches = Cli::command().try_get_matches_from(argv).map_err(|e| e.to_string())?;
        let cli = Cli::from_arg_matches(&matches).map_err(|e| e.to_string())?;
        load(&matches, &cli, env)
    }

    /// A config file with `text`, and its path.
    fn file(text: &str) -> (TempDir, String) {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("f.toml");
        std::fs::write(&path, text).unwrap();
        let path = path.to_str().unwrap().to_string();
        (dir, path)
    }

    fn mount<'a>(config: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
        let mut args = vec!["--config", config, "mount", "/mnt", "--store", "/s"];
        args.extend_from_slice(extra);
        args
    }

    const INTERVAL: &str = "[mount]\ncommit_interval = 10\n";

    #[test]
    fn the_file_sets_a_key() {
        let (_d, f) = file(INTERVAL);
        assert_eq!(run(&mount(&f, &[]), &[]).unwrap().mount.commit_interval, Some(10));
    }

    #[test]
    fn a_variable_overrides_the_file() {
        let (_d, f) = file(INTERVAL);
        let c = run(&mount(&f, &[]), &[("SLICEFS_MOUNT_COMMIT_INTERVAL", "20")]).unwrap();
        assert_eq!(c.mount.commit_interval, Some(20));
    }

    #[test]
    fn a_flag_overrides_the_variable_and_the_file() {
        let (_d, f) = file(INTERVAL);
        let c = run(&mount(&f, &["--commit-interval", "40"]), &[("SLICEFS_MOUNT_COMMIT_INTERVAL", "20")]).unwrap();
        assert_eq!(c.mount.commit_interval, Some(40));
    }

    /// clap fills `default_value_t` (30, 5, 24 h), but that is no flag.
    #[test]
    fn a_default_of_clap_does_not_override_the_file() {
        let (_d, f) = file("[mount]\ncommit_interval = 10\ndirty_idle = 7\nnoatime = false\n[gc]\nname_grace = 60\n");
        let c = run(&mount(&f, &[]), &[]).unwrap();
        assert_eq!((c.mount.commit_interval, c.mount.dirty_idle, c.mount.noatime), (Some(10), Some(7), Some(false)));
        let c = run(&["--config", &f, "gc", "/s"], &[]).unwrap();
        assert_eq!(c.gc.name_grace, Some(60));
    }

    /// The key `pools`: `true` or `false` from the file, the variable and
    /// the flag; another value is an error that names the key.
    #[test]
    fn the_key_pools_takes_true_and_false() {
        let (_d, f) = file("pools = false\n");
        assert_eq!(run(&["--config", &f, "stats", "/s"], &[]).unwrap().host.pools, Some(false));
        assert_eq!(run(&["--config", &f, "stats", "/s"], &[("SLICEFS_POOLS", "true")]).unwrap().host.pools, Some(true));
        assert_eq!(run(&["stats", "/s", "--pools", "false"], &[("SLICEFS_POOLS", "true")]).unwrap().host.pools, Some(false));
        assert_eq!(run(&["stats", "/s"], &[]).unwrap().host.pools, None);
        let e = run(&["stats", "/s"], &[("SLICEFS_POOLS", "yes")]).unwrap_err();
        assert!(e.contains("SLICEFS_POOLS") && e.contains("true or false"), "{e}");
    }

    /// A global flag after the subcommand is a flag too.
    #[test]
    fn a_global_flag_after_the_subcommand_wins() {
        let (_d, f) = file("branch = \"a\"\n");
        assert_eq!(run(&["--config", &f, "stats", "/s"], &[]).unwrap().host.branch.as_deref(), Some("a"));
        assert_eq!(run(&["--config", &f, "stats", "/s"], &[("SLICEFS_BRANCH", "e")]).unwrap().host.branch.as_deref(), Some("e"));
        let c = run(&["--config", &f, "stats", "/s", "--branch", "b"], &[("SLICEFS_BRANCH", "e")]).unwrap();
        assert_eq!(c.host.branch.as_deref(), Some("b"));
        let c = run(&["--s3-path-style", "--config", &f, "stats", "/s"], &[("SLICEFS_S3_PATH_STYLE", "false")]).unwrap();
        assert!(c.s3.path_style);
    }

    #[test]
    fn an_unknown_key_is_an_error_that_names_it() {
        let (_d, f) = file("[mount]\ncomit_interval = 10\n");
        let e = run(&mount(&f, &[]), &[]).unwrap_err();
        assert!(e.contains("mount.comit_interval") && e.contains("unknown key"), "{e}");
        let (_d, f) = file("[foo]\nbar = 1\n");
        let e = run(&["--config", &f, "stats", "/s"], &[]).unwrap_err();
        assert!(e.contains("foo.bar"), "{e}");
    }

    #[test]
    fn a_bad_value_in_the_file_names_the_key() {
        let (_d, f) = file("[mount]\ndirty_budget = \"x\"\n");
        let e = run(&["--config", &f, "stats", "/s"], &[]).unwrap_err();
        assert!(e.contains("mount.dirty_budget") && e.contains("invalid size"), "{e}");
        let (_d, f) = file("[mount]\ncommit_interval = 1.5\n");
        let e = run(&["--config", &f, "stats", "/s"], &[]).unwrap_err();
        assert!(e.contains("mount.commit_interval"), "{e}");
    }

    #[test]
    fn a_bad_value_in_a_variable_names_the_variable() {
        let e = run(&["stats", "/s"], &[("SLICEFS_S3_PATH_STYLE", "maybe")]).unwrap_err();
        assert!(e.contains("SLICEFS_S3_PATH_STYLE") && e.contains("true or false"), "{e}");
    }

    #[test]
    fn an_endpoint_with_user_info_in_the_file_is_refused_without_the_url() {
        let (_d, f) = file("[s3]\nendpoint = \"http://uname-x:pw-y@127.0.0.1:9000\"\n");
        let e = run(&["--config", &f, "stats", "/s"], &[]).unwrap_err();
        assert!(e.contains("s3.endpoint") && e.contains("user name"), "{e}");
        assert!(!e.contains("uname-x") && !e.contains("pw-y") && !e.contains('@'), "{e}");
    }

    /// A syntax error gives the line, not the text of the line.
    #[test]
    fn a_syntax_error_does_not_repeat_the_line() {
        let (_d, f) = file("[s3]\nendpoint = \"http://uname-x:pw-y@h\n");
        let e = run(&["--config", &f, "stats", "/s"], &[]).unwrap_err();
        assert!(e.contains(&f) && e.contains("line 2"), "{e}");
        assert!(!e.contains("uname-x") && !e.contains("pw-y"), "{e}");
    }

    #[test]
    fn a_missing_file_is_an_error_that_names_it() {
        let dir = TempDir::new().unwrap();
        let f = dir.path().join("missing.toml");
        let e = run(&["--config", f.to_str().unwrap(), "stats", "/s"], &[]).unwrap_err();
        assert!(e.contains("missing.toml"), "{e}");
    }

    /// The lenient load of `slicefs report` (review WR-01).
    fn report_load(args: &[&str], env: &[(&str, &str)]) -> (Config, ConfigStatus) {
        let argv: Vec<&str> = std::iter::once("slicefs").chain(args.iter().copied()).collect();
        let matches = Cli::command().try_get_matches_from(argv).unwrap();
        let cli = Cli::from_arg_matches(&matches).unwrap();
        load_report(&matches, &cli, env.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect::<Vec<_>>())
    }

    /// Review WR-01: a bad variable, a bad key of the file, a file that is not
    /// TOML and a missing file leave their source out and give a fixed word;
    /// the keys that load keep their values; the strict load still fails.
    #[test]
    fn the_report_load_leaves_a_bad_source_out_and_keeps_the_rest() {
        let ok = report_load(&["report", "/s", "--branch", "b1"], &[]);
        assert_eq!((ok.0.host.branch.as_deref(), ok.1), (Some("b1"), ConfigStatus::Ok));
        let bad_var = [("SLICEFS_POOLS", "envvalue-canary"), ("SLICEFS_MOUNT_WORKERS", "4")];
        let (c, s) = report_load(&["report", "/s", "--branch", "b1", "--local-dir", "/l"], &bad_var);
        assert_eq!(s, ConfigStatus::Invalid);
        assert_eq!(c.host.branch.as_deref(), Some("b1"), "a flag that loads stays");
        assert_eq!(c.host.local_dir, Some(PathBuf::from("/l")));
        assert_eq!(c.mount.workers, Some(4), "a variable that loads stays");
        assert_eq!(c.host.pools, None, "the bad variable is left out");
        assert!(run(&["report", "/s"], &bad_var).is_err(), "the strict load of the other commands still fails");
        let (_d, f) = file("branch = \"fb\"\nnot_a_key = 1\ns3.endpoint = \"http://u:p@h\"\n");
        let (c, s) = report_load(&["--config", &f, "report", "/s"], &[]);
        assert_eq!((c.host.branch.as_deref(), c.s3.endpoint.as_deref(), s), (Some("fb"), None, ConfigStatus::Invalid));
        let (_d, f) = file("pools = [\n");
        let (c, s) = report_load(&["--config", &f, "report", "/s", "--branch", "b2"], &[]);
        assert_eq!((c.host.branch.as_deref(), s), (Some("b2"), ConfigStatus::Unreadable));
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("missing.toml");
        let (_, s) = report_load(&["--config", missing.to_str().unwrap(), "report", "/s"], &[("SLICEFS_POOLS", "x")]);
        assert_eq!(s, ConfigStatus::Unreadable, "the worst fault wins");
        assert_eq!([ConfigStatus::Ok, ConfigStatus::Invalid, ConfigStatus::Unreadable].map(ConfigStatus::word), ["ok", "invalid", "unreadable"]);
    }

    #[test]
    fn other_variables_are_not_read() {
        let env = [("SLICEFS_FUSE_TRACE", "1"), ("SLICEFS_NO_SUCH_KEY", "garbage"), ("SLICEFS_TEST_HOOK", "x"), ("HOME", "/h")];
        // HOME gives only the default of `run_dir` (R8).
        let mut want = Config::default();
        want.host.run_dir = Some(PathBuf::from("/h/.local/state/slicefs"));
        assert_eq!(run(&["stats", "/s"], &env), Ok(want));
        assert_eq!(run(&mount("/dev/null", &[]), &env).map(|c| c.mount), Ok(Default::default()));
    }

    /// An empty variable is no value (as `SLICEFS_MACHINE_ID_FILE` was before).
    #[test]
    fn an_empty_variable_is_no_value() {
        let (_d, f) = file("machine_id_file = \"/etc/f\"\n");
        let c = run(&["--config", &f, "stats", "/s"], &[("SLICEFS_MACHINE_ID_FILE", ""), ("SLICEFS_S3_PATH_STYLE", "")]).unwrap();
        assert_eq!(c.host.machine_id_file, Some(PathBuf::from("/etc/f")));
        let c = run(&["stats", "/s"], &[("SLICEFS_MACHINE_ID_FILE", "/var/f")]).unwrap();
        assert_eq!(c.host.machine_id_file, Some(PathBuf::from("/var/f")));
        let c = run(&["--machine-id-file", "/opt/f", "stats", "/s"], &[("SLICEFS_MACHINE_ID_FILE", "/var/f")]).unwrap();
        assert_eq!(c.host.machine_id_file, Some(PathBuf::from("/opt/f")), "the option wins over the variable");
    }

    #[test]
    fn a_variable_that_is_not_text_is_an_error_only_for_a_key() {
        use std::os::unix::ffi::OsStringExt;
        let bad = || OsString::from_vec(vec![0xff, 0xfe]);
        let e = run_os(&["stats", "/s"], vec![(OsString::from("SLICEFS_BRANCH"), bad())]).unwrap_err();
        assert!(e.contains("SLICEFS_BRANCH") && e.contains("UTF-8"), "{e}");
        assert!(run_os(&["stats", "/s"], vec![(OsString::from("SLICEFS_OTHER"), bad()), (bad(), bad())]).is_ok());
        // A path key takes any bytes.
        let c = run_os(&["stats", "/s"], vec![(OsString::from("SLICEFS_LOCAL_DIR"), bad())]).unwrap();
        assert_eq!(c.host.local_dir, Some(PathBuf::from(bad())));
    }

    #[test]
    fn the_file_sets_each_kind_of_value() {
        let (_d, f) = file(concat!(
            "branch = \"build-07\"\nlocal_dir = \"/var/lib/slicefs\"\n",
            "[s3]\nendpoint = \"http://127.0.0.1:7070\"\npath_style = true\n",
            "[mount]\ncompression = \"zstd:6\"\ndirty_budget = \"128M\"\nworkers = 4\nwal_strategy = \"no-wal\"\n",
        ));
        let c = run(&["--config", &f, "stats", "/s"], &[]).unwrap();
        assert_eq!(c.host.branch.as_deref(), Some("build-07"));
        assert_eq!(c.host.local_dir, Some(PathBuf::from("/var/lib/slicefs")));
        assert_eq!((c.s3.endpoint.as_deref(), c.s3.path_style), (Some("http://127.0.0.1:7070"), true));
        assert_eq!((c.mount.compression, c.mount.dirty_budget, c.mount.workers), (Some(6), Some(128 << 20), Some(4)));
        assert_eq!(c.mount.wal_strategy.as_deref(), Some("no-wal"));
    }

    /// The key table: each variable name follows from the key name, each flag
    /// is an argument of clap at its level (or the key has no flag), and
    /// there are 29 keys.
    #[test]
    fn the_key_table_matches_the_names_and_the_flags() {
        let cmd = Cli::command();
        assert_eq!(KEYS.len(), 29);
        for (i, key) in KEYS.iter().enumerate() {
            assert_eq!(key.env, format!("SLICEFS_{}", key.name.to_uppercase().replace('.', "_")));
            assert!(KEYS[..i].iter().all(|k| k.name != key.name), "{} twice", key.name);
            let level = match key.sub {
                None => &cmd,
                Some(sub) => cmd.find_subcommand(sub).unwrap_or_else(|| panic!("no subcommand {sub}")),
            };
            assert!(key.arg == NO_FLAG || level.get_arguments().any(|a| a.get_id() == key.arg), "{}: no flag {}", key.name, key.arg);
        }
    }

    /// R8: the run folder is the key `run_dir` (file or variable), else
    /// `$XDG_STATE_HOME/slicefs`, else `$HOME/.local/state/slicefs`, else
    /// none; an empty variable is no value; other variables are not read.
    #[test]
    fn the_run_folder_has_a_key_and_a_default() {
        let env = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect::<Vec<_>>();
        let run_dir = |args: &[&str], pairs: &[(&str, &str)]| run_os(args, env(pairs)).unwrap().host.run_dir;
        let stats = ["stats", "/s"];
        assert_eq!(run_dir(&stats, &[]), None);
        assert_eq!(run_dir(&stats, &[("HOME", "/h")]), Some(PathBuf::from("/h/.local/state/slicefs")));
        assert_eq!(run_dir(&stats, &[("HOME", "/h"), ("XDG_STATE_HOME", "/x")]), Some(PathBuf::from("/x/slicefs")));
        assert_eq!(run_dir(&stats, &[("HOME", "/h"), ("XDG_STATE_HOME", "")]), Some(PathBuf::from("/h/.local/state/slicefs")));
        assert_eq!(run_dir(&stats, &[("HOME", ""), ("XDG_STATE_HOME", "")]), None);
        assert_eq!(run_dir(&stats, &[("HOME", "/h"), ("SLICEFS_RUN_DIR", "/r")]), Some(PathBuf::from("/r")));
        let (_d, f) = file("run_dir = \"/f\"\n");
        assert_eq!(run_dir(&["--config", &f, "stats", "/s"], &[("HOME", "/h")]), Some(PathBuf::from("/f")));
        assert_eq!(run_dir(&["--config", &f, "stats", "/s"], &[("SLICEFS_RUN_DIR", "/r")]), Some(PathBuf::from("/r")));
        assert!(env_names().contains(&"SLICEFS_RUN_DIR"));
        assert!(!env_names().contains(&"HOME"), "the report names no other variable");
        // WR-04 of the Phase 61 review: a relative run folder would put
        // `ctl/` in another place for each current folder. The XDG rule: a
        // relative XDG_STATE_HOME is ignored (and a relative HOME too); a
        // relative key `run_dir` is an error that names its source and key.
        assert_eq!(run_dir(&stats, &[("HOME", "/h"), ("XDG_STATE_HOME", "state")]), Some(PathBuf::from("/h/.local/state/slicefs")));
        assert_eq!(run_dir(&stats, &[("HOME", "h"), ("XDG_STATE_HOME", "./x")]), None);
        let e = run_os(&stats, env(&[("HOME", "/h"), ("SLICEFS_RUN_DIR", ".run")])).unwrap_err();
        assert!(e.contains("SLICEFS_RUN_DIR") && e.contains("absolute"), "{e}");
        let (_d, f) = file("run_dir = \"state\"\n");
        let e = run_os(&["--config", &f, "stats", "/s"], env(&[])).unwrap_err();
        assert!(e.contains("run_dir") && e.contains("absolute"), "{e}");
    }

    /// A key and its flag take the same values and give the same reasons.
    #[test]
    fn a_key_and_its_flag_use_the_same_parser() {
        let cases = [
            ("mount.wal_strategy", "--wal-strategy", "perop"),
            ("mount.workers", "--workers", "0"),
            ("mount.dirty_idle", "--dirty-idle", "0"),
            ("mount.dirty_expire", "--dirty-expire", "-1"),
            ("mount.compression", "--compression", "zstd:30"),
            ("mount.dirty_budget", "--dirty-budget", "3M"),
            ("mount.meta_cache_size", "--meta-cache-size", "0"),
            ("mount.commit_interval", "--commit-interval", "x"),
            ("mount.stall_limit", "--stall-limit", "67"),
            ("write.step_fallback", "--step-fallback", "0"),
        ];
        for (name, flag, bad) in cases {
            let why = (find(name).unwrap().set)(&mut Config::builder(), OsStr::new(bad)).unwrap_err();
            let given = format!("{flag}={bad}");
            let by_flag = run(&mount("/dev/null", &[&given])[2..], &[]).unwrap_err();
            assert!(by_flag.contains(&why), "{flag} {bad}: {by_flag} does not give {why}");
            let (part, field) = name.split_once('.').unwrap();
            let (_d, f) = file(&format!("[{part}]\n{field} = \"{bad}\"\n"));
            let by_file = run(&mount(&f, &[]), &[]).unwrap_err();
            assert!(by_file.contains(&why) && by_file.contains(name), "{name}: {by_file}");
        }
    }

    /// D-03 of Phase 64: `mount.unmount_limit` comes from the file and the
    /// variable (the variable wins), in whole seconds, 1 or more; it has no
    /// flag.
    #[test]
    fn the_unmount_limit_key_takes_whole_seconds() {
        let (_d, f) = file("[mount]\nunmount_limit = 9\n");
        assert_eq!(run(&mount(&f, &[]), &[]).unwrap().mount.unmount_limit, Some(9));
        assert_eq!(run(&mount(&f, &[]), &[("SLICEFS_MOUNT_UNMOUNT_LIMIT", "3")]).unwrap().mount.unmount_limit, Some(3));
        assert_eq!(run(&mount("/dev/null", &[]), &[]).unwrap().mount.unmount_limit, None);
        let (_d, zero) = file("[mount]\nunmount_limit = 0\n");
        let e = run(&mount(&zero, &[]), &[]).unwrap_err();
        assert!(e.contains("mount.unmount_limit") && e.contains("not in 1-"), "{e}");
        let e = run(&mount("/dev/null", &[]), &[("SLICEFS_MOUNT_UNMOUNT_LIMIT", "0")]).unwrap_err();
        assert!(e.contains("SLICEFS_MOUNT_UNMOUNT_LIMIT") && e.contains("not in 1-"), "{e}");
        assert!(run(&mount("/dev/null", &["--unmount-limit", "3"]), &[]).is_err(), "no flag");
        assert!(env_names().contains(&"SLICEFS_MOUNT_UNMOUNT_LIMIT"));
    }

    /// STALL-02: `mount.stall_limit` comes from the flag, the variable or the
    /// file (flag, then variable, then file), 1 to 66; each bad value names
    /// its source and the bound of the pool watchdog.
    #[test]
    fn the_stall_limit_key_comes_from_a_flag_a_variable_or_the_file() {
        let limit = |c: Result<Config, String>| c.unwrap().mount.stall_limit;
        let (_d, f) = file("[mount]\nstall_limit = 9\n");
        assert_eq!(limit(run(&mount(&f, &[]), &[])), Some(9));
        assert_eq!(limit(run(&mount(&f, &[]), &[("SLICEFS_MOUNT_STALL_LIMIT", "3")])), Some(3));
        assert_eq!(limit(run(&mount(&f, &["--stall-limit", "5"]), &[("SLICEFS_MOUNT_STALL_LIMIT", "3")])), Some(5));
        assert_eq!(limit(run(&mount("/dev/null", &[]), &[])), None);
        let bound = "SUBMIT_WAIT > 3 x stall_limit";
        let (_d, zero) = file("[mount]\nstall_limit = 0\n");
        let e = run(&mount(&zero, &[]), &[]).unwrap_err();
        assert!(e.contains("mount.stall_limit") && e.contains(bound), "{e}");
        let e = run(&mount("/dev/null", &[]), &[("SLICEFS_MOUNT_STALL_LIMIT", "67")]).unwrap_err();
        assert!(e.contains("SLICEFS_MOUNT_STALL_LIMIT") && e.contains(bound), "{e}");
        for bad in ["0", "67"] {
            let e = run(&mount("/dev/null", &["--stall-limit", bad]), &[]).unwrap_err();
            assert!(e.contains(bound), "{bad}: {e}");
        }
        assert!(env_names().contains(&"SLICEFS_MOUNT_STALL_LIMIT"));
    }

    /// D-05: `write.step_fallback` comes from the flag, the variable or the
    /// file (flag, then variable, then file): `off` or a whole number of 1 or
    /// more; each bad value names its source and the rule.
    #[test]
    fn the_step_fallback_key_comes_from_a_flag_a_variable_or_the_file() {
        use slicefs::StepFallback::{After, Off};
        let value = |c: Result<Config, String>| c.unwrap().write.step_fallback;
        let (_d, f) = file("[write]\nstep_fallback = 5\n");
        assert_eq!(value(run(&mount(&f, &[]), &[])), Some(After(5)), "the file, a number");
        let (_d, off) = file("[write]\nstep_fallback = \"off\"\n");
        assert_eq!(value(run(&mount(&off, &[]), &[])), Some(Off), "the file, off");
        assert_eq!(value(run(&mount(&f, &[]), &[("SLICEFS_WRITE_STEP_FALLBACK", "4")])), Some(After(4)), "the variable wins over the file");
        assert_eq!(value(run(&mount(&f, &["--step-fallback", "6"]), &[("SLICEFS_WRITE_STEP_FALLBACK", "4")])), Some(After(6)), "the flag wins over the variable");
        assert_eq!(value(run(&mount(&f, &["--step-fallback", "off"]), &[])), Some(Off), "the flag, off");
        assert_eq!(value(run(&mount("/dev/null", &[]), &[("SLICEFS_WRITE_STEP_FALLBACK", "off")])), Some(Off), "the variable alone");
        assert_eq!(value(run(&mount("/dev/null", &[]), &[("SLICEFS_WRITE_STEP_FALLBACK", "")])), None, "an empty variable is no value");
        assert_eq!(value(run(&mount("/dev/null", &[]), &[])), None, "no source gives None");
        assert_eq!(value(run(&["stats", "/s"], &[("SLICEFS_WRITE_STEP_FALLBACK", "2")])), Some(After(2)), "the key is read for any command");
        let rule = "use off or a whole number of 1 or more";
        let (_d, zero) = file("[write]\nstep_fallback = 0\n");
        let e = run(&mount(&zero, &[]), &[]).unwrap_err();
        assert!(e.contains("write.step_fallback") && e.contains(rule), "{e}");
        let e = run(&mount("/dev/null", &[]), &[("SLICEFS_WRITE_STEP_FALLBACK", "0")]).unwrap_err();
        assert!(e.contains("SLICEFS_WRITE_STEP_FALLBACK") && e.contains(rule), "{e}");
        let e = run(&mount("/dev/null", &[]), &[("SLICEFS_WRITE_STEP_FALLBACK", "nope")]).unwrap_err();
        assert!(e.contains("SLICEFS_WRITE_STEP_FALLBACK") && e.contains(rule), "{e}");
        let e = run(&mount("/dev/null", &["--step-fallback", "0"]), &[]).unwrap_err();
        assert!(e.contains("--step-fallback") && e.contains(rule), "{e}");
        assert!(env_names().contains(&"SLICEFS_WRITE_STEP_FALLBACK"));
    }

    /// `mount.follow_interval` needs `--read-only` as a flag; from the file
    /// it is no error on a writable mount.
    #[test]
    fn follow_interval_in_the_file_is_no_error_on_a_writable_mount() {
        let (_d, f) = file("[mount]\nfollow_interval = 3\n");
        assert_eq!(run(&mount(&f, &[]), &[]).unwrap().mount.follow_interval, Some(3));
        assert!(run(&mount(&f, &["--follow-interval", "4"]), &[]).is_err(), "the flag still needs --read-only");
    }
}
