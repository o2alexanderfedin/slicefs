//! The configuration of SliceFS: data only, no IO.
//!
//! A program builds a [`Config`] with [`Config::builder`]. The CLI builds it
//! from its flags. [`ConfigBuilder::build`] checks the values and does no IO.
//! An error names the key ([`ConfigError`]).

use std::path::PathBuf;
use std::time::Duration;

/// All the configuration of SliceFS. Each field that is `None` has the default
/// of its key (ADR 0002, "The configuration keys").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub host: HostConfig,
    pub s3: S3Config,
    pub mount: MountConfig,
    pub gc: GcConfig,
    pub write: WriteConfig,
}

/// The keys of this machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostConfig {
    /// `branch`: the branch that a command works on (`None`: the host name).
    pub branch: Option<String>,
    /// `local_dir`: the folder of the host-local files (`None`: `local` in the
    /// store directory).
    pub local_dir: Option<PathBuf>,
    /// `machine_id_file`: the file that names the machine id when the system
    /// has none.
    pub machine_id_file: Option<PathBuf>,
    /// `run_dir`: the run folder of this user. It holds the `ctl/` folder of
    /// each store at a URL, in a folder named by a digest of the store
    /// location and its S3 endpoint, so every mount and command of one such
    /// store on this machine finds one `ctl/` folder, whatever its
    /// `--local-dir` (R8 of Phase 61). `None`: the `ctl/` folder of a store at
    /// a URL is in its journal folder in `--local-dir` (the place of v2.7.0).
    /// The command line fills the default (`$XDG_STATE_HOME/slicefs`, else
    /// `$HOME/.local/state/slicefs`); the builder has none.
    pub run_dir: Option<PathBuf>,
    /// `pools`: reuse memory between requests: the zstd contexts and the
    /// read buffers of the stores (`None`: on). The pools keep at most 16
    /// idle zstd contexts of each kind and at most 2 MiB of idle read
    /// buffers. Off is for A/B runs: each use gets a new context or buffer.
    /// The key does not switch the decoded-chunk slot: with both values, a
    /// chunk that is larger than a READ (or that a READ ends in) is fetched
    /// and checked once and kept for the next READs of that file (the last
    /// 8 such chunks of a file; at most 64 MiB for all files together; the
    /// slot of a file is normally freed when its last handle closes). With
    /// off, that chunk is in a new buffer. The stored bytes and the bytes
    /// that reads return are the same with both values.
    pub pools: Option<bool>,
}

/// How to reach an S3 server. The login is not here: it is the standard chain
/// of AWS.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct S3Config {
    /// `s3.endpoint`: the URL of a server that is not Amazon.
    pub endpoint: Option<String>,
    /// `s3.region`.
    pub region: Option<String>,
    /// `s3.path_style`: the bucket is in the path of the URL.
    pub path_style: bool,
    /// `s3.allow_http`: plain HTTP also to another host.
    pub allow_http: bool,
    /// `s3.ca_file`: more certificates to trust.
    pub ca_file: Option<PathBuf>,
}

/// The defaults of the mount options. `None`: the default of the flag.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MountConfig {
    pub noatime: Option<bool>,
    pub allow_other: Option<bool>,
    pub wal_strategy: Option<String>,
    pub backend: Option<String>,
    /// Seconds.
    pub commit_interval: Option<u64>,
    /// Seconds.
    pub gc_interval: Option<u64>,
    /// The zstd level.
    pub compression: Option<i32>,
    /// Bytes.
    pub dirty_budget: Option<usize>,
    /// Bytes.
    pub dirty_limit: Option<usize>,
    /// Seconds.
    pub dirty_idle: Option<u64>,
    /// Seconds.
    pub dirty_expire: Option<u64>,
    /// Bytes.
    pub meta_cache_size: Option<usize>,
    pub workers: Option<usize>,
    /// Seconds.
    pub follow_interval: Option<u64>,
    /// Seconds. The time that a mount has at the first stop signal to
    /// unmount before its FUSE session is stopped.
    pub unmount_limit: Option<u64>,
    /// Seconds. The stall limit of the store process: the time with no
    /// finished pack upload after which a wait for the store ends with an
    /// error. 1 to [`STALL_LIMIT_MAX`]. A value of the whole store.
    pub stall_limit: Option<u64>,
}

/// The defaults of `slicefs gc`. `None`: the default of the flag.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GcConfig {
    /// Seconds.
    pub grace: Option<u64>,
    /// Seconds.
    pub name_grace: Option<u64>,
}

/// The keys of the write path of a mount and of the replay of a write log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteConfig {
    /// `write.step_fallback`: what a write does after its unlocked steps are
    /// dropped (#655). `None`: [`STEP_FALLBACK_DEFAULT`].
    pub step_fallback: Option<StepFallback>,
}

/// The value of `write.step_fallback`: what a write does after it has dropped
/// steps in a row.
///
/// The enum is `#[non_exhaustive]`: a later version can add a value. A
/// program that embeds SliceFS and matches it outside this crate needs a
/// wildcard arm:
///
/// ```
/// use slicefs::StepFallback;
/// fn after(f: StepFallback) -> Option<u32> {
///     match f {
///         StepFallback::After(k) => Some(k),
///         _ => None,
///     }
/// }
/// assert_eq!(after(StepFallback::After(3)), Some(3));
/// assert_eq!(after(StepFallback::Off), None);
/// ```
///
/// A match with no wildcard arm does not compile outside this crate:
///
/// ```compile_fail,E0004
/// use slicefs::StepFallback;
/// fn after(f: StepFallback) -> Option<u32> {
///     match f {
///         StepFallback::After(k) => Some(k),
///         StepFallback::Off => None,
///     }
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StepFallback {
    /// `off`: the old rule. A write tries its step again with the cell
    /// unlocked, and gives EIO after 16 dropped steps in a row.
    Off,
    /// A whole number K of 1 or more: after K dropped steps in a row, the
    /// next step of the call runs with the cell locked. It cannot be dropped,
    /// so the write finishes. There is no upper bound.
    After(u32),
}

impl std::fmt::Display for StepFallback {
    /// The text form of the flag, the variable and `store_options`: `off` or
    /// the number.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StepFallback::Off => f.write_str("off"),
            StepFallback::After(k) => write!(f, "{k}"),
        }
    }
}

/// A bad value of a configuration key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the configuration key {key}: {why}")]
pub struct ConfigError {
    /// The key, for example `s3.endpoint`.
    pub key: &'static str,
    /// The reason. It never repeats a secret of the value.
    pub why: String,
}

impl Config {
    /// A builder with every key at its default.
    pub fn builder() -> ConfigBuilder {
        ConfigBuilder::default()
    }
}

/// Builds a [`Config`]: one setter for each key.
#[derive(Clone, Debug, Default)]
pub struct ConfigBuilder {
    config: Config,
}

macro_rules! setters {
    ($($(#[$doc:meta])* $name:ident: $part:ident . $field:ident: $ty:ty;)*) => {
        $(
            $(#[$doc])*
            pub fn $name(mut self, value: impl Into<$ty>) -> Self {
                self.config.$part.$field = Some(value.into());
                self
            }
        )*
    };
}

impl ConfigBuilder {
    setters! {
        /// `branch`.
        branch: host.branch: String;
        /// `local_dir`.
        local_dir: host.local_dir: PathBuf;
        /// `machine_id_file`.
        machine_id_file: host.machine_id_file: PathBuf;
        /// `run_dir`.
        run_dir: host.run_dir: PathBuf;
        /// `pools` (`true`: on).
        pools: host.pools: bool;
        /// `s3.endpoint`.
        s3_endpoint: s3.endpoint: String;
        /// `s3.region`.
        s3_region: s3.region: String;
        /// `s3.ca_file`.
        s3_ca_file: s3.ca_file: PathBuf;
        /// `mount.noatime`.
        mount_noatime: mount.noatime: bool;
        /// `mount.allow_other`.
        mount_allow_other: mount.allow_other: bool;
        /// `mount.wal_strategy`.
        mount_wal_strategy: mount.wal_strategy: String;
        /// `mount.backend`.
        mount_backend: mount.backend: String;
        /// `mount.commit_interval` (seconds).
        mount_commit_interval: mount.commit_interval: u64;
        /// `mount.gc_interval` (seconds).
        mount_gc_interval: mount.gc_interval: u64;
        /// `mount.compression` (the zstd level).
        mount_compression: mount.compression: i32;
        /// `mount.dirty_budget` (bytes).
        mount_dirty_budget: mount.dirty_budget: usize;
        /// `mount.dirty_limit` (bytes).
        mount_dirty_limit: mount.dirty_limit: usize;
        /// `mount.dirty_idle` (seconds).
        mount_dirty_idle: mount.dirty_idle: u64;
        /// `mount.dirty_expire` (seconds).
        mount_dirty_expire: mount.dirty_expire: u64;
        /// `mount.meta_cache_size` (bytes).
        mount_meta_cache_size: mount.meta_cache_size: usize;
        /// `mount.workers`.
        mount_workers: mount.workers: usize;
        /// `mount.follow_interval` (seconds).
        mount_follow_interval: mount.follow_interval: u64;
        /// `mount.unmount_limit` (seconds).
        mount_unmount_limit: mount.unmount_limit: u64;
        /// `mount.stall_limit` (seconds).
        mount_stall_limit: mount.stall_limit: u64;
        /// `write.step_fallback`.
        write_step_fallback: write.step_fallback: StepFallback;
        /// `gc.grace` (seconds).
        gc_grace: gc.grace: u64;
        /// `gc.name_grace` (seconds).
        gc_name_grace: gc.name_grace: u64;
    }

    /// `s3.path_style`.
    pub fn s3_path_style(mut self, on: bool) -> Self {
        self.config.s3.path_style = on;
        self
    }

    /// `s3.allow_http`.
    pub fn s3_allow_http(mut self, on: bool) -> Self {
        self.config.s3.allow_http = on;
        self
    }

    /// Checks the values (no IO). An error names the key.
    pub fn build(self) -> Result<Config, ConfigError> {
        if let Some(url) = &self.config.s3.endpoint {
            check_endpoint(url).map_err(|why| ConfigError { key: "s3.endpoint", why })?;
        }
        if let Some(dir) = &self.config.host.run_dir {
            check_run_dir(dir).map_err(|why| ConfigError { key: "run_dir", why })?;
        }
        if let Some(secs) = self.config.mount.stall_limit {
            check_stall_limit(secs).map_err(|why| ConfigError { key: "mount.stall_limit", why })?;
        }
        if let Some(f) = self.config.write.step_fallback {
            check_step_fallback(f).map_err(|why| ConfigError { key: "write.step_fallback", why })?;
        }
        Ok(self.config)
    }
}

/// The default of `write.step_fallback`: after 3 dropped steps in a row, the
/// next step runs with the cell locked.
pub const STEP_FALLBACK_DEFAULT: StepFallback = StepFallback::After(crate::step_policy::STEP_FALLBACK_AFTER_DEFAULT);

/// The one check of `write.step_fallback` for the flag, the variable, the key
/// of the file and [`ConfigBuilder::build`]: `off`, or a whole number of 1 or
/// more. There is no upper bound: a larger number only means that the write
/// tries the step unlocked more often before it locks the cell.
pub fn check_step_fallback(f: StepFallback) -> Result<StepFallback, String> {
    if f == StepFallback::After(0) {
        return Err("0 is not a valid value: use off or a whole number of 1 or more".to_string());
    }
    Ok(f)
}

/// The default of `mount.stall_limit`: 60 s.
pub const STALL_LIMIT_DEFAULT: Duration = Duration::from_secs(60);

/// The largest `mount.stall_limit` in seconds. Each wait of a request job
/// ends at most `stall_limit` after its last progress, so the pool watchdog
/// needs `SUBMIT_WAIT > 3 x stall_limit`. The maximum comes from
/// [`crate::pool::SUBMIT_WAIT`]: a change of `SUBMIT_WAIT` moves it.
pub const STALL_LIMIT_MAX: u64 = (crate::pool::SUBMIT_WAIT.as_secs() - 1) / 3;

const _: () = assert!(STALL_LIMIT_DEFAULT.as_secs() >= 1 && STALL_LIMIT_DEFAULT.as_secs() <= STALL_LIMIT_MAX);

/// The one check of `mount.stall_limit` for the flag, the variable, the key
/// of the file and [`ConfigBuilder::build`]: whole seconds from 1 to
/// [`STALL_LIMIT_MAX`]. The text names a number and the bound only.
pub fn check_stall_limit(secs: u64) -> Result<u64, String> {
    if (1..=STALL_LIMIT_MAX).contains(&secs) {
        return Ok(secs);
    }
    Err(format!(
        "{secs} s is not in 1-{STALL_LIMIT_MAX}: the pool watchdog needs SUBMIT_WAIT > 3 x stall_limit, and SUBMIT_WAIT is {} s",
        crate::pool::SUBMIT_WAIT.as_secs()
    ))
}

/// The check of the stall limit of the slot wait (`Tuning::slot_stall`) of
/// the stores of a mount, at the start of the mount (WR-01 of the Phase 70
/// review). A program that embeds SliceFS can set this value in its
/// `Tuning`, and the value then stays (see `App::open_store`). The rule is
/// the rule of `mount.stall_limit`: more than 0 and at most
/// [`STALL_LIMIT_MAX`] s.
///
/// The reason: a request job with no park (a release, a truncate) and no
/// progress ends at most `stall_limit` + `slot_stall` + the throttle wait
/// (0.2 s) + one slice of the slot wait (1 s) after its last progress. The
/// pool watchdog aborts the daemon at [`crate::pool::SUBMIT_WAIT`] with no
/// progress, so this sum must stay below it. With both limits at most
/// [`STALL_LIMIT_MAX`], the assert below holds. A seed or another command
/// with no pool does not use this check: it may keep a larger value.
pub fn check_slot_stall(d: Duration) -> Result<Duration, String> {
    if !d.is_zero() && d <= Duration::from_secs(STALL_LIMIT_MAX) {
        return Ok(d);
    }
    Err(format!(
        "Tuning::slot_stall of this program is {d:?}; a mount needs more than 0 s and at most {STALL_LIMIT_MAX} s: a request with no progress must end before the pool watchdog (SUBMIT_WAIT, {} s) stops the daemon",
        crate::pool::SUBMIT_WAIT.as_secs()
    ))
}

// The bound of `check_slot_stall`: `stall_limit` + `slot_stall` + 0.2 s + 1 s
// stays below `SUBMIT_WAIT` when both limits are at most `STALL_LIMIT_MAX`.
const _: () = assert!(2 * STALL_LIMIT_MAX + 2 < crate::pool::SUBMIT_WAIT.as_secs());

/// Refuses a relative run folder (WR-04 of the Phase 61 review): it would
/// put the `ctl/` folder of a store at a URL in another place for each
/// current folder, so two mounts of one store would start two store
/// processes.
pub fn check_run_dir(dir: &std::path::Path) -> Result<(), String> {
    if dir.is_absolute() {
        return Ok(());
    }
    Err(format!("{} is a relative path; give an absolute path, so that each command finds the same run folder", dir.display()))
}

/// Refuses an endpoint with a user name or a password in its URL: the text of
/// an error can name the endpoint, and no secret may be in a message. The
/// refusal does not repeat the URL.
pub fn check_endpoint(url: &str) -> Result<(), String> {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("--s3-endpoint must not have a user name or a password in the URL".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builder_sets_each_key() {
        let c = Config::builder()
            .branch("b")
            .local_dir("/l")
            .machine_id_file("/m")
            .run_dir("/r")
            .pools(false)
            .s3_endpoint("http://127.0.0.1:9000")
            .s3_region("r")
            .s3_path_style(true)
            .s3_allow_http(true)
            .s3_ca_file("/ca")
            .mount_commit_interval(10u64)
            .mount_compression(6)
            .mount_unmount_limit(9u64)
            .gc_name_grace(5u64)
            .build()
            .unwrap();
        assert_eq!(c.host, HostConfig { branch: Some("b".into()), local_dir: Some("/l".into()), machine_id_file: Some("/m".into()), run_dir: Some("/r".into()), pools: Some(false) });
        // The builder fills no run folder: a library Config keeps `ctl/` of
        // a store at a URL in its `--local-dir` (R8).
        assert_eq!(Config::builder().build().unwrap().host.run_dir, None);
        // WR-04 of the Phase 61 review: a relative run folder is refused.
        assert_eq!(Config::builder().run_dir("state").build().unwrap_err().key, "run_dir");
        assert_eq!(c.s3, S3Config { endpoint: Some("http://127.0.0.1:9000".into()), region: Some("r".into()), path_style: true, allow_http: true, ca_file: Some("/ca".into()) });
        assert_eq!((c.mount.commit_interval, c.mount.compression, c.gc.name_grace), (Some(10), Some(6), Some(5)));
        assert_eq!(c.mount.unmount_limit, Some(9));
        assert_eq!(Config::builder().build().unwrap(), Config::default());
    }

    /// STALL-02: the limit is 1 to 66 (from `SUBMIT_WAIT`), checked the same
    /// way by `check_stall_limit` and by `build`.
    #[test]
    fn the_stall_limit_is_checked_against_the_pool_bound() {
        assert_eq!(STALL_LIMIT_MAX, 66);
        assert_eq!(check_stall_limit(1), Ok(1));
        assert_eq!(check_stall_limit(60), Ok(60));
        assert_eq!(check_stall_limit(66), Ok(66));
        for bad in [0, 67] {
            let why = check_stall_limit(bad).unwrap_err();
            assert!(why.contains("1-66") && why.contains("SUBMIT_WAIT > 3 x stall_limit") && why.contains("200 s"), "{why}");
        }
        assert_eq!(Config::builder().mount_stall_limit(67u64).build().unwrap_err().key, "mount.stall_limit");
        assert_eq!(Config::builder().mount_stall_limit(30u64).build().unwrap().mount.stall_limit, Some(30));
        assert_eq!(Config::default().mount.stall_limit, None);
    }

    /// D-05 of Phase 72 (#655): `write.step_fallback` is `off` or a whole
    /// number of 1 or more, with no upper bound. 0 is refused with a text that
    /// names the key, `off` and the range. The check is the same for
    /// `check_step_fallback` and for `build`. No key: the default, 3.
    #[test]
    fn the_step_fallback_of_zero_is_refused_and_the_rest_is_kept() {
        assert_eq!(Config::default().write.step_fallback, None);
        assert_eq!(STEP_FALLBACK_DEFAULT, StepFallback::After(3));
        let why = check_step_fallback(StepFallback::After(0)).unwrap_err();
        assert!(why.contains("off") && why.contains("1 or more"), "{why}");
        let e = Config::builder().write_step_fallback(StepFallback::After(0)).build().unwrap_err();
        assert_eq!(e.key, "write.step_fallback");
        assert!(e.why.contains("off") && e.why.contains("1 or more"), "{e}");
        for ok in [StepFallback::Off, StepFallback::After(1), StepFallback::After(3), StepFallback::After(u32::MAX)] {
            assert_eq!(check_step_fallback(ok), Ok(ok));
            assert_eq!(Config::builder().write_step_fallback(ok).build().unwrap().write.step_fallback, Some(ok));
        }
    }

    /// The text form of the value is `off` or the number: the form of the
    /// flag, the variable and `store_options`.
    #[test]
    fn the_step_fallback_shows_as_off_or_the_number() {
        assert_eq!(StepFallback::Off.to_string(), "off");
        assert_eq!(StepFallback::After(3).to_string(), "3");
        assert_eq!(StepFallback::After(u32::MAX).to_string(), "4294967295");
    }

    /// WR-01 of the Phase 70 review: a mount refuses a `slot_stall` of 0 and
    /// one above 66 s, and accepts each value up to 66 s (also below 1 s).
    #[test]
    fn the_slot_stall_of_a_mount_is_checked_against_the_pool_bound() {
        let max = Duration::from_secs(STALL_LIMIT_MAX);
        assert_eq!(check_slot_stall(max), Ok(max), "the maximum is accepted");
        assert_eq!(check_slot_stall(STALL_LIMIT_DEFAULT), Ok(STALL_LIMIT_DEFAULT));
        assert_eq!(check_slot_stall(Duration::from_millis(100)), Ok(Duration::from_millis(100)), "a value below 1 s is accepted");
        for bad in [Duration::ZERO, max + Duration::from_nanos(1), Duration::from_secs(67), Duration::from_secs(7 * 3600)] {
            let why = check_slot_stall(bad).unwrap_err();
            assert!(why.contains("Tuning::slot_stall") && why.contains("at most 66 s") && why.contains("SUBMIT_WAIT, 200 s"), "{why}");
        }
    }

    #[test]
    fn an_endpoint_with_user_info_is_refused_by_key_without_its_text() {
        for url in ["http://uname-x:pw-y@127.0.0.1:9000", "https://keyname-z@host/path", "http://a:b@h"] {
            let e = Config::builder().s3_endpoint(url).build().unwrap_err();
            assert_eq!(e.key, "s3.endpoint");
            let text = e.to_string();
            assert!(text.contains("s3.endpoint") && text.contains("user name"), "{text}");
            assert!(!text.contains("uname-x") && !text.contains("pw-y") && !text.contains("keyname-z") && !text.contains('@'), "{text}");
        }
        for url in ["http://127.0.0.1:9000", "https://host/a@b", "host:9000"] {
            assert!(Config::builder().s3_endpoint(url).build().is_ok(), "{url}");
        }
    }
}
