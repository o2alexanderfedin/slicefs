//! [`App`]: the services of SliceFS, built once by the composition root.

use std::io;
use std::path::{Path, PathBuf};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use object_core::hash::ObjectHasher;
use storage::FileSync;
use storage_engine::{Buffers, BusyCounters, Clock, Codecs, DirHome, HostIds, LogHome, Siblings, StopFlag, Store, SystemClock, Tuning, DEFAULT_CODECS};

use crate::backend::{Backend, DirBackend, DirBackendWith};
use crate::collector::{Collector, EngineCollector};
use crate::config::Config;
use crate::location::{self, Location};
use crate::opener::OpenMode;
use crate::step_policy::StepPolicy;

/// The one function that builds an engine `Store` (see [`App::open_store`]).
pub trait StoreOpener {
    fn open_store(&self, at: &Location, mode: &OpenMode) -> io::Result<Store>;

    /// True when this program knows the header flag `name` although the list
    /// of the flags of this release does not have it: a test plays a newer
    /// release that knows the flag (see [`AppBuilder::known_flag`]). Default:
    /// no flag.
    #[doc(hidden)]
    fn knows_flag(&self, _name: &str) -> bool {
        false
    }

    /// The stall limit of the slot wait (`Tuning::slot_stall`) that
    /// [`StoreOpener::open_store`] gives each store. A mount checks it at
    /// its start ([`crate::config::check_slot_stall`]). Default: the default
    /// of `mount.stall_limit`.
    #[doc(hidden)]
    fn slot_stall(&self) -> Duration {
        crate::config::STALL_LIMIT_DEFAULT
    }
}

/// The places of this machine for a store.
pub trait HostPlaces {
    /// The branch that a command works on: `branch` of the config, else the
    /// host name ([`crate::host::default_branch`]).
    fn branch(&self) -> io::Result<String>;
    /// The journal folder of the branches of the store `at` on this machine:
    /// the folder of the store in `local` (the `--local-dir` of the call), else
    /// in `local_dir` of the config, else `local` in the store directory. The
    /// lease home and the journal of a branch are always this one folder.
    fn journal_dir(&self, at: &Location, local: Option<&Path>) -> PathBuf;
    /// The folder of the control files of a mount: `ctl` in the store
    /// directory. For a store with no directory (a URL): `ctl` in a folder of
    /// the run folder of this user (`run_dir` of the config), named by a digest
    /// of the store location and its S3 endpoint, the same for every `local`
    /// (R8 of Phase 61); with no run folder, `ctl` in
    /// [`HostPlaces::journal_dir`] (the place of v2.7.0).
    fn ctl_dir(&self, at: &Location, local: Option<&Path>) -> PathBuf;
    /// The ids of this host for the proof of a lease: the base ids, and the
    /// machine id of `machine_id_file` of the config when they have none
    /// ([`crate::host::host_ids_from`]).
    fn host_ids(&self, at: &Location, local: Option<&Path>) -> io::Result<HostIds>;
    /// How the journals of the branches make their files durable (default
    /// `FileSync::Full`).
    fn file_sync(&self) -> FileSync {
        FileSync::Full
    }
    /// The home of the journals of the branches of the store `at` (the write
    /// log of each branch and its lock), with the ids `ids` of this host:
    /// a [`DirHome`] in [`HostPlaces::journal_dir`] with
    /// [`HostPlaces::file_sync`]. Each open of a branch and the lease sweep
    /// of a root map get their home here.
    fn log_home(&self, at: &Location, local: Option<&Path>, ids: HostIds) -> Arc<dyn LogHome + Send + Sync> {
        Arc::new(DirHome::with_ids(&self.journal_dir(at, local), ids).with_sync(self.file_sync()))
    }
    /// The time with no progress of the store after which a wait for the
    /// store ends with an error: `mount.stall_limit` of the config (default
    /// [`crate::config::STALL_LIMIT_DEFAULT`]). Each file system that a mount
    /// builds gets it.
    fn stall_limit(&self) -> Duration {
        crate::config::STALL_LIMIT_DEFAULT
    }
    /// The test hook of the recovery of a write log (see
    /// [`AppBuilder::recovery_hook`]). Default: none.
    #[doc(hidden)]
    fn recovery_hook(&self) -> Option<RecoveryHook> {
        None
    }
    /// The step policy of the writes (#655). Each file system that a mount
    /// or a write-log recovery builds gets it. The default body gives
    /// `After(STEP_FALLBACK_DEFAULT)` (3) and reads no config. [`App`] gives
    /// the policy of [`AppBuilder::step_policy`], else the policy of
    /// `write.step_fallback` of its config.
    fn step_policy(&self) -> Arc<dyn StepPolicy> {
        crate::step_policy::policy_of(crate::config::STEP_FALLBACK_DEFAULT)
    }
}

/// A point of the recovery of a write log (and the open of the copy of a
/// rehash) where the hook of [`AppBuilder::recovery_hook`] runs.
///
/// For the tests of the workspace only. Not a stable API.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryPoint {
    /// The chunk store of the branch is open (the own writer of the mount
    /// start or of the command), and the replay did not start.
    BeforeReplay,
    /// A recovery of a command (`recover_pending_log`) ended its replay and
    /// its commit; the chunk store is not closed.
    BeforeClose,
    /// Not a recovery: `slicefs rehash` opened the chunk store of its copy,
    /// and the copy did not put anything yet (plan 71-18).
    CopyOpened,
}

/// A function that a test runs at each [`RecoveryPoint`], with the chunk
/// store of the recovery (for example, to make that store busy).
///
/// For the tests of the workspace only. Not a stable API.
#[doc(hidden)]
pub type RecoveryHook = Arc<dyn Fn(RecoveryPoint, &Arc<chunk_store::ChunkStore>) + Send + Sync>;

/// The hashers that this program knows. The header check and the open take
/// the hasher from here.
pub trait Hashers {
    fn hasher_by_name(&self, name: &str) -> Option<&'static dyn ObjectHasher>;
    fn hasher_by_tag(&self, tag: u8) -> Option<&'static dyn ObjectHasher>;
}

/// The accessor of the GC policy of an [`App`] (see [`AppBuilder::collector`]).
/// It is one of the bounds of [`MountServices`]: the collector thread of a
/// mount runs its rounds through it.
pub trait CollectorService {
    fn collector(&self) -> Arc<dyn Collector>;
}

/// The services of a mount: the four small traits ([`StoreOpener`],
/// [`HostPlaces`], [`Hashers`], [`CollectorService`]), and a cheap clone that
/// the threads of the mount keep (the request thread, the collector check, the
/// follower). It is only a name for these bounds: each type that has them has
/// it.
pub trait MountServices: StoreOpener + HostPlaces + Hashers + CollectorService + Clone + Send + Sync + 'static {}

impl<T: StoreOpener + HostPlaces + Hashers + CollectorService + Clone + Send + Sync + 'static> MountServices for T {}

/// Owns the shared services. Cheap to clone (one `Arc`).
#[derive(Clone)]
pub struct App {
    inner: Arc<Inner>,
}

struct Inner {
    config: Config,
    clock: Arc<dyn Clock>,
    tuning: Tuning,
    /// One backend for each scheme.
    backends: Vec<Arc<dyn Backend>>,
    /// The base ids of this host: given to the builder, else the system ids,
    /// read at the first use.
    host_ids: OnceLock<HostIds>,
    hashers: Vec<&'static dyn ObjectHasher>,
    /// The header flags that a test says this program knows.
    known_flags: Vec<String>,
    /// The GC policy.
    collector: Arc<dyn Collector>,
    /// The sync of the journals and of the directory backend.
    file_sync: FileSync,
    /// The one home of the journals of every store of a test (see
    /// [`AppBuilder::log_home`]). `None`: a `DirHome` for each store.
    log_home: Option<Arc<dyn LogHome + Send + Sync>>,
    /// The zstd contexts of every store.
    codecs: Arc<Codecs>,
    /// One sibling set for each store location (its home key), given to
    /// each store that this `App` opens there (MULTI-01). `None`: the
    /// builder turned the sharing off. Only memory; a leaf lock.
    siblings: Option<Mutex<HashMap<Vec<u8>, Arc<Siblings>>>>,
    /// The read buffers of every store.
    buffers: Arc<Buffers>,
    /// The busy-source counters of every store that this `App` opens.
    busy: Arc<BusyCounters>,
    /// The test hook of the recovery of a write log (`None`: no hook).
    recovery_hook: Option<RecoveryHook>,
    /// The process stop flag of every store that this `App` opens. It is set
    /// at the first stop signal. Each store gets its own per-mount part
    /// through `StopFlag::for_store`.
    stop: StopFlag,
    /// What a write does after dropped steps in a row (#655): built once, in
    /// `AppBuilder::build`.
    step_policy: Arc<dyn StepPolicy>,
}

impl App {
    /// The default services for `config`.
    pub fn new(config: Config) -> io::Result<App> {
        App::builder(config).build()
    }

    pub fn builder(config: Config) -> AppBuilder {
        AppBuilder { config, clock: None, tuning: None, backends: Vec::new(), host_ids: None, hashers: Vec::new(), known_flags: Vec::new(), collector: None, file_sync: FileSync::Full, log_home: None, codecs: None, buffers: None, share_dedup: true, recovery_hook: None, step_policy: None, check_step_policy: true }
    }

    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    /// The clock that [`AppBuilder::clock`] set (default: `SystemClock`). It is
    /// the clock of every store that this `App` opens. A program that embeds
    /// SliceFS gives it to its own threads, so that one clock moves all waits;
    /// a test sets a `ManualClock` and advances it.
    pub fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.inner.clock)
    }

    /// The zstd contexts of every store that this `App` opens: those of
    /// [`AppBuilder::codecs`], else pools of [`DEFAULT_CODECS`] contexts, or
    /// no pools with the key `pools = off`.
    pub fn codecs(&self) -> Arc<Codecs> {
        Arc::clone(&self.inner.codecs)
    }

    /// The read buffers of every store that this `App` opens: those of
    /// [`AppBuilder::buffers`], else `Buffers::pooled()`, or
    /// `Buffers::none()` with the key `pools = off` (no idle buffer, but the
    /// decoded-chunk slots stay).
    pub fn buffers(&self) -> Arc<Buffers> {
        Arc::clone(&self.inner.buffers)
    }

    /// The busy-source counters of every store that this `App` opens (the
    /// collector store too). One set for the `App`: all roots of one store
    /// process share it. Only memory.
    pub fn busy_counters(&self) -> Arc<BusyCounters> {
        Arc::clone(&self.inner.busy)
    }

    /// The stop flag of this `App`. Call `stop_process` on it at the first
    /// stop signal: every wait of every store that this `App` opened then
    /// ends. A program that embeds SliceFS and has its own signal handling
    /// uses it. Each store has its own part too (`for_store`), which one
    /// mount sets when it ends.
    pub fn stop_flag(&self) -> StopFlag {
        self.inner.stop.clone()
    }

    pub(crate) fn tuning(&self) -> &Tuning {
        &self.inner.tuning
    }

    pub(crate) fn known_flags(&self) -> &[String] {
        &self.inner.known_flags
    }

    /// The backend for `scheme`.
    pub(crate) fn backend(&self, scheme: &str) -> Option<&Arc<dyn Backend>> {
        self.inner.backends.iter().find(|b| b.scheme() == scheme)
    }

    /// The local folder of a call: `local`, else `local_dir` of the config.
    pub(crate) fn local<'a>(&'a self, local: Option<&'a Path>) -> Option<&'a Path> {
        local.or(self.inner.config.host.local_dir.as_deref())
    }

    /// The bytes that name the place of `at` (its backend says them).
    fn home_key(&self, at: &Location) -> Vec<u8> {
        match self.backend(at.scheme()) {
            Some(b) => b.home_key(at),
            None => DirBackend.home_key(at),
        }
    }

    /// The whole folder of this machine that holds the journals: `local`, else
    /// `local_dir` of the config, else [`default_local_dir`]. The machine id
    /// file must be outside all of it.
    /// The sibling set of the store at `at`: the same one for each open of
    /// one location, `None` when the builder turned the sharing off
    /// ([`AppBuilder::share_dedup`]).
    pub(crate) fn siblings(&self, at: &Location) -> Option<Arc<Siblings>> {
        let sets = self.inner.siblings.as_ref()?;
        let key = self.home_key(at);
        let mut sets = sets.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Some(Arc::clone(sets.entry(key).or_default()))
    }

    fn machine_dir(&self, at: &Location, local: Option<&Path>) -> PathBuf {
        self.local(local).map_or_else(|| default_local_dir(at), Path::to_path_buf)
    }

    /// The bytes that name the `ctl/` folder of the store at `at` in the run
    /// folder: the home key of the store, a 0 byte, then the S3 endpoint of
    /// the config ([`normal_endpoint`]; none: AWS). One bucket and prefix on
    /// two servers are two stores, so they get two folders.
    fn ctl_key(&self, at: &Location) -> Vec<u8> {
        let mut key = self.home_key(at);
        key.push(0);
        if let Some(url) = &self.inner.config.s3.endpoint {
            key.extend_from_slice(normal_endpoint(url).as_bytes());
        }
        key
    }
}

/// The S3 endpoint `url` in one form: the scheme and the host (with its
/// port) in lower case, no port when it is the default port of the scheme
/// (80 for `http`, 443 for `https`: IN-05 of the Phase 61 review), the rest
/// as it is, no trailing `/`.
pub(crate) fn normal_endpoint(url: &str) -> String {
    let url = url.trim_end_matches('/');
    let (scheme, rest) = url.split_once("://").map_or(("", url), |(scheme, rest)| (scheme, rest));
    let (host, path) = rest.split_once('/').map_or((rest, None), |(host, path)| (host, Some(path)));
    let scheme = scheme.to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => Some(":80"),
        "https" => Some(":443"),
        _ => None,
    };
    let host = default_port.and_then(|port| host.strip_suffix(port)).unwrap_or(&host);
    let mut out = String::new();
    if !scheme.is_empty() {
        out.push_str(&scheme);
        out.push_str("://");
    }
    out.push_str(host);
    if let Some(path) = path {
        out.push('/');
        out.push_str(path);
    }
    out
}

/// The journal folder of `at` when no local folder is given: `local` in the
/// store directory. A store with no directory needs `--local-dir`; a command
/// with no such option was refused before, and the path here is one that no
/// command uses.
fn default_local_dir(at: &Location) -> PathBuf {
    match at {
        Location::Dir(dir) => dir.join("local"),
        Location::Url { .. } => PathBuf::from("/nonexistent/slicefs-local-dir-is-required"),
    }
}

impl HostPlaces for App {
    fn branch(&self) -> io::Result<String> {
        match &self.inner.config.host.branch {
            Some(b) => Ok(b.clone()),
            None => crate::host::default_branch(),
        }
    }

    fn journal_dir(&self, at: &Location, local: Option<&Path>) -> PathBuf {
        match self.local(local) {
            Some(local) => location::store_home_in(at, &self.home_key(at), local),
            None => default_local_dir(at),
        }
    }

    fn ctl_dir(&self, at: &Location, local: Option<&Path>) -> PathBuf {
        match (at, &self.inner.config.host.run_dir) {
            (Location::Dir(dir), _) => dir.join("ctl"),
            (Location::Url { .. }, Some(run)) => run.join(location::digest_name(&self.ctl_key(at))).join("ctl"),
            (Location::Url { .. }, None) => self.journal_dir(at, local).join("ctl"),
        }
    }

    fn host_ids(&self, at: &Location, local: Option<&Path>) -> io::Result<HostIds> {
        let base = self.inner.host_ids.get_or_init(HostIds::system).clone();
        crate::host::host_ids_from(base, self.inner.config.host.machine_id_file.as_deref(), &at.path(), &self.machine_dir(at, local))
    }

    fn file_sync(&self) -> FileSync {
        self.inner.file_sync
    }

    fn log_home(&self, at: &Location, local: Option<&Path>, ids: HostIds) -> Arc<dyn LogHome + Send + Sync> {
        match &self.inner.log_home {
            Some(home) => Arc::clone(home),
            None => Arc::new(DirHome::with_ids(&self.journal_dir(at, local), ids).with_sync(self.file_sync())),
        }
    }

    fn stall_limit(&self) -> Duration {
        crate::mount::stall_limit(&self.inner.config)
    }

    fn recovery_hook(&self) -> Option<RecoveryHook> {
        self.inner.recovery_hook.clone()
    }

    fn step_policy(&self) -> Arc<dyn StepPolicy> {
        Arc::clone(&self.inner.step_policy)
    }
}

impl CollectorService for App {
    fn collector(&self) -> Arc<dyn Collector> {
        Arc::clone(&self.inner.collector)
    }
}

impl Hashers for App {
    fn hasher_by_name(&self, name: &str) -> Option<&'static dyn ObjectHasher> {
        self.inner.hashers.iter().copied().find(|h| h.name() == name)
    }

    fn hasher_by_tag(&self, tag: u8) -> Option<&'static dyn ObjectHasher> {
        self.inner.hashers.iter().copied().find(|h| h.tag() == tag)
    }
}

/// Builds an [`App`]. Each service that is not given has its default.
pub struct AppBuilder {
    config: Config,
    clock: Option<Arc<dyn Clock>>,
    tuning: Option<Tuning>,
    backends: Vec<Arc<dyn Backend>>,
    host_ids: Option<HostIds>,
    hashers: Vec<&'static dyn ObjectHasher>,
    known_flags: Vec<String>,
    collector: Option<Arc<dyn Collector>>,
    file_sync: FileSync,
    log_home: Option<Arc<dyn LogHome + Send + Sync>>,
    codecs: Option<Arc<Codecs>>,
    buffers: Option<Arc<Buffers>>,
    share_dedup: bool,
    recovery_hook: Option<RecoveryHook>,
    step_policy: Option<Arc<dyn StepPolicy>>,
    /// False only for an in-crate test that needs a policy that locks the
    /// first step (`step_policy_unchecked`).
    check_step_policy: bool,
}

impl AppBuilder {
    /// The clock of every store (default: `SystemClock`).
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = Some(clock);
        self
    }

    /// The sizes and the times of every store, also the lease times (default:
    /// `Tuning::default()`).
    pub fn tuning(mut self, t: Tuning) -> Self {
        self.tuning = Some(t);
        self
    }

    /// A backend. It replaces the backend of the same scheme (default: the
    /// directory backend for `""`).
    pub fn backend(mut self, b: Arc<dyn Backend>) -> Self {
        self.backends.retain(|old| old.scheme() != b.scheme());
        self.backends.push(b);
        self
    }

    /// The base ids of this host (default: `HostIds::system()`).
    pub fn host_ids(mut self, ids: HostIds) -> Self {
        self.host_ids = Some(ids);
        self
    }

    /// One more hasher, after those of `object_core::hash::hashers()`.
    pub fn hasher(mut self, h: &'static dyn ObjectHasher) -> Self {
        self.hashers.push(h);
        self
    }

    /// The GC policy of the collector thread of a mount and of `slicefs gc`
    /// (default: [`EngineCollector`], the rounds of today).
    pub fn collector(mut self, c: Arc<dyn Collector>) -> Self {
        self.collector = Some(c);
        self
    }

    /// The step policy of the writes of every file system of a mount and of
    /// a write-log recovery (default: the policy of `write.step_fallback`).
    /// An injected policy wins over the key. A program that embeds SliceFS or
    /// a test sets it. [`AppBuilder::build`] refuses a policy that locks the
    /// first step (`After(0)`), as the key refuses 0.
    pub fn step_policy(mut self, p: Arc<dyn StepPolicy>) -> Self {
        self.step_policy = Some(p);
        self
    }

    /// The one check of the step fallback at the composition root (IN-03 of
    /// the Phase 72 review): 0 means "never optimistic" and is refused, also
    /// when it does not come through `ConfigBuilder` (the public field
    /// `Config.write`) and when it comes as an injected policy that locks the
    /// first step (`After(0)`).
    fn check_step_fallback(&self) -> io::Result<()> {
        let refuse = |text: String| Err(io::Error::new(io::ErrorKind::InvalidInput, text));
        if let Some(f) = self.config.write.step_fallback
            && let Err(e) = crate::config::check_step_fallback(f)
        {
            return refuse(format!("write.step_fallback: {e}"));
        }
        if let Some(p) = &self.step_policy
            && self.check_step_policy
            && p.decide(0) == crate::step_policy::StepDecision::Locked
        {
            return refuse(format!(
                "the injected step policy {p:?} locks the first step (a step fallback of 0): it is not valid; use off or a fallback after 1 or more dropped steps"
            ));
        }
        Ok(())
    }

    /// `step_policy` with no check, for an in-crate test that runs every step
    /// locked (`AlwaysLocked`).
    #[cfg(test)]
    pub(crate) fn step_policy_unchecked(mut self, p: Arc<dyn StepPolicy>) -> Self {
        self.step_policy = Some(p);
        self.check_step_policy = false;
        self
    }

    /// The zstd contexts of every store (default: pools of
    /// [`DEFAULT_CODECS`] contexts, or `Codecs::none()` with the key
    /// `pools = off`). These win over the key.
    pub fn codecs(mut self, c: Arc<Codecs>) -> Self {
        self.codecs = Some(c);
        self
    }

    /// The read buffers of every store (default: `Buffers::pooled()`, or
    /// `Buffers::none()` with the key `pools = off`). These win over the key.
    pub fn buffers(mut self, b: Arc<Buffers>) -> Self {
        self.buffers = Some(b);
        self
    }

    /// Lets the writers of one store in this process find the durable packs
    /// of each other (default: on). On: a file that two roots of one store
    /// write is stored once after the data of the first root is durable
    /// (MULTI-01). Off: each writer finds only its own places, so two roots
    /// can store a file two times until the collector drops a copy.
    pub fn share_dedup(mut self, on: bool) -> Self {
        self.share_dedup = on;
        self
    }

    /// For a test only: this program knows the header flag `name`, as a newer
    /// release that knows it would ([`StoreOpener::knows_flag`]). A header is
    /// a create-once tag, so a test cannot take a flag out of it; it gives the
    /// store to an `App` that knows the flag in place of that.
    #[doc(hidden)]
    pub fn known_flag(mut self, name: impl Into<String>) -> Self {
        self.known_flags.push(name.into());
        self
    }

    /// For a test only: how the journals and the directory backend make
    /// their files durable (default `FileSync::Full`). `FileSync::Skip` makes
    /// no sync call, so it is only for a store in a temporary folder of a test
    /// that does not crash the system: there a full sync on macOS costs much
    /// and proves nothing (#490). A backend given to [`AppBuilder::backend`]
    /// has its own sync.
    #[doc(hidden)]
    pub fn file_sync(mut self, sync: FileSync) -> Self {
        self.file_sync = sync;
        self
    }

    /// For a test only: the journals of the branches of every store of this
    /// `App` are in `home` (for example the `MemHome` of the `conformance`
    /// feature of `storage-engine`: in RAM, no file), not in a `DirHome` in
    /// the journal folder of each store. The journals are found by the name
    /// of the branch only, so the `App` must open only one store. Its host
    /// ids should be the ids of `home` ([`AppBuilder::host_ids`]).
    #[doc(hidden)]
    pub fn log_home(mut self, home: Arc<dyn LogHome + Send + Sync>) -> Self {
        self.log_home = Some(home);
        self
    }

    /// A function that runs at each [`RecoveryPoint`] of the recovery of a
    /// write log (the mount start and the commands that replay a log), with
    /// the chunk store of the recovery. A test uses it to make the own
    /// writer of that recovery busy. Default: none, and the recovery is as
    /// before.
    ///
    /// For the tests of the workspace only. Not a stable API.
    #[doc(hidden)]
    pub fn recovery_hook(mut self, hook: RecoveryHook) -> Self {
        self.recovery_hook = Some(hook);
        self
    }

    pub fn build(self) -> io::Result<App> {
        self.check_step_fallback()?;
        let mut backends: Vec<Arc<dyn Backend>> = Vec::new();
        if !self.backends.iter().any(|b| b.scheme().is_empty()) {
            backends.push(match self.file_sync {
                FileSync::Full => Arc::new(DirBackend),
                sync => Arc::new(DirBackendWith(sync)),
            });
        }
        backends.extend(self.backends);
        let mut hashers = object_core::hash::hashers().to_vec();
        hashers.extend(self.hashers);
        let host_ids = OnceLock::new();
        if let Some(ids) = self.host_ids {
            let _ = host_ids.set(ids);
        }
        let codecs = self.codecs.unwrap_or_else(|| {
            Arc::new(match self.config.host.pools {
                Some(false) => Codecs::none(),
                _ => Codecs::pooled(DEFAULT_CODECS),
            })
        });
        let buffers = self.buffers.unwrap_or_else(|| {
            Arc::new(match self.config.host.pools {
                Some(false) => Buffers::none(),
                _ => Buffers::pooled(),
            })
        });
        // One policy for the whole `App`: an injected one wins over the key
        // (both checked above).
        let step_policy = self
            .step_policy
            .unwrap_or_else(|| crate::step_policy::policy_of(self.config.write.step_fallback.unwrap_or(crate::config::STEP_FALLBACK_DEFAULT)));
        Ok(App {
            inner: Arc::new(Inner {
                config: self.config,
                clock: self.clock.unwrap_or_else(|| Arc::new(SystemClock::default())),
                tuning: self.tuning.unwrap_or_default(),
                backends,
                host_ids,
                hashers,
                known_flags: self.known_flags,
                collector: self.collector.unwrap_or_else(|| Arc::new(EngineCollector)),
                file_sync: self.file_sync,
                log_home: self.log_home,
                codecs,
                buffers,
                busy: Arc::new(BusyCounters::default()),
                recovery_hook: self.recovery_hook,
                stop: StopFlag::default(),
                siblings: self.share_dedup.then(Mutex::default),
                step_policy,
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IN-03 of the Phase 72 review: a step fallback of 0 ("never
    /// optimistic") is refused also when it does not come through
    /// `ConfigBuilder` (the public field `Config.write`) and when it comes as
    /// an injected policy object (`After(0)`): one check, at the build of the
    /// `App`. A valid value and a valid injected policy are kept.
    #[test]
    fn in03_the_app_refuses_a_step_fallback_of_0_from_the_field_and_from_an_injected_policy() {
        use crate::config::{StepFallback, WriteConfig};
        use crate::step_policy::{After, Off};
        let field = |f| Config { write: WriteConfig { step_fallback: Some(f) }, ..Config::default() };
        let refused = |r: io::Result<App>| r.err().map(|e| (e.kind(), e.to_string()));
        let from_field = refused(App::builder(field(StepFallback::After(0))).build());
        let injected = refused(App::builder(Config::default()).step_policy(Arc::new(After(0))).build());
        eprintln!("in03: from the field {from_field:?}; injected {injected:?}");
        assert!(from_field.as_ref().is_some_and(|(k, t)| *k == io::ErrorKind::InvalidInput && t.contains("write.step_fallback") && t.contains("0 is not a valid value")), "the field: {from_field:?}");
        assert!(injected.as_ref().is_some_and(|(k, t)| *k == io::ErrorKind::InvalidInput && t.contains("locks the first step")), "an injected After(0): {injected:?}");
        assert!(App::builder(field(StepFallback::After(1))).build().is_ok(), "1 is valid");
        assert!(App::builder(field(StepFallback::Off)).build().is_ok(), "off is valid");
        assert!(App::builder(Config::default()).step_policy(Arc::new(After(1))).build().is_ok(), "an injected After(1)");
        assert!(App::builder(Config::default()).step_policy(Arc::new(Off)).build().is_ok(), "an injected Off");
    }

    fn app(local: Option<&Path>) -> App {
        let mut c = Config::builder().branch("b");
        if let Some(l) = local {
            c = c.local_dir(l);
        }
        App::new(c.build().unwrap()).unwrap()
    }

    /// #862: with no home given, the home of the journals is a `DirHome` in
    /// the journal folder of the store: a lock of a branch makes its lock
    /// file there.
    #[test]
    fn the_default_log_home_is_a_dir_home_in_the_journal_folder() {
        let dir = tempfile::tempdir().unwrap();
        let at = Location::Dir(dir.path().join("store"));
        let a = App::builder(Config::builder().branch("b").build().unwrap()).file_sync(FileSync::Skip).build().unwrap();
        let journal = a.journal_dir(&at, None);
        let home = a.log_home(&at, None, HostIds::new(None, Some([7; 16])));
        let key = "k";
        let _held = home.lock(key).expect("the lock of a journal");
        assert!(journal.join(format!("{key}.lock")).is_file(), "the lock file is in the journal folder");
        assert!(home.ids() == HostIds::new(None, Some([7; 16])), "the home has the ids of the call");
    }

    /// #862: a home given to the builder is the home of every store of the
    /// `App`, whatever the store and the local folder, and the default home
    /// is not used.
    #[test]
    fn a_log_home_of_the_builder_is_the_home_of_every_store() {
        let dir = tempfile::tempdir().unwrap();
        let given: Arc<dyn LogHome + Send + Sync> = Arc::new(storage_engine::conformance::MemHome::new(1));
        let a = App::builder(Config::builder().branch("b").build().unwrap()).log_home(Arc::clone(&given)).build().unwrap();
        let ids = HostIds::new(None, Some([7; 16]));
        for at in [Location::Dir(dir.path().join("one")), Location::Dir(dir.path().join("two"))] {
            let home = a.log_home(&at, Some(dir.path()), ids.clone());
            assert!(std::ptr::addr_eq(Arc::as_ptr(&home), Arc::as_ptr(&given)), "the given home");
            let _held = home.lock("k2").expect("the lock of a journal");
            assert!(!a.journal_dir(&at, Some(dir.path())).exists(), "no file of the default home");
        }
    }

    #[test]
    fn the_journal_folder_has_one_rule() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let at = Location::Dir(store.clone());
        let name = location::digest_name(&location::dir_key(&store));
        // No local folder: `local` in the store.
        assert_eq!(app(None).journal_dir(&at, None), store.join("local"));
        // The config.
        let cfg = dir.path().join("cfg");
        assert_eq!(app(Some(&cfg)).journal_dir(&at, None), cfg.join(&name));
        // The local folder of the call wins.
        let call = dir.path().join("call");
        assert_eq!(app(Some(&cfg)).journal_dir(&at, Some(&call)), call.join(&name));
        assert_eq!(app(None).ctl_dir(&at, Some(&call)), store.join("ctl"));
        let s3 = Location::Url { scheme: "s3".into(), bucket: "b".into(), prefix: "p".into() };
        assert_eq!(app(Some(&cfg)).ctl_dir(&s3, None).parent().unwrap().parent(), Some(cfg.as_path()));
        assert!(app(None).journal_dir(&s3, None).starts_with("/nonexistent"));
    }

    /// R8: with a run folder, `ctl/` of a store at a URL is
    /// `<run folder>/<digest>/ctl` for every `--local-dir`; another prefix or
    /// another S3 endpoint is another folder; the endpoint has one form; a
    /// store in a folder keeps `<store>/ctl`.
    #[test]
    fn the_ctl_folder_of_a_url_store_is_keyed_by_the_store_not_by_the_local_dir() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        let with = |endpoint: Option<&str>| {
            let mut c = Config::builder().branch("b").run_dir(run.clone());
            if let Some(e) = endpoint {
                c = c.s3_endpoint(e);
            }
            App::new(c.build().unwrap()).unwrap()
        };
        let url = |prefix: &str| Location::Url { scheme: "s3".into(), bucket: "b".into(), prefix: prefix.into() };
        let (l1, l2) = (dir.path().join("l1"), dir.path().join("l2"));
        let a = with(None);
        let ctl = a.ctl_dir(&url("p"), Some(&l1));
        assert_eq!(ctl, a.ctl_dir(&url("p"), Some(&l2)));
        assert_eq!(ctl, a.ctl_dir(&url("p"), None));
        assert_eq!(ctl.parent().unwrap().parent(), Some(run.as_path()));
        assert_eq!(ctl.file_name().unwrap(), "ctl");
        assert!(ctl.parent().unwrap().file_name().unwrap().to_string_lossy().starts_with("store-"));
        assert_ne!(ctl, a.ctl_dir(&url("q"), Some(&l1)));
        // Another endpoint, another folder; the endpoint has one form.
        let e1 = with(Some("http://127.0.0.1:9000")).ctl_dir(&url("p"), Some(&l1));
        assert_ne!(e1, ctl);
        assert_ne!(e1, with(Some("http://127.0.0.1:9001")).ctl_dir(&url("p"), Some(&l1)));
        assert_eq!(e1, with(Some("HTTP://127.0.0.1:9000/")).ctl_dir(&url("p"), Some(&l2)));
        // IN-05 of the Phase 61 review: the default port of the scheme is
        // the same endpoint as no port. (An endpoint with no scheme opens no
        // store: the S3 client refuses it, so it gets no default scheme.)
        assert_eq!(normal_endpoint("HTTPS://S3.Example.COM:443/Path/"), "https://s3.example.com/Path");
        assert_eq!(normal_endpoint("http://h:80"), "http://h");
        assert_eq!(normal_endpoint("https://[::1]:443/"), "https://[::1]");
        assert_eq!(normal_endpoint("http://h:8080"), "http://h:8080");
        assert_eq!(normal_endpoint("http://h:443"), "http://h:443");
        assert_eq!(normal_endpoint("https://h:80"), "https://h:80");
        assert_eq!(normal_endpoint("host:9000"), "host:9000");
        assert_eq!(with(Some("http://h")).ctl_dir(&url("p"), Some(&l1)), with(Some("http://H:80/")).ctl_dir(&url("p"), Some(&l2)));
        // A store in a folder keeps `ctl/` in its folder.
        let store = dir.path().join("store");
        assert_eq!(a.ctl_dir(&Location::Dir(store.clone()), Some(&l1)), store.join("ctl"));
        // With no run folder, the place of v2.7.0: in the journal folder.
        let old = app(Some(&l1));
        assert_eq!(old.ctl_dir(&url("p"), None), old.journal_dir(&url("p"), None).join("ctl"));
    }

    #[test]
    fn the_branch_is_the_config_or_the_host() {
        assert_eq!(app(None).branch().unwrap(), "b");
        let host = App::new(Config::default()).unwrap().branch();
        assert_eq!(host.ok(), crate::host::default_branch().ok());
    }

    #[test]
    fn the_hashers_are_the_defaults_and_the_given_ones() {
        let a = app(None);
        let blake = object_core::hash::DEFAULT_HASHER;
        assert_eq!(a.hasher_by_name(blake.name()).map(|h| h.tag()), Some(blake.tag()));
        assert_eq!(a.hasher_by_tag(blake.tag()).map(|h| h.name()), Some(blake.name()));
        assert!(a.hasher_by_name("no-such-hash").is_none());
    }

    #[test]
    fn the_given_host_ids_are_used() {
        let ids = HostIds::new(None, Some([7; 16]));
        let a = App::builder(Config::default()).host_ids(ids.clone()).build().unwrap();
        let at = Location::Dir("/nonexistent/store".into());
        assert!(a.host_ids(&at, None).unwrap() == ids);
    }

    #[test]
    fn only_the_given_flags_are_known() {
        let a = App::builder(Config::default()).known_flag("test-ro-feature").build().unwrap();
        assert!(a.knows_flag("test-ro-feature"));
        assert!(!a.knows_flag("other"));
        assert!(!App::new(Config::default()).unwrap().knows_flag("test-ro-feature"));
    }
}
