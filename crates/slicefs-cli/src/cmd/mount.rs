//! `slicefs mount` and `slicefs unmount`.

use slicefs::{App, Config, MountConfig};
use slicefs_cli::cli::Cmd;
use slicefs_cli::{mount, unmount};

use super::fail;

/// Runs `mount` or `unmount`. The mount takes the keys of `config.mount`
/// for the flags that the user did not give ([`with_config`]), and the branch
/// and the journal folder of `config.host`.
pub fn run(_app: &App, config: &Config, command: Cmd, json: bool) {
    let command = with_config(command, &config.mount);
    let dirty = command.dirty_config();
    match command {
        Cmd::Mount { mountpoint, store, noatime, allow_other, cache_size, wal_strategy, backend, force, commit_interval, gc_interval, compression, hash, chunk_profile, workers, meta_cache_size, root, commit, temp, force_takeover, read_only, follow_interval, .. } => {
            let dirty = dirty.expect("mount has dirty values");
            if let Err(e) = mount::run_mount(
                &store,
                &mountpoint,
                noatime,
                allow_other,
                cache_size,
                wal_strategy.as_deref(),
                backend.as_deref(),
                force,
                commit_interval,
                gc_interval,
                compression,
                hash.as_deref(),
                chunk_profile,
                dirty,
                workers,
                meta_cache_size,
                root.as_deref(),
                commit.as_deref(),
                temp,
                config.host.branch.as_deref(),
                config.host.local_dir.as_deref(),
                json,
                force_takeover,
                read_only,
                follow_interval,
            ) {
                fail(json, "mount", &e, 1);
            }
        }
        Cmd::Unmount { mountpoint, store } => {
            if let Err(e) = unmount::run_unmount(&mountpoint, store.as_deref()) {
                fail(json, "unmount", &e, 1);
            }
        }
        other => unreachable!("not a mount command: {other:?}"),
    }
}

/// `command` with the keys of `c` in place of the values that the user did
/// not give. `c` already holds a flag that the user gave
/// ([`crate::config_file::load`]), so a key of `c` wins over the value of
/// `command`, which is then a default of clap. `mount.follow_interval` applies
/// only with `--read-only`: a writable mount has no follow interval. A command
/// other than `mount` does not change.
pub fn with_config(command: Cmd, c: &MountConfig) -> Cmd {
    match command {
        Cmd::Mount { mountpoint, store, noatime, cache_size, allow_other, wal_strategy, backend, force, commit_interval, gc_interval, compression, hash, chunk_profile, dirty_budget, dirty_limit, dirty_idle, dirty_expire, meta_cache_size, workers, root, commit, temp, force_takeover, read_only, follow_interval } => Cmd::Mount {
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
        },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use slicefs_cli::cli::Cli;

    fn mount_cmd(extra: &[&str]) -> Cmd {
        let args: Vec<&str> = ["slicefs", "mount", "/mnt", "--store", "/s"].into_iter().chain(extra.iter().copied()).collect();
        Cli::try_parse_from(args).unwrap().command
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

    #[test]
    fn another_command_does_not_change() {
        let cmd = Cli::try_parse_from(["slicefs", "stats", "/s"]).unwrap().command;
        let c = MountConfig { commit_interval: Some(10), ..MountConfig::default() };
        assert!(matches!(with_config(cmd, &c), Cmd::Stats { .. }));
    }
}
