//! `slicefs mount` and `slicefs unmount`.

use slicefs::{App, Config, MountConfig};
use crate::cli::Cmd;
use crate::lease::LeaseSetup;
use crate::mount::{MountOptions, StartArgs};
use crate::{mount, unmount};

use super::{exit_code, fail};

/// Runs `mount` or `unmount` on the services of `app`. The mount takes the
/// keys of `config.mount` for the flags that the user did not give
/// ([`with_config`]), and the branch and the journal folder of `config.host`
/// ([`options`]).
pub fn run(app: &App, config: &Config, command: Cmd, json: bool) {
    match with_config(command, &config.mount) {
        Cmd::Unmount { mountpoint, store } => {
            if let Err(e) = unmount::run_unmount(app, &mountpoint, store.as_deref()) {
                // The unmount client reads no final-commit result: its
                // errors are never busy, so its codes stay. The daemon
                // (`slicefs mount`) exits 75 for a busy final commit.
                fail(json, "unmount", &e, exit_code(&*e, 1));
            }
        }
        command @ Cmd::Mount { .. } => {
            if let Err(e) = mount::run_mount(app, &options(command, config, json)) {
                fail(json, "mount", &e, exit_code(&*e, 1));
            }
        }
        other => unreachable!("not a mount command: {other:?}"),
    }
}

/// The options of `run_mount` for the mount command `command`: each flag goes
/// into its field. The branch and the journal folder of `config.host` go into
/// [`crate::mount::StartArgs`] (`mount_target::resolve` compares
/// `--root` with the branch). `config` goes with the options: a later mount
/// of a store sends the values of the whole store that it sets (D3,
/// [`crate::mount::store_options`]). `json` is the global `--json`. Another
/// command gives the default options.
pub fn options(command: Cmd, config: &Config, json: bool) -> MountOptions {
    let host = &config.host;
    let Some(dirty) = command.dirty_config() else { return MountOptions::default() };
    let Cmd::Mount { mountpoint, store, noatime, cache_size, allow_other, wal_strategy, backend, force, commit_interval, gc_interval, compression, hash, chunk_profile, meta_cache_size, workers, root, commit, temp, force_takeover, read_only, follow_interval, tar, #[cfg(debug_assertions)] test_panic_create, .. } = command else {
        return MountOptions::default();
    };
    let start = StartArgs {
        noatime,
        allow_other,
        wal_strategy,
        commit_interval_secs: commit_interval,
        gc_interval_secs: gc_interval,
        zstd_level: compression,
        hash,
        chunk_profile,
        dirty,
        meta_cache_size: Some(meta_cache_size),
        root,
        commit,
        temp,
        branch: host.branch.clone(),
        local_dir: host.local_dir.clone(),
        pools: host.pools,
        force_takeover,
        read_only,
        follow_interval_secs: follow_interval,
        tar,
        lease: LeaseSetup::default(),
        #[cfg(debug_assertions)]
        test_panic_create,
    };
    // The process ends when the mount ends: `unmount --store` waits for it.
    MountOptions { store, mountpoint, start, workers, backend, force, cache_size, json, record_pid: true, config: config.clone() }
}

/// `command` with the keys of `c` in place of the values that the user did
/// not give. `c` already holds a flag that the user gave
/// ([`crate::config_file::load`]), so a key of `c` wins over the value of
/// `command`, which is then a default of clap. `mount.follow_interval` applies
/// only with `--read-only`: a writable mount has no follow interval. A command
/// other than `mount` does not change.
pub fn with_config(command: Cmd, c: &MountConfig) -> Cmd {
    match command {
        Cmd::Mount { mountpoint, store, noatime, cache_size, allow_other, wal_strategy, backend, force, commit_interval, gc_interval, compression, hash, chunk_profile, dirty_budget, dirty_limit, dirty_idle, dirty_expire, meta_cache_size, workers, stall_limit, step_fallback, root, commit, temp, force_takeover, read_only, follow_interval, tar, #[cfg(debug_assertions)] test_panic_create } => Cmd::Mount {
            mountpoint,
            store,
            noatime: c.noatime.unwrap_or(noatime),
            cache_size,
            allow_other: c.allow_other.unwrap_or(allow_other),
            wal_strategy: c.wal_strategy.clone().or(wal_strategy),
            backend: c.backend.clone().or(backend),
            force,
            commit_interval: c.commit_interval.unwrap_or(commit_interval),
            gc_interval: c.gc_interval.unwrap_or(gc_interval),
            compression: c.compression.unwrap_or(compression),
            hash,
            chunk_profile,
            dirty_budget: c.dirty_budget.unwrap_or(dirty_budget),
            dirty_limit: c.dirty_limit.or(dirty_limit),
            dirty_idle: c.dirty_idle.unwrap_or(dirty_idle),
            dirty_expire: c.dirty_expire.unwrap_or(dirty_expire),
            meta_cache_size: c.meta_cache_size.unwrap_or(meta_cache_size),
            workers: c.workers.or(workers),
            stall_limit: c.stall_limit.or(stall_limit),
            // `write.step_fallback` is not a key of `config.mount`: the flag is
            // already in the `Config` (`config_file::load`), so it stays as given.
            step_fallback,
            root,
            commit,
            temp,
            force_takeover,
            read_only,
            follow_interval: if read_only { c.follow_interval.or(follow_interval) } else { None },
            tar,
            #[cfg(debug_assertions)]
            test_panic_create,
        },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use crate::cli::Cli;

    fn mount_cmd(extra: &[&str]) -> Cmd {
        let args: Vec<&str> = ["slicefs", "mount", "/mnt", "--store", "/s"].into_iter().chain(extra.iter().copied()).collect();
        Cli::try_parse_from(args).unwrap().command
    }

    /// Owner answer Q2, D-17, R3-W18: `slicefs mount` exits 75 when its final
    /// unit gave up on a busy store (the end result with the busy kind), and
    /// 1 for the same failure with no busy kind.
    #[test]
    fn exit_code_of_a_busy_mount_end_is_75() {
        let text = "the store is busy: it made no progress for 60 s (no pack upload ended); the final commit at the unmount failed; the next mount replays a write log that the mount left";
        let report = crate::mount::StopReport { temp: None, final_commit_failed: true, failure: Some(text.to_owned()) };
        let busy = crate::mount::end_result(&report, true).unwrap_err();
        assert_eq!(super::super::exit_code(&*busy, 1), 75, "{busy}");
        let plain = crate::mount::end_result(&report, false).unwrap_err();
        assert_eq!(super::super::exit_code(&*plain, 1), 1, "{plain}");
    }

    /// No key: the values of clap stay.
    #[test]
    fn no_key_keeps_the_values_of_clap() {
        let cmd = with_config(mount_cmd(&[]), &MountConfig::default());
        let Cmd::Mount { commit_interval, compression, workers, follow_interval, noatime, .. } = &cmd else { panic!("expected Mount") };
        assert_eq!((*commit_interval, *compression, *workers, *follow_interval, *noatime), (30, 3, None, None, true));
        assert_eq!(cmd.dirty_config(), mount_cmd(&[]).dirty_config());
    }

    /// The dirty limit follows a budget of the file when the limit is not set.
    #[test]
    fn the_keys_replace_the_defaults_and_the_limit_follows_the_budget() {
        let c = MountConfig { commit_interval: Some(10), compression: Some(6), dirty_budget: Some(16 << 20), workers: Some(2), noatime: Some(false), wal_strategy: Some("no-wal".into()), ..MountConfig::default() };
        let cmd = with_config(mount_cmd(&[]), &c);
        let dirty = cmd.dirty_config().unwrap();
        assert_eq!((dirty.budget, dirty.limit), (16 << 20, 16 << 20));
        assert_eq!(dirty.check(), Ok(()));
        let Cmd::Mount { commit_interval, compression, workers, noatime, wal_strategy, .. } = cmd else { panic!("expected Mount") };
        assert_eq!((commit_interval, compression, workers, noatime, wal_strategy.as_deref()), (10, 6, Some(2), false, Some("no-wal")));
    }

    /// `mount.follow_interval` is used only by a read-only mount.
    #[test]
    fn follow_interval_applies_only_to_a_read_only_mount() {
        let c = MountConfig { follow_interval: Some(3), ..MountConfig::default() };
        let Cmd::Mount { follow_interval, .. } = with_config(mount_cmd(&[]), &c) else { panic!("expected Mount") };
        assert_eq!(follow_interval, None);
        let Cmd::Mount { follow_interval, .. } = with_config(mount_cmd(&["--read-only"]), &c) else { panic!("expected Mount") };
        assert_eq!(follow_interval, Some(3));
    }

    /// Each flag of the mount goes into its field of the options, with a
    /// value that is not the default; the branch and the journal folder come
    /// from the config.
    #[test]
    fn each_flag_goes_into_its_field() {
        let cmd = mount_cmd(&[
            "--cache-size", "7", "--allow-other", "--wal-strategy", "no-wal", "--backend", "fskit", "--force",
            "--commit-interval", "11", "--gc-interval", "13", "--compression", "zstd:9", "--hash", "sha256", "--chunk-profile", "16/64/256",
            "--dirty-budget", "16M", "--dirty-limit", "8M", "--dirty-idle", "3", "--dirty-expire", "17", "--meta-cache-size", "5M",
            "--workers", "3", "--root", "dev", "--force-takeover",
        ]);
        let host = slicefs::HostConfig { branch: Some("b1".into()), local_dir: Some("/l".into()), machine_id_file: None, run_dir: None, pools: None };
        let o = options(cmd, &Config { host, ..Config::default() }, true);
        assert_eq!((o.store.to_str(), o.mountpoint.to_str()), (Some("/s"), Some("/mnt")));
        assert_eq!((o.workers, o.backend.as_deref(), o.force, o.cache_size, o.json), (Some(3), Some("fskit"), true, 7, true));
        let a = &o.start;
        assert_eq!((a.noatime, a.allow_other, a.wal_strategy.as_deref()), (true, true, Some("no-wal")));
        assert_eq!((a.commit_interval_secs, a.gc_interval_secs, a.zstd_level), (11, 13, 9));
        assert_eq!((a.hash.as_deref(), a.chunk_profile.map(|p| p.to_string())), (Some("sha256"), Some("16/64/256 KiB".to_owned())));
        assert_eq!((a.dirty.budget, a.dirty.limit, a.dirty.idle_secs, a.dirty.expire_secs), (16 << 20, 8 << 20, 3, 17));
        assert_eq!(a.meta_cache_size, Some(5 << 20));
        assert_eq!((a.root.as_deref(), a.commit.as_deref(), a.temp, a.force_takeover), (Some("dev"), None, false, true));
        assert_eq!((a.branch.as_deref(), a.local_dir.as_deref()), (Some("b1"), Some(std::path::Path::new("/l"))));
        assert_eq!((a.read_only, a.follow_interval_secs), (false, None));
    }

    /// The flags of a temp mount and of a read-only mount.
    #[test]
    fn the_temp_and_read_only_flags_go_into_their_fields() {
        let hash = "a".repeat(66);
        let o = options(mount_cmd(&["--commit", &hash, "--temp"]), &Config::default(), false);
        assert_eq!((o.start.commit.as_deref(), o.start.temp, o.json), (Some(hash.as_str()), true, false));
        let o = options(mount_cmd(&["--read-only", "--follow-interval", "4"]), &Config::default(), false);
        assert_eq!((o.start.read_only, o.start.follow_interval_secs, o.start.branch), (true, Some(4), None));
        assert_eq!(o.start.meta_cache_size, Some(64 << 20), "the default of --meta-cache-size");
    }

    /// #433: the process of the command ends when the mount ends, so the
    /// mount records its pid for `unmount --store`. The default (a program
    /// that runs on after the mount) records none.
    #[test]
    fn the_mount_command_records_its_pid() {
        assert!(options(mount_cmd(&[]), &Config::default(), false).record_pid);
        assert!(!MountOptions::default().record_pid);
    }

    /// `--test-panic-create K` (debug builds only) takes a number of 1 or
    /// more, and goes into the hidden field.
    #[cfg(debug_assertions)]
    #[test]
    fn test_panic_create_goes_into_the_hidden_field() {
        assert_eq!(options(mount_cmd(&["--test-panic-create", "2"]), &Config::default(), false).start.test_panic_create, Some(2));
        assert_eq!(options(mount_cmd(&[]), &Config::default(), false).start.test_panic_create, None);
        let args = ["slicefs", "mount", "/mnt", "--store", "/s", "--test-panic-create", "0"];
        assert!(Cli::try_parse_from(args).is_err(), "0 is refused");
    }

    /// The `MountOptions` of `slicefs ARGS` with the variables `env`, as
    /// `run_main` makes them: the one `Config`, then [`with_config`] and
    /// [`options`].
    fn loaded(args: &[&str], env: &[(&str, &str)]) -> MountOptions {
        use clap::{CommandFactory, FromArgMatches};
        let argv: Vec<&str> = std::iter::once("slicefs").chain(args.iter().copied()).collect();
        let matches = Cli::command().try_get_matches_from(argv).unwrap();
        let cli = Cli::from_arg_matches(&matches).unwrap();
        let config = crate::config_file::load(&matches, &cli, env.iter().map(|(k, v)| (k.into(), v.into()))).unwrap();
        options(with_config(cli.command, &config.mount), &config, false)
    }

    /// The given values of the whole store of a mount: (name, value).
    fn given(o: &MountOptions) -> Vec<(&'static str, String)> {
        slicefs::mount::store_options(o).into_iter().filter(|v| v.given).map(|v| (v.name, v.value)).collect()
    }

    /// The value of `name` that the mount runs with.
    fn value(o: &MountOptions, name: &str) -> String {
        slicefs::mount::store_options(o).into_iter().find(|v| v.name == name).unwrap().value
    }

    /// D3 (PD-11): a value of the whole store counts as given when a flag, a
    /// variable or a key of the config file gives it, with its parsed value;
    /// a default of clap is not given. The path of `--config` is not a
    /// value: a file with no key gives nothing.
    #[test]
    fn a_whole_store_value_is_given_by_a_flag_a_variable_or_a_key_of_the_file() {
        let base = ["mount", "/mnt", "--store", "/s"];
        let none = loaded(&base, &[]);
        assert_eq!(given(&none), Vec::new(), "no flag, variable or key: nothing given");
        assert_eq!(value(&none, "--commit-interval"), "30", "the default of the store process");
        let flag = loaded(&[&base[..], &["--commit-interval", "30"]].concat(), &[]);
        assert_eq!(given(&flag), vec![("--commit-interval", "30".to_owned())]);
        let var = loaded(&base, &[("SLICEFS_MOUNT_COMMIT_INTERVAL", "30")]);
        assert_eq!(given(&var), vec![("--commit-interval", "30".to_owned())]);
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join("c.toml");
        std::fs::write(&file, "[mount]\ncommit_interval = 30\n").unwrap();
        let in_file = loaded(&["--config", file.to_str().unwrap(), "mount", "/mnt", "--store", "/s"], &[]);
        assert_eq!(given(&in_file), vec![("--commit-interval", "30".to_owned())]);
        let empty = dir.path().join("empty.toml");
        std::fs::write(&empty, "").unwrap();
        assert_eq!(given(&loaded(&["--config", empty.to_str().unwrap(), "mount", "/mnt", "--store", "/s"], &[])), Vec::new(), "a config file with no key gives nothing");
        // The parsed value: 16M and 16777216 are one value.
        let a = loaded(&[&base[..], &["--dirty-budget", "16M"]].concat(), &[]);
        let b = loaded(&[&base[..], &["--dirty-budget", "16777216"]].concat(), &[]);
        assert_eq!(given(&a), given(&b));
        // Two given values: two entries.
        let two = loaded(&[&base[..], &["--commit-interval", "30", "--gc-interval", "60"]].concat(), &[]);
        assert_eq!(given(&two), vec![("--commit-interval", "30".to_owned()), ("--gc-interval", "60".to_owned())]);
        // Phase 64: the unmount limit of the signal stop is a value of the
        // whole store (the store process stops every mount with its own).
        assert_eq!(value(&none, "mount.unmount_limit"), "5", "the default of the store process");
        let limit = loaded(&base, &[("SLICEFS_MOUNT_UNMOUNT_LIMIT", "7")]);
        assert_eq!(given(&limit), vec![("mount.unmount_limit", "7".to_owned())]);
        // Phase 68: the stall limit is a value of the whole store, from a
        // flag, a variable or a key of the file.
        assert_eq!(value(&none, "--stall-limit"), "60", "the default of the store process");
        let want = vec![("--stall-limit", "30".to_owned())];
        assert_eq!(given(&loaded(&[&base[..], &["--stall-limit", "30"]].concat(), &[])), want);
        assert_eq!(given(&loaded(&base, &[("SLICEFS_MOUNT_STALL_LIMIT", "30")])), want);
        let stall = dir.path().join("stall.toml");
        std::fs::write(&stall, "[mount]\nstall_limit = 30\n").unwrap();
        assert_eq!(given(&loaded(&["--config", stall.to_str().unwrap(), "mount", "/mnt", "--store", "/s"], &[])), want);
        // Phase 72: the step fallback is a value of the whole store (the
        // policy of the first mount serves every root of the store process),
        // from a flag, a variable or a key of the file.
        assert_eq!(value(&none, "--step-fallback"), "3", "the default of the store process");
        assert_eq!(value(&loaded(&[&base[..], &["--step-fallback", "off"]].concat(), &[]), "--step-fallback"), "off");
        assert_eq!(given(&loaded(&[&base[..], &["--step-fallback", "off"]].concat(), &[])), vec![("--step-fallback", "off".to_owned())]);
        let want = vec![("--step-fallback", "5".to_owned())];
        assert_eq!(given(&loaded(&base, &[("SLICEFS_WRITE_STEP_FALLBACK", "5")])), want);
        let step = dir.path().join("step.toml");
        std::fs::write(&step, "[write]\nstep_fallback = 5\n").unwrap();
        assert_eq!(given(&loaded(&["--config", step.to_str().unwrap(), "mount", "/mnt", "--store", "/s"], &[])), want);
        assert_eq!(value(&loaded(&["--config", step.to_str().unwrap(), "mount", "/mnt", "--store", "/s"], &[]), "--step-fallback"), "5");
    }

    /// D3: the options of one root are never values of the whole store.
    #[test]
    fn the_options_of_one_root_are_not_whole_store_values() {
        let o = loaded(&["mount", "/mnt", "--store", "/s", "--branch", "x", "--read-only", "--follow-interval", "3"], &[]);
        assert_eq!(given(&o), Vec::new());
        let o = loaded(&["mount", "/mnt", "--store", "/s", "--root", "dev", "--force-takeover"], &[]);
        assert_eq!(given(&o), Vec::new());
        let names: Vec<&str> = slicefs::mount::store_options(&o).into_iter().map(|v| v.name).collect();
        for per_root in ["--branch", "--root", "--commit", "--temp", "--tar", "--force-takeover", "--read-only", "--follow-interval", "--hash", "--chunk-profile", "--config"] {
            assert!(!names.contains(&per_root), "{per_root} is not an option of the whole store");
        }
    }

    #[test]
    fn another_command_does_not_change() {
        let cmd = Cli::try_parse_from(["slicefs", "stats", "/s"]).unwrap().command;
        let c = MountConfig { commit_interval: Some(10), ..MountConfig::default() };
        assert!(matches!(with_config(cmd, &c), Cmd::Stats { .. }));
    }
}
