//! Command-line interface definitions for the `slicefs` binary.
//!
//! Provides a clap-derived [`Cli`] struct with subcommands:
//! - `mount`    — mount a SliceFS volume at a mountpoint
//! - `unmount`  — unmount a SliceFS volume
//! - `seed`     — ingest files from a source directory into a store
//! - `gc`       — run offline garbage collection
//! - `snapshot` — create, list, and switch snapshots
//! - `stats`    — show store statistics (dedup ratio, block counts, etc.)
//! - `scrub`    — check every stored object and list the files that a bad
//!   object damages

use std::path::PathBuf;

use chunk_store::ChunkProfile;
use crate::content::SaltOpt;
use clap::{Parser, Subcommand};

/// The exit status block of `slicefs scrub --help` (clap prints it as is,
/// after the options). `docs/user/scrub.md` has the same block.
pub const SCRUB_EXIT_HELP: &str = "\
Exit status:
  0    the store is clean
  1    damage found: a bad object, or a metadata node that cannot be read
  2    scrub could not run: no store, a legacy store, a refused header,
       segments that do not load, or no temp folder in <store>/gc-tmp
  101  an internal error (a panic); Rust prints the cause";

/// SliceFS deduplicating filesystem
#[derive(Parser, Debug)]
#[command(name = "slicefs", version, about = "SliceFS deduplicating filesystem")]
pub struct Cli {
    /// Output structured JSON instead of human-readable text.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Cmd,
}

/// Subcommands available via the `slicefs` binary.
#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Mount a SliceFS store at the given mountpoint.
    Mount {
        /// Directory to mount the filesystem at.
        mountpoint: PathBuf,
        /// Path to the SliceFS block store directory.
        #[arg(long)]
        store: PathBuf,
        /// Do not update access times (recommended for dedup workloads).
        #[arg(long, default_value_t = true)]
        noatime: bool,
        /// Accepted for compatibility; it has no effect now (there is no read cache).
        #[arg(long, default_value_t = 0)]
        cache_size: usize,
        /// Allow other users to access the mount (passes allow_other to FUSE).
        #[arg(long, default_value_t = false)]
        allow_other: bool,
        /// WAL durability strategy: per-op, periodic, flush-on-fsync, or no-wal.
        ///
        /// - per-op (default): each completed request is written to the log file
        ///   at once, so it survives a crash of the daemon; fsync, fsyncdir or a
        ///   commit makes it survive a power loss (POSIX rules)
        /// - flush-on-fsync: keep up to 4 MiB of records in RAM; write them to
        ///   the log at fsync, at a commit, or when they pass 4 MiB
        /// - periodic: as flush-on-fsync, and also sync the log every 5 s
        /// - no-wal: no request log; commits and ref changes are still written
        ///   and synced, requests since the last commit are lost on a crash
        ///
        /// After a crash with no fsync, flush-on-fsync and periodic can lose up
        /// to the last 4 MiB of records, and a file can come back shorter: a
        /// correct first part of the data that was written.
        #[arg(long, value_name = "STRATEGY", value_parser = ["per-op", "flush-on-fsync", "periodic", "no-wal"])]
        wal_strategy: Option<String>,
        /// Mount a specific snapshot read-only (by version number or name).
        #[arg(long)]
        snapshot: Option<String>,
        /// Automatically create a snapshot on clean unmount.
        #[arg(long, default_value_t = false)]
        auto_snapshot: bool,
        /// FUSE-T backend (macOS): fskit, the default and only backend.
        /// Needs the FUSE-T extension enabled in System Settings.
        #[arg(long, value_name = "BACKEND")]
        backend: Option<String>,
        /// Accepted for compatibility; currently has no effect (no backend is blocked).
        #[arg(long, default_value_t = false)]
        force: bool,
        /// Commit metadata every SECS seconds while mounted, when something
        /// changed (0 = only at unmount). A commit also syncs the write log.
        /// With per-op (the default), a crash of the daemon loses no
        /// completed request; a power loss can lose the changes of about the
        /// last SECS seconds that no fsync synced. With no-wal, a crash of
        /// the daemon can also lose that much.
        #[arg(long, value_name = "SECS", default_value_t = crate::commit_timer::DEFAULT_COMMIT_INTERVAL_SECS)]
        commit_interval: u64,
        /// GC the stored objects while mounted: at most every SECS seconds,
        /// only when something was committed since the last GC, and with a
        /// gap of at least 10 times the last GC's duration
        /// (0 = only when `slicefs gc` asks for one). With less than 5 % free
        /// disk space, a GC starts at once, without this wait, while GCs free
        /// at least 1 MiB. A failed GC backs off (1 s, 2 s, 4 s, ... up to SECS).
        #[arg(long, value_name = "SECS", default_value_t = crate::online_gc::DEFAULT_GC_INTERVAL_SECS)]
        gc_interval: u64,
        /// Compression of new file data in this mount: `zstd`, `zstd:LEVEL`
        /// (1-22) or `none`. Data already stored keeps its form, so this can
        /// change at each mount.
        #[arg(long, value_name = "SPEC", default_value = "zstd:3", value_parser = crate::content::parse_compression)]
        compression: i32,
        /// Hash of the IDs of new objects (`blake3-256`). Default: the hash
        /// that the store records (blake3-256 for a new store). A new hash is
        /// recorded; objects of the old hash stay readable.
        #[arg(long, value_name = "NAME", value_parser = crate::content::parse_hash)]
        hash: Option<String>,
        /// Refuse the mount when the store has another chunk profile
        /// (MIN/AVG/MAX in KiB, MAX at most 1024, for example 16/64/256).
        /// Default: the profile that the store records. A mount does not
        /// make a store, so it never sets the profile: `slicefs seed` does.
        #[arg(long, value_name = "MIN/AVG/MAX", value_parser = crate::content::parse_chunk_profile)]
        chunk_profile: Option<ChunkProfile>,
        /// Most dirty file data (data that is not stored yet) of all open
        /// files together. This is memory that the daemon may use. SIZE is
        /// bytes, or a number with K, M or G (1024-based). Default 64M, at
        /// least 4M, no upper bound. A writer over it waits up to 200 ms for
        /// the background flusher, then stores part of its own file. Below
        /// 64M, a file that is written from start to end with out-of-order
        /// writes (a stream) can become a file changed in place (an
        /// overlay) when the total reaches the budget.
        #[arg(long, value_name = "SIZE", default_value = "64M", value_parser = crate::content::parse_dirty_bytes)]
        dirty_budget: usize,
        /// Most dirty file data of one file that is changed in place (an
        /// overlay). SIZE is bytes, or a number with K, M or G (1024-based).
        /// Default 32M, or --dirty-budget if that is less. At least 4M, not
        /// above --dirty-budget. A file that is written from start to end
        /// (a stream) can also hold out-of-order writes up to a fixed
        /// 64 MiB window, whatever this limit is.
        #[arg(long, value_name = "SIZE", value_parser = crate::content::parse_dirty_bytes)]
        dirty_limit: Option<usize>,
        /// Store the dirty data of a file after SECS seconds with no write
        /// to it (default 5, at least 1).
        #[arg(long, value_name = "SECS", default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=u64::MAX / 1000))]
        dirty_idle: u64,
        /// Store dirty data that is SECS seconds old (default 30, at least
        /// 1). A file that is written with no pause of 300 ms or more is
        /// kept under its limit by its own writer instead.
        #[arg(long, value_name = "SECS", default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..=u64::MAX / 1000))]
        dirty_expire: u64,
        /// Byte cap of the metadata node cache (the decoded nodes of the
        /// metadata trees). This is memory that the daemon may use, beside
        /// --dirty-budget. SIZE is bytes, or a number with K, M or G
        /// (1024-based). Default 64M. A small cap makes metadata reads
        /// slower; it does not change any result.
        #[arg(long, value_name = "SIZE", default_value = "64M", value_parser = crate::content::parse_meta_cache_bytes)]
        meta_cache_size: usize,
        /// Request worker threads. Default on Linux: half the CPUs, at least
        /// 1 and at most 8; default on macOS: 1. With 1, each request runs
        /// on the FUSE reader thread. At least 1; an explicit value above 8
        /// is allowed.
        #[arg(long, value_name = "N", value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..))]
        workers: Option<usize>,
    },

    /// Unmount a SliceFS filesystem mounted at the given path.
    Unmount {
        /// Mountpoint to unmount.
        mountpoint: PathBuf,
        /// Path to the SliceFS store (optional; enables mount.lock cleanup).
        #[arg(long)]
        store: Option<PathBuf>,
    },

    /// Seed a source directory tree into a SliceFS block store.
    Seed {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// Source directory to ingest.
        source_dir: PathBuf,
        /// Hash of the IDs of new objects (`blake3-256`). Default: the hash
        /// that the store records (blake3-256 for a new store). A new hash is
        /// recorded; objects of the old hash stay readable.
        #[arg(long, value_name = "NAME", value_parser = crate::content::parse_hash)]
        hash: Option<String>,
        /// The FastCDC chunk sizes of a new store: MIN/AVG/MAX in KiB,
        /// powers of two, MAX at most 1024 (for example 16/64/256). Default
        /// 4/8/32. The profile is fixed when the store is made, so a store
        /// with another profile is refused.
        #[arg(long, value_name = "MIN/AVG/MAX", value_parser = crate::content::parse_chunk_profile)]
        chunk_profile: Option<ChunkProfile>,
        /// A per-store salt for the cut points of the metadata trees of a
        /// new store: `random` (32 bytes from /dev/urandom) or 64 lowercase
        /// hex digits. Default: no salt, so equal metadata gives equal tree
        /// nodes in every store. The salt is fixed when the store is made;
        /// an existing store refuses another salt.
        #[arg(long, value_name = "random|HEX", value_parser = crate::content::parse_boundary_salt)]
        boundary_salt: Option<SaltOpt>,
    },

    /// Run offline garbage collection on a SliceFS block store.
    ///
    /// On a mounted store, this asks the GC thread of the mount to run the
    /// GC and waits for the result.
    Gc {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// Full GC: compact every pack with a dead record and punch no
        /// holes, so every dead object goes. Slower than the normal GC,
        /// which punches mostly live packs and can leave dead records that
        /// no whole 4 KiB block holds. RAM: both modes have an exact mark
        /// in sorted temp files in the store, so RAM does not grow with the
        /// file or snapshot count. Disk: no temp file while the keys fit in
        /// a 4 MiB buffer; else about 33 bytes per key per root (about 3
        /// keys per file), up to twice that at the last merge, and the
        /// exact mark (about 33 bytes per object, up to twice that). With
        /// less free space than that (plus a reserve of 1 %, at least 64
        /// MiB), the GC marks in RAM instead: no temp file, about 4.7 bits
        /// per object (at most a quarter of the RAM, 64 MiB to 4 GiB; a
        /// larger store runs in up to 64 passes). It frees space mostly by
        /// punching holes.
        #[arg(long)]
        full: bool,
    },

    /// Convert an offline store to another hash: rewrite every live
    /// object, switch the root and every snapshot in one step, record the
    /// hash, and free the old objects with a full GC. The store must not be
    /// mounted.
    Rehash {
        /// The target hash, for example sha256 or blake3-256.
        #[arg(long, value_name = "NAME", value_parser = crate::content::parse_hash)]
        to: String,
        /// Walk and verify the store and report what a real run would
        /// rewrite; write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Path to the SliceFS block store directory.
        store: PathBuf,
    },

    /// Manage snapshots for a SliceFS block store.
    ///
    /// Snapshots capture an immutable point-in-time view of the filesystem.
    /// The store must NOT be mounted when running snapshot commands.
    Snapshot {
        #[command(subcommand)]
        action: SnapshotAction,
    },

    /// Show store statistics: dedup ratio, block counts, snapshot info, refcount distribution.
    ///
    /// Works on both mounted and unmounted stores (read-only scan).
    Stats {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
    },

    /// Check every stored object and list the files that a bad object damages.
    ///
    /// It reads each object of the live root and of each snapshot once and
    /// checks its CRC and its hash. When it finds damage, it walks the
    /// directories again and prints the paths that use each bad object. On a
    /// mounted store, writes that are not committed yet are not checked.
    #[command(after_help = SCRUB_EXIT_HELP)]
    Scrub {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
    },
}

impl Cmd {
    /// The dirty-data values of `slicefs mount` (not checked; see
    /// `DirtyConfig::check`). With no `--dirty-limit`, the limit is
    /// `DIRTY_LIMIT`, or the budget if that is less. `None` for another
    /// subcommand.
    pub fn dirty_config(&self) -> Option<crate::filesystem::DirtyConfig> {
        match self {
            Cmd::Mount { dirty_budget, dirty_limit, dirty_idle, dirty_expire, .. } => Some(crate::filesystem::DirtyConfig {
                budget: *dirty_budget,
                limit: dirty_limit.unwrap_or(crate::filesystem::DIRTY_LIMIT.min(*dirty_budget)),
                idle_secs: *dirty_idle,
                expire_secs: *dirty_expire,
            }),
            _ => None,
        }
    }
}

/// Snapshot subcommands.
#[derive(Subcommand, Debug)]
pub enum SnapshotAction {
    /// Create a new snapshot of the current committed state.
    Create {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// Optional human-readable name/tag for the snapshot.
        #[arg(long)]
        name: Option<String>,
    },
    /// List all snapshots in the store.
    List {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
    },
    /// Switch the live filesystem root to a snapshot's root.
    ///
    /// Automatically saves the current state as an auto-snapshot before switching.
    Switch {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// Snapshot version number or name to switch to.
        version_or_name: String,
    },
    /// Delete a snapshot. The store must be unmounted.
    ///
    /// Only the snapshot record goes; the next `slicefs gc` (or the online GC
    /// of a mount) frees the objects that no other root uses. The live tree
    /// and the other snapshots do not change. A crash leaves the snapshot
    /// present or deleted, never half.
    Delete {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// Snapshot version number or name to delete.
        version_or_name: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mount_refuses_an_unknown_wal_strategy() {
        for good in ["per-op", "flush-on-fsync", "periodic", "no-wal"] {
            assert!(Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--wal-strategy", good]).is_ok(), "{good}");
        }
        for bad in ["perop", "FLUSH-ON-FSYNC", ""] {
            let err = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--wal-strategy", bad]).map(|_| ()).expect_err(bad);
            assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue, "{bad}");
        }
    }

    #[test]
    fn test_mount_basic() {
        let cli = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data"]).unwrap();
        match cli.command {
            Cmd::Mount { mountpoint, store, .. } => {
                assert_eq!(mountpoint, PathBuf::from("/mnt"));
                assert_eq!(store, PathBuf::from("/data"));
            }
            _ => panic!("expected Mount"),
        }
    }

    #[test]
    fn test_unmount() {
        let cli = Cli::try_parse_from(["slicefs", "unmount", "/mnt"]).unwrap();
        match cli.command {
            Cmd::Unmount { mountpoint, store } => {
                assert_eq!(mountpoint, PathBuf::from("/mnt"));
                assert!(store.is_none());
            }
            _ => panic!("expected Unmount"),
        }
    }

    #[test]
    fn test_unmount_with_store() {
        let cli =
            Cli::try_parse_from(["slicefs", "unmount", "/mnt", "--store", "/data"]).unwrap();
        match cli.command {
            Cmd::Unmount { mountpoint, store } => {
                assert_eq!(mountpoint, PathBuf::from("/mnt"));
                assert_eq!(store.as_deref(), Some(PathBuf::from("/data").as_path()));
            }
            _ => panic!("expected Unmount with --store"),
        }
    }

    #[test]
    fn test_seed() {
        let cli = Cli::try_parse_from(["slicefs", "seed", "/data", "/src"]).unwrap();
        match cli.command {
            Cmd::Seed { store, source_dir, hash, chunk_profile, boundary_salt } => {
                assert_eq!(store, PathBuf::from("/data"));
                assert_eq!(source_dir, PathBuf::from("/src"));
                assert!(hash.is_none(), "no --hash: keep the store's recorded hash");
                assert!(chunk_profile.is_none(), "no --chunk-profile: keep the store's recorded profile");
                assert!(boundary_salt.is_none(), "no --boundary-salt: no salt for a new store, the recorded one otherwise");
            }
            _ => panic!("expected Seed"),
        }
    }

    /// `--hash` takes a known hash name; an unknown one is refused with the
    /// list of the known names.
    #[test]
    fn test_hash_flag() {
        let cli = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--hash", "blake3-256"]).unwrap();
        match cli.command {
            Cmd::Mount { hash, .. } => assert_eq!(hash.as_deref(), Some("blake3-256")),
            _ => panic!("expected Mount"),
        }
        let cli = Cli::try_parse_from(["slicefs", "seed", "/data", "/src", "--hash", "blake3-256"]).unwrap();
        match cli.command {
            Cmd::Seed { hash, .. } => assert_eq!(hash.as_deref(), Some("blake3-256")),
            _ => panic!("expected Seed"),
        }
        for args in [
            &["slicefs", "mount", "/mnt", "--store", "/data", "--hash", "md5"][..],
            &["slicefs", "seed", "/data", "/src", "--hash", "md5"][..],
        ] {
            let err = Cli::try_parse_from(args).expect_err("an unknown hash is refused").to_string();
            assert!(err.contains("unknown hash \"md5\"") && err.contains("blake3-256"), "{err}");
        }
    }

    /// `--boundary-salt` takes `random` or 64 lowercase hex digits on seed
    /// only; anything else is refused at parse.
    #[test]
    fn test_boundary_salt_flag() {
        let salt = |v: &str| match Cli::try_parse_from(["slicefs", "seed", "/data", "/src", "--boundary-salt", v]).unwrap().command {
            Cmd::Seed { boundary_salt, .. } => boundary_salt,
            _ => panic!("expected Seed"),
        };
        assert_eq!(salt("random"), Some(SaltOpt::Random));
        let hex = "0123456789abcdef".repeat(4);
        assert_eq!(salt(&hex), Some(SaltOpt::Value([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef].repeat(4).try_into().unwrap())));
        assert_eq!(SaltOpt::Value([0xab; 32]).to_string(), "ab".repeat(32));
        assert_eq!(SaltOpt::Random.to_string(), "random");
        let cli = Cli::try_parse_from(["slicefs", "seed", "/data", "/src"]).unwrap();
        assert!(matches!(cli.command, Cmd::Seed { boundary_salt: None, .. }));
        for bad in ["", &hex[..63], &(hex.clone() + "0"), &hex.to_uppercase(), &format!("g{}", &hex[1..]), "Random"] {
            let err = Cli::try_parse_from(["slicefs", "seed", "/data", "/src", "--boundary-salt", bad]).expect_err(bad).to_string();
            assert!(err.contains("invalid boundary salt"), "{bad:?}: {err}");
        }
        assert!(Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--boundary-salt", "random"]).is_err(), "mount has no --boundary-salt");
    }

    /// `--chunk-profile` takes MIN/AVG/MAX in KiB on seed and mount; a bad
    /// profile is refused at parse.
    #[test]
    fn test_chunk_profile_flag() {
        let cli = Cli::try_parse_from(["slicefs", "seed", "/data", "/src", "--chunk-profile", "16/64/256"]).unwrap();
        match cli.command {
            Cmd::Seed { chunk_profile, .. } => assert_eq!(chunk_profile, Some(ChunkProfile::new(16384, 65536, 262144).unwrap())),
            _ => panic!("expected Seed"),
        }
        let cli = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--chunk-profile", "4/8/32"]).unwrap();
        match cli.command {
            Cmd::Mount { chunk_profile, .. } => assert_eq!(chunk_profile, Some(ChunkProfile::DEFAULT)),
            _ => panic!("expected Mount"),
        }
        let cli = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data"]).unwrap();
        match cli.command {
            Cmd::Mount { chunk_profile, .. } => assert!(chunk_profile.is_none()),
            _ => panic!("expected Mount"),
        }
        for value in ["16/64", "12/24/48"] {
            for args in [
                &["slicefs", "mount", "/mnt", "--store", "/data", "--chunk-profile", value][..],
                &["slicefs", "seed", "/data", "/src", "--chunk-profile", value][..],
            ] {
                let err = Cli::try_parse_from(args).expect_err("a bad profile is refused").to_string();
                assert!(err.contains("chunk profile"), "{value}: {err}");
                if value == "16/64" {
                    assert!(err.contains("MIN/AVG/MAX"), "{err}");
                }
            }
        }
    }

    /// The dirty values of `slicefs mount ... extra`, as the mount gets them.
    fn dirty_config(extra: &[&str]) -> Result<crate::filesystem::DirtyConfig, String> {
        let args: Vec<&str> = ["slicefs", "mount", "/mnt", "--store", "/data"].into_iter().chain(extra.iter().copied()).collect();
        let cli = Cli::try_parse_from(&args).map_err(|e| e.to_string())?;
        Ok(cli.command.dirty_config().expect("expected Mount"))
    }

    /// The budget and the limit of `slicefs mount ... extra`.
    fn dirty_sizes(extra: &[&str]) -> Result<(usize, usize), String> {
        dirty_config(extra).map(|c| (c.budget, c.limit))
    }

    /// With no --dirty-limit, the limit is 32M, or the budget if that is
    /// less. An explicit limit above the budget is still refused.
    #[test]
    fn a_small_budget_alone_gives_a_limit_of_the_budget() {
        let mib = 1 << 20;
        let cfg = dirty_config(&["--dirty-budget", "16M"]).unwrap();
        assert_eq!((cfg.budget, cfg.limit), (16 * mib, 16 * mib), "{cfg:?}");
        assert_eq!(cfg.check(), Ok(()), "--dirty-budget 16M alone is accepted");
        assert_eq!(dirty_sizes(&["--dirty-budget", "4M"]), Ok((4 * mib, 4 * mib)));
        assert_eq!(dirty_sizes(&["--dirty-budget", "128M"]), Ok((128 * mib, 32 * mib)));
        let cfg = dirty_config(&["--dirty-budget", "16M", "--dirty-limit", "32M"]).unwrap();
        assert!(cfg.check().is_err(), "an explicit limit above the budget is refused: {cfg:?}");
    }

    /// With no option, the values are the constants of the file system.
    #[test]
    fn dirty_size_defaults_are_the_constants() {
        use crate::filesystem::{DIRTY_BUDGET, DIRTY_LIMIT};
        assert_eq!(dirty_sizes(&[]), Ok((DIRTY_BUDGET, DIRTY_LIMIT)));
        assert_eq!((DIRTY_BUDGET, DIRTY_LIMIT), (67108864, 33554432));
    }

    #[test]
    fn dirty_size_options_parse() {
        for (b, l) in [("8M", "4M"), ("8388608", "4194304")] {
            let got = dirty_sizes(&["--dirty-budget", b, "--dirty-limit", l]);
            assert_eq!(got, Ok((8 << 20, 4 << 20)), "--dirty-budget {b} --dirty-limit {l}");
        }
        for extra in [&["--dirty-budget", "-5"][..], &["--dirty-budget=-5"], &["--dirty-limit", "0"], &["--dirty-limit", "3M"]] {
            assert!(dirty_sizes(extra).is_err(), "{extra:?} is refused");
        }
    }

    /// The idle and expire times of `slicefs mount ... extra`.
    fn dirty_times(extra: &[&str]) -> Result<(u64, u64), String> {
        let args: Vec<&str> = ["slicefs", "mount", "/mnt", "--store", "/data"].into_iter().chain(extra.iter().copied()).collect();
        match Cli::try_parse_from(&args).map_err(|e| e.to_string())?.command {
            Cmd::Mount { dirty_idle, dirty_expire, .. } => Ok((dirty_idle, dirty_expire)),
            _ => panic!("expected Mount"),
        }
    }

    #[test]
    fn dirty_time_options_parse() {
        let def = crate::filesystem::DirtyConfig::default();
        assert_eq!(dirty_times(&[]), Ok((5, 30)));
        assert_eq!((def.idle_secs, def.expire_secs), (5, 30), "the defaults are the constants");
        assert_eq!(dirty_times(&["--dirty-idle", "7", "--dirty-expire", "60"]), Ok((7, 60)));
        let max = (u64::MAX / 1000).to_string();
        assert_eq!(dirty_times(&["--dirty-expire", &max]), Ok((5, u64::MAX / 1000)));
        let over = (u64::MAX / 1000 + 1).to_string();
        for opt in ["--dirty-idle", "--dirty-expire"] {
            for v in ["0", "-1", over.as_str()] {
                assert!(dirty_times(&[opt, v]).is_err(), "{opt} {v} is refused");
            }
        }
    }

    /// The `--meta-cache-size` value of `slicefs mount ... extra`.
    fn meta_cache_size(extra: &[&str]) -> Result<usize, String> {
        let args: Vec<&str> = ["slicefs", "mount", "/mnt", "--store", "/data"].into_iter().chain(extra.iter().copied()).collect();
        match Cli::try_parse_from(&args).map_err(|e| e.to_string())?.command {
            Cmd::Mount { meta_cache_size, .. } => Ok(meta_cache_size),
            _ => panic!("expected Mount"),
        }
    }

    #[test]
    fn meta_cache_size_default_is_64_mib() {
        assert_eq!(meta_cache_size(&[]), Ok(64 << 20));
        assert_eq!(meta_cache_size(&[]), Ok(metadata::store_io::NODE_CACHE_BYTES));
    }

    #[test]
    fn meta_cache_size_option_parses() {
        assert_eq!(meta_cache_size(&["--meta-cache-size", "1M"]), Ok(1 << 20));
        assert_eq!(meta_cache_size(&["--meta-cache-size", "512"]), Ok(512));
        assert_eq!(meta_cache_size(&["--meta-cache-size=2G"]), Ok(2 << 30));
    }

    #[test]
    fn meta_cache_size_bad_values_are_usage_errors() {
        for v in ["0", "-1", "1.5M", "64X", "", "M", "99999999999G"] {
            assert!(meta_cache_size(&["--meta-cache-size", v]).is_err(), "{v:?} is refused");
        }
    }

    #[test]
    fn test_mount_extra_options() {
        let cli = Cli::try_parse_from([
            "slicefs",
            "mount",
            "/mnt",
            "--store",
            "/data",
            "--noatime",
            "--cache-size",
            "1048576",
        ])
        .unwrap();
        match cli.command {
            Cmd::Mount { mountpoint, store, noatime, cache_size, .. } => {
                assert_eq!(mountpoint, PathBuf::from("/mnt"));
                assert_eq!(store, PathBuf::from("/data"));
                assert!(noatime);
                assert_eq!(cache_size, 1048576);
            }
            _ => panic!("expected Mount"),
        }
    }

    // ── Snapshot CLI tests ───────────────────────────────────────────────────

    #[test]
    fn test_snapshot_create_no_name() {
        let cli = Cli::try_parse_from(["slicefs", "snapshot", "create", "/data"]).unwrap();
        match cli.command {
            Cmd::Snapshot { action: SnapshotAction::Create { store, name } } => {
                assert_eq!(store, PathBuf::from("/data"));
                assert!(name.is_none());
            }
            _ => panic!("expected Snapshot::Create"),
        }
    }

    #[test]
    fn test_snapshot_create_with_name() {
        let cli = Cli::try_parse_from([
            "slicefs", "snapshot", "create", "/data", "--name", "release-1.0",
        ])
        .unwrap();
        match cli.command {
            Cmd::Snapshot { action: SnapshotAction::Create { store, name } } => {
                assert_eq!(store, PathBuf::from("/data"));
                assert_eq!(name.as_deref(), Some("release-1.0"));
            }
            _ => panic!("expected Snapshot::Create with name"),
        }
    }

    #[test]
    fn test_snapshot_list() {
        let cli = Cli::try_parse_from(["slicefs", "snapshot", "list", "/data"]).unwrap();
        match cli.command {
            Cmd::Snapshot { action: SnapshotAction::List { store } } => {
                assert_eq!(store, PathBuf::from("/data"));
            }
            _ => panic!("expected Snapshot::List"),
        }
    }

    #[test]
    fn test_snapshot_switch_by_version() {
        let cli =
            Cli::try_parse_from(["slicefs", "snapshot", "switch", "/data", "3"]).unwrap();
        match cli.command {
            Cmd::Snapshot { action: SnapshotAction::Switch { store, version_or_name } } => {
                assert_eq!(store, PathBuf::from("/data"));
                assert_eq!(version_or_name, "3");
            }
            _ => panic!("expected Snapshot::Switch"),
        }
    }

    #[test]
    fn test_snapshot_switch_by_name() {
        let cli = Cli::try_parse_from([
            "slicefs", "snapshot", "switch", "/data", "release-1.0",
        ])
        .unwrap();
        match cli.command {
            Cmd::Snapshot { action: SnapshotAction::Switch { store, version_or_name } } => {
                assert_eq!(store, PathBuf::from("/data"));
                assert_eq!(version_or_name, "release-1.0");
            }
            _ => panic!("expected Snapshot::Switch by name"),
        }
    }

    #[test]
    fn test_mount_with_snapshot_flag() {
        let cli = Cli::try_parse_from([
            "slicefs", "mount", "/mnt", "--store", "/data", "--snapshot", "3",
        ])
        .unwrap();
        match cli.command {
            Cmd::Mount { snapshot, auto_snapshot, .. } => {
                assert_eq!(snapshot.as_deref(), Some("3"));
                assert!(!auto_snapshot);
            }
            _ => panic!("expected Mount with --snapshot"),
        }
    }

    #[test]
    fn test_mount_with_auto_snapshot_flag() {
        let cli = Cli::try_parse_from([
            "slicefs", "mount", "/mnt", "--store", "/data", "--auto-snapshot",
        ])
        .unwrap();
        match cli.command {
            Cmd::Mount { snapshot, auto_snapshot, .. } => {
                assert!(snapshot.is_none());
                assert!(auto_snapshot);
            }
            _ => panic!("expected Mount with --auto-snapshot"),
        }
    }

    // ── Stats / Scrub / JSON CLI tests ───────────────────────────────────────

    #[test]
    fn test_stats_subcommand() {
        let cli = Cli::try_parse_from(["slicefs", "stats", "/data"]).unwrap();
        match cli.command {
            Cmd::Stats { store } => {
                assert_eq!(store, PathBuf::from("/data"));
            }
            _ => panic!("expected Stats"),
        }
    }

    #[test]
    fn test_scrub_subcommand() {
        let cli = Cli::try_parse_from(["slicefs", "scrub", "/data"]).unwrap();
        match cli.command {
            Cmd::Scrub { store } => {
                assert_eq!(store, PathBuf::from("/data"));
            }
            _ => panic!("expected Scrub"),
        }
    }

    #[test]
    fn test_json_flag_global() {
        let cli = Cli::try_parse_from(["slicefs", "--json", "stats", "/data"]).unwrap();
        assert!(cli.json, "expected --json to be true");
        match cli.command {
            Cmd::Stats { store } => {
                assert_eq!(store, PathBuf::from("/data"));
            }
            _ => panic!("expected Stats"),
        }
    }

    #[test]
    fn test_json_flag_after_subcommand() {
        // Global flags work after the subcommand name too.
        let cli = Cli::try_parse_from(["slicefs", "stats", "--json", "/data"]).unwrap();
        assert!(cli.json, "expected --json to be true");
        match cli.command {
            Cmd::Stats { store } => {
                assert_eq!(store, PathBuf::from("/data"));
            }
            _ => panic!("expected Stats after --json"),
        }
    }

    #[test]
    fn test_no_json_flag_default() {
        let cli = Cli::try_parse_from(["slicefs", "stats", "/data"]).unwrap();
        assert!(!cli.json, "expected --json to default to false");
    }

    /// The `--workers` value of `slicefs mount` with `extra` options.
    fn workers(extra: &[&str]) -> Result<Option<usize>, clap::Error> {
        let mut args = vec!["slicefs", "mount", "/mnt", "--store", "/data"];
        args.extend_from_slice(extra);
        match Cli::try_parse_from(args)?.command {
            Cmd::Mount { workers, .. } => Ok(workers),
            _ => panic!("expected Mount"),
        }
    }

    #[test]
    fn workers_flag_parses() {
        assert_eq!(workers(&["--workers", "4"]).unwrap(), Some(4));
    }

    #[test]
    fn workers_zero_is_refused() {
        let e = workers(&["--workers", "0"]).expect_err("--workers 0 is refused");
        assert_eq!(e.kind(), clap::error::ErrorKind::ValueValidation, "{e}");
    }

    #[test]
    fn workers_absent_is_none() {
        assert_eq!(workers(&[]).unwrap(), None);
    }

    #[test]
    fn workers_above_eight_is_accepted() {
        assert_eq!(workers(&["--workers", "16"]).unwrap(), Some(16));
    }

    #[test]
    fn rehash_parses_to_and_dry_run() {
        let cli = Cli::try_parse_from(["slicefs", "rehash", "--to", "sha256", "./s"]).unwrap();
        match cli.command {
            Cmd::Rehash { to, dry_run, store } => assert_eq!((to.as_str(), dry_run, store), ("sha256", false, PathBuf::from("./s"))),
            _ => panic!("expected Rehash"),
        }
        let cli = Cli::try_parse_from(["slicefs", "rehash", "--to", "blake3-256", "--dry-run", "./s"]).unwrap();
        match cli.command {
            Cmd::Rehash { to, dry_run, .. } => assert_eq!((to.as_str(), dry_run), ("blake3-256", true)),
            _ => panic!("expected Rehash"),
        }
    }

    /// `--to` is required and takes a known hash name.
    #[test]
    fn rehash_refuses_an_unknown_hash() {
        let err = Cli::try_parse_from(["slicefs", "rehash", "--to", "md5", "./s"]).expect_err("an unknown hash is refused").to_string();
        assert!(err.contains("unknown hash \"md5\"") && err.contains("sha256"), "{err}");
        Cli::try_parse_from(["slicefs", "rehash", "./s"]).expect_err("--to is required");
    }
}
