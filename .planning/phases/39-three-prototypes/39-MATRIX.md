# Phase 39: the three prototypes in one matrix

## The short answer

- **In memory and on a real directory:** no candidate fails.
- **On S3:** A and B passed the two properties that ran. C does not open there.
- **Not run:** 11 of the 13 S3 properties, the full scale, and the 1 GiB test.

| Where it ran | A | B | C |
|---|---|---|---|
| Fault world (in memory), 37 rows each | 35 Pass, 2 NotRun | 37 Pass | 37 Pass |
| Real directory, no syncs, 12 rows each | 12 Pass | 12 Pass | 12 Pass |
| Real directory, real syncs, 12 rows each | 12 Pass | 12 Pass | 12 Pass |
| S3 on VersityGW, 13 rows each | 2 Pass, 11 NotRun | 2 Pass, 11 NotRun | 2 Fail, 11 NotRun |
| S3 on RustFS, 13 rows each | 2 Pass, 11 NotRun | 2 Pass, 11 NotRun | 2 Fail, 11 NotRun |

**NotRun is not a pass.** A row is one candidate, one property and one crash
model.

Everything ran on 2026-12-03, on macOS, in a debug build, at the small scale.
Other programs were using the machine too. No speed was measured.

## What did not pass, and why

### C fails on S3: a limit of candidate C

Both rows end at the first open, on both servers:

- `round_trip_dedup`: `open as Writer: open: Unsupported`
- `root_after_objects`: `crash at the end of call 0: a run with no crash inside: open: Unsupported`

The cause:

- C needs the local space of a world (`Spaces::new` in `proto-c/src/lower.rs`).
- `S3World` has none. It gives a directory for local data in its `location()`.
  The facade permits both.
- A and B use that directory. C never asks for `location()`, and it has no
  other constructor.

So it is a candidate bug. It is not a bug of the world or of the properties.
Nothing was changed to help C. Its other 11 S3 properties did not run. They
start with the same open.

### A has 2 NotRun in the fault world

Both are under DirtyWindow, where A uses local files:

- `ambiguous_outcome`: `no call of the candidate can lose its response`
- `sweep_tolerance`: `no list of a GC can have ListSkips`

A said this in its own summary too. `PROPERTIES.md` leaves such a row for a
person to decide.

## How the runner treats the candidates

- Each candidate has its default settings: `ProtoA::default()`,
  `ProtoB::default()`, `ProtoC::default()`.
- All three get the same worlds and the same properties, on the same code path.
- On S3, A and B keep local files in the directory of the world. Their default
  constructors do this. No other constructor was used.
- Each row runs in a new process. So `bounded_memory` sees only its own memory,
  and a crash or a hang stays in its row.
- A process that ends with no result is a Fail. A row that has no time left, or
  whose world cannot be made, is NotRun.
- The gate test fails on each row that is not Pass, except the 2 NotRun of A.
  These are in a list. The test also fails when that list is not right any more.

## What these runs cannot show

- On a real directory and on S3 a "crash" is only a new open in the same
  process. No power is lost, so a missing sync is not found.
- The S3 servers are emulators on this machine.

## All rows

The fault-world, no-sync and S3 tables come from one run each. The real-sync
table comes from one run per candidate, with a limit of 5 minutes each. No run
came to its limit.

### Fault world (in memory)

| Property | Model | A | B | C |
|---|---|---|---|---|
| `bounded_memory` | DirtyWindow | Pass | Pass | Pass |
| `bounded_memory` | AckDurable | Pass | Pass | Pass |
| `round_trip_dedup` | DirtyWindow | Pass | Pass | Pass |
| `round_trip_dedup` | AckDurable | Pass | Pass | Pass |
| `root_after_objects` | DirtyWindow | Pass | Pass | Pass |
| `root_after_objects` | AckDurable | Pass | Pass | Pass |
| `torn_writes` | DirtyWindow | Pass | Pass | Pass |
| `torn_writes` | AckDurable | Pass | Pass | Pass |
| `fsync_promise` | DirtyWindow | Pass | Pass | Pass |
| `fsync_promise` | AckDurable | Pass | Pass | Pass |
| `head_cas_race` | DirtyWindow | Pass | Pass | Pass |
| `head_cas_race` | AckDurable | Pass | Pass | Pass |
| `ambiguous_outcome` | DirtyWindow | **NotRun** | Pass | Pass |
| `ambiguous_outcome` | AckDurable | Pass | Pass | Pass |
| `epoch_replay` | DirtyWindow | Pass | Pass | Pass |
| `epoch_replay` | AckDurable | Pass | Pass | Pass |
| `gc_pin` | DirtyWindow | Pass | Pass | Pass |
| `gc_pin` | AckDurable | Pass | Pass | Pass |
| `gc_parked_writer` | DirtyWindow | Pass | Pass | Pass |
| `gc_parked_writer` | AckDurable | Pass | Pass | Pass |
| `removed_object_reads` | DirtyWindow | Pass | Pass | Pass |
| `removed_object_reads` | AckDurable | Pass | Pass | Pass |
| `list_pages` | DirtyWindow | Pass | Pass | Pass |
| `list_pages` | AckDurable | Pass | Pass | Pass |
| `fault_matrix` | DirtyWindow | Pass | Pass | Pass |
| `fault_matrix` | AckDurable | Pass | Pass | Pass |
| `batch_equivalence` | DirtyWindow | Pass | Pass | Pass |
| `batch_equivalence` | AckDurable | Pass | Pass | Pass |
| `sweep_tolerance` | DirtyWindow | **NotRun** | Pass | Pass |
| `sweep_tolerance` | AckDurable | Pass | Pass | Pass |
| `offload_equivalence` | DirtyWindow | Pass | Pass | Pass |
| `offload_equivalence` | AckDurable | Pass | Pass | Pass |
| `offload_refusal` | DirtyWindow | Pass | Pass | Pass |
| `offload_refusal` | AckDurable | Pass | Pass | Pass |
| `fencing` | DirtyWindow | Pass | Pass | Pass |
| `fencing` | AckDurable | Pass | Pass | Pass |
| `abandoned_uploads` | AckDurable | Pass | Pass | Pass |

111 rows: 109 Pass, 0 Fail, 2 NotRun.

### Real directory, no syncs

| Property | Model | A | B | C |
|---|---|---|---|---|
| `bounded_memory` | DirtyWindow | Pass | Pass | Pass |
| `round_trip_dedup` | DirtyWindow | Pass | Pass | Pass |
| `root_after_objects` | DirtyWindow | Pass | Pass | Pass |
| `fsync_promise` | DirtyWindow | Pass | Pass | Pass |
| `head_cas_race` | DirtyWindow | Pass | Pass | Pass |
| `epoch_replay` | DirtyWindow | Pass | Pass | Pass |
| `gc_pin` | DirtyWindow | Pass | Pass | Pass |
| `gc_parked_writer` | DirtyWindow | Pass | Pass | Pass |
| `removed_object_reads` | DirtyWindow | Pass | Pass | Pass |
| `list_pages` | DirtyWindow | Pass | Pass | Pass |
| `batch_equivalence` | DirtyWindow | Pass | Pass | Pass |
| `fencing` | DirtyWindow | Pass | Pass | Pass |

36 rows: 36 Pass, 0 Fail, 0 NotRun.

### Real directory, real syncs

| Property | Model | A | B | C |
|---|---|---|---|---|
| `bounded_memory` | DirtyWindow | Pass | Pass | Pass |
| `round_trip_dedup` | DirtyWindow | Pass | Pass | Pass |
| `root_after_objects` | DirtyWindow | Pass | Pass | Pass |
| `fsync_promise` | DirtyWindow | Pass | Pass | Pass |
| `head_cas_race` | DirtyWindow | Pass | Pass | Pass |
| `epoch_replay` | DirtyWindow | Pass | Pass | Pass |
| `gc_pin` | DirtyWindow | Pass | Pass | Pass |
| `gc_parked_writer` | DirtyWindow | Pass | Pass | Pass |
| `removed_object_reads` | DirtyWindow | Pass | Pass | Pass |
| `list_pages` | DirtyWindow | Pass | Pass | Pass |
| `batch_equivalence` | DirtyWindow | Pass | Pass | Pass |
| `fencing` | DirtyWindow | Pass | Pass | Pass |

36 rows: 36 Pass, 0 Fail, 0 NotRun.

### S3: VersityGW 1.11.0

| Property | Model | A | B | C |
|---|---|---|---|---|
| `bounded_memory` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `round_trip_dedup` | AckDurable | Pass | Pass | **Fail** |
| `root_after_objects` | AckDurable | Pass | Pass | **Fail** |
| `fsync_promise` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `head_cas_race` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `epoch_replay` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `gc_pin` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `gc_parked_writer` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `removed_object_reads` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `list_pages` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `batch_equivalence` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `fencing` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `abandoned_uploads` | AckDurable | **NotRun** | **NotRun** | **NotRun** |

39 rows: 4 Pass, 2 Fail, 33 NotRun.

### S3: RustFS 1.0.7

| Property | Model | A | B | C |
|---|---|---|---|---|
| `bounded_memory` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `round_trip_dedup` | AckDurable | Pass | Pass | **Fail** |
| `root_after_objects` | AckDurable | Pass | Pass | **Fail** |
| `fsync_promise` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `head_cas_race` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `epoch_replay` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `gc_pin` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `gc_parked_writer` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `removed_object_reads` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `list_pages` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `batch_equivalence` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `fencing` | AckDurable | **NotRun** | **NotRun** | **NotRun** |
| `abandoned_uploads` | AckDurable | **NotRun** | **NotRun** | **NotRun** |

39 rows: 4 Pass, 2 Fail, 33 NotRun.

## What did not run

Run these from the root of the repository. `$DIR` is a directory on the disk to
test.

| What | Command |
|---|---|
| Full scale, fault world | `cargo +1.100.0 run --release --manifest-path labs/storage-lab/Cargo.toml -p lab-matrix -- run --place fault --full --limit-s 14400` |
| Full scale, real directory | `TMPDIR=$DIR cargo +1.100.0 run --release --manifest-path labs/storage-lab/Cargo.toml -p lab-matrix -- run --place local --full --limit-s 14400` |
| 1 GiB (gate G2), fault world | `cargo +1.100.0 run --release --manifest-path labs/storage-lab/Cargo.toml -p lab-matrix -- run --place fault --full --property bounded_memory --limit-s 3600` |
| 1 GiB, real directory | `TMPDIR=$DIR cargo +1.100.0 run --release --manifest-path labs/storage-lab/Cargo.toml -p lab-matrix -- run --place local --full --property bounded_memory --limit-s 3600` |
| All 13 S3 properties, small scale | the S3 steps below with no `MORE` |
| All 13 S3 properties, full scale | the S3 steps below with `MORE=--full` |
| 1 GiB on S3 | the S3 steps below, with `--full --property bounded_memory` typed in the place of `$MORE` |

The S3 steps, first with `SERVER=versitygw`, then with `SERVER=rustfs`:

```sh
eval "$(labs/storage-lab/scripts/emulator.sh start "$SERVER")"
cargo +1.100.0 run --release --manifest-path labs/storage-lab/Cargo.toml -p lab-matrix -- run --place s3 --limit-s 3600 $MORE
labs/storage-lab/scripts/emulator.sh stop "$SERVER"
```

The time limits are guesses. The options were checked with `--limit-s 0`, which
starts no row.

Also NOT RUN: Linux, real S3, a power loss, the bench and the product tests.

## The two tests by hand

| Test | State | Command |
|---|---|---|
| `directory_with_real_syncs` | ran one time: ok | `cargo +1.100.0 test --manifest-path labs/storage-lab/Cargo.toml -p lab-matrix --test matrix -- --ignored --exact directory_with_real_syncs` |
| `s3_server` | NOT RUN. It will fail, because C does not open on S3 | `cargo +1.100.0 test --manifest-path labs/storage-lab/Cargo.toml -p lab-matrix --test matrix -- --ignored --exact s3_server`, between the start and the stop of the S3 steps |

## The size and the time of each candidate

| | A | B | C |
|---|---|---|---|
| Code lines in `src`, no unit tests | 3277 | 2619 | 2825 |
| Code lines in `tests` | 681 | 611 | 539 |
| Time, from the common base commit to the last commit in the crate | 36 min | 58 min | 65 min |

The base is `d6bf38a` (10:00 UTC) for all three. The summaries of A and B also
count the writing of the summary: A says 42 minutes, B says 61.

The lines, with one command. It leaves out empty lines, comment lines and the
unit tests at the end of a source file. So no row has those unit tests. B and C
have some, A has none.

```sh
for p in a b c; do for d in src tests; do find labs/storage-lab/crates/proto-$p/$d -name '*.rs' -exec awk 'FNR==1{t=0} /^#\[cfg\(test\)\]/{t=1} !t&&!/^[[:space:]]*($|\/\/)/{n++} END{print n+0}' {} + | awk -v p="proto-$p $d" '{s+=$1}END{print p,s}'; done; done
```

The time, with one command. The number is the time of the base commit, as
`git log -1 --date=unix --format=%cd d6bf38a` prints it.

```sh
git log --no-merges --date=unix --format="T %cd" --name-only d6bf38a..6fa4ee5 -- labs/storage-lab/crates/proto-a labs/storage-lab/crates/proto-b labs/storage-lab/crates/proto-c | awk -v start=1796292043 '/^T /{t=$2} /proto-[abc]/{split($0,f,"/"); p=f[4]; if(!(p in end)||t>end[p])end[p]=t} END{for(p in end)printf "%s %d min\n",p,(end[p]-start)/60}' | sort
```
