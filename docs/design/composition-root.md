# The composition root

This page shows how SliceFS builds its services. The decision is in [ADR 0002](adr/0002-composition-root.md) (ADR: architecture
decision record). This page shows the result.

One place builds the services. In the binary, that place is `main`. In a
program that uses SliceFS as a library, that place is the code of the program.
All other code gets its services as arguments (plain constructor injection).
SliceFS uses no DI (dependency injection) framework.

## The two crates

A crate is one Rust package. SliceFS has two crates for this work:

| Crate | What it has |
|---|---|
| `slicefs` (library) | `Config`, `App`, the store factory, the backends, and the file system: the mount, the commands, the opens of a store, the header, the leases, the collector |
| `slicefs-cli` | the binary `slicefs`: the flag parser (`cli.rs`), the configuration file and the variables (`config_file.rs`), the dispatch of the commands (`cmd/`), `main`, the tests and the examples `crash_load` and `s1_probe` |

The library does not use `clap` or `toml`. `cargo tree -p slicefs` shows
neither crate.

`slicefs-cli/src/lib.rs` re-exports the library (`pub use slicefs::*`). Thus
the tests can use the old paths, for example `slicefs_cli::mount`. The code
that finds the FUSE-T backend (the FUSE layer of macOS; FUSE: file system in
user space) is `slicefs::fuset_backend`, because `slicefs::backend` is the
module of the store backends. `slicefs_cli::backend` is the FUSE-T module.

## The types

### Config

`Config` (`config.rs`) holds data only. It does no IO (input and output).

- `host`: `branch`, `local_dir`, `machine_id_file`, `pools`.
- `s3`: `endpoint`, `region`, `path_style`, `allow_http`, `ca_file`.
- `mount`: the defaults of the mount options.
- `gc`: `grace`, `name_grace`.

`Config::builder()` gives a `ConfigBuilder`. It has one setter for each key.
`ConfigBuilder::build` checks the values and does no IO. An error names the key.

### App

`App` (`app.rs`) owns the services. A clone of `App` costs one `Arc`.
`App::new(config)` gives the default services. `App::builder(config)` gives an
`AppBuilder`. Each service that you do not give has its default:

| `AppBuilder` method | The service | Default |
|---|---|---|
| `clock` | the clock of each store, and so of each mount (see [clocks.md](clocks.md)) | `SystemClock` |
| `tuning` | the sizes and the times of each store, and the lease times | `Tuning::default()` |
| `backend` | a store backend; it replaces the backend of the same scheme | `DirBackend` for a directory |
| `host_ids` | the base ids of this host | `HostIds::system()` |
| `hasher` | one more hasher | the hashers of `object_core::hash::hashers()` |
| `collector` | the GC policy: when a round of the engine collector runs (see [The collector](#the-collector)) | `EngineCollector` |

The lease times are in the code only. No file key and no variable sets them.
A wrong `expire` value on one machine can cause a collector to delete data
that a live writer needs.

### The collector

The `Collector` trait (`collector.rs`) is the GC policy of an `App`. It has one
method, `collect`. Each call gets a `CollectStep` and the options of the round.
`CollectStep::run` is the only way to start a round of the engine collector. A
collector cannot make a step or change a step. The fields of `CollectStep` are
private, and only `collect_with` makes a step.

The library has two collectors:

- `EngineCollector` is the default. Each round runs the step with the options
  that the round gets.
- `NoCollector` runs no step. When the `App` has `NoCollector`, `slicefs gc`
  stops after one idle round, and a mount deletes nothing.

The limit is "only the engine deletes". The collector decides when a round
runs and which options the round uses. The engine round decides what to
delete. It uses its protocol of condemn, leases and grace (see
[storage-many-writers.md](storage-many-writers.md#collect)). Thus a collector cannot
delete an object or a pack.

The collector thread of a mount and `slicefs gc` call the collector of the
`App`. For all collectors, `slicefs gc` also runs the expiry pass and ends
the dead leases. These steps change refs and leases. They do not change
packs. A program that embeds SliceFS sets its own collector with
`AppBuilder::collector`.

### The traits that the code uses

A function takes only the traits that it uses. It does not take all of `App`.

| Trait | Methods |
|---|---|
| `StoreOpener` | `open_store(at, mode)`: the one function that builds an engine `Store`; `knows_flag(name)`: a header flag that this program knows (default: none; a test sets one with the hidden `AppBuilder::known_flag`) |
| `HostPlaces` | `branch`, `journal_dir`, `ctl_dir`, `host_ids` |
| `Hashers` | `hasher_by_name`, `hasher_by_tag` |
| `CollectorService` | `collector()`: the GC policy of this `App` (see [The collector](#the-collector)) |
| `MountServices` | No methods. The four traits, and `Clone + Send + Sync + 'static`. |

`App` implements all four traits. Thus `App` is also a `MountServices`.

The mount (`run_mount`, `mount::start`) takes `MountServices`. Its threads
keep a clone of the services. These threads are the request thread of
`root commit`, the reader check of the collector thread, and the follower of
a read-only mount. `Started` and `follow::Source` keep the clone in a
closure. Thus these types have no type parameter.

### Location, Backend and Parts

`Location` (`location.rs`) is the place of a store: `Dir(path)`, or
`Url { scheme, bucket, prefix }` for a store such as `s3://BUCKET/PREFIX`.

`Backend` (`backend.rs`) is a kind of storage:

- `scheme()`: the URL scheme that the backend serves (`""` for a directory).
- `home_key(at)`: the bytes that name the place of the store. A keyed digest of
  these bytes names the folder of the store in the local folder.
- `connect(at, home)`: makes the `Parts` of the store (`packs`, `values`,
  `scratch`).

`DirBackend` serves a directory. `S3Backend` (`backend/s3.rs`, feature `s3`)
serves `s3://`. It keeps its cache of S3 handles in the backend object.

## The factory

`App::open_store(at, mode)` (`opener.rs`) is the only function that builds an
engine `Store`. It does these steps in this sequence:

1. It finds the backend of the scheme of `at`. An unknown scheme is an error
   that names the scheme. A store with no directory needs a local folder.
2. It connects to the storage. The backend makes the packs, the values and the
   scratch folder.
3. It sets the clock and the `Tuning` of the `App`. With `mode.front`, it calls
   `ChunkStore::prepare` (hash, chunk sizes, zstd level).
4. With `mode.lease_proof`, it sets the lease home in
   `HostPlaces::journal_dir`. Without it, the store has no lease home.

`OpenMode` has four fields: `front`, `lease_proof`, `scratch` and `local`.
`OpenMode::bare()` has none of them. A read of the header uses a bare open,
because the node id is not known before the header is read.

### The journal folder

The journal folder has one rule. The `local` of the call has priority. If it
is not given, `local_dir` of the `Config` is used. If that is not given, the
folder is `local` in the store directory. The lease home and the journal of a
branch use the same function (`HostPlaces::journal_dir`) with the same
`local`. Thus they are always one folder.

A `grep 'lease_home ='` in `crates/slicefs/src` and `crates/slicefs-cli/src`
finds one line, in the factory.

## The open matrix

Each open function of `open.rs` builds one `OpenMode`:

| Open function | `front` | `lease_proof` |
|---|---|---|
| `open`, `open_with_hasher`, `store_io`, `store_io_with_level`, `store_io_unchecked` (through `open_parsed`) | yes | the node id of the header |
| `open_copy_target` | yes | the node id of the header |
| `open_branch`, `store_io_on_branch`, `store_io_on_branch_with`, `store_io_on_branch_unchecked` | yes | the node id of the header |
| `collector_store` | yes | the node id of the header |
| `ref_map`, `ref_map_for_write`, `copy_ref_map` | yes | the node id of the header |
| `store_io_read_tag`, `store_io_read_ref`, `store_io_read_branch_held` (through `store_io_read_held`) | yes, read only | the node id of the header |
| `store_io_read_branch` | yes, read only | none |
| `open_read_only`, `store_io_read_only` | yes, read only | none |
| `engine_store_for_read` | none | none |

These opens are bare (`OpenMode::bare()`): the read and the write of the header
(`header.rs`, also for the store probe of `store create`, `seed` and
`import`), `gc::store_usage`, the pack count of `stats`, and the check of a
new branch in `mount`.

## The configuration keys

The CLI (the command-line program) reads a setting from four sources. The
order of priority is: flag, then environment variable, then the file of
`--config`, then the default. The key table, the names of the variables and
an example file are in
[Configuration: flags, variables and a file](../user/config.md).

The CLI module `config_file.rs` reads the variables and the file. It gives the
values to the same parse functions as the flags. The library sees only the
`Config` that the CLI made.

## The CLI is one user of the library

`main` of `slicefs-cli` (`main.rs`) does these steps:

1. It parses the flags with `clap`.
2. It makes the `Config` with `config_file::load` (flag, variable, file,
   default).
3. It checks the stores of the command.
4. It builds one `App`. A build with the feature `s3` also gives the
   `S3Backend`.
5. It gives the `App` and the command to `cmd::run`.

## A program is a user of the library

A program configures SliceFS in code. It has no flag parser, no environment
and no configuration file. Two examples show this:

- The example in the docs of the crate `slicefs` (`lib.rs`) opens a store with
  no header, puts an object on a branch and commits.
- `crates/slicefs/examples/embed.rs` makes a store with
  `store_create::create`, copies a directory into it as a tag with
  `seed::run_seed_opts`, makes a branch from the tag with `roots::clone`,
  opens the branch with `mount::load_store`, writes one file through the
  metadata API (application programming interface), commits, and reads the
  file back after a new open. It is the example `embed` of the package
  `slicefs`, and `cargo test` runs its test.

## SOLID

SOLID is a set of five rules of object design. This is how the code obeys
each rule:

- **S (one reason to change).** `Config` holds data and does no IO. The CLI
  parses the flags, the variables and the file. `App` owns the services. The
  factory builds the stores.
- **O (open for extension).** A new backend is a new `impl Backend` that you
  give to `AppBuilder::backend`. A new clock is a new `impl Clock` (see
  [clocks.md](clocks.md)). A new
  hasher goes to `AppBuilder::hasher`. A new GC policy is a new
  `impl Collector` that you give to `AppBuilder::collector`. You do not change
  `App` or a command.
- **L (substitution).** `DirBackend` passes the conformance suite of the
  storage layer (`crates/slicefs/tests/backend_conformance.rs`). The system
  clock and a virtual clock pass one clock contract
  (`crates/slicefs/tests/clock_contract.rs`).
- **I (small interfaces).** A function takes only the traits that it uses
  (`StoreOpener`, `HostPlaces`, `Hashers`, `CollectorService`). The mount
  takes `MountServices`.
  A test can give a fake. The test
  `mount::tests::the_mount_runs_on_a_double_of_the_services` starts a mount
  with a fake that is not `App`. Then it sends a commit request.
- **D (depend on abstractions).** The commands, the mount and the collector use
  only the traits. Only `main`, a program, a benchmark binary and a test name
  the concrete types (`SystemClock`, `DirBackend`, `S3Backend`). Only `main`,
  the `cmd/` modules of the CLI, a program and a test name `App`.

## How to add a backend

1. Write a type that implements `Backend`: a new `scheme()`, a `home_key()`
   that names the place of the store, and a `connect()` that makes the
   `Parts`.
2. Run the conformance suite of the storage layer on its `Parts`, as
   `backend_conformance.rs` does for `DirBackend`.
3. Give the backend to `AppBuilder::backend`. In the CLI, do this in the
   function `app` of `main.rs`, as for `S3Backend`. If the backend needs an
   optional crate, put it behind a feature of `slicefs`, as `s3` does.

Today `Location::parse` knows only the URL form `s3://`. A backend with a new
scheme also needs a change of `Location::parse`.
