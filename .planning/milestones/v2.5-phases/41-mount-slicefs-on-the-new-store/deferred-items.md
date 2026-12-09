# Phase 41: deferred items

Found by plan 41-28. Not fixed there: they are outside its files, and none of
them fails a test.

## Read cost of a writable front (storage-engine, `Writer::get_many`)

`get_many` calls `from_buffer` for the open pack first, under the `open` lock,
and then for each sealed pack that waits for its upload. `from_buffer` makes a
`HashMap` of the wanted ids and then walks all entries of the pack buffer. So
every read on a writable front does work in proportion to the number of
objects in the open pack (up to `pack_objects`, 16 Ki by default), also when
the object is in a pack that was uploaded long ago, and a put waits for that
walk because both use the `open` lock. The walk also hashes with SipHash
(the std `HashMap`).

Seen as: a lib test of `prolly` took 60 s in a debug build (a read of each node
of a tree of 100,000 keys). The dev profile of the workspace now builds
`storage-engine`, `storage` and `blake3` at opt-level 3, which hides most of it
in tests. It is not hidden in a release build. Look at it in the A/B numbers
of the PR (`small_file_bench`, `commit_bench`).

A fix is small: find the wanted ids in the entries by a lookup (a map of the
open pack kept next to `entries`, or `entries` sorted by id) instead of a walk,
and take the read out of the `open` lock. Plan 41-27 (open time and speed)
is the place for it.

## Phase 37 scripts that name deleted code (found by plan 41-13)

Plan 41-13 deleted `benchmarks/index-bench` and the old chunk store files
`mem.rs` and `pack_io.rs`. Three Phase 37 files still name them. No CI
workflow runs them, and the plan rule says not to edit Phase 37 files, so they
are not changed here:

- `scripts/storage-inventory.sh` reads `crates/chunk-store/src/mem.rs` and
  `pack_io.rs` (the inventory of the `MemIo` fault switches). It fails now.
- `scripts/baseline/check-phase37.sh` runs the inventory script and compares
  its output with `inventory.generated.tsv`, so it fails too.
- `scripts/baseline/run-all.sh` builds `-p index-bench` and runs its
  `run` mode (the baseline of the old index). The baseline runs are deferred
  to before Phase 43; the owner decides then what the baseline measures on the
  engine store. The old `index-bench` is in the history of `develop` before
  the merge of plan 41-13.
  status: acknowledged

## Power-loss lab scripts read the FORMAT file (found by plan 41-16)

Plan 41-16 moved the store header from the file `FORMAT` into the engine tag
`sys/format`, and the done marker of `slicefs rehash` from the file
`REHASH-DONE` into the tag `sys/rehash-done`. No CI workflow runs the
power-loss lab, and the script also counts the old pack files, so it needs more
than this one line. It is not changed here:

- `scripts/power-loss/powerloss.sh:169` runs `grep -q "$TO" $S/FORMAT` (the header
  records the target hash). There is no such file now.
- `scripts/power-loss/README.md:36` says that `FORMAT` records the target.
- `scripts/baseline/syncshim.c:50` names the file `FORMAT` in a table of
  file kinds for the baseline runs (they are deferred to before Phase 43).
  status: acknowledged

## Found by plan 41-29 (head and write log on the engine branch)

- **Write-behind of the journal (issue #170).** The segment writer kept the
  dirty pages of the write log near `BEHIND_CAP` (a background sync past a
  cap). The journal of the engine (`FileJournal`) writes with no write-behind,
  so a long per-op log can again leave up to the kernel limit of dirty pages
  that a later pack sync or commit sync waits for. The test
  `the_write_log_keeps_few_unsynced_bytes` (Linux, `cachestat`) was deleted
  with the segment writer (row in `41-DELETED-TESTS.md`). Plan 41-27 (speed)
  must bound the unsynced bytes of the journal and bring the test back.
- **The remount after `kill -9` is slow and silent (issue #313, plan 41-18).**
  The remount of the same branch on the same host comes up after about 32 s (the
  engine watches the lease of the dead writer for one renew) with the write log
  replayed. `verify-phases.sh` and `panic-replay.sh` wait up to 120 s for these
  remounts and pass. Plan 41-18 makes the takeover quick, with a progress line.
- **A reader beside a live mount sees the last commit only.** `stats`,
  `scrub`, `root list` (when the request server is not used), `gc` and `rehash`
  read the head record of the branch and the ref records of its journal. A
  journal that a mount holds open cannot be read (the file lock), so these
  commands show the last commit, not the ref records since it. `root list` asks
  the mount first, so it is not affected.
- **A/B speed lines** (`commit_bench`, `small_file_bench` on `origin/develop`
  and on this branch) were not run for this PR; the owner marked them
  indicative only. Plan 41-27 measures the journal.
  status: acknowledged
