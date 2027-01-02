//! Command-line interface definitions for the `slicefs` binary.
//!
//! Provides a clap-derived [`Cli`] struct with subcommands:
//! - `mount`    — mount a SliceFS volume at a mountpoint
//! - `unmount`  — unmount a SliceFS volume
//! - `store`    — `store create` makes a new store (its header only)
//! - `seed`     — ingest files from a source directory into a store
//! - `gc`       — run the ref expiry pass and the engine collector
//! - `rehash`   — write a copy of a store with another hash or chunk profile
//! - `stats`    — show store statistics (dedup ratio, block counts, etc.)
//! - `scrub`    — check objects reachable from current refs and list affected files
//! - `report`   — print facts for a bug report, with no file names, file
//!   data or paths
//! - `root`     — `root list` shows the refs of a store (branches, tags,
//!   pins); `root create` makes a branch at an empty commit
//! - `pin`      — `pin add`, `pin list` and `pin rm` keep a commit alive
//!   through GC

use std::path::PathBuf;

use chunk_store::ChunkProfile;
use metadata::names::RefKind;
use crate::content::SaltOpt;
use clap::{Parser, Subcommand};

/// The default of `--compression`. A replay outside a mount (`root commit`)
/// writes new data with it too.
pub const DEFAULT_COMPRESSION: &str = "zstd:3";

/// The exit status block of `slicefs report --help` (clap prints it as is,
/// after the options).
pub const REPORT_EXIT_HELP: &str = "\
Exit status:
  0    the report was printed
  1    the path is not a SliceFS store; the other parts were printed";

/// The exit status block of `slicefs scrub --help` (clap prints it as is,
/// after the options). `docs/user/scrub.md` has the same block.
pub const SCRUB_EXIT_HELP: &str = "\
Exit status:
  0    no damage found in the checked roots
  1    damage found: a bad object, or a metadata node that cannot be read
  2    scrub could not run: no store, a refused header, a hold that is
       lost, or no temp folder below <store>/local
  101  an internal error (a panic); Rust prints the cause";

/// The exit status block of `slicefs gc --help` (clap prints it as is, after
/// the options). `docs/user/roots.md` has the same codes.
pub const GC_EXIT_HELP: &str = "\
Exit status:
  0    gc worked, and the store-index step did not fail
  1    gc was refused or failed; or a pack does not read, or a live
       object has no pack (run slicefs scrub). The code is 1 also
       when the store-index step failed
  2    the command line is wrong
  3    the store-index step failed in a round; gc still deleted the
       packs that it chose, and the next gc tries the index step again.
       When the index step fails and the store is also busy, the code
       is 3
  75   the store is busy: no pack upload ended for the time of the
       stall limit; run gc again later";

/// The exit status block of each command that can end on a busy store
/// (owner answer Q2 of Phase 71): `mount`, `seed`, `import`, `rehash`,
/// `root commit` and `root keep` (clap prints it as is, after the
/// options). 75 is `EX_TEMPFAIL` of `sysexits.h`. `store create` has its
/// own block ([`STORE_CREATE_EXIT_HELP`]).
pub const BUSY_EXIT_HELP: &str = "\
Exit status:
  0    the command worked
  1    the command failed
  2    the command line is wrong
  75   the store is busy: no pack upload ended for the time of the
       stall limit. After a stop, the final commit of a mount uses
       mount.unmount_limit if that limit is shorter. Nothing is lost;
       run the command again later. A mount that exits 75 keeps its
       write log, and the next mount replays it";

/// The exit status block of `store create`. It has no 75: the command
/// never waits on a busy store (plan 71-16). It puts one object, and its
/// flush uploads it on the thread of the command.
pub const STORE_CREATE_EXIT_HELP: &str = "\
Exit status:
  0    the store was made, or a store with the same settings is there
  1    the command failed or was refused
  2    the command line is wrong";

/// The strategies of `--wal-strategy` and of the key `mount.wal_strategy`.
pub const WAL_STRATEGIES: [&str; 4] = ["per-op", "flush-on-fsync", "periodic", "no-wal"];

/// Parse `--wal-strategy` (and the key `mount.wal_strategy`): one of
/// [`WAL_STRATEGIES`].
pub fn parse_wal_strategy(s: &str) -> Result<String, String> {
    if WAL_STRATEGIES.contains(&s) {
        Ok(s.to_string())
    } else {
        Err(format!("unknown strategy {s:?}; use per-op, flush-on-fsync, periodic or no-wal"))
    }
}

/// Parse `--workers` (and the key `mount.workers`): a whole number, at least
/// 1 and at most `slicefs::pool::WORKERS_LIMIT`.
pub fn parse_workers(s: &str) -> Result<usize, String> {
    let limit = slicefs::pool::WORKERS_LIMIT;
    match s.parse::<usize>() {
        Ok(0) => Err("0 workers; use at least 1".to_string()),
        Ok(n) if n > limit => Err(format!("{n} workers is too many; use at most {limit}")),
        Ok(n) => Ok(n),
        Err(_) => Err(format!("invalid number {s:?}; use a whole number of at least 1")),
    }
}

/// Parse `--pools` (and the key `pools`): `true` or `false`, as every other
/// on/off key.
pub fn parse_pools(s: &str) -> Result<bool, String> {
    match s {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("invalid value {s:?}; use true or false")),
    }
}

/// Parse a number of seconds (`--commit-interval`, `--gc-interval`,
/// `--follow-interval`, `gc --grace`, `gc --name-grace` and their keys).
pub fn parse_secs(s: &str) -> Result<u64, String> {
    s.parse::<u64>().map_err(|_| format!("invalid number of seconds {s:?}; use a whole number"))
}

/// Parse `--dirty-idle` and `--dirty-expire` (and their keys): seconds, at
/// least 1 and at most `u64::MAX / 1000` (the value becomes milliseconds).
pub fn parse_secs_nonzero(s: &str) -> Result<u64, String> {
    let max = u64::MAX / 1000;
    match parse_secs(s)? {
        n @ 1.. if n <= max => Ok(n),
        n => Err(format!("{n} seconds is not in 1-{max}")),
    }
}

/// Parse `--stall-limit` and its key `mount.stall_limit`: whole seconds from 1
/// to the maximum that the pool watchdog allows. One check for the flag, the
/// variable and the key of the file.
pub fn parse_stall_limit(s: &str) -> Result<u64, String> {
    slicefs::config::check_stall_limit(parse_secs(s)?)
}

/// Parse `--step-fallback` and its key `write.step_fallback`: exactly `off`,
/// or a whole number of 1 or more (digits only, at most `u32::MAX`). One
/// check for the flag, the variable and the key of the file; the number goes
/// through `slicefs::config::check_step_fallback`, as `Config::build` does.
pub fn parse_step_fallback(s: &str) -> Result<slicefs::StepFallback, String> {
    use slicefs::StepFallback;
    const RULE: &str = "use off or a whole number of 1 or more";
    if s == "off" {
        return Ok(StepFallback::Off);
    }
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid value {s:?}; {RULE}"));
    }
    let n = s.parse::<u32>().map_err(|_| format!("{s} is too large. The largest value is {}.", u32::MAX))?;
    slicefs::config::check_step_fallback(StepFallback::After(n))
}

/// SliceFS deduplicating filesystem
#[derive(Parser, Debug)]
#[command(name = "slicefs", version, about = "SliceFS deduplicating filesystem")]
pub struct Cli {
    /// Output structured JSON instead of human-readable text.
    #[arg(long, global = true)]
    pub json: bool,

    /// The branch of the store that a command works on: the mount writes it,
    /// `gc`, `root` and `pin` commit to it, `stats` and `scrub` read it. A
    /// seed or an import never uses it: they make tags only. Default: the
    /// host name (made a valid branch name). Another live writer that holds
    /// the branch refuses a writer.
    #[arg(long, global = true, value_name = "NAME")]
    pub branch: Option<String>,

    /// The directory of this machine that holds the write log (the journal of
    /// the branch). Default: `local` in the store directory. It must be a
    /// directory on a local file system of this machine: the journal lock is a
    /// flock, and a flock over NFS or SMB is not reliable. A store
    /// `s3://BUCKET/PREFIX` has no directory of its own: it needs this option.
    /// One directory can serve many stores: each store gets a folder of its
    /// own in it.
    #[arg(long, global = true, value_name = "DIR")]
    pub local_dir: Option<std::path::PathBuf>,

    /// A file with the id of this machine: 32 hex digits, as `/etc/machine-id`.
    /// It is used only when this machine has no system machine id
    /// (`/etc/machine-id`, or the platform UUID on macOS). With an id, a mount
    /// that the machine restarted takes its branch back after one renew time.
    /// The file must be outside the store and outside the journal folder, and
    /// each machine needs its own value. The variable `SLICEFS_MACHINE_ID_FILE`
    /// gives the same when this option is not there.
    #[arg(long, global = true, value_name = "FILE")]
    pub machine_id_file: Option<std::path::PathBuf>,

    /// Reuse memory between requests (`true`, the default): the zstd
    /// contexts and the read buffers of the store. The pools keep at most 16
    /// idle zstd contexts of each kind and at most 2 MiB of idle read
    /// buffers. `false` makes a new one for each use, for A/B runs of the
    /// speed. The decoded-chunk slot stays with both values: a chunk that is
    /// larger than a READ (or that a READ ends in) is fetched and checked
    /// once and kept for the next READs of that file (the last 8 such chunks
    /// of a file; at most 64 MiB for all files together; the slot of a file
    /// is normally freed when its last handle closes). The stored bytes and
    /// the bytes that reads return are the same with both values.
    #[arg(long, global = true, value_name = "true|false", value_parser = parse_pools)]
    pub pools: Option<bool>,

    /// The URL of an S3 server that is not Amazon (for a store
    /// `s3://BUCKET/PREFIX`; the s3 feature of the build). It must have no
    /// user name and no password. The login is the standard one of AWS (the
    /// variables AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY, a profile, and so
    /// on); this program never takes a key as an option.
    #[arg(long, global = true, value_name = "URL")]
    pub s3_endpoint: Option<String>,

    /// The region of the bucket of an S3 store. Default: AWS_REGION, or the
    /// profile.
    #[arg(long, global = true, value_name = "REGION")]
    pub s3_region: Option<String>,

    /// Put the bucket into the path of the URL, not into the name of the host
    /// (most S3 servers that are not Amazon need this).
    #[arg(long, global = true)]
    pub s3_path_style: bool,

    /// Plain HTTP also to another host than this one. Anybody on the way can
    /// then read and change the data: use it only toward a test server.
    #[arg(long, global = true)]
    pub s3_allow_http: bool,

    /// A file with more certificates to trust for an S3 server.
    #[arg(long, global = true, value_name = "FILE")]
    pub s3_ca_file: Option<std::path::PathBuf>,

    /// A TOML file with configuration keys (see docs/user/config.md). A flag
    /// wins over the variable `SLICEFS_*` of its key, and the variable wins
    /// over the file. The store settings (hash, chunk profile, boundary
    /// salt; see `slicefs store create`) are not keys.
    #[arg(long, global = true, value_name = "FILE")]
    pub config: Option<std::path::PathBuf>,

    #[command(subcommand)]
    pub command: Cmd,
}

/// Subcommands available via the `slicefs` binary.
#[derive(Subcommand, Debug)]
#[allow(clippy::large_enum_variant, reason = "the parsed command line: one value for each run; `Mount` has the most flags")]
pub enum Cmd {
    /// Mount a SliceFS store at the given mountpoint.
    ///
    /// The first mount of a store on this machine becomes the store process
    /// of the store. A later mount of the same store sends a request to the
    /// store process. The store process then serves the new mount too. The
    /// later `slicefs mount` stays in the foreground until its own mount
    /// ends. The store process ends after the last mount of the store ends.
    ///
    /// Each mount has its own root (`--branch`, `--root`, `--commit` or
    /// `--temp`), its own mount point, and its own values of `--read-only`,
    /// `--follow-interval`, `--tar`, `--force-takeover`, `--hash` and
    /// `--chunk-profile`. The options that set how the store process runs are
    /// options of the whole store (for example `--local-dir`, `--workers`,
    /// `--commit-interval`, `--gc-interval`, `--compression`, `--stall-limit`
    /// and `--dirty-limit`). The first mount sets them. A later mount can give an
    /// option of the whole store as a flag, as an environment variable or as a
    /// key of the configuration file. If that value is not the value of the store
    /// process, the mount is refused. The message names the option and the two
    /// values. An option that the later mount does not give takes the value of
    /// the store process.
    ///
    /// A branch has one writable mount. When no store process of the store
    /// runs on this machine, a `--read-only` mount runs alone in its own
    /// process.
    ///
    /// SIGTERM, SIGINT or SIGHUP to the store process requests a clean unmount of every
    /// mount of the store on this machine. Each mount has 5 s to unmount before SliceFS
    /// attempts forced teardown and a final commit. A busy macOS FSKit mount may remain
    /// mounted after exit (issue #786). Programs using a stopped mount get I/O errors.
    /// The key `mount.unmount_limit` or the variable `SLICEFS_MOUNT_UNMOUNT_LIMIT` sets
    /// this wait. After a stop, the final commit gives up when no pack upload ends for
    /// that time, if that time is shorter than the stall limit. A second signal stops
    /// the process immediately. The mounts that still run get no final commit. Recorded writes
    /// replay at the next mount. A signal to a later `slicefs mount` ends only the
    /// mount of that command.
    #[command(after_help = BUSY_EXIT_HELP)]
    Mount {
        /// Directory to mount the filesystem at.
        mountpoint: PathBuf,
        /// Path to the SliceFS block store directory.
        #[arg(long)]
        store: PathBuf,
        /// Do not update access times (recommended for dedup workloads). On by
        /// default, and this flag cannot set it off: use the key
        /// `mount.noatime = false` or `SLICEFS_MOUNT_NOATIME=false`.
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
        #[arg(long, value_name = "STRATEGY", value_parser = parse_wal_strategy)]
        wal_strategy: Option<String>,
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
        #[arg(long, value_name = "SECS", default_value_t = crate::commit_timer::DEFAULT_COMMIT_INTERVAL_SECS, value_parser = parse_secs)]
        commit_interval: u64,
        /// Run the engine collector in a thread of the mount every SECS
        /// seconds (0: off). A round does what `slicefs gc` does. When another
        /// collector runs, the round is skipped with a note. Only a mount that
        /// writes runs the collector. A store process with several mounts runs one
        /// collector thread for all of them. The first mount sets the interval.
        #[arg(long, value_name = "SECS", default_value_t = 0, value_parser = parse_secs)]
        gc_interval: u64,
        /// Compression of new file data in this mount: `zstd`, `zstd:LEVEL`
        /// (1-22) or `none`. Data already stored keeps its form, so this can
        /// change at each mount. The engine has no "no compression": `none`
        /// gives the default zstd level.
        #[arg(long, value_name = "SPEC", default_value = DEFAULT_COMPRESSION, value_parser = crate::content::parse_compression)]
        compression: i32,
        /// Refuse the mount when the store has another hash (`blake3-256` or
        /// `sha256`). Default: the hash that the store records. The hash of a
        /// store is fixed when the store is made; `slicefs rehash` copies a
        /// store to another hash.
        #[arg(long, value_name = "NAME", value_parser = crate::content::parse_hash)]
        hash: Option<String>,
        /// Refuse the mount when the store has another chunk profile (MIN/AVG/MAX in
        /// KiB, MAX at most 16384, for example 16/64/256). Default: the profile that
        /// the store records. A mount does not make a store, so it never sets the
        /// profile: `slicefs store create` does.
        ///
        /// Each chunk of 1 MiB (1024 KiB) or more goes into its own object. A
        /// profile with a MIN of 1024 or more gives one object for each chunk.
        /// A profile with an AVG or MAX of 1024 or more gives one object for
        /// some chunks.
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
        #[arg(long, value_name = "SECS", default_value_t = 5, value_parser = parse_secs_nonzero)]
        dirty_idle: u64,
        /// Store dirty data that is SECS seconds old (default 30, at least
        /// 1). A file that is written with no pause of 300 ms or more is
        /// kept under its limit by its own writer instead.
        #[arg(long, value_name = "SECS", default_value_t = 30, value_parser = parse_secs_nonzero)]
        dirty_expire: u64,
        /// Byte cap of the metadata node cache (the decoded nodes of the
        /// metadata trees). This is memory that the daemon may use, beside
        /// --dirty-budget. SIZE is bytes, or a number with K, M or G
        /// (1024-based). Default 64M. A small cap makes metadata reads
        /// slower; it does not change any result.
        #[arg(long, value_name = "SIZE", default_value = "64M", value_parser = crate::content::parse_meta_cache_bytes)]
        meta_cache_size: usize,
        /// Request worker threads. Default: half the CPUs, at least 1 and at
        /// most 8 on Linux, at most 4 on macOS. With 1, each request runs
        /// on the FUSE reader thread. At least 1; an explicit value above 8
        /// is allowed.
        #[arg(long, value_name = "N", value_parser = parse_workers)]
        workers: Option<usize>,
        /// The stall limit of the store process, in whole seconds. The range
        /// is 1 to 66. The default is 60. When the store makes no progress for
        /// this time, a wait for the store ends with an error (EIO). One pack
        /// upload that ends is one step of progress. Each step starts the time
        /// again. A pack that needs more time than the limit to upload looks
        /// like no progress. A stop signal or the unmount ends the wait within
        /// one second. The maximum is 66 because the pool watchdog (the check
        /// that stops the daemon when the workers do not move) needs
        /// `SUBMIT_WAIT > 3 x stall_limit`. `SUBMIT_WAIT` is 200 s. This is an
        /// option of the whole store. A
        /// later mount with a different value is refused. The key
        /// `mount.stall_limit` or the variable `SLICEFS_MOUNT_STALL_LIMIT`
        /// also sets it.
        #[arg(long, value_name = "SECONDS", value_parser = parse_stall_limit)]
        stall_limit: Option<u64>,
        /// Step fallback of the store process. The value is `off` or a whole
        /// number N of 1 or more. There is no upper limit. The default is 3.
        ///
        /// A write runs in steps. Sometimes another request changes the same
        /// file during a step. Then the step is dropped, and the write tries
        /// it again. After N dropped steps in a row, the write runs its next
        /// step with the file locked. In that step, no other request can
        /// change the file. So contention on one file does not make the write
        /// fail. While that one step runs, other requests for the same file
        /// wait for it. Requests for other files do not wait for this step.
        /// Only the background flusher can wait for it. While the flusher
        /// waits, a write of another file can be above the dirty budget (the
        /// maximum of data in RAM that is not stored yet, for all open
        /// files). Such a write waits for a maximum of 200 ms. Then that
        /// write stores its own data.
        ///
        /// `off` keeps the old rule. A write ends with an input/output (I/O)
        /// error (`EIO`) after 16 dropped steps in a row.
        ///
        /// 0 is refused. This option is for the whole store. A later mount
        /// with a different value is refused. The key `write.step_fallback`
        /// or the variable `SLICEFS_WRITE_STEP_FALLBACK` also sets this
        /// option.
        #[arg(long, value_name = "off|N", value_parser = parse_step_fallback)]
        step_fallback: Option<slicefs::StepFallback>,
        /// The ref to mount: a branch mounts writable, a tag or a pin
        /// read-only (a write gives "Read-only file system"). A tag mount
        /// holds its commit, so the collector keeps it while the mount runs,
        /// also when the tag is deleted. A temporary branch is not mounted
        /// this way: keep it first with `slicefs root keep`.
        #[arg(long, value_name = "REF")]
        root: Option<String>,
        /// Mount the commit HASH (66 hex digits) through a new temporary
        /// branch. Needs --temp.
        #[arg(long, value_name = "HASH", requires = "temp", conflicts_with = "root")]
        commit: Option<String>,
        /// With --commit: make a temporary branch at the commit and mount it
        /// writable. A clean unmount removes the temporary branch and prints
        /// its final commit.
        #[arg(long, requires = "commit")]
        temp: bool,
        /// Take the branch at once, with no wait, from the writer that has
        /// its lease. Use it when you know that writer is dead (a mount that
        /// was killed, on a host that is lost). That writer loses the data
        /// that no commit has; its next commit fails. Without this option, a
        /// mount of a branch that another writer holds waits for that writer
        /// to renew its lease, and prints how long it waits.
        #[arg(long)]
        force_takeover: bool,
        /// Mount the branch (--branch NAME, else the branch of this host)
        /// read-only, through a reader that holds its newest commit. The
        /// mount takes no writer lease and writes no data (only the hold
        /// records of its reader), so the writer of the branch (for example
        /// on another machine) runs on. The mount
        /// shows new commits of the branch (see --follow-interval); a file
        /// that is open keeps its commit.
        #[arg(long, conflicts_with_all = ["root", "commit", "temp", "force_takeover"])]
        read_only: bool,
        /// With --read-only: look at the head of the branch every SECS seconds
        /// and show a new commit when there is one (default 10; 0 = show only
        /// the commit that the mount opened). One look reads one small record.
        /// A file that is open keeps reading the commit that it was opened
        /// on; the newest commit shows for new opens and new lookups, within
        /// SECS seconds and the attribute cache time of one second.
        #[arg(long, value_name = "SECS", requires = "read_only", value_parser = parse_secs)]
        follow_interval: Option<u64>,
        /// With --root TAG (or a pin): show one read-only file, NAME.tar,
        /// whose bytes are the stored tar view of the commit (the tag name,
        /// else the ID of the ref, with .tar). The bytes are the same as
        /// `slicefs root tar`. Reads come from the chunks of the view, and
        /// the kernel keeps what it read. A commit with no stored view is
        /// refused: make one with `slicefs seed --tar-view` or
        /// `slicefs import --tar-view`. A branch is refused.
        #[arg(long, requires = "root", conflicts_with_all = ["commit", "temp", "read_only", "follow_interval", "force_takeover"])]
        tar: bool,
        /// Debug builds only, for the POOL-03 live check: the K-th new entry
        /// of this mount (creates, mknods, symlinks and mkdirs count together)
        /// panics at its half-done point. Not shown in the help.
        #[cfg(debug_assertions)]
        #[arg(long, hide = true, value_name = "K", value_parser = clap::value_parser!(u64).range(1..))]
        test_panic_create: Option<u64>,
    },

    /// Unmount a SliceFS filesystem mounted at the given path.
    Unmount {
        /// Mountpoint to unmount.
        mountpoint: PathBuf,
        /// Path to the SliceFS store (optional). Without this option, the command
        /// finds the mount of the mount point in the open files of the daemon. Then
        /// the command waits only for the end of that mount. This is also true for
        /// the first mount point of a store process. The store process continues to
        /// serve the other mounts of the store. With this option, the command also
        /// uses the pid in the lock of the store. The command stops the wait after
        /// 30 s.
        #[arg(long)]
        store: Option<PathBuf>,
    },

    /// Make a new store: its header, with no branch and no tag.
    ///
    /// Run it once before the first `seed`, `import` or `mount`.
    Store {
        #[command(subcommand)]
        cmd: StoreCmd,
    },

    /// Seed a source directory tree into a SliceFS block store.
    ///
    /// STORE must be a store that `slicefs store create` made: it sets the
    /// store settings (hash, chunk profile, boundary salt). A path with no
    /// store is refused, and nothing is made there. The seed always makes
    /// the tag of `--name` and never a branch.
    #[command(after_help = BUSY_EXIT_HELP)]
    Seed {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// Source directory to ingest.
        source_dir: PathBuf,
        /// The name of the tag that the seed makes (a new root, with no
        /// parent). A repeat with the same name and the same tree makes
        /// nothing and exits 0. The same name with another tree is refused
        /// with exit 1, and nothing is written. A new name of a tree that a
        /// tag has already makes the new tag and names the oldest such tag
        /// in a note.
        #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
        name: String,
        /// A ref (a tag, or a branch whose head a seed made) whose snapshot
        /// object the seed reads to find objects of the store again (dedup).
        /// Repeat it for more refs, newest first. Default: none. A ref with no
        /// snapshot object is refused before anything is written. The seed
        /// prints the counts of the lookups in these snapshots on stderr.
        #[arg(long = "dedup-from", value_name = "REF", allow_hyphen_values = true)]
        dedup_from: Vec<String>,
        /// The files whose content the seed chunks and stores at the same
        /// time (at least 1). Default: the CPU count, at most 8. The root ID
        /// does not depend on it.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..))]
        jobs: Option<u16>,
        /// Also store the canonical tar of the seeded tree (a tar view) and
        /// link it from the commit. The view holds the tar headers and the
        /// IDs of the file chunks, so no file data is stored twice.
        /// `slicefs root tar` then writes these bytes with no tar work.
        #[arg(long)]
        tar_view: bool,
    },

    /// Import a tar archive into a SliceFS block store as a new root.
    ///
    /// STORE must be a store that `slicefs store create` made: a path with no
    /// store is refused, and nothing is made there. The archive (a
    /// ustar, GNU or pax tar) is read in one pass, so `-` (stdin) works. Its
    /// tree is stored as the tag of `--name`, with no parent. A later member
    /// at the same path wins. An absolute path, a `..` part, or a hard link
    /// to a path that is not in the tree yet makes the import fail, and no
    /// tag is made. The command prints the ID of the tag and its name.
    #[command(after_help = BUSY_EXIT_HELP)]
    Import {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The tar archive to read, or `-` for stdin.
        input: PathBuf,
        /// The name of the tag that the import makes (a new root, with no
        /// parent). A repeat with the same name and the same tree makes
        /// nothing and exits 0. The same name with another tree is refused
        /// with exit 1, and nothing is written. A new name of a tree that a
        /// tag has already makes the new tag and names the oldest such tag
        /// in a note.
        #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
        name: String,
        /// Also keep the bytes of the archive as a tar view of the commit:
        /// `slicefs root tar` then writes the input bytes again, the bytes
        /// after the end blocks too. The view holds the tar headers and the
        /// IDs of the file chunks, so no file data is stored twice.
        #[arg(long)]
        tar_view: bool,
        /// A ref (a tag, or a branch whose head a seed made) whose snapshot
        /// object the import reads to find objects of the store again
        /// (dedup). Repeat it for more refs, newest first. Default: none. A ref
        /// with no snapshot object is refused before anything is written. The
        /// import prints the counts of the lookups in these snapshots on
        /// stderr.
        #[arg(long = "dedup-from", value_name = "REF", allow_hyphen_values = true)]
        dedup_from: Vec<String>,
    },

    /// Run the ref expiry pass and the engine collector on a SliceFS block store.
    ///
    /// Free the space of deleted data with the engine collector.
    ///
    /// First the expiry pass: each pin and each temporary branch whose end
    /// time has passed is deleted by name. Then collector rounds: the packs
    /// that no ref and no lease reaches are deleted, the live part of a pack
    /// that is one fifth dead is copied, and small packs are put together. The
    /// command takes no lock: it is safe beside mounts of this and of other
    /// machines. Two readers of this machine stop it: a mount of a store
    /// that this release can only read, and a running `slicefs rehash` of
    /// the store. Another collector that runs makes a round
    /// skipped, with a note; that is no error.
    #[command(after_help = GC_EXIT_HELP)]
    Gc {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// Seconds between the choice of a pack and its delete. A reader with
        /// no hold can go on that long after its ref was deleted.
        #[arg(long, value_name = "SECS", default_value_t = 0, value_parser = parse_secs)]
        grace: u64,
        /// Seconds that the name of a deleted tag or branch stays taken, on
        /// the clock of this process (default 24 h).
        #[arg(long, value_name = "SECS", default_value_t = 24 * 60 * 60, value_parser = parse_secs)]
        name_grace: u64,
        /// Go on with rounds for so many seconds after a round has found
        /// nothing to do.
        #[arg(long = "for", value_name = "SECS", default_value_t = 0)]
        stay: u64,
        /// Compact a bounded batch of index deltas only; no pack scan or GC
        /// round. Repeat periodically between full collector rounds.
        #[arg(long, conflicts_with_all = ["grace", "name_grace", "stay", "rebuild_index"])]
        index_only: bool,
        /// Force a new store-index base after scrub reports index damage.
        #[arg(long, conflicts_with = "stay")]
        rebuild_index: bool,
        /// Accepted, with no effect: the engine collector has one mode.
        #[arg(long, hide = true)]
        full: bool,
    },

    /// Write a copy of a store with another hash or another chunk profile.
    ///
    /// Every live object of SRC (the head and every ref) is written into the
    /// new store DST under the new hash, cut with the new chunk profile.
    /// Before the copy, the recovery of SRC that is not done yet is completed:
    /// a write log with writes that no commit has is replayed and committed,
    /// as a mount start does. SRC is not changed in other ways. A store has
    /// one hash and one profile, so a store is never converted in place. DST
    /// is a new path, or the unfinished copy of this SRC; until the copy is
    /// done no command opens DST, and the same command run again finishes it.
    /// --to and --chunk-profile default to the values of SRC, and at least one
    /// of them must differ. A branch of SRC that a live mount holds is in use,
    /// and the command is refused.
    #[command(after_help = BUSY_EXIT_HELP)]
    Rehash {
        /// The target hash, for example sha256 or blake3-256 (default: the
        /// hash of SRC).
        #[arg(long, value_name = "NAME", value_parser = crate::content::parse_hash)]
        to: Option<String>,
        /// The target chunk profile, MIN/AVG/MAX in whole KiB, for example
        /// 16/64/256 (default: the profile of SRC).
        ///
        /// Each chunk of 1 MiB (1024 KiB) or more goes into its own object. A
        /// profile with a MIN of 1024 or more gives one object for each chunk.
        /// A profile with an AVG or MAX of 1024 or more gives one object for
        /// some chunks.
        #[arg(long, value_name = "MIN/AVG/MAX", value_parser = crate::content::parse_chunk_profile)]
        chunk_profile: Option<chunk_store::ChunkProfile>,
        /// Walk and verify SRC and report what a real run would copy; write
        /// nothing.
        #[arg(long)]
        dry_run: bool,
        /// Path to the SliceFS block store directory that is copied.
        src: PathBuf,
        /// Path of the new store (required unless --dry-run).
        dst: Option<PathBuf>,
    },

    /// Show store statistics: dedup ratio, block counts, content sharing.
    ///
    /// Works on both mounted and unmounted stores (read-only scan).
    Stats {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
    },

    /// Check objects reachable from current refs and list affected files.
    ///
    /// It checks the CRC and hash of objects reachable from the live root and each ref,
    /// once per distinct commit subject to bounded traversal caches. It does not scan
    /// every physical pack or redundant copy. When it finds damage, it walks the
    /// directories again and prints the paths that use each bad object. On a mounted
    /// store, writes that are not committed yet are not checked.
    #[command(after_help = SCRUB_EXIT_HELP)]
    Scrub {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
    },

    /// Print facts for a bug report, with no private data.
    ///
    /// The report shows the SliceFS version and git commit, the OS and the
    /// kernel, and the FUSE library and its version. It also shows the store
    /// format and flags, the numbers of `slicefs stats`, and the options of
    /// each mount of the store on this machine.
    ///
    /// The report shows no file names, no file data, and no paths. It shows
    /// no branch, tag or pin names, no host name, no user name, and no values
    /// of variables. Thus you can paste the output into an issue.
    ///
    /// SliceFS has no telemetry: this command only prints. It sends no data.
    ///
    /// A bad value in a variable `SLICEFS_*` or in the config file does not
    /// stop the report. A config file that cannot be read does not stop it
    /// either. The report runs without that value or file, and the line
    /// `config.status` is `invalid` or `unreadable`. The report does not show
    /// the value or the path. A bad value of an option on the command line is
    /// still a usage error before the report runs.
    ///
    /// The stats part has a time limit of 2 minutes. When the limit is
    /// reached, or when the stats part fails, the line `stats.status` is
    /// `timeout` or `error`, and the report shows the other facts.
    ///
    /// The list of mounts shows each mount of the store on this machine that
    /// holds its lock in `ctl/`. This includes the first mount of the store
    /// process, each mount that joined it, and a `--read-only` mount alone.
    /// The line `mount.N.role` is `first`, `joined` or `alone`. The report
    /// does not name a mount point. These mounts are not in the list of
    /// mounts: a mount of a store that this release can only read, and a
    /// mount of a store on a file system with no file locks. The line
    /// `mounts.scope: locked-only` tells you this.
    ///
    /// With `--json`, the command prints the same facts as one JSON object.
    #[command(after_help = REPORT_EXIT_HELP)]
    Report {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
    },

    /// Branches, tags and pins of a store.
    ///
    /// The commands read and change the refs in the store, also while the
    /// store is mounted. Only `root commit` goes through the mount: on a
    /// mounted store, the mount runs it.
    Root {
        #[command(subcommand)]
        cmd: RootCmd,
    },

    /// Pins keep a commit alive through GC.
    ///
    /// The commands read and change the pins in the store, also while the
    /// store is mounted.
    Pin {
        #[command(subcommand)]
        cmd: PinCmd,
    },
}

/// The kind of ref that `--kind` selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum KindArg {
    Branch,
    Tag,
    Pin,
    Temp,
}

impl KindArg {
    /// The registry kind.
    pub fn kind(self) -> RefKind {
        match self {
            KindArg::Branch => RefKind::Branch,
            KindArg::Tag => RefKind::Tag,
            KindArg::Pin => RefKind::Pin,
            KindArg::Temp => RefKind::Temp,
        }
    }
}

/// The `slicefs root` subcommands.
#[derive(Subcommand, Debug)]
pub enum RootCmd {
    /// Make a branch at an empty commit and print its ID.
    ///
    /// The new branch is an engine branch named NAME (or by its ID). It holds
    /// an empty root directory and has no parent. A name that is taken, also
    /// a deleted one that the collector has not freed, is refused, and so are
    /// the prefixes pin/, tmp/ and sys/. The command runs beside a mount.
    Create {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// A name for the branch (not empty, no leading `-`, no control character, at
        /// most 255 bytes, not the text of an ID); encoded backend key at most 240
        /// bytes.
        #[arg(long, allow_hyphen_values = true)]
        name: Option<String>,
    },

    /// List the refs of a store: ID prefix, kind, name, target commit,
    /// parent, creation time, expiry, mounted, and the mount points on this
    /// machine.
    ///
    /// `mounted` means that a writer holds the lease of the branch. This
    /// writer can also be on a different machine. The column MOUNT shows the
    /// mount points of the ref on this machine. It also shows the mount of a
    /// tag, a pin and a `--read-only` mount.
    ///
    /// Takes no lock and asks no mount: it reads the engine names, so a ref
    /// that was made a moment ago is there. With `--json` it prints one object
    /// with `schema`, full IDs and full commit hashes. Each ref has the list
    /// `mounts` (`mountpoint` and `access`).
    List {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// Show only refs of this kind (default: all kinds).
        #[arg(long, value_enum)]
        kind: Option<KindArg>,
    },

    /// Not supported on this store: the properties of a ref are written once,
    /// when the ref is made. The command is refused.
    Set {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The ref: a full ID, a name, or an ID prefix of at least 6 hex
        /// digits.
        #[arg(value_name = "REF", allow_hyphen_values = true)]
        target: String,
        /// The property: `name`, `default`, `kind`, or a free key (at most
        /// 64 bytes).
        key: String,
        /// The value (none for `default`; `branch` for `kind`; at most 1024
        /// bytes).
        #[arg(allow_hyphen_values = true)]
        value: Option<String>,
    },

    /// Not supported on this store: the properties of a ref are written once,
    /// when the ref is made. The command is refused.
    Unset {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The ref: a full ID, a name, or an ID prefix of at least 6 hex
        /// digits.
        #[arg(value_name = "REF", allow_hyphen_values = true)]
        target: String,
        /// The property to remove.
        key: String,
    },

    /// Make a new ref at the commit of another ref, in O(1).
    ///
    /// The new ref has the last commit of SOURCE as its first commit, and
    /// SOURCE as its parent ref. No object is copied (the engine keeps the
    /// packs of that commit for the new name). The source can be of any
    /// kind. No property of the source is copied, only `--name`. A clone of
    /// a mounted branch takes its last commit, and the command runs beside the
    /// mount.
    Clone {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The ref to clone: a full ID, a name, or an ID prefix of at least
        /// 6 hex digits.
        #[arg(value_name = "SOURCE", allow_hyphen_values = true)]
        source: String,
        /// A name for the clone (not empty, no leading `-`, no control character, at
        /// most 255 bytes, not the text of an ID); encoded backend key at most 240
        /// bytes.
        #[arg(long, allow_hyphen_values = true)]
        name: Option<String>,
        /// The kind of the clone.
        #[arg(long, value_enum, default_value_t = CloneKind::Branch)]
        kind: CloneKind,
    },

    /// Keep a temporary branch as a branch.
    ///
    /// Makes a new branch, with a new ID, at the last commit of the temporary
    /// branch, with no end time, then deletes the temporary branch. The new
    /// branch is named NAME; with no name, it is named by the text of its
    /// ID. Prints the ID of the new branch. A
    /// temporary branch that a mount holds is refused: unmount it first. A
    /// mount that was killed leaves its lease record, and the command refuses
    /// that branch too until the engine can prove that the writer is dead.
    #[command(after_help = BUSY_EXIT_HELP)]
    Keep {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The temporary branch: a full ID, or an ID prefix of at least 6 hex
        /// digits.
        #[arg(value_name = "REF", allow_hyphen_values = true)]
        target: String,
        /// A name for the new branch (the name rules of root create).
        #[arg(long, allow_hyphen_values = true)]
        name: Option<String>,
    },

    /// Delete a ref and print its last commit.
    ///
    /// A branch that a mount holds is refused, also with `--force`. The last
    /// branch needs `--force`. The engine leaves a tombstone: the name is
    /// taken until a collector run frees it. The command frees no object: a
    /// later collector round (`slicefs gc`, or the collector of a mount) frees
    /// the objects that no ref reaches. The command runs beside a mount.
    Delete {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The ref to delete: a full ID, a name, or an ID prefix of at least
        /// 6 hex digits.
        #[arg(value_name = "REF", allow_hyphen_values = true)]
        target: String,
        /// Delete the last branch.
        #[arg(long)]
        force: bool,
    },

    /// Print the history of a ref: its first-parent chain, newest first.
    ///
    /// One line for each commit: the short hash, the time (UTC), the first 8
    /// hex digits of the node and the message. The chain ends at the first
    /// parent that the collector removed (parents are weak links); the last
    /// line is then `older commits were removed by the collector`, and the
    /// command succeeds. A parent whose objects are in the store and do not
    /// read is an error, and so is a commit that the ref names and that is
    /// gone. With `--json`, the command prints full 66 digit hashes (and `gone`
    /// names the first commit that is gone). It takes no lock, so it also runs
    /// while the store is mounted.
    Log {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The ref: a full ID, a name, or an ID prefix of at least 6 hex
        /// digits.
        #[arg(value_name = "REF", allow_hyphen_values = true)]
        target: String,
    },

    /// Commit the current state of a branch or a temporary branch now, and
    /// print the commit hash.
    ///
    /// Without REF: the branch of this host (`--branch` names another). If a
    /// crash left a write log for that branch, the command first replays it
    /// onto the branch and commits it. With no change and no --snapshot, it
    /// prints the hash that the ref has and writes nothing, except the
    /// removals of the expiry pass when a ref has ended. With --snapshot, it
    /// also makes a tag at the printed commit and prints the ID of the tag on
    /// a second line. A tag or
    /// a pin is refused. On a mounted store, the mount runs the command: it
    /// commits the mounted ref, or prints the commit of another ref. While
    /// two or more roots of the store are mounted, give REF. A commit with no
    /// REF is refused.
    #[command(after_help = BUSY_EXIT_HELP)]
    Commit {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The ref: a full ID, a name, or an ID prefix of at least 6 hex
        /// digits (default: the branch of this host).
        #[arg(value_name = "REF", allow_hyphen_values = true)]
        target: Option<String>,
        /// The commit message (at most 65536 bytes; an empty message is no
        /// message).
        #[arg(short = 'm', long = "message", value_name = "MSG", allow_hyphen_values = true)]
        message: Option<String>,
        /// Also make a tag at the commit that the command prints, also when
        /// there was no change.
        #[arg(long)]
        snapshot: bool,
        /// A name for the tag of --snapshot (the name rules of root create).
        #[arg(long, value_name = "N", requires = "snapshot", allow_hyphen_values = true)]
        name: Option<String>,
    },
    /// Write the canonical tar of the commit of a ref.
    ///
    /// When the commit has a tar view (`seed --tar-view` or
    /// `import --tar-view`), the command writes the stored bytes of the view.
    /// Else it makes the canonical tar of the tree of the commit (POSIX
    /// ustar, entries in byte order of names). The view of `seed` has the
    /// bytes of the canonical tar of its tree. The view of `import` has the
    /// bytes of the input archive, which can differ from the canonical tar.
    /// The command holds the
    /// commit while it reads, so a collector keeps it, also when the ref is
    /// deleted. For a branch it writes the last commit, not the changes of a
    /// mount that are not committed yet. It takes no lock, so it also runs
    /// while the store is mounted.
    Tar {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The ref: a full ID, a name, or an ID prefix of at least 6 hex
        /// digits.
        #[arg(value_name = "REF", allow_hyphen_values = true)]
        target: String,
        /// The output file (default, or `-`: stdout). On an error the command
        /// removes the file.
        #[arg(short = 'o', long = "output", value_name = "FILE")]
        out: Option<PathBuf>,
    },
}

/// The `slicefs store` subcommands.
#[derive(Subcommand, Debug)]
pub enum StoreCmd {
    /// Make a new store, one time, and print its settings.
    ///
    /// The command makes the store header only: no branch and no tag. The
    /// hash, the chunk profile and the boundary salt are fixed for the life
    /// of the store. The command prints one line on stdout that starts with
    /// `created` or `exists`, then the settings. A repeat is safe: a store
    /// with the same settings gives `exists` (exit 0) and writes nothing. A
    /// store with other settings is refused (exit 1), and the error names
    /// each setting that differs. A path that holds something that is not a
    /// store is refused (exit 1). If you do not give an option, the command
    /// uses its default.
    #[command(after_help = STORE_CREATE_EXIT_HELP)]
    Create {
        /// Path to the new store: a new directory, an empty directory, or
        /// `s3://BUCKET/PREFIX`.
        store: PathBuf,
        /// Hash of the IDs of the objects: `blake3-256` (the default) or
        /// `sha256`.
        #[arg(long, value_name = "NAME", value_parser = crate::content::parse_hash)]
        hash: Option<String>,
        /// The FastCDC chunk sizes: MIN/AVG/MAX in KiB, powers of two,
        /// MIN < AVG < MAX, MAX at most 16384 (16 MiB; for example 16/64/256).
        /// Default 4/8/32.
        ///
        /// Each chunk of 1 MiB (1024 KiB) or more goes into its own object. A
        /// profile with a MIN of 1024 or more gives one object for each chunk.
        /// A profile with an AVG or MAX of 1024 or more gives one object for
        /// some chunks.
        #[arg(long, value_name = "MIN/AVG/MAX", value_parser = crate::content::parse_chunk_profile)]
        chunk_profile: Option<ChunkProfile>,
        /// A salt for the cut points of the metadata trees: `random` (32
        /// bytes from /dev/urandom) or 64 lowercase hex digits. Default: no
        /// salt. On a store that exists, `random` matches any salt.
        #[arg(long, value_name = "random|HEX", value_parser = crate::content::parse_boundary_salt)]
        boundary_salt: Option<SaltOpt>,
        /// Test hook: a line to add to the header of a new store, for example
        /// `incompat test-new-feature r-test`. Repeat it for more lines. The
        /// scripts use it to make a store with an unknown feature flag. A
        /// store that exists does not compare the lines.
        #[arg(long = "format-line", value_name = "LINE", hide = true)]
        format_line: Vec<String>,
    },
}

/// The `slicefs pin` subcommands.
#[derive(Subcommand, Debug)]
pub enum PinCmd {
    /// Pin a commit and print the ID of the pin.
    ///
    /// Give a full commit hash (66 hex digits) or `--ref`, the ref whose
    /// commit is pinned. A hash is checked: the commit and all that it holds
    /// must be in the store. `--ttl` sets the end time of the pin. The
    /// command runs beside a mount.
    Add {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The full hash of the commit (66 hex digits). An object hash never
        /// takes a prefix.
        #[arg(value_name = "COMMIT", required_unless_present = "from_ref", conflicts_with = "from_ref")]
        hash: Option<String>,
        /// Pin the commit that this ref has now (a full ID, a name, or an ID
        /// prefix of at least 6 hex digits).
        #[arg(long = "ref", value_name = "REF", allow_hyphen_values = true)]
        from_ref: Option<String>,
        /// A name for the pin (not empty, no leading `-`, no control
        /// character, at most 255 bytes, not the text of an ID).
        #[arg(long, allow_hyphen_values = true)]
        name: Option<String>,
        /// How long the pin lasts: a number and one unit of s, m, h, d or w
        /// (for example 30m, 24h, 7d), at most 3650 days. It is stored as an
        /// end time.
        #[arg(long, value_name = "TTL")]
        ttl: Option<String>,
    },

    /// List the pins of a store (the same columns as `root list`).
    ///
    /// Takes no lock. It reads the store, also while the store is mounted.
    /// With `--json` it prints one object with
    /// `schema`, full IDs and full commit hashes.
    List {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
    },

    /// Remove a pin and print its commit.
    ///
    /// Only a pin is taken: a branch, a tag and a temp ref are refused (use
    /// `root delete` for those). The command frees no object: the next GC
    /// does. The command runs beside a mount.
    Rm {
        /// Path to the SliceFS block store directory.
        store: PathBuf,
        /// The pin: a full ID, a name, or an ID prefix of at least 6 hex
        /// digits.
        #[arg(value_name = "PIN", allow_hyphen_values = true)]
        target: String,
    },
}

/// The kind of ref that `root clone --kind` makes (also in a request to a
/// mount, so a request can ask for no other kind).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloneKind {
    Branch,
    Tag,
}

impl CloneKind {
    /// The registry kind.
    pub fn kind(self) -> RefKind {
        match self {
            CloneKind::Branch => RefKind::Branch,
            CloneKind::Tag => RefKind::Tag,
        }
    }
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

    /// The stores that the command names (a store is a directory or
    /// `s3://BUCKET/PREFIX`). `main` checks each one before the command runs
    /// ([`crate::store_spec::check_stores`]).
    pub fn stores(&self) -> Vec<&std::path::Path> {
        fn root(c: &RootCmd) -> &std::path::Path {
            match c {
            RootCmd::Create { store, .. }
            | RootCmd::List { store, .. }
            | RootCmd::Set { store, .. }
            | RootCmd::Unset { store, .. }
            | RootCmd::Clone { store, .. }
            | RootCmd::Keep { store, .. }
            | RootCmd::Delete { store, .. }
            | RootCmd::Log { store, .. }
            | RootCmd::Commit { store, .. }
            | RootCmd::Tar { store, .. } => store.as_path(),
            }
        }
        match self {
            Cmd::Mount { store, .. } | Cmd::Seed { store, .. } | Cmd::Import { store, .. } | Cmd::Gc { store, .. } | Cmd::Stats { store } | Cmd::Scrub { store } | Cmd::Report { store } => vec![store.as_path()],
            Cmd::Unmount { store, .. } => store.iter().map(PathBuf::as_path).collect(),
            Cmd::Rehash { src, dst, .. } => std::iter::once(src.as_path()).chain(dst.iter().map(PathBuf::as_path)).collect(),
            Cmd::Store { cmd: StoreCmd::Create { store, .. } } => vec![store.as_path()],
            Cmd::Root { cmd } => vec![root(cmd)],
            Cmd::Pin { cmd: PinCmd::Add { store, .. } | PinCmd::List { store } | PinCmd::Rm { store, .. } } => vec![store.as_path()],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D-05: `off` or a whole number of 1 or more; one check for the flag, the
    /// variable and the key of the file. Anything else is refused with the
    /// rule in the text.
    #[test]
    fn the_step_fallback_text_is_off_or_a_whole_number_of_1_or_more() {
        use slicefs::StepFallback::{After, Off};
        assert_eq!(parse_step_fallback("off"), Ok(Off));
        assert_eq!(parse_step_fallback("3"), Ok(After(3)));
        assert_eq!(parse_step_fallback("1"), Ok(After(1)));
        assert_eq!(parse_step_fallback("4294967295"), Ok(After(u32::MAX)));
        let rule = "use off or a whole number of 1 or more";
        for bad in ["0", "", "x", "-1", "+3", "3.5", "OFF ", "OFF", "Off", " off", "off "] {
            let why = parse_step_fallback(bad).expect_err(bad);
            assert!(why.contains(rule), "{bad:?}: {why}");
        }
        let why = parse_step_fallback("4294967296").unwrap_err();
        assert!(why.contains("4294967295"), "a number above u32 names the largest: {why}");
    }

    /// The flag goes into the field of `slicefs mount`; a bad value is a usage
    /// error that names the flag; no flag gives `None` (the default is the
    /// business of the `Config`, not of clap).
    #[test]
    fn the_step_fallback_flag_goes_into_the_mount_command() {
        use slicefs::StepFallback::{After, Off};
        let field = |extra: &[&str]| {
            let args: Vec<&str> = ["slicefs", "mount", "/mnt", "--store", "/s"].into_iter().chain(extra.iter().copied()).collect();
            let Cmd::Mount { step_fallback, .. } = Cli::try_parse_from(args).unwrap().command else { panic!("expected Mount") };
            step_fallback
        };
        assert_eq!(field(&[]), None);
        assert_eq!(field(&["--step-fallback", "off"]), Some(Off));
        assert_eq!(field(&["--step-fallback", "5"]), Some(After(5)));
        let err = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/s", "--step-fallback", "0"]).map(|_| ()).unwrap_err().to_string();
        assert!(err.contains("--step-fallback") && err.contains("use off or a whole number of 1 or more"), "{err}");
    }

    #[test]
    fn test_mount_refuses_an_unknown_wal_strategy() {
        for good in ["per-op", "flush-on-fsync", "periodic", "no-wal"] {
            assert!(Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--wal-strategy", good]).is_ok(), "{good}");
        }
        for bad in ["perop", "FLUSH-ON-FSYNC", ""] {
            let err = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--wal-strategy", bad]).map(|_| ()).expect_err(bad);
            assert_eq!(err.kind(), clap::error::ErrorKind::ValueValidation, "{bad}");
            assert!(err.to_string().contains("use per-op, flush-on-fsync, periodic or no-wal"), "{err}");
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
    fn test_mount_root_parse() {
        let cli = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--root", "dev"]).unwrap();
        match cli.command {
            Cmd::Mount { root, .. } => assert_eq!(root.as_deref(), Some("dev")),
            _ => panic!("expected Mount"),
        }
        let cli = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data"]).unwrap();
        match cli.command {
            Cmd::Mount { root, .. } => assert_eq!(root, None),
            _ => panic!("expected Mount"),
        }
    }

    /// TMP-01: `--commit <H> --temp` parses; `--commit` needs `--temp`,
    /// `--temp` needs `--commit`, and `--commit` does not go with `--root`.
    #[test]
    fn test_mount_commit_temp_parse() {
        let h = "ab".repeat(33);
        let cli = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--commit", &h, "--temp"]).unwrap();
        match cli.command {
            Cmd::Mount { commit, temp, root, .. } => {
                assert_eq!(commit.as_deref(), Some(h.as_str()));
                assert!(temp);
                assert_eq!(root, None);
            }
            _ => panic!("expected Mount"),
        }
        let kind = |args: &[&str]| {
            let mut all = vec!["slicefs", "mount", "/mnt", "--store", "/data"];
            all.extend_from_slice(args);
            Cli::try_parse_from(all).map(|_| ()).expect_err("must be refused").kind()
        };
        assert_eq!(kind(&["--commit", &h]), clap::error::ErrorKind::MissingRequiredArgument);
        assert_eq!(kind(&["--temp"]), clap::error::ErrorKind::MissingRequiredArgument);
        assert_eq!(kind(&["--commit", &h, "--temp", "--root", "dev"]), clap::error::ErrorKind::ArgumentConflict);
    }

    /// OBJ-07 (plan 49-19): `--tar` needs `--root`, and does not go with the
    /// options of a branch mount (`--commit --temp`, `--read-only`,
    /// `--follow-interval`, `--force-takeover`).
    #[test]
    fn test_mount_tar_parse() {
        let cli = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--root", "rel", "--tar"]).unwrap();
        match cli.command {
            Cmd::Mount { root, tar, .. } => {
                assert_eq!(root.as_deref(), Some("rel"));
                assert!(tar);
            }
            _ => panic!("expected Mount"),
        }
        let cli = Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--root", "rel"]).unwrap();
        assert!(matches!(cli.command, Cmd::Mount { tar: false, .. }));
        let h = "ab".repeat(33);
        let kind = |args: &[&str]| {
            let mut all = vec!["slicefs", "mount", "/mnt", "--store", "/data", "--tar"];
            all.extend_from_slice(args);
            Cli::try_parse_from(all).map(|_| ()).expect_err("must be refused").kind()
        };
        assert_eq!(kind(&[]), clap::error::ErrorKind::MissingRequiredArgument);
        assert_eq!(kind(&["--commit", &h, "--temp"]), clap::error::ErrorKind::ArgumentConflict);
        assert_eq!(kind(&["--root", "rel", "--read-only"]), clap::error::ErrorKind::ArgumentConflict);
        assert_eq!(kind(&["--root", "rel", "--force-takeover"]), clap::error::ErrorKind::ArgumentConflict);
        assert_eq!(kind(&["--root", "rel", "--read-only", "--follow-interval", "5"]), clap::error::ErrorKind::ArgumentConflict);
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
        let cli = Cli::try_parse_from(["slicefs", "seed", "/data", "/src", "--name", "n"]).unwrap();
        match cli.command {
            Cmd::Seed { store, source_dir, name, dedup_from, jobs, tar_view } => {
                assert!(jobs.is_none(), "no --jobs: the default count");
                assert!(!tar_view, "no --tar-view: no view");
                assert_eq!(name, "n");
                assert!(dedup_from.is_empty(), "no --dedup-from: no dedup bases");
                assert_eq!(store, PathBuf::from("/data"));
                assert_eq!(source_dir, PathBuf::from("/src"));
            }
            _ => panic!("expected Seed"),
        }
    }

    /// #623: `seed` needs `--name`, and it has no store settings: those are
    /// set by `store create` only.
    #[test]
    fn test_seed_needs_a_name_and_takes_no_store_settings() {
        let err = Cli::try_parse_from(["slicefs", "seed", "/data", "/src"]).map(|_| ()).expect_err("no --name");
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
        assert!(err.to_string().contains("--name <NAME>"), "{err}");
        for flag in [["--hash", "sha256"], ["--chunk-profile", "16/64/256"], ["--boundary-salt", "random"], ["--format-line", "x"]] {
            let args = [&["slicefs", "seed", "/data", "/src", "--name", "n"][..], &flag[..]].concat();
            let err = Cli::try_parse_from(args).map(|_| ()).expect_err(flag[0]);
            assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument, "{}", flag[0]);
        }
    }

    /// `seed --name` takes a name (also one that starts with a hyphen), and
    /// `--dedup-from` is repeatable and keeps its order.
    #[test]
    fn test_seed_name_and_dedup_from() {
        let cli = Cli::try_parse_from(["slicefs", "seed", "/data", "/src", "--name", "-rel", "--dedup-from", "t2", "--dedup-from", "t1"]).unwrap();
        match cli.command {
            Cmd::Seed { name, dedup_from, .. } => {
                assert_eq!(name, "-rel");
                assert_eq!(dedup_from, ["t2", "t1"]);
            }
            _ => panic!("expected Seed"),
        }
    }

    /// `seed --tar-view` is a switch (D-1 of Phase 49).
    #[test]
    fn test_seed_tar_view() {
        match Cli::try_parse_from(["slicefs", "seed", "/data", "/src", "--name", "n", "--tar-view"]).unwrap().command {
            Cmd::Seed { tar_view, .. } => assert!(tar_view),
            _ => panic!("expected Seed"),
        }
    }

    /// `import STORE TARFILE|-` with its flags; the input `-` is stdin.
    #[test]
    fn test_import_parse() {
        let cli = Cli::try_parse_from(["slicefs", "import", "/data", "-", "--tar-view", "--name", "rel", "--dedup-from", "a", "--dedup-from", "b"]).unwrap();
        assert_eq!(cli.command.stores(), vec![std::path::Path::new("/data")], "the store is checked, not the input");
        match cli.command {
            Cmd::Import { store, input, name, tar_view, dedup_from } => {
                assert_eq!((store, input), (PathBuf::from("/data"), PathBuf::from("-")));
                assert_eq!(name, "rel");
                assert!(tar_view);
                assert_eq!(dedup_from, ["a", "b"]);
            }
            _ => panic!("expected Import"),
        }
        match Cli::try_parse_from(["slicefs", "import", "/data", "/in.tar", "--name", "-rel"]).unwrap().command {
            Cmd::Import { name, tar_view, dedup_from, .. } => assert_eq!((name.as_str(), tar_view, dedup_from.len()), ("-rel", false, 0)),
            _ => panic!("expected Import"),
        }
        assert!(Cli::try_parse_from(["slicefs", "import", "/data", "--name", "n"]).is_err(), "the input is required");
    }

    /// #623: `import` needs `--name`, and it has no store settings.
    #[test]
    fn test_import_needs_a_name() {
        let err = Cli::try_parse_from(["slicefs", "import", "/data", "/in.tar"]).map(|_| ()).expect_err("no --name");
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
        assert!(err.to_string().contains("--name <NAME>"), "{err}");
        for flag in [["--hash", "sha256"], ["--chunk-profile", "16/64/256"], ["--boundary-salt", "random"], ["--format-line", "x"]] {
            let args = [&["slicefs", "import", "/data", "/in.tar", "--name", "n"][..], &flag[..]].concat();
            let err = Cli::try_parse_from(args).map(|_| ()).expect_err(flag[0]);
            assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument, "{}", flag[0]);
        }
    }

    /// `seed --jobs` takes a count of at least 1; 0 is refused at parse.
    #[test]
    fn test_seed_jobs() {
        let jobs = |args: &[&str]| match Cli::try_parse_from([&["slicefs", "seed", "/data", "/src", "--name", "n"][..], args].concat()).unwrap().command {
            Cmd::Seed { jobs, .. } => jobs,
            _ => panic!("expected Seed"),
        };
        assert_eq!(jobs(&["--jobs", "8"]), Some(8));
        assert_eq!(jobs(&["--jobs", "1"]), Some(1));
        assert_eq!(jobs(&[]), None);
        for bad in ["0", "x"] {
            let err = Cli::try_parse_from(["slicefs", "seed", "/data", "/src", "--name", "n", "--jobs", bad]).map(|_| ()).expect_err(bad);
            assert_eq!(err.kind(), clap::error::ErrorKind::ValueValidation, "{bad}");
        }
        assert!(Cli::try_parse_from(["slicefs", "seed", "/data", "/src", "--name", "n", "--jobs", "-1"]).is_err(), "a negative count is refused");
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
        let cli = Cli::try_parse_from(["slicefs", "store", "create", "/data", "--hash", "blake3-256"]).unwrap();
        match cli.command {
            Cmd::Store { cmd: StoreCmd::Create { hash, .. } } => assert_eq!(hash.as_deref(), Some("blake3-256")),
            _ => panic!("expected Store Create"),
        }
        for args in [
            &["slicefs", "mount", "/mnt", "--store", "/data", "--hash", "md5"][..],
            &["slicefs", "store", "create", "/data", "--hash", "md5"][..],
        ] {
            let err = Cli::try_parse_from(args).expect_err("an unknown hash is refused").to_string();
            assert!(err.contains("unknown hash \"md5\"") && err.contains("blake3-256"), "{err}");
        }
    }

    /// `--boundary-salt` takes `random` or 64 lowercase hex digits on
    /// `store create` only; anything else is refused at parse.
    #[test]
    fn test_boundary_salt_flag() {
        let salt = |v: &str| match Cli::try_parse_from(["slicefs", "store", "create", "/data", "--boundary-salt", v]).unwrap().command {
            Cmd::Store { cmd: StoreCmd::Create { boundary_salt, .. } } => boundary_salt,
            _ => panic!("expected Store Create"),
        };
        assert_eq!(salt("random"), Some(SaltOpt::Random));
        let hex = "0123456789abcdef".repeat(4);
        assert_eq!(salt(&hex), Some(SaltOpt::Value([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef].repeat(4).try_into().unwrap())));
        assert_eq!(SaltOpt::Value([0xab; 32]).to_string(), "ab".repeat(32));
        assert_eq!(SaltOpt::Random.to_string(), "random");
        let cli = Cli::try_parse_from(["slicefs", "store", "create", "/data"]).unwrap();
        assert!(matches!(cli.command, Cmd::Store { cmd: StoreCmd::Create { boundary_salt: None, .. } }));
        for bad in ["", &hex[..63], &(hex.clone() + "0"), &hex.to_uppercase(), &format!("g{}", &hex[1..]), "Random"] {
            let err = Cli::try_parse_from(["slicefs", "store", "create", "/data", "--boundary-salt", bad]).expect_err(bad).to_string();
            assert!(err.contains("invalid boundary salt"), "{bad:?}: {err}");
        }
        assert!(Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--boundary-salt", "random"]).is_err(), "mount has no --boundary-salt");
    }

    /// `store create` takes the three store settings, each optional, and
    /// names its store for the checks of `main`.
    #[test]
    fn test_store_create_flags() {
        let cli = Cli::try_parse_from(["slicefs", "store", "create", "/data"]).unwrap();
        assert_eq!(cli.command.stores(), vec![std::path::Path::new("/data")]);
        let Cmd::Store { cmd: StoreCmd::Create { store, hash, chunk_profile, boundary_salt, format_line } } = cli.command else { panic!("expected Store Create") };
        assert_eq!((store, hash, chunk_profile, boundary_salt), (PathBuf::from("/data"), None, None, None));
        assert!(format_line.is_empty(), "no --format-line: the header has no extra line");
        let args = ["slicefs", "store", "create", "/data", "--format-line", "compat b r-test", "--format-line", "compat a r-test"];
        let Cmd::Store { cmd: StoreCmd::Create { format_line, .. } } = Cli::try_parse_from(args).unwrap().command else { panic!("expected Store Create") };
        assert_eq!(format_line, ["compat b r-test", "compat a r-test"], "repeatable, in order");
        let args = ["slicefs", "store", "create", "/data", "--hash", "sha256", "--chunk-profile", "16/64/256", "--boundary-salt", "random"];
        let Cmd::Store { cmd: StoreCmd::Create { hash, chunk_profile, boundary_salt, .. } } = Cli::try_parse_from(args).unwrap().command else { panic!("expected Store Create") };
        assert_eq!((hash.as_deref(), chunk_profile, boundary_salt), (Some("sha256"), Some(ChunkProfile::new(16384, 65536, 262144).unwrap()), Some(SaltOpt::Random)));
        assert!(Cli::try_parse_from(["slicefs", "store", "create", "/data", "--hash", "md5"]).is_err());
        assert!(Cli::try_parse_from(["slicefs", "store", "create"]).is_err(), "STORE is required");
    }

    /// `--chunk-profile` takes MIN/AVG/MAX in KiB on `store create` and
    /// mount; a bad profile is refused at parse.
    #[test]
    fn test_chunk_profile_flag() {
        let cli = Cli::try_parse_from(["slicefs", "store", "create", "/data", "--chunk-profile", "16/64/256"]).unwrap();
        match cli.command {
            Cmd::Store { cmd: StoreCmd::Create { chunk_profile, .. } } => assert_eq!(chunk_profile, Some(ChunkProfile::new(16384, 65536, 262144).unwrap())),
            _ => panic!("expected Store Create"),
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
                &["slicefs", "store", "create", "/data", "--chunk-profile", value][..],
            ] {
                let err = Cli::try_parse_from(args).expect_err("a bad profile is refused").to_string();
                assert!(err.contains("chunk profile"), "{value}: {err}");
                if value == "16/64" {
                    assert!(err.contains("MIN/AVG/MAX"), "{err}");
                }
            }
        }
    }

    /// The long help of `--chunk-profile` on `store create`, `mount` and
    /// `rehash` states the large-chunk rule (BOPEN-04).
    #[test]
    fn chunk_profile_help_states_the_large_chunk_rule() {
        use clap::CommandFactory;
        let root = Cli::command();
        let store = root.find_subcommand("store").expect("store");
        for (name, cmd) in [
            ("store create", store.find_subcommand("create").expect("store create")),
            ("mount", root.find_subcommand("mount").expect("mount")),
            ("rehash", root.find_subcommand("rehash").expect("rehash")),
        ] {
            let help = cmd.clone().render_long_help().to_string();
            // Wrapped help can split the phrase over two lines.
            let flat = help.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(flat.contains("1 MiB (1024 KiB) or more"), "{name}: {help}");
            assert!(flat.contains("one object for each chunk"), "{name}: {help}");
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

    // ── Removed snapshot surface ─────────────────────────────────────────────

    #[test]
    fn test_snapshot_command_and_mount_flags_are_rejected() {
        assert!(Cli::try_parse_from(["slicefs", "snapshot", "list", "/data"]).is_err());
        assert!(Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--snapshot", "3"]).is_err());
        assert!(Cli::try_parse_from(["slicefs", "mount", "/mnt", "--store", "/data", "--auto-snapshot"]).is_err());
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
    fn test_report_subcommand() {
        let cli = Cli::try_parse_from(["slicefs", "report", "/data"]).unwrap();
        match cli.command {
            Cmd::Report { store } => {
                assert_eq!(store, PathBuf::from("/data"));
            }
            _ => panic!("expected Report"),
        }
    }

    /// The help of `report` says what it never prints, that there is no
    /// telemetry, which mounts the list cannot show, and the exit status.
    #[test]
    fn report_help_says_what_is_never_printed() {
        use clap::CommandFactory;
        let mut cmd = Cli::command();
        let help = cmd.find_subcommand_mut("report").expect("a report command").render_long_help().to_string();
        for text in ["no file names", "no paths", "no telemetry", "mounts.scope: locked-only", "--read-only", "Exit status:", "1    the path is not a SliceFS store"] {
            assert!(help.contains(text), "no {text:?} in:\n{help}");
        }
    }

    /// The help of `gc` lists the exit status 0, 1, 2 and 3, as
    /// docs/user/roots.md does (review WR-04).
    #[test]
    fn gc_help_lists_each_exit_status() {
        use clap::CommandFactory;
        let mut cmd = Cli::command();
        let help = cmd.find_subcommand_mut("gc").expect("a gc command").render_long_help().to_string();
        for text in ["Exit status:", "\n  0    gc worked", "\n  1    gc was refused or failed", "\n  2    the command line is wrong", "\n  3    the store-index step failed", "\n  75   the store is busy"] {
            assert!(help.contains(text), "no {text:?} in:\n{help}");
        }
        assert!(!help.contains("Exit status 1 when"), "{help}");
        // 3 wins over 75 (the gc decision of Plan 71-12): the help says it
        // as one rule, with no line that reads as a second meaning of 3.
        assert!(help.contains("When the index step fails and the store is also busy, the code\n       is 3"), "{help}");
        assert!(!help.contains("The code is 3 also when the store is busy"), "{help}");
    }

    /// Owner answer Q2 of Phase 71 (Plan 71-12): the help of each command
    /// that can end on a busy store lists the exit status 75.
    #[test]
    fn busy_exit_help_is_on_each_command_that_can_be_busy() {
        use clap::CommandFactory;
        let mut cmd = Cli::command();
        for path in [&["mount"][..], &["seed"], &["import"], &["rehash"], &["root", "commit"], &["root", "keep"]] {
            let mut sub = &mut cmd;
            for name in path {
                sub = sub.find_subcommand_mut(name).unwrap_or_else(|| panic!("no command {path:?}"));
            }
            let help = sub.render_long_help().to_string();
            for text in ["Exit status:", "\n  0    ", "\n  1    ", "\n  75   the store is busy"] {
                assert!(help.contains(text), "slicefs {}: no {text:?} in:\n{help}", path.join(" "));
            }
        }
    }

    /// Plan 73.1-09: the help of `mount` names the bound of the final commit
    /// after a stop (`mount.unmount_limit`, when it is shorter than the stall
    /// limit), not "not the final commit deadline".
    #[test]
    fn mount_help_names_the_unmount_limit_of_the_final_commit_after_a_stop() {
        use clap::CommandFactory;
        let mut cmd = Cli::command();
        let help = cmd.find_subcommand_mut("mount").expect("a mount command").render_long_help().to_string();
        let flat = help.split_whitespace().collect::<Vec<_>>().join(" ");
        for text in [
            "`SLICEFS_MOUNT_UNMOUNT_LIMIT` sets this wait.",
            "After a stop, the final commit gives up when no pack upload ends for that time, if that time is shorter than the stall limit.",
        ] {
            assert!(flat.contains(text), "no {text:?} in:\n{help}");
        }
        assert!(!flat.contains("not the final commit deadline"), "{help}");
    }

    /// Plan 71-16: `store create` never waits on a busy store, so its help
    /// lists 0, 1 and 2 and no 75.
    #[test]
    fn store_create_help_has_no_busy_exit() {
        use clap::CommandFactory;
        let mut cmd = Cli::command();
        let store = cmd.find_subcommand_mut("store").expect("a store command");
        let help = store.find_subcommand_mut("create").expect("a store create command").render_long_help().to_string();
        for text in ["Exit status:", "\n  0    the store was made", "\n  1    the command failed or was refused", "\n  2    the command line is wrong"] {
            assert!(help.contains(text), "no {text:?} in:\n{help}");
        }
        assert!(!help.contains("75"), "the help of store create names 75:\n{help}");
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

    /// `root tar STORE REF [-o FILE]`: no `-o` is stdout.
    #[test]
    fn test_root_tar_parse() {
        match Cli::try_parse_from(["slicefs", "root", "tar", "S", "v1"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Tar { store, target, out } } => assert_eq!((store, target, out), (PathBuf::from("S"), "v1".to_owned(), None)),
            _ => panic!("expected Root Tar"),
        }
        match Cli::try_parse_from(["slicefs", "root", "tar", "S", "-v", "-o", "x.tar"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Tar { target, out, .. } } => assert_eq!((target, out), ("-v".to_owned(), Some(PathBuf::from("x.tar")))),
            _ => panic!("expected Root Tar"),
        }
        match Cli::try_parse_from(["slicefs", "root", "tar", "S", "v1", "--output", "-"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Tar { out, .. } } => assert_eq!(out, Some(PathBuf::from("-"))),
            _ => panic!("expected Root Tar"),
        }
        Cli::try_parse_from(["slicefs", "root", "tar", "S"]).expect_err("the ref is needed");
    }

    #[test]
    fn test_root_list_parse() {
        match Cli::try_parse_from(["slicefs", "root", "list", "S"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::List { store, kind } } => assert_eq!((store, kind), (PathBuf::from("S"), None)),
            _ => panic!("expected Root List"),
        }
        match Cli::try_parse_from(["slicefs", "root", "list", "S", "--kind", "tag"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::List { kind, .. } } => assert_eq!(kind, Some(KindArg::Tag)),
            _ => panic!("expected Root List"),
        }
        let cli = Cli::try_parse_from(["slicefs", "--json", "root", "list", "S"]).unwrap();
        assert!(cli.json);
        assert!(matches!(cli.command, Cmd::Root { cmd: RootCmd::List { .. } }));
        Cli::try_parse_from(["slicefs", "root", "list", "S", "--kind", "bogus"]).expect_err("an unknown kind is refused");
    }

    #[test]
    fn test_root_create_parse() {
        match Cli::try_parse_from(["slicefs", "root", "create", "S"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Create { store, name } } => assert_eq!((store, name), (PathBuf::from("S"), None)),
            _ => panic!("expected Root Create"),
        }
        match Cli::try_parse_from(["slicefs", "root", "create", "S", "--name", "dev"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Create { name, .. } } => assert_eq!(name.as_deref(), Some("dev")),
            _ => panic!("expected Root Create"),
        }
        // A name with a leading dash reaches the name check, not clap.
        match Cli::try_parse_from(["slicefs", "root", "create", "S", "--name", "-x"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Create { name, .. } } => assert_eq!(name.as_deref(), Some("-x")),
            _ => panic!("expected Root Create"),
        }
    }

    #[test]
    fn test_root_set_and_unset_parse() {
        match Cli::try_parse_from(["slicefs", "root", "set", "S", "R", "k", "v"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Set { store, target, key, value } } => {
                assert_eq!((store, target.as_str(), key.as_str(), value.as_deref()), (PathBuf::from("S"), "R", "k", Some("v")));
            }
            _ => panic!("expected Root Set"),
        }
        match Cli::try_parse_from(["slicefs", "root", "set", "S", "R", "default"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Set { key, value, .. } } => assert_eq!((key.as_str(), value), ("default", None)),
            _ => panic!("expected Root Set"),
        }
        match Cli::try_parse_from(["slicefs", "root", "unset", "S", "R", "k"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Unset { store, target, key } } => assert_eq!((store, target.as_str(), key.as_str()), (PathBuf::from("S"), "R", "k")),
            _ => panic!("expected Root Unset"),
        }
        // A value with a leading dash reaches the name check, not clap.
        let cli = Cli::try_parse_from(["slicefs", "--json", "root", "set", "S", "R", "name", "-x"]).unwrap();
        assert!(cli.json);
        match cli.command {
            Cmd::Root { cmd: RootCmd::Set { key, value, .. } } => assert_eq!((key.as_str(), value.as_deref()), ("name", Some("-x"))),
            _ => panic!("expected Root Set"),
        }
        Cli::try_parse_from(["slicefs", "root", "set", "S", "R"]).expect_err("a key is required");
        Cli::try_parse_from(["slicefs", "root", "unset", "S", "R"]).expect_err("a key is required");
    }

    #[test]
    fn test_root_clone_parse() {
        match Cli::try_parse_from(["slicefs", "root", "clone", "S", "SRC"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Clone { store, source, name, kind } } => {
                assert_eq!((store, source.as_str(), name, kind), (PathBuf::from("S"), "SRC", None, CloneKind::Branch));
            }
            _ => panic!("expected Root Clone"),
        }
        match Cli::try_parse_from(["slicefs", "root", "clone", "S", "SRC", "--name", "-x", "--kind", "tag"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Clone { name, kind, .. } } => assert_eq!((name.as_deref(), kind), (Some("-x"), CloneKind::Tag)),
            _ => panic!("expected Root Clone"),
        }
        Cli::try_parse_from(["slicefs", "root", "clone", "S", "SRC", "--kind", "pin"]).expect_err("a clone is a branch or a tag");
        Cli::try_parse_from(["slicefs", "root", "clone", "S"]).expect_err("a source is required");
    }

    #[test]
    fn test_root_delete_parse() {
        match Cli::try_parse_from(["slicefs", "root", "delete", "S", "R"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Delete { store, target, force } } => {
                assert_eq!((store, target.as_str(), force), (PathBuf::from("S"), "R", false));
            }
            _ => panic!("expected Root Delete"),
        }
        match Cli::try_parse_from(["slicefs", "root", "delete", "S", "-x", "--force"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Delete { target, force, .. } } => assert_eq!((target.as_str(), force), ("-x", true)),
            _ => panic!("expected Root Delete"),
        }
        Cli::try_parse_from(["slicefs", "root", "delete", "S"]).expect_err("a ref is required");
        Cli::try_parse_from(["slicefs", "root", "delete", "S", "R", "--gc"]).expect_err("--gc is gone");
    }

    #[test]
    fn test_root_log_parse() {
        match Cli::try_parse_from(["slicefs", "root", "log", "S", "R"]).unwrap().command {
            Cmd::Root { cmd: RootCmd::Log { store, target } } => assert_eq!((store, target.as_str()), (PathBuf::from("S"), "R")),
            _ => panic!("expected Root Log"),
        }
        let cli = Cli::try_parse_from(["slicefs", "--json", "root", "log", "S", "-x"]).unwrap();
        assert!(cli.json);
        match cli.command {
            Cmd::Root { cmd: RootCmd::Log { target, .. } } => assert_eq!(target, "-x"),
            _ => panic!("expected Root Log"),
        }
        Cli::try_parse_from(["slicefs", "root", "log", "S"]).expect_err("a ref is required");
    }

    #[test]
    fn test_root_commit_parse() {
        let commit = |args: &[&str]| match Cli::try_parse_from(args).unwrap().command {
            Cmd::Root { cmd: RootCmd::Commit { store, target, message, .. } } => (store, target, message),
            _ => panic!("expected Root Commit"),
        };
        let snapshot = |args: &[&str]| match Cli::try_parse_from(args).unwrap().command {
            Cmd::Root { cmd: RootCmd::Commit { target, snapshot, name, .. } } => (target, snapshot, name),
            _ => panic!("expected Root Commit"),
        };
        assert_eq!(snapshot(&["slicefs", "root", "commit", "S"]), (None, false, None));
        assert_eq!(snapshot(&["slicefs", "root", "commit", "S", "--snapshot"]), (None, true, None));
        assert_eq!(snapshot(&["slicefs", "root", "commit", "S", "R", "--snapshot", "--name", "n"]), (Some("R".into()), true, Some("n".into())));
        // A name can start with a hyphen: the name rules refuse it, the parser does not.
        assert_eq!(snapshot(&["slicefs", "root", "commit", "S", "--snapshot", "--name", "-x"]), (None, true, Some("-x".into())));
        // `--name` needs `--snapshot`.
        let err = Cli::try_parse_from(["slicefs", "root", "commit", "S", "--name", "n"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument, "{err}");
        assert_eq!(commit(&["slicefs", "root", "commit", "S"]), (PathBuf::from("S"), None, None));
        assert_eq!(commit(&["slicefs", "root", "commit", "S", "R", "-m", "msg"]), (PathBuf::from("S"), Some("R".into()), Some("msg".into())));
        assert_eq!(commit(&["slicefs", "root", "commit", "S", "--message=-x"]), (PathBuf::from("S"), None, Some("-x".into())));
        // `-m` with no ref: the default branch.
        assert_eq!(commit(&["slicefs", "root", "commit", "S", "-m", "msg"]), (PathBuf::from("S"), None, Some("msg".into())));
        assert_eq!(commit(&["slicefs", "root", "commit", "S", "-m", "-x"]), (PathBuf::from("S"), None, Some("-x".into())));
        assert_eq!(commit(&["slicefs", "root", "commit", "S", "-r", "-m", ""]), (PathBuf::from("S"), Some("-r".into()), Some(String::new())));
    }

    #[test]
    fn test_pin_subcommands_parse() {
        match Cli::try_parse_from(["slicefs", "pin", "add", "S", "HASH"]).unwrap().command {
            Cmd::Pin { cmd: PinCmd::Add { store, hash, from_ref, name, ttl } } => {
                assert_eq!((store, hash.as_deref(), from_ref, name, ttl), (PathBuf::from("S"), Some("HASH"), None, None, None));
            }
            _ => panic!("expected Pin Add"),
        }
        match Cli::try_parse_from(["slicefs", "pin", "add", "S", "--ref", "main", "--name", "n", "--ttl", "7d"]).unwrap().command {
            Cmd::Pin { cmd: PinCmd::Add { hash, from_ref, name, ttl, .. } } => {
                assert_eq!((hash, from_ref.as_deref(), name.as_deref(), ttl.as_deref()), (None, Some("main"), Some("n"), Some("7d")));
            }
            _ => panic!("expected Pin Add"),
        }
        // A ref and a name can start with a hyphen: the name rules refuse them, the parser does not.
        match Cli::try_parse_from(["slicefs", "pin", "add", "S", "--ref", "-r", "--name", "-x"]).unwrap().command {
            Cmd::Pin { cmd: PinCmd::Add { from_ref, name, .. } } => assert_eq!((from_ref.as_deref(), name.as_deref()), (Some("-r"), Some("-x"))),
            _ => panic!("expected Pin Add"),
        }
        match Cli::try_parse_from(["slicefs", "pin", "list", "S"]).unwrap().command {
            Cmd::Pin { cmd: PinCmd::List { store } } => assert_eq!(store, PathBuf::from("S")),
            _ => panic!("expected Pin List"),
        }
        let cli = Cli::try_parse_from(["slicefs", "--json", "pin", "rm", "S", "-p"]).unwrap();
        assert!(cli.json);
        match cli.command {
            Cmd::Pin { cmd: PinCmd::Rm { store, target } } => assert_eq!((store, target.as_str()), (PathBuf::from("S"), "-p")),
            _ => panic!("expected Pin Rm"),
        }
        Cli::try_parse_from(["slicefs", "pin", "rm", "S"]).expect_err("a pin is required");
        Cli::try_parse_from(["slicefs", "pin", "add", "S"]).expect_err("a hash or --ref is required");
        Cli::try_parse_from(["slicefs", "pin", "add", "S", "HASH", "--ref", "main"]).expect_err("a hash and --ref together are refused");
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
    fn workers_above_the_limit_is_refused() {
        let limit = slicefs::pool::WORKERS_LIMIT;
        assert_eq!(workers(&["--workers", &limit.to_string()]).unwrap(), Some(limit));
        let e = workers(&["--workers", &(limit + 1).to_string()]).expect_err("above the limit is refused");
        assert_eq!(e.kind(), clap::error::ErrorKind::ValueValidation, "{e}");
        assert!(e.to_string().contains(&limit.to_string()), "the error names the limit: {e}");
        assert_eq!(parse_workers(&usize::MAX.to_string()).unwrap_err(), format!("{} workers is too many; use at most {limit}", usize::MAX));
    }

    #[test]
    fn workers_above_eight_is_accepted() {
        assert_eq!(workers(&["--workers", "16"]).unwrap(), Some(16));
    }

    #[test]
    fn rehash_parses_to_and_dry_run() {
        let cli = Cli::try_parse_from(["slicefs", "rehash", "--to", "sha256", "./s", "./d"]).unwrap();
        match cli.command {
            Cmd::Rehash { to, chunk_profile, dry_run, src, dst } => {
                assert_eq!((to.as_deref(), chunk_profile, dry_run), (Some("sha256"), None, false));
                assert_eq!((src, dst), (PathBuf::from("./s"), Some(PathBuf::from("./d"))));
            }
            _ => panic!("expected Rehash"),
        }
        let cli = Cli::try_parse_from(["slicefs", "rehash", "--to", "blake3-256", "--dry-run", "./s"]).unwrap();
        match cli.command {
            Cmd::Rehash { to, dry_run, dst, .. } => assert_eq!((to.as_deref(), dry_run, dst), (Some("blake3-256"), true, None)),
            _ => panic!("expected Rehash"),
        }
    }

    #[test]
    fn rehash_parses_a_chunk_profile_in_kib() {
        let cli = Cli::try_parse_from(["slicefs", "rehash", "--chunk-profile", "64/256/1024", "./s", "./d"]).unwrap();
        match cli.command {
            Cmd::Rehash { to, chunk_profile, .. } => {
                assert_eq!(to, None, "--to defaults to the hash of the source");
                assert_eq!(chunk_profile, Some(chunk_store::ChunkProfile::new(64 << 10, 256 << 10, 1 << 20).unwrap()));
            }
            _ => panic!("expected Rehash"),
        }
        Cli::try_parse_from(["slicefs", "rehash", "--chunk-profile", "64K/256K/1M", "./s", "./d"]).expect_err("units are refused");
    }

    #[test]
    fn rehash_refuses_an_unknown_hash() {
        let err = Cli::try_parse_from(["slicefs", "rehash", "--to", "md5", "./s", "./d"]).expect_err("an unknown hash is refused").to_string();
        assert!(err.contains("unknown hash \"md5\"") && err.contains("sha256"), "{err}");
        Cli::try_parse_from(["slicefs", "rehash"]).expect_err("the source path is required");
    }
}
