# Phase 42: Goal-backward check

**Base:** `b7f362c` (origin/develop). All file:line citations are at this commit.
**CI evidence:** run 47736929281 (`storage-s3.yml`, dispatch on develop at `ec00498`). Both servers PASS. The test counts are not zero: `emulator` 4 passed, `emulator_memory` 1, `processes` 1, `s3_front_tests` 4 (1 filtered: the 1 GiB test), on VersityGW and on RustFS.
**Changes after `ec00498`:** none in `crates/storage-s3`, `crates/storage`, `scripts/storage-s3` or `storage-s3.yml`. The engine changed (#357, #358: `collect.rs`, `writer.rs`, `liveness.rs`, `store.rs`, `reader.rs`) and `slicefs-cli` changed (`content.rs`, `store_spec.rs`). These changes did not run on an S3 server.

Legend: **MET** = code, test and CI job prove it. **PARTIAL** = some proof is missing. **GAP** = no proof.

## Summary

| Item | Status | Plan |
|---|---|---|
| SC1 / S3-01: optional crate, no tokio, TLS or S3 crate in the default daemon | MET | 42-02 (record) |
| SC2 / S3-02: the conformance suite passes on the emulator, on `main` and by hand | PARTIAL | 42-02 |
| SC3 / S3-03: parts with bounded memory, conditional writes with one winner, lifecycle rule | MET | 42-02 (record) |
| SC4 / S3-04: retire then purge after a grace bound; a parked writer loses no object | PARTIAL | 42-01, owner question |
| INT-06 on S3 | MET | 42-02 (record) |
| INT-07 on S3 | MET | 42-02 (record) |
| #358 lease lock files do not weaken S3 | MET (code); not run on S3 | 42-02 |

## SC1 / S3-01: MET

| Proof | Where |
|---|---|
| The crate is optional, behind the feature `s3` | `crates/slicefs-cli/Cargo.toml:27` (`s3 = ["dep:storage-s3"]`), `:36` (`optional = true`) |
| The client is `aws-sdk-s3 =1.163.0` | `crates/storage-s3/Cargo.toml` |
| A check of the dependency tree of `slicefs-cli`, normal and build edges, all targets. It fails on `storage-s3`, `aws-*`, `tokio`, `rustls`, `hyper`, `native-tls`, `openssl`. It also proves that it can fail: it must find `aws-sdk-s3`, `tokio` and `hyper` in `storage-s3` | `scripts/storage-s3/check-daemon.sh:12-27` |
| CI runs the check on each push and PR to `main` and `develop` | `.github/workflows/ci.yml:8-12` (triggers), `:101` (job `macos`, line 79). `--target all` makes one run enough for every platform |
| Run here at `b7f362c` | `DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate` |
| A build with the feature also compiles and passes its tests | `ci.yml:103-110` |

Note: `storage-cli` (binary `slicefs-store`) depends on `storage-s3` with no feature (`crates/storage-cli/Cargo.toml:16`). It is a test and admin tool for a shared store, not the daemon. The daemon is `slicefs-cli`.

## SC2 / S3-02: PARTIAL

What runs on both servers (`scripts/storage-s3/emulator.sh:49-60`, debug build, `--ignored`):

| Test | What it proves |
|---|---|
| `crates/storage-s3/tests/emulator.rs:26` `store` | `storage::conformance::store` (`conformance.rs:24`): packs in one call and in parts, limits, pages, `pack_race`, `one_winner_takes_parts`, root values, `root_race`, open of a writer, `retire_then_purge` |
| `emulator.rs:34` `root_create_race` | 20 rounds of a create race of a root, one winner |
| `emulator.rs:46` `full_pages` | a list of 1001 items with pages of 1000 |
| `emulator.rs:55` `shared_store` | `conformance::shared(.., true)` (`conformance.rs:370`): shared packs, values with conditional delete, `value_race` |
| `emulator_memory.rs:13` `bounded_memory` | INT-07 on the `Packs` primitive: 1 GiB in 8 MiB parts |
| `crates/storage-cli/tests/processes.rs:300` `an_s3_server` | the engine with real processes: 16 writers, collectors, readers, some killed; a check at the end |
| `crates/slicefs-cli/tests/s3_front_tests.rs:299, 402, 429, 555` | SliceFS on S3: write, commit, reopen; 64 MiB with bounded memory; 16 MiB chunks below 512 MiB; each command |
| `storage-s3.yml` job `two-machine` | the Phase 41 two-machine test (Boost tree) on both servers |

The in-process stub (`crates/storage-s3/tests/stub.rs`) runs the same suites in `ci.yml` with no Docker (`conformance`, `shared_conformance`), plus lost answers, busy servers and parts that the bucket removed.

### The lab properties that apply to S3, and their product tests

The lab suite cannot drive the product crates (`labs/storage-lab/scripts/check-isolation.sh`). So each lab property with `Backend::S3` maps to a product test:

| Lab property | Product test | Runs on S3 server |
|---|---|---|
| abandoned_uploads | replaced by the owner decision (lifecycle rule); `stub.rs:479` `parts_that_the_bucket_removed`; the product makes no multipart upload | not needed |
| batch_equivalence | engine logic, not backend logic; `s3_front_tests` round trips | yes (end to end) |
| bounded_memory | `emulator_memory.rs:13`, `s3_front_tests.rs:402` | yes |
| calls_at_once | `processes.rs:300` `an_s3_server` | yes (random) |
| epoch_replay | the journal is local (D1); `storage-engine/tests/branch_log_faults.rs` | not needed |
| fencing | `value_race`, `root_race`; `storage-engine/tests/takeover.rs` (Sim); two-machine job | yes |
| fsync_promise | the journal is local (D1); an S3 write is durable on return (`PackLimits::durable_on_return`, `lib.rs:48`) | not needed |
| gc_parked_writer | `storage-engine/tests/attacks.rs:82` `a_hit_is_saved`, `:59` `a_condemned_pack_gives_no_hit` (Sim only) | **no: plan 42-01** |
| gc_pin | `attacks.rs:271` `a_hold_beside_a_delete` (Sim); readers in `an_s3_server` | yes (random) |
| head_cas_race | `value_race`, `root_race`, `root_create_race` | yes |
| list_pages | `full_pages`, `pages` in `store`, shared lists with page 3 | yes |
| old_writer | `attacks.rs` late writers (Sim); CAS primitives on S3 | primitives yes |
| removed_object_reads | `attacks.rs:271` (Sim); `NotFound` after remove in `shared_packs` | primitives yes |
| root_after_objects | `storage-engine/tests/each_step.rs` (Sim); two-machine kill and remount | yes (end to end) |
| round_trip_dedup | `s3_front_tests.rs:299` | yes |
| stale_reads | `storage-engine/tests/model.rs` (Sim); readers in `an_s3_server` | yes (random) |
| two_hosts | two-machine job | yes |
| two_openers | `takeover.rs` (Sim); two-machine job | yes |

### What is missing

1. **gc_parked_writer on S3.** No test on an S3 server parks a writer between a dedup hit and its publish while the product collector runs. See SC4.
2. **The engine after `ec00498` did not run on S3.** #357 and #358 changed the collector, the writer and the lease proof. No S3 run has that code.
3. **"On `main`".** The last runs on `main` are at `27639b6` (2026-12-04), before Phase 41. The current code reaches `main` only with the next release merge.
4. **"By hand".** 41-27-SUMMARY records a run by hand on both servers. That run is older than #357 and #358.

## SC3 / S3-03: MET

| Part | Proof |
|---|---|
| Parts with bounded memory (product path) | Packs of at most 64 MiB, one PUT each (`shared.rs:92-133`); `write_shared` sends the caller's buffer with no copy (`shared.rs:131`). `s3_front_tests.rs:402` `front_streams_64mib_on_s3_with_bounded_memory` passes on both servers (`FRONTMEM s3 total_mib=64 grew_mib=1`). The 1 GiB twin (`:415`) is a long test, by hand (LONG-TESTS.md) |
| Parts with bounded memory (primitive) | `begin`, `part`, `finish` (`lib.rs:602-650`); `emulator_memory.rs:13` 1 GiB in 8 MiB parts |
| Create if absent | `if_none_match("*")` on a pack PUT (`shared.rs:96`, `lib.rs:592`), on a root create (`lib.rs:548`), on the end of a multipart upload (`lib.rs:646`) |
| Compare and swap | `if_match(tag)` on a root or value PUT (`lib.rs:549`); conditional delete `if_match` (`shared.rs:202`) with a fallback for servers that compare the tag with no quotes |
| Exactly one winner in a race | `one_winner` (`conformance.rs:218`) in `pack_race` (`:230`), `one_winner_takes_parts` (`:241`), `root_race` (`:294`), `root_create_race` (`:310`, 20 rounds on the server), `value_race` (`:510`, 8 threads, 10 rounds, create and swap). All pass on VersityGW 1.11.0 and RustFS 1.0.7 (images pinned by digest, `emulator.sh:20-21`) |
| Unfinished uploads go to a lifecycle rule | `docs/design/storage-backends.md:54-57, 83-91`; the doc comment of `begin` (`lib.rs:600-601`); no call of `list_multipart_uploads` in the code; `stub.rs:479` `parts_that_the_bucket_removed` (a writer whose parts the rule removed publishes nothing and can start again) |

## SC4 / S3-04: PARTIAL

| Part | Proof |
|---|---|
| Retire then purge (primitive) | `RetireList` (`crates/storage/src/retire.rs`); `retire_then_purge` (`conformance.rs:317`) with a 500 ms grace bound, on both servers through `store`. The product does not use it |
| Retire then purge (product) | the engine collector: condemn, lease wait, `grace`, doom, delete (`collect.rs:347-357`); `docs/design/storage-many-writers.md` part "Collect" |
| A parked writer loses no object | `attacks.rs:82` `a_hit_is_saved` and `:59` `a_condemned_pack_gives_no_hit`. They run on the Sim (a store in memory), not on an S3 server |
| On an S3 server | only `an_s3_server` (random processes). It can miss the exact order |

Gap: a test that parks a writer between a dedup hit and its publish, runs the product collector on an S3 server, and finds no object lost (plan 42-01). Open: the owner must confirm that the engine collector meets the words "retire-then-purge with a grace bound" (`42-CONTEXT.md`, "Open for the owner").

## INT-06 on S3: MET

- `assert_none_at_least(Rank::Store)` runs at each engine entry of the front (`crates/chunk-store/src/engine.rs:422, 441, 457, 469, 482, 517, 528, 536`). The check does not know the backend, so it covers S3.
- The check is a no-op in a release build (`crates/chunk-store/src/sync.rs:422-424`). `emulator.sh` runs debug tests, so `s3_front_tests` run the check on both servers.

## INT-07 on S3: MET

- `s3_front_tests.rs:402` (product front, 64 MiB, on both servers) and `emulator_memory.rs:13` (primitive, 1 GiB).

## #358 lease lock files: MET in the code, not run on S3

- The lock file is local: `LeaseHome::new(&journal_dir(store, None), ..)` (`crates/slicefs-cli/src/content.rs:476-482`). For an S3 store the journal folder is the local home (`content.rs:440-459`). No bucket key holds a lock file.
- A missing file, a held flock or no proof gives `Unknown`: wait for `expire` (`crates/storage-engine/src/liveness.rs:317-334`). Test: `crates/storage-engine/tests/dead_leases.rs:225` `a_proof_of_another_home_is_not_taken`.
- Two homes on one kernel cannot prove each other dead. Row 1 needs the same lock file (boot id, device and inode in `kernel_file`, `liveness.rs:200-205`) and a free flock. A collector opens the file in its own journal folder (`liveness.rs:287-289, 325`). The two containers of the two-machine job have separate volumes for `/local` (`scripts/docker-linux-test/two-machine.yml:78, 91`), so they never share a lock file. Row 2 needs another boot (`kernel` not equal, `liveness.rs:238`); on one kernel the boot is the same.
- This code did not run on an S3 server (see SC2, item 2). Plan 42-02 runs it.
