# ADR 0002: One composition root builds the services of SliceFS

- Date: 2026-12-07
- Decided by: the owner (Phase 42.1 decisions, 2026-12-07)
- Status: accepted. Phase 42.1 did the work (plans 01 to 10). The result is in
  [The composition root](../composition-root.md).

## The problem

Today the commands of SliceFS find their services in global state. They do not
get them as arguments. The evidence (code at `e3aa874a`):

- `main` writes the choices of the command line into three globals before a
  command runs:
  - `host::select` writes `--branch`, `--local-dir` and `--machine-id-file`
    into `SELECTED` (`crates/slicefs-cli/src/host.rs:23`). 17 calls of
    `selected_branch`, `selected_local` and `selected_s3` read them.
  - `store_spec::select` writes the `--s3-*` options into a second `SELECTED`
    (`crates/slicefs-cli/src/store_spec.rs:121`).
  - The S3 handles are in the global map `HANDLES`
    (`crates/slicefs-cli/src/store_spec.rs:349`).
- Many functions build an engine `Store`. `content.rs` has 12 open variants. Each
  variant sets a different part of the store by hand. Five of them set
  `es.lease_home` (`content.rs:388, 488, 554, 639, 657`). Three of them set no
  lease home on purpose (`store_io_read_branch`, `engine_store_for_read`,
  `open_read_only`). `header.rs` opens a store in four more places
  (`header.rs:577, 632, 1006, 1198`), and `gc.rs:78` and `mount.rs:875` open
  one more each. PR #358 almost missed one variant.
- `mount::run_mount` has 26 arguments (`crates/slicefs-cli/src/mount.rs:1183`).
- A test changes the lease times through a side door: `LeaseSetup` has the
  fields `times`, `host_ids` and `machine_id_file`
  (`crates/slicefs-cli/src/lease.rs:61-77`). `LeaseTimes::apply` writes them
  into the `Tuning` of some opens, but not of all opens.
- A unit test makes a header flag "known" through the global `KNOWN`
  (`crates/slicefs-cli/src/header.rs:901`).
- The library code (about 30 000 lines) is in the crate `slicefs-cli`. Only
  `cli.rs` and `main.rs` use `clap`. A program cannot use SliceFS as a library
  without the CLI crate.

All the globals, `static` items and environment reads of the workspace, and the
decision for each (code outside tests):

| Item | Place | Decision |
|---|---|---|
| `SELECTED` (branch, local dir, machine id file) | `slicefs-cli/src/host.rs:23` | delete; `Config` holds it |
| `SELECTED` (S3 options) | `slicefs-cli/src/store_spec.rs:121` | delete; `Config` holds it |
| `HANDLES` (S3 handles) | `slicefs-cli/src/store_spec.rs:349` | delete; the S3 backend object owns its cache |
| `KNOWN` (test only) | `slicefs-cli/src/header.rs:901` | delete; a test gives `App` the known flags |
| `SLICEFS_MACHINE_ID_FILE` | `slicefs-cli/src/host.rs:62` | keep the name; the CLI adapter reads it (key `machine_id_file`) |
| `SLICEFS_TEST_PANIC_CREATE` | `slicefs-cli/src/mount.rs:563` | delete; a hidden flag of `mount` in a debug build only, which fills a hidden field of the mount options |
| `SLICEFS_FUSE_TRACE` | `slicefs-cli/src/fuse_callbacks.rs:44` | keep: a debug switch, not configuration |
| `AWS_*` variables | `storage-s3/src/lib.rs:311` | keep: the standard login chain of AWS |
| `HASHERS` | `object-core/src/hash.rs:91` | keep as the default list; `App` owns the list that the commands use |
| `LOG_SYNCS` | `chunk-store/src/lib.rs:140` | keep for now: a log switch of the daemon; out of scope |
| `CLOCK_EPOCH` | `slicefs-cli/src/filesystem.rs:273` | keep: the start time of the flusher of one process |
| `HANDLES` (directory handles) | `storage/src/shared_dir.rs:52` | keep: one handle for each directory of a process; not configuration |
| counters, thread locals, `PIPE_WRITE`, `BIG_OUT`, `WINDOW` | engine, chunk store, signals | keep: not configuration |

## The decision

One composition root builds the services of SliceFS. In the binary it is
`main`. In a library user it is the code of that user. Every other function gets
its services as arguments (plain constructor injection). There is no DI
(dependency injection) framework crate.

### The public crate

A new crate `crates/slicefs` (package `slicefs`, library `slicefs`) is the
public API. It does not depend on `clap`. The crate `slicefs-cli` becomes a
thin user of it: it parses the flags, the environment and the TOML file into a
`Config`, builds one `App`, and calls the library.

Why a new crate, and not a rename of `slicefs-cli`:

- The owner wants a public crate that is not `slicefs-cli`.
- A rename of `slicefs-cli` changes about 30 scripts and workflows that use
  `-p slicefs-cli` or `crates/slicefs-cli/src/...` (`crash.yml`, `ci.yml`,
  `scripts/safety/*.sh`, `scripts/storage-inventory.sh`, and more). The binary,
  the tests and the example `crash_load` stay in `slicefs-cli`, so these scripts
  do not change.
- The work goes in steps. Plan 01 starts `slicefs` with the composition types
  and the store factory. Plan 09 moves the library modules of `slicefs-cli`
  into `slicefs`, and `slicefs-cli/src/lib.rs` re-exports them, so the 58 test
  files compile with no change.

### The types

```rust
// crate `slicefs`

/// Data only. No IO. Built once.
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub host: HostConfig,    // branch, local_dir, machine_id_file
    pub s3: S3Config,        // endpoint, region, path_style, allow_http, ca_file
    pub mount: MountConfig,  // the defaults of the mount options (TOML table)
    pub gc: GcConfig,        // grace, name_grace
}

impl Config {
    pub fn builder() -> ConfigBuilder;
}

impl ConfigBuilder {
    pub fn branch(self, name: impl Into<String>) -> Self;
    pub fn local_dir(self, dir: impl Into<PathBuf>) -> Self;
    pub fn s3_endpoint(self, url: impl Into<String>) -> Self;
    // ... one setter for each key of the TOML table
    /// Checks the values (no IO). An error names the key.
    pub fn build(self) -> Result<Config, ConfigError>;
}

/// Where a store is: a directory, or a URL of a backend (`s3://BUCKET/PREFIX`).
pub enum Location {
    Dir(PathBuf),
    Url { scheme: String, bucket: String, prefix: String },
}

/// The parts of an engine store that a backend gives.
pub struct Parts {
    pub packs: Arc<dyn SharedPacks>,
    pub values: Arc<dyn Values>,
    pub scratch: PathBuf,
}

/// A kind of storage. A new backend is a new implementation (O).
pub trait Backend: Send + Sync {
    /// The URL scheme that this backend serves ("" for a directory).
    fn scheme(&self) -> &str;
    /// The bytes that name the place of the store (for an S3 store: the
    /// endpoint, the bucket and the prefix). A keyed digest of them names the
    /// host-local folder of the store in `--local-dir`.
    fn home_key(&self, at: &Location) -> Vec<u8>;
    /// Connects to the store at `at`. `home` is the host-local folder of the
    /// store. The S3 backend keeps its handle cache in `self`.
    fn connect(&self, at: &Location, home: &Path) -> io::Result<Parts>;
}

/// How one open builds the store.
pub struct OpenMode {
    /// `Some`: the front options (hash, chunk profile, zstd level,
    /// read only). The factory calls `ChunkStore::prepare` with them.
    pub front: Option<chunk_store::Options>,
    /// `Some(node)`: set `Store::lease_home` with the node id of the header.
    /// `None`: no lease home (a bare open, a reader that writes nothing).
    pub lease_proof: Option<[u8; 16]>,
    /// Another scratch folder (for example the scratch of a sorter).
    pub scratch: Option<PathBuf>,
    /// The `--local-dir` of this call, if the call has one (a mount with
    /// `StartArgs::local_dir`, `rehash` into a copy). It wins over
    /// `Config.host.local_dir`.
    pub local: Option<PathBuf>,
}

/// The small traits that the commands use (I, D).
pub trait StoreOpener {
    /// THE one function that builds an engine `Store`.
    fn open_store(&self, at: &Location, mode: &OpenMode) -> io::Result<Store>;
}
pub trait HostPlaces {
    fn branch(&self) -> io::Result<String>;
    fn journal_dir(&self, at: &Location, local: Option<&Path>) -> PathBuf;
    fn ctl_dir(&self, at: &Location, local: Option<&Path>) -> PathBuf;
    fn host_ids(&self, at: &Location, local: Option<&Path>) -> io::Result<HostIds>;
}

/// The hashers that this program knows (O: a new hasher is given to the
/// builder). The header check and the open take the hasher from here.
pub trait Hashers {
    fn hasher_by_name(&self, name: &str) -> Option<&'static dyn ObjectHasher>;
    fn hasher_by_tag(&self, tag: u8) -> Option<&'static dyn ObjectHasher>;
}

/// The services of a mount: the three traits, and a clone that its threads
/// keep. Each type with these bounds has this trait.
pub trait MountServices: StoreOpener + HostPlaces + Hashers + Clone + Send + Sync + 'static {}

/// Owns the shared services. Cheap to clone (one `Arc`).
#[derive(Clone)]
pub struct App { /* Arc<Inner> */ }

impl App {
    /// The default services for `config`.
    pub fn new(config: Config) -> io::Result<App>;
    pub fn builder(config: Config) -> AppBuilder;
    pub fn config(&self) -> &Config;
}
impl StoreOpener for App { /* ... */ }
impl HostPlaces for App { /* ... */ }

impl AppBuilder {
    pub fn clock(self, clock: Arc<dyn Clock>) -> Self;       // default: SystemClock
    pub fn tuning(self, t: Tuning) -> Self;                  // default: Tuning::default()
    pub fn backend(self, b: Arc<dyn Backend>) -> Self;       // default: the directory backend
    pub fn host_ids(self, ids: HostIds) -> Self;             // default: HostIds::system()
    pub fn hasher(self, h: &'static dyn ObjectHasher) -> Self; // default: object_core::hash::hashers()
    pub fn build(self) -> io::Result<App>;
}
```

`App` owns these services: the `Config`, the clock, the `Tuning` (also the
lease times `renew`, `poll` and `expire`), the base `HostIds`, the hasher list,
and the backends by scheme (each backend owns its own cache, for example the S3
handles). `App::open_store` is the only function that builds an engine
`Store`. It does these steps in this sequence:

1. Find the backend for the scheme of the location. An unknown scheme is an
   error that names the scheme.
2. Connect (the backend makes `packs`, `values` and `scratch`).
3. Set `clock`, `t` (the `Tuning` of `App`), and, with `front`, call
   `ChunkStore::prepare` (hash, sizes of the profile, zstd level).
4. With `lease_proof`, set `lease_home` from `journal_dir(at, mode.local)`,
   `host_ids(at, mode.local)` and the node id. Without it, set no lease home.

The journal folder has one rule. The `local` of the call wins, then
`Config.host.local_dir`, then `local` in the store directory. The lease home
and the `DirHome` of the branch journal use the same function
(`HostPlaces::journal_dir`) with the same `local`, so they are always one
folder. The branch name is not part of the folder.

### The open matrix

Each open of today becomes one `OpenMode`. The behavior does not change.

| Open today | Header check | `front` | `lease_proof` |
|---|---|---|---|
| `open_copy_target` | `check_copy_target` | yes | yes |
| `open`, `store_io`, `store_io_with_level`, `store_io_unchecked` (`open_parsed_with`) | `Write`, or read only | yes | yes |
| `open_branch_timed` and its users | `Write`, or read only | yes | yes, when the header has a node id |
| `collector_store` | read only | yes | yes |
| `ref_map_for`, `copy_ref_map` | `Read` or `Write`; `check_copy_target` | yes | yes |
| `store_io_read_held` (`store_io_read_tag`, `store_io_read_ref`, `store_io_read_branch_held`) | `Read` | yes, read only | yes |
| `store_io_read_branch` | `Read` | yes, read only | no |
| `open_read_only` | `Read` | yes, read only | no |
| `engine_store_for_read`, `gc.rs:78`, `mount.rs:875` | none | no | no |
| `header.rs:577, 632, 1006, 1198` (read and write the header tag) | none | no | no |

A header read needs a store before the node id is known. That is the bare open
(`front: None, lease_proof: None`) of the same factory.

One change: today only some opens take the lease times of a test
(`LeaseSetup::apply`). With `App`, every open takes the `Tuning` of `App`. A
test that wants short times builds an `App` with a short `Tuning`.

### The clock

The `Clock` of `App` goes into `Store::clock` of each store, and so into
the file system of each mount. After Phase 45, the clock controls each wait
and each read of the monotonic time in `slicefs` and `storage-engine`:

- The engine: the expiry of a lease, the wait of a takeover, the steps and
  graces of the collector, the wait for a free upload slot, the retries of a
  call that changed nothing, and the renewals of `build::keep_alive`.
- The threads of a mount: the lease renew threads (writer, hold, views), the
  collector thread, the follower, and the progress lines of a lease wait.
- The request layer: the deadline of a request, the busy retry, the retry
  park, the worker pool and its watchdog, the commit timer, and the unmount
  watcher of FUSE-T.
- The file system: the passes of the flusher, the throttle wait, and the
  waits for a step of a file.

A thread that waits between its passes waits on a `StopSignal` of the clock.
A condvar wait gets each slice of its time from `Clock::slice` on the line of
the wait. Thus, when a test moves the clock, the wait wakes.

The `Clock` does not control these times:

- The wall time: file times, the times of roots and pins, the UUIDv7 IDs
  (unique IDs that start with a time) of refs and of `ctl/` requests, and
  the times in log lines. A test sets the wall time of a file operation with
  `oplog::Clock::freeze_at`.
- Waits on other processes: the `flock` retries (`flock` is the file lock
  call of the OS) of `store.lock` and of the `ctl/` locks, the poll of the
  `ctl/` client for its reply, and the waits of `slicefs unmount` for the
  daemon processes.
- The `ctl/` server. Real client processes write its spool, so the server
  waits on the system clock.
- The crates `metadata`, `storage` and `chunk-store` (but not `SyncWait`).
  Phase 45 does not change them.

The API for tests:

- `ManualClock` (in `storage-engine`, also exported by `slicefs`): a clock
  that only the test moves (`advance`, `run_for`, `advance_until`, `drive`).
  It has limits of real time. Thus a test that hangs fails and does not
  block CI (the checks that run on each push and pull request).
- `App::clock` gives the clock of an `App`. `AppBuilder::clock` sets it.
- `StopSignal::with_clock` gives a stop signal on a clock.
  `StopSignal::new` uses the system clock.
- `TokioClock` and `S3Store::connect_with_timer` (in `storage-s3`): between
  two tries, the S3 store waits on a tokio runtime that a test can pause.

`scripts/time-inventory.sh` keeps this list, and CI runs it. The script
fails when a new wait or time read in the production code does not use the
clock and has no rule with a reason. It also fails on a wait in a test that
does not wait for an event. This is a real sleep call, a timed wait or a
loop that only the time ends. A timed wait is `recv_timeout` or
`recv_deadline` with a constant time, a condvar wait, `park_timeout`, or a
tokio `timeout` on real time. These waits pass:

- an event poll (`// real time: event poll: <what>`) in a loop that has an
  exit on the state and a time limit;
- a timed wait that fails the test at its time limit;
- a timed wait under `// real time: watchdog: <reason>` (the limit of a wait
  for an event);
- a wait on virtual time;
- a sleep of a by-hand spike that has a row in the `SPIKES` table of the
  script.

The script does not find a sleep through a `Clock` value or a fixed wait in
a production function that a test calls. The code review must find these.
`docs/design/clocks.md` gives the full rule.

## The configuration keys

The CLI reads the configuration from four sources. The precedence is:
**flag > environment > file > default**. A flag overrides the same key of the
file. An environment variable overrides only the file.

- The file: `slicefs --config FILE ...`. The format is TOML (a text format of keys and values). One table for each part.
- The environment: the variable name is `SLICEFS_` and the key in upper case,
  with `_` for `.`. Example: `mount.commit_interval` is
  `SLICEFS_MOUNT_COMMIT_INTERVAL`. The CLI reads only the variables of the key
  table. It does not read other `SLICEFS_*` variables (for example
  `SLICEFS_FUSE_TRACE`).
- A flag: the CLI knows that a flag was given from
  `ArgMatches::value_source(id) == Some(ValueSource::CommandLine)`. A value
  that `clap` set from `default_value_t` does not override the file.
- A key of the file or of the environment is a default of its flag. It obeys
  the same rules as the flag. Each flag that the file can set has a named
  parse function (for example `parse_wal_strategy`, `parse_workers`), and
  `clap` and the key table use the same function. A key whose flag needs
  another flag applies only when that flag is given: `mount.follow_interval`
  applies only with `--read-only`; with a writable mount it is not used and is
  no error.
- An unknown key in the file is an error that names the key. A bad value in the
  file or in a variable is an error that names the key or the variable and gives
  the reason. The value of a key goes through the same parser as the flag
  (for example `parse_dirty_bytes` for sizes).

| Key | Environment variable | Flag | Default |
|---|---|---|---|
| `branch` | `SLICEFS_BRANCH` | `--branch` | the host name |
| `local_dir` | `SLICEFS_LOCAL_DIR` | `--local-dir` | `local` in the store directory |
| `machine_id_file` | `SLICEFS_MACHINE_ID_FILE` | `--machine-id-file` | none |
| `pools` | `SLICEFS_POOLS` | `--pools` | `true` |
| `s3.endpoint` | `SLICEFS_S3_ENDPOINT` | `--s3-endpoint` | AWS |
| `s3.region` | `SLICEFS_S3_REGION` | `--s3-region` | the AWS chain |
| `s3.path_style` | `SLICEFS_S3_PATH_STYLE` | `--s3-path-style` | `false` |
| `s3.allow_http` | `SLICEFS_S3_ALLOW_HTTP` | `--s3-allow-http` | `false` |
| `s3.ca_file` | `SLICEFS_S3_CA_FILE` | `--s3-ca-file` | none |
| `mount.noatime` | `SLICEFS_MOUNT_NOATIME` | `--noatime` | `true` |
| `mount.allow_other` | `SLICEFS_MOUNT_ALLOW_OTHER` | `--allow-other` | `false` |
| `mount.wal_strategy` | `SLICEFS_MOUNT_WAL_STRATEGY` | `--wal-strategy` | `per-op` |
| `mount.backend` | `SLICEFS_MOUNT_BACKEND` | `--backend` | automatic (macOS) |
| `mount.commit_interval` | `SLICEFS_MOUNT_COMMIT_INTERVAL` | `--commit-interval` | `30` |
| `mount.gc_interval` | `SLICEFS_MOUNT_GC_INTERVAL` | `--gc-interval` | `0` |
| `mount.compression` | `SLICEFS_MOUNT_COMPRESSION` | `--compression` | `zstd:3` |
| `mount.dirty_budget` | `SLICEFS_MOUNT_DIRTY_BUDGET` | `--dirty-budget` | `64M` |
| `mount.dirty_limit` | `SLICEFS_MOUNT_DIRTY_LIMIT` | `--dirty-limit` | none |
| `mount.dirty_idle` | `SLICEFS_MOUNT_DIRTY_IDLE` | `--dirty-idle` | `5` |
| `mount.dirty_expire` | `SLICEFS_MOUNT_DIRTY_EXPIRE` | `--dirty-expire` | `30` |
| `mount.meta_cache_size` | `SLICEFS_MOUNT_META_CACHE_SIZE` | `--meta-cache-size` | `64M` |
| `mount.workers` | `SLICEFS_MOUNT_WORKERS` | `--workers` | the CPU count rule of `pool::default_workers` |
| `mount.follow_interval` | `SLICEFS_MOUNT_FOLLOW_INTERVAL` | `--follow-interval` | `10` |
| `mount.stall_limit` | `SLICEFS_MOUNT_STALL_LIMIT` | `--stall-limit` | `60` |
| `gc.grace` | `SLICEFS_GC_GRACE` | `slicefs gc --grace` | `0` |
| `gc.name_grace` | `SLICEFS_GC_NAME_GRACE` | `slicefs gc --name-grace` | `86400` |

These values are not in the file and not in the environment. They are flags
only, or code only:

- The store path, the mount point, `--root`, `--commit`, `--temp`,
  `--read-only`, `--force-takeover`, `--force`, `--json`, and `gc --for`: they
  are for one run.
- `--hash`, `--chunk-profile` and `--boundary-salt`: they change the store for
  all time. A value in a file that is forgotten must not change a store.
- The lease times and the other `Tuning` values: code only (`AppBuilder::tuning`).
  If one machine has a wrong `expire`, a collector can delete data that a live
  writer needs.

Example file:

```toml
branch = "build-07"
local_dir = "/var/lib/slicefs"

[s3]
endpoint = "http://127.0.0.1:7070"
path_style = true

[mount]
commit_interval = 10
compression = "zstd:6"
dirty_budget = "256M"
```

## How a program uses it

A library user configures SliceFS in code. There is no `clap`, no environment
and no TOML:

```rust
use std::sync::Arc;
use slicefs::{App, Config, Location, OpenMode, StoreOpener};

let config = Config::builder()
    .branch("lib")
    .local_dir("/tmp/slicefs-local")
    .build()?;
let app = App::builder(config)
    .clock(Arc::new(MyClock::default()))
    .tuning(storage_engine::Tuning { expire: Duration::from_secs(60), ..Default::default() })
    .build()?;
let store = app.open_store(&Location::Dir("/tmp/store".into()), &OpenMode::bare())?;
// open a branch on `store`, put an object, commit
```

This store has no SliceFS header, so the CLI does not open it. Plan 09 adds
an example that seeds a store and commits a file through the open functions
of the library, with the header.

The CLI uses the same API:

```rust
fn main() {
    let matches = Cli::command().get_matches();
    let cli = Cli::from_arg_matches(&matches)?;
    // flag > environment > file > default
    let config = config_file::load(&matches, &cli, std::env::vars())?;
    let mut app = App::builder(config);
    #[cfg(feature = "s3")]
    {
        app = app.backend(Arc::new(slicefs::backend::S3Backend::new(config.s3.clone())));
    }
    let app = app.build()?;
    cmd::run(&app, cli.command)
}
```

## SOLID

- **S (one reason to change).** `Config` holds data and does no IO. The CLI
  adapter (`slicefs-cli`) parses flags, the environment and TOML. `App` wires
  the services and owns them. The factory `open_store` builds stores.
- **O (open for extension).** A new backend is a new `impl Backend`, given to
  `AppBuilder::backend`. A new clock is a new `impl Clock`. A new hasher is
  given to `AppBuilder::hasher`. No edit of `App` or of a command is necessary.
- **L (substitution).** Each backend passes the conformance suite of
  `storage-engine` (`conformance` feature). Each clock passes one shared test
  set (time does not go back; `sleep(d)` moves `now` by at least `d`).
- **I (small interfaces).** A command takes only the traits that it uses
  (`StoreOpener`, `HostPlaces`, `Hashers`). It does not take all of `App`. The
  mount takes `MountServices`: the three traits, and a clone for the threads of
  the mount. A test can give a fake (a test double).
- **D (depend on abstractions).** The commands, the mount and the collector
  name only traits. Only `main` and the library user name the concrete types
  (`SystemClock`, `DirBackend`, `S3Backend`). Only `main`, the `cmd/` modules
  of the CLI (the command-line program) and the library user name `App`. A
  thread of the mount keeps a clone of the services in a closure. It does not
  keep an `App`.

## The steps

Each step is one PR. Each PR passes `cargo test --workspace`, clippy with
`-D warnings`, the PR CI, and a run of `crash.yml` (mode `both`, 50 rounds),
because the composition root builds the leases and the collector. No step changes the
file format.

During the steps, one bridge function, `compose::current()`, gives an `App`
to the code that does not get one as an argument yet. It is built from the old
globals. Plan 08 deletes it.

| Plan | What it does |
|---|---|
| 01 | The crate `slicefs`: `Config`, `App`, `Location`, `Backend`, `OpenMode`, the factory; `stats` gets `&App` from `main`; a library test opens a store and commits |
| 02 | Every open of `content.rs` goes through the factory; `lease_home =` is set only in the factory |
| 03 | The CLI adapter: `--config FILE`, the environment, the precedence; the commands of `main` go to `src/cmd/` |
| 04 | `gc`, `scrub`, `rehash`, `seed` and the collector get `&App`; a collector test uses a virtual clock |
| 05 | `root` and `pin` get `&App`; the library takes typed options, not `clap` types |
| 06 | `run_mount` takes one `MountOptions` struct |
| 07 | Delete `host::select`, `store_spec::select`, `selected_*`, `HANDLES` and `KNOWN`; the header functions get the opener |
| 08 | Delete `compose::current()` and the side doors of `LeaseSetup`; the tests build an `App` |
| 09 | Move the library modules into `slicefs`; `slicefs-cli` keeps the binary, the parsers of the flags, the environment and the file, and the tests |
| 10 | The mount takes `MountServices`, not `&App`: `run_mount`, `start`, the request thread and the follower. A test starts a mount on a fake. |

## Risks

- **A missed open.** A grep shows `lease_home =` in five places today. After
  plan 02 it must show it in one place only, in `crates/slicefs/src` and
  `crates/slicefs-cli/src`. Each plan checks this grep. The crash run checks
  the leases under load.
- **Other test times.** Every open now takes the `Tuning` of `App`. A test that
  gave short lease times to some opens only can now see short times in more
  opens. The tests show it.
- **Two parallel changes.** PR #363 changes `gc.rs` and `scrub.rs`. Plan 04
  starts after #363 is merged.
- **The bridge stays.** If plan 08 is late, `compose::current()` is a global
  again. Plan 08 has a grep that finds no call of it.
- **The move of plan 09** conflicts with each open PR that changes
  `crates/slicefs-cli/src`. Plan 09 starts only when no such PR is open.
- **A new package.** The TOML parser (`toml`) is a new dependency of
  `slicefs-cli` only. `scripts/storage-s3/check-daemon.sh` must still pass.
- **One name for two targets.** The library `slicefs` and the binary `slicefs`
  have the same name. Plan 01 checks `cargo doc --workspace`. If the names
  collide, the binary gets `doc = false`.

## Not in scope

- A DI framework crate.
- A change of the file format or of the store layout.
- A virtual wall clock (pin expiry, `RefId::new_v7`, commit times).
- A `fuse` feature that removes the FUSE code from the library.
- The NVMe backend (it will be a new `impl Backend`).
- A `SLICEFS_CONFIG` variable or a default path of the config file.

## Note, 2026-12-10

This record is the decision as it was made. The code moved on after it. The
current state is in [the composition root](../composition-root.md) and in
[clocks.md](../clocks.md). The main changes:

- The library modules are in the crate `slicefs` (`crates/slicefs/src`), not
  in `crates/slicefs-cli/src`. The file paths with line numbers above are of
  the code before the move.
- The `Clock` of `App` now also controls the deadline of a request, the
  retry park, the worker pool, the commit timer and the unmount watcher of a
  mount. `ManualClock` (in `storage-engine`, exported again by `slicefs`) and
  `TokioClock` (in `storage-s3`) are clocks that a test or a program can
  give to `AppBuilder::clock`.
- The wall clock is still not virtual. After Phase 45, the flusher and the
  periods of the renew threads, the collector thread and the follower of a
  mount also wait on the clock (see [The clock](#the-clock)).
