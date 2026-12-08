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
use slicefs_cli::cli::{Cli, parse_secs, parse_secs_nonzero, parse_wal_strategy, parse_workers};
use slicefs_cli::content::{parse_compression, parse_dirty_bytes, parse_meta_cache_bytes};

/// One configuration key.
pub struct Key {
    /// The name in the file, for example `mount.commit_interval`.
    pub name: &'static str,
    /// The variable: `SLICEFS_` and the name in upper case, `_` for `.`.
    pub env: &'static str,
    /// The subcommand that has the flag (`None`: a global option).
    pub sub: Option<&'static str>,
    /// The clap id of the flag.
    pub arg: &'static str,
    /// Parses the value with the parse function of the flag and sets the key.
    pub set: fn(&mut ConfigBuilder, &OsStr) -> Result<(), String>,
}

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

/// Sets the parsed value `v` with the setter `f` of the builder.
fn put<T>(b: &mut ConfigBuilder, v: Result<T, String>, f: fn(ConfigBuilder, T) -> ConfigBuilder) -> Result<(), String> {
    let v = v?;
    *b = f(std::mem::take(b), v);
    Ok(())
}

/// All the keys (ADR 0002). The order is the order of the user page.
pub static KEYS: &[Key] = &[];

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
    let _ = (matches, &cli.config, env.into_iter().count());
    let b = Config::builder();
    b.build().map_err(|e| e.to_string())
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

    #[test]
    fn other_variables_are_not_read() {
        let env = [("SLICEFS_FUSE_TRACE", "1"), ("SLICEFS_NO_SUCH_KEY", "garbage"), ("SLICEFS_TEST_PANIC_CREATE", "x"), ("HOME", "/h")];
        assert_eq!(run(&["stats", "/s"], &env), Ok(Config::default()));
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
    /// is an argument of clap at its level, and there are 24 keys.
    #[test]
    fn the_key_table_matches_the_names_and_the_flags() {
        let cmd = Cli::command();
        assert_eq!(KEYS.len(), 24);
        for (i, key) in KEYS.iter().enumerate() {
            assert_eq!(key.env, format!("SLICEFS_{}", key.name.to_uppercase().replace('.', "_")));
            assert!(KEYS[..i].iter().all(|k| k.name != key.name), "{} twice", key.name);
            let level = match key.sub {
                None => &cmd,
                Some(sub) => cmd.find_subcommand(sub).unwrap_or_else(|| panic!("no subcommand {sub}")),
            };
            assert!(level.get_arguments().any(|a| a.get_id() == key.arg), "{}: no flag {}", key.name, key.arg);
        }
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

    /// `mount.follow_interval` needs `--read-only` as a flag; from the file
    /// it is no error on a writable mount.
    #[test]
    fn follow_interval_in_the_file_is_no_error_on_a_writable_mount() {
        let (_d, f) = file("[mount]\nfollow_interval = 3\n");
        assert_eq!(run(&mount(&f, &[]), &[]).unwrap().mount.follow_interval, Some(3));
        assert!(run(&mount(&f, &["--follow-interval", "4"]), &[]).is_err(), "the flag still needs --read-only");
    }
}
