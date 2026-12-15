//! `slicefs mount` and `slicefs unmount`.

use slicefs::{App, Config, HostConfig, MountConfig};
use crate::cli::Cmd;
use crate::lease::LeaseSetup;
use crate::mount::{MountOptions, StartArgs};
use crate::{mount, unmount};

use super::fail;

/// Runs `mount` or `unmount` on the services of `app`. The mount takes the
/// keys of `config.mount` for the flags that the user did not give
/// ([`with_config`]), and the branch and the journal folder of `config.host`
/// ([`options`]).
pub fn run(app: &App, config: &Config, command: Cmd, json: bool) {
    match with_config(command, &config.mount) {
        Cmd::Unmount { mountpoint, store } => {
            if let Err(e) = unmount::run_unmount(app, &mountpoint, store.as_deref()) {
                fail(json, "unmount", &e, 1);
            }
        }
        command @ Cmd::Mount { .. } => {
            if let Err(e) = mount::run_mount(app, &options(command, &config.host, json)) {
                fail(json, "mount", &e, 1);
            }
        }
        other => unreachable!("not a mount command: {other:?}"),
    }
}

/// The options of `run_mount` for the mount command `command`: each flag goes
/// into its field. The branch and the journal folder of `host` go into
/// [`crate::mount::StartArgs`] (`mount_target::resolve` compares
/// `--root` with the branch). `json` is the global `--json`. Another command
/// gives the default options.
pub fn options(command: Cmd, host: &HostConfig, json: bool) -> MountOptions {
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
        compression,
        hash,
        chunk_profile,
        dirty,
        meta_cache_size: Some(meta_cache_size),
        root,
        commit,
        temp,
        branch: host.branch.clone(),
        local_dir: host.local_dir.clone(),
        force_takeover,
        read_only,
        follow_interval_secs: follow_interval,
        tar,
        lease: LeaseSetup::default(),
        #[cfg(debug_assertions)]
        test_panic_create,
    };
    // The process ends when the mount ends: `unmount --store` waits for it.
    MountOptions { store, mountpoint, start, workers, backend, force, cache_size, json, record_pid: true }
}

/// `command` with the keys of `c` in place of the values that the user did
/// not give. `c` already holds a flag that the user gave
/// ([`crate::config_file::load`]), so a key of `c` wins over the value of
/// `command`, which is then a default of clap. `mount.follow_interval` applies
/// only with `--read-only`: a writable mount has no follow interval. A command
/// other than `mount` does not change.
pub fn with_config(command: Cmd, c: &MountConfig) -> Cmd {
    match command {
        Cmd::Mount { mountpoint, store, noatime, cache_size, allow_other, wal_strategy, backend, force, commit_interval, gc_interval, compression, hash, chunk_profile, dirty_budget, dirty_limit, dirty_idle, dirty_expire, meta_cache_size, workers, root, commit, temp, force_takeover, read_only, follow_interval, tar, #[cfg(debug_assertions)] test_panic_create } => Cmd::Mount {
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

    /// No key: the values of clap stay.
    #[test]
    fn no_key_keeps_the_values_of_clap() {
        let cmd = with_config(mount_cmd(&[]), &MountConfig::default());
        let Cmd::Mount { commit_interval, compression, workers, follow_interval, noatime, .. } = &cmd else { panic!("expected Mount") };
        assert_eq!((*commit_interval, *compression, *workers, *follow_interval, *noatime), (30, crate::Compression::Zstd(3), None, None, true));
        assert_eq!(cmd.dirty_config(), mount_cmd(&[]).dirty_config());
    }

    /// The dirty limit follows a budget of the file when the limit is not set.
    #[test]
    fn the_keys_replace_the_defaults_and_the_limit_follows_the_budget() {
        let c = MountConfig { commit_interval: Some(10), compression: Some(crate::Compression::Zstd(6)), dirty_budget: Some(16 << 20), workers: Some(2), noatime: Some(false), wal_strategy: Some("no-wal".into()), ..MountConfig::default() };
        let cmd = with_config(mount_cmd(&[]), &c);
        let dirty = cmd.dirty_config().unwrap();
        assert_eq!((dirty.budget, dirty.limit), (16 << 20, 16 << 20));
        assert_eq!(dirty.check(), Ok(()));
        let Cmd::Mount { commit_interval, compression, workers, noatime, wal_strategy, .. } = cmd else { panic!("expected Mount") };
        assert_eq!((commit_interval, compression, workers, noatime, wal_strategy.as_deref()), (10, crate::Compression::Zstd(6), Some(2), false, Some("no-wal")));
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
        let host = HostConfig { branch: Some("b1".into()), local_dir: Some("/l".into()), machine_id_file: None };
        let o = options(cmd, &host, true);
        assert_eq!((o.store.to_str(), o.mountpoint.to_str()), (Some("/s"), Some("/mnt")));
        assert_eq!((o.workers, o.backend.as_deref(), o.force, o.cache_size, o.json), (Some(3), Some("fskit"), true, 7, true));
        let a = &o.start;
        assert_eq!((a.noatime, a.allow_other, a.wal_strategy.as_deref()), (true, true, Some("no-wal")));
        assert_eq!((a.commit_interval_secs, a.gc_interval_secs, a.compression), (11, 13, crate::Compression::Zstd(9)));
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
        let o = options(mount_cmd(&["--commit", &hash, "--temp"]), &HostConfig::default(), false);
        assert_eq!((o.start.commit.as_deref(), o.start.temp, o.json), (Some(hash.as_str()), true, false));
        let o = options(mount_cmd(&["--read-only", "--follow-interval", "4"]), &HostConfig::default(), false);
        assert_eq!((o.start.read_only, o.start.follow_interval_secs, o.start.branch), (true, Some(4), None));
        assert_eq!(o.start.meta_cache_size, Some(64 << 20), "the default of --meta-cache-size");
    }

    /// #433: the process of the command ends when the mount ends, so the
    /// mount records its pid for `unmount --store`. The default (a program
    /// that runs on after the mount) records none.
    #[test]
    fn the_mount_command_records_its_pid() {
        assert!(options(mount_cmd(&[]), &HostConfig::default(), false).record_pid);
        assert!(!MountOptions::default().record_pid);
    }

    /// `--test-panic-create K` (debug builds only) takes a number of 1 or
    /// more, and goes into the hidden field.
    #[cfg(debug_assertions)]
    #[test]
    fn test_panic_create_goes_into_the_hidden_field() {
        assert_eq!(options(mount_cmd(&["--test-panic-create", "2"]), &HostConfig::default(), false).start.test_panic_create, Some(2));
        assert_eq!(options(mount_cmd(&[]), &HostConfig::default(), false).start.test_panic_create, None);
        let args = ["slicefs", "mount", "/mnt", "--store", "/s", "--test-panic-create", "0"];
        assert!(Cli::try_parse_from(args).is_err(), "0 is refused");
    }

    #[test]
    fn another_command_does_not_change() {
        let cmd = Cli::try_parse_from(["slicefs", "stats", "/s"]).unwrap().command;
        let c = MountConfig { commit_interval: Some(10), ..MountConfig::default() };
        assert!(matches!(with_config(cmd, &c), Cmd::Stats { .. }));
    }
}
