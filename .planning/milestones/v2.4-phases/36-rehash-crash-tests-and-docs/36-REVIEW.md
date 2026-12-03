---
phase: 36-rehash-crash-tests-and-docs
reviewed: 2026-12-02T06:15:18Z
depth: standard
files_reviewed: 28
files_reviewed_list:
  - crates/slicefs-cli/src/rehash.rs
  - crates/metadata/src/registry.rs
  - crates/metadata/src/commit.rs
  - crates/slicefs-cli/src/scrub.rs
  - crates/slicefs-cli/src/roots.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/filesystem.rs
  - crates/slicefs-cli/src/pool.rs
  - crates/metadata/src/store.rs
  - crates/metadata/src/segment/writer.rs
  - crates/metadata/src/wal/buffered.rs
  - crates/metadata/src/wal/mod.rs
  - crates/metadata/src/wal/per_op.rs
  - crates/slicefs-cli/examples/crash_load/main.rs
  - crates/slicefs-cli/examples/crash_load/refs.rs
  - scripts/docker-linux-test/crash.sh
  - crates/metadata/tests/ref_race_tests.rs
  - crates/slicefs-cli/tests/scrub_report_tests.rs
  - docs/design/registry.md
  - docs/design/store-format.md
  - docs/design/write-log.md
  - docs/design/chunk-store.md
  - docs/design/limits.md
  - docs/design/unsafe-review.md
  - docs/user/scrub.md
  - docs/user/roots.md
  - docs/user/limits.md
  - README.md
findings:
  critical: 0
  warning: 3
  info: 3
  total: 6
  necessity: 0
status: issues_found
---

# Phase 36: Code Review Report

**Reviewed:** 2026-12-02T06:15:18Z
**Depth:** standard
**Files Reviewed:** 28
**Status:** issues_found

## Summary

Scope: the files changed in `git diff 66c3591..HEAD` on `feat/phase-36-plan-05` (HEAD
`8e6b636`), without `.planning/` and the run logs. Two test files of the diff were checked only
by their test names, not line by line: `crates/slicefs-cli/tests/rehash_tests.rs` (the names that
`registry.md` cites exist) and `crates/metadata/tests/wal_write_behind_tests.rs`. They are not in
`files_reviewed_list`.

What I checked and found sound:

- **`parents_first` (rehash.rs:255-291).** The order is correct. A node goes to `order` only
  when it is popped in state `OPEN`. All parents that it pushed sit above it on the stack, so they
  are `DONE` by then. A node that two children push is handled once: the upper copy does the work,
  and the lower copy pops as `DONE`. A cycle cannot hang the walk, because only `NEW` nodes are
  pushed. I traced the chain, diamond, duplicate-parent and cycle cases by hand.
- **Parent mapping in the rewrite (rehash.rs:345-357).** `commit_map` is filled in parents-first
  order. So `parents != c.parents` catches a child whose only change is a new parent hash.
  `remap_targets` uses the same map for `target` and `parent` (registry.rs:647-656), so a ref
  `parent` that is not live keeps its old key. A rerun after a stop at each step is idempotent:
  the rewritten commits already have the target tag, their trees and parents do not change, and
  `commit_map` stays empty.
- **Rehash and scrub memory.** The new state is one `HashMap` index of the live commits
  (rehash.rs:259), plus a `roots` list and a `HashSet` of trees in scrub (scrub.rs:466-479). Both
  are O(refs), and the registry caps them (`MAX_REFS`). No per-object state was added. Also see
  IN-03.
- **Scrub, damaged versus pruned.** A ref target that is `Missing` or `Unreadable` goes into
  `file_roots` (scrub.rs:451-456). The verify pass then reports its missing or bad object, so
  scrub never hides damage to a ref target as pruned. A target that is `Bad` gives an error line.
- **`read_commit` split (commit.rs:85-93).** Only `chunk_store::Error::Missing` maps to `Missing`.
  That error comes only from "no index entry" (chunk-store lib.rs:3375-3392). `UnknownHash`,
  `Corrupt` and I/O errors map to `Unreadable`.
- **Docs against code.** These items match the code:
  - the byte tables of `store-format.md`: the field order against `Commit::encode`,
    `RefEntry::encode` and `RootState::encode`; the constants (`MAX_COMMIT_BYTES` = 74,032,
    `MIN_ENTRY` = 61, `ROOT_STATE_HEAD` = 87, the caps); the record frame against
    `frame_record`;
  - `registry.md`, all sections: the name rules against `validate_name` (`MAX_NAME` = 255), the
    6-digit prefix minimum, the GC root table, the lock table, `TEMP_TTL_SECS`, `POLL`, and the
    two `Gone` texts of `ctl::send`;
  - the error text `write log record <n>` in `write-log.md` against `oplog::replay_stream`;
  - the `root log` error texts in `roots.md` (roots.rs:1087-1097);
  - the scrub label rules and the JSON fields in `scrub.md`;
  - the write-behind constants in `write-log.md` (8 MiB, 24 MiB, 2 s, 192.4 s);
  - the rehash steps in `chunk-store.md` and `registry.md`.

Problems found:

- **No Critical issues.**
- **WR-01: the crash oracle can pass a rollback of `main`.** The "weak" pass of `commit_rule`
  accepts any chain that ends at a pruned parent. GCs (online and the offline `gc` after each
  round) prune the parents of `main`. So a crash that takes `main` back past an acknowledged
  commit can pass the round. This conflicts with the claim in `docs/user/limits.md:76-77`.
- **WR-02: the daemon check of the ref actor has a race.** If the kill comes between the check
  and the start of the command, the command runs offline on the crashed store before `cp -a`. An
  offline `root commit` replays and commits the write log of the crash. The doc says that this
  cannot happen.
- **WR-03: `root log` can show damage as `(pruned)`.** A missing chunk of a parent that is itself
  a live ref target shows as `(pruned)`. Scrub still reports it.

The Info items are about scrub counts after the early stop of the path pass, a code comment that
says the opposite of the code, and how much RAM the commits of a rehash can hold.

No necessity findings. The cycle guard of `parents_first` is a cheap state that also handles a
node that two children push, so it is not an impossible-state guard.

## Warnings

### WR-01: The `commit_rule` weak pass accepts a rollback of `main` past the acknowledged commits

**File:** `crates/slicefs-cli/examples/crash_load/refs.rs:393-411` (the rule),
`crates/slicefs-cli/examples/crash_load/refs.rs:297-311` (`Chain` drops the pruned key),
tests at `refs.rs:1159` and `refs.rs:1183`. Docs: `docs/user/limits.md:76-77`,
`docs/design/write-log.md:600-605`.

**Issue:** `commit_rule(h, before, chain)` returns `Ok(CommitPass::Pruned)` in these cases:

- `h` is not in `chain.commits`;
- `before` is not in `chain.commits`;
- the walk ended at a pruned parent after at least one commit.

The rule does not check that the commits in the chain are newer than `before`. Parents are weak.
The online GC and the offline `gc` after each passing round (crash.sh:403-406) can free the
parents of `main`, in whole or in part. So the chain of `main` at the start of a round can be
`[m0, (pruned)]`, and then this branch is active. The runs show that it happens:

- round 2 of the first kill run of 2026-12-01 met a parent of `main` that a GC had freed in part
  (write-log.md:780-784);
- three rounds passed commits only through this branch (`weak=12`, `9`, `6`; write-log.md:774).

A GC does not always free the parent: the punch rule keeps a dead record that holds no whole
block. So this branch is active in some rounds, not in every round.

Concrete failure case:

1. Round R starts with `main` at `m0`.
2. The commit timer commits `h0` on top of `m0`.
3. The actor reads `before = h0`, runs `root commit`, and gets `D k h1`.
4. A durability bug takes the on-disk `main` back to `m0` at the crash.

The crashed copy then gives `chain = {commits: [m0], pruned: true}`. `h1` and `h0` are not in the
chain, so the rule returns `Ok(Pruned)`. `weak` goes up by one, and the round passes. The
acknowledged commit `h1` is lost (and the timer commit `h0`), and the check does not see it. The same happens in these cases:

- `before == "-"`: the test at refs.rs:1183 asserts that any pruned chain passes.
- `main` is at any commit older than `before` whose parent is pruned. In the test's own terms,
  `commit_rule("h1", "aa", &chain(&["a9"], true))` gives `Ok(Pruned)`.

`docs/user/limits.md:76-77` says that each acknowledged `root commit` "is in the history of
`main` (or a GC freed it after a newer commit)". The oracle never checks "after a newer commit".
The kill run of 2026-12-01 passed 27 acknowledged commits only through this branch. So the check
did not really test those commits.

**Fix:** Keep the pruned key in `Chain`, and give the rule every hash that the journal knows is
not newer than `h`:

- the `before` value of each command up to and including `k`;
- each acknowledged commit hash before `k`;
- the target of `main` at the start of the round, which the driver can read with `root log`
  before `load_round`.

Leave out each value that is equal to `h`: a commit with no change prints the target that `main`
already had (the last case of `the_commit_rule`). A healthy chain `[x, (pruned h)]` then still
passes. Fail when `h` is absent and the chain holds one of the other hashes, or when the pruned
key is one of them. `main` only moves forward. So if `x`'s first parent is an older hash, then `x`
was not made on top of `h`.

```rust
pub struct Chain { pub commits: Vec<String>, pub pruned: Option<String> }

pub fn commit_rule(h: &str, older: &[&str], chain: &Chain) -> Result<CommitPass, String> {
    if chain.commits.iter().any(|c| c == h) {
        return Ok(CommitPass::InChain);
    }
    // `older`: the hashes not newer than `h`, with every value equal to `h` left out.
    let seen = |x: &String| older.iter().any(|o| *o == x);
    if chain.commits.iter().any(seen) || chain.pruned.as_ref().is_some_and(seen) {
        return Err(format!("main is at or behind a commit older than the acknowledged {h}: it is lost"));
    }
    if chain.pruned.is_some() && !chain.commits.is_empty() {
        return Ok(CommitPass::Pruned);
    }
    Err(/* as now */)
}
```

Add a test for the failure case above, and one for `[x, (pruned h)]` with `h == before` (it must
pass).

### WR-02: A kill between the daemon check and the command makes the actor run offline on the crashed store

**File:** `crates/slicefs-cli/examples/crash_load/refs.rs:750-762` (`run_actor`: `daemon_alive`,
then `w.start`, then `Command::output`), `crates/slicefs-cli/src/ctl.rs:626-629` (`mode`: a free
store lock means offline), `crates/slicefs-cli/src/roots.rs:1275-1323` (offline `run_commit` runs
`recover_pending_log`), `scripts/docker-linux-test/crash.sh:283-296,324`. Doc:
`docs/design/write-log.md` "The ref actor": "So no command of the actor runs offline beside the
copy and the remount."

**Issue:** The actor checks `/proc/<pid>/stat` once, then writes the `S` record (a synced write),
then starts `slicefs`. In a `kill=time` round, `kill -9 $MP` can come in that window. The time
between commands is 200-1000 ms, and the window is a synced write plus a process start plus the
header check. When the daemon dies, its `flock` goes away. So `ctl::mode` in the child gets the
offline store lock and returns `Mode::Offline`. The child then changes the store as an offline
command:

- `root commit` (offline) runs `recover_pending_log`. It replays the write log of the crash,
  commits it, and prints the hash. The actor records `D`, sleeps, sees the daemon gone, and exits
  with 3. `kill_round` sees status 3 and goes on. Then `check_round` runs `cp -a $W/store
  $W/crashed`, after the offline recovery. In this round the "crashed" copy is not the crash
  state, and the remount finds no log to recover. The round reports PASS for a mount recovery
  that never ran. The `p*` subtree checks then test the offline recovery path, not the mount path.
- `root create`, `root clone`, `pin add` and `pin rm` (offline) open the store and write a new
  segment with ref records before the copy. A refusal of the offline path gives an `E` with a
  text that is not a `Gone` text, and so a false FAIL.

This does not hide a loss directly. But the copy and the remount no longer test the crash state.
The design doc says that this case cannot occur.

**Fix:** Stop the actor from going offline. The simplest way: set an environment variable that
the CLI reads in `ctl::mode`, and refuse `Mode::Offline` when it is set. The actor then records
the refusal as a `Gone`-class end:

```rust
// ctl::mode
Some(lock) if std::env::var_os("SLICEFS_REQUIRE_ONLINE").is_some() =>
    Err("the store is not mounted (SLICEFS_REQUIRE_ONLINE)".into()),
```

Then add that text to `GONE_TEXTS`, and set the variable in `run_actor`
(`Command::new(a.bin).env("SLICEFS_REQUIRE_ONLINE", "1")`). Another way: let the driver send
`kill -STOP` to the actor's process group before `kill -9 $MP`. Then it must kill that group
(`kill -9 -- -$RP`) and not continue it: a `kill -CONT` opens the race again. The driver then
treats the in-flight command as an open `S`.

### WR-03: `root log` shows a missing chunk of a live parent as `(pruned)`

**File:** `crates/slicefs-cli/src/roots.rs:1095` (new: `Err(CommitError::Missing { .. }) if
!first => Pruned`), `crates/slicefs-cli/src/roots.rs:1087-1091` (old behavior: `!contains` gives
`Pruned`). Docs: `docs/user/roots.md:828-837`, `docs/design/registry.md:44-50`.

**Issue:** The rule "a parent that is `Missing` is pruned" is true only for a parent that no ref
holds. The GC marks the commit of every ref and of the head whole (chunk-store.md, the new GC
paragraph). So for those commits, a `Missing` object is damage, not pruning. `walk_log` does not
know which keys are live.

Failure case: a tag `t` names `C1`, and `main` names `C2` with parent `C1`. The index entry of the
chunk of `C1` is lost (damage). `slicefs root log <store> main` then prints `(pruned) <C1>` and
exits 0. Before this phase the same was true for a lost top node; now it is also true for a lost
chunk. The damage still shows in two places:

- `root log <store> t` fails, because the start must read whole (roots.rs:1096);
- scrub reports it, because `t`'s target is a file root (scrub.rs:451-456).

But the `main` log hides it, and the docs say that a parent "whose objects are there and do not
read is an error".

**Fix:** Give `walk_log` the set of live commits: the registry targets and the head commit, at
most `MAX_REFS` + 1 keys. It already has the state in `run_log`. Use `Pruned` only for a key not
in that set:

```rust
let live = |k: &ObjectKey| live_set.contains(k);
if !contains(&key) {
    if first || live(&key) { return Err(/* "... is not in the store; run slicefs scrub" */); }
    return emit(LogItem::Pruned(key));
}
match read(&key) {
    Err(CommitError::Missing { .. }) if !first && !live(&key) => return emit(LogItem::Pruned(key)),
    ...
}
```

Add one sentence to `roots.md`: "A parent that a ref names is never `(pruned)`; if it is gone,
that is an error."

## Info

### IN-01: After the early stop of the path pass, `files_total` and `corrupted_roots` count less than the docs say

**File:** `crates/slicefs-cli/src/scrub.rs:520-531`. Docs: `docs/user/scrub.md` field table
(`files_total`: "All uses found, also the ones not listed"; `corrupted_roots`: "The roots ...
with at least one find").

**Issue:** When `recorded >= caps.paths`, the loop breaks, so later trees add nothing to
`files_total` or to `bad_root`. The unit test asserts this (scrub.rs:1456-1459: `files_total ==
1` while the tag tree also uses the object). The text line `(N more files not listed)`
(scrub.rs:864-867) then shows too small an N. `damaged_truncated` is set, so the result says that
the list is cut. But the numbers are lower bounds, and the docs present them as totals.

**Fix:** Say this in `scrub.md` for `files_total` and `corrupted_roots`: "a lower bound when the
path pass stopped early (`damaged_truncated`)". Another way: keep counting `files_total` and stop
only the recording. The early stop exists to save the walks, so the doc fix fits better.

### IN-02: The relog comment says that the relog starts background syncs, but `unpaced` starts none

**File:** `crates/slicefs-cli/src/filesystem.rs:4312-4314`

**Issue:** The comment says "the records still start background syncs of the log, but a wait for
one would stop every request". `unpaced` makes `write_behind` return `None` for every record
write in the closure (writer.rs:378-380), so no sync starts. `docs/design/write-log.md` gives the
correct rule ("no background sync starts and nothing waits there").

**Fix:** "No write-behind step under the exclusive gate (issue #170): no background sync starts
and nothing waits; the next write-out after the commit starts the sync of these bytes."

### IN-03: The commits that a rehash collects can need about 1.2 GB of RAM at the registry cap

**File:** `crates/slicefs-cli/src/rehash.rs:208-246` (`Old.commits`), `rehash.rs:250-252` (the
memory claim of `parents_first`)

**Issue:** `collect_old` keeps each distinct live commit whole, with its message. A commit can be
up to `MAX_COMMIT_BYTES` (74,032 bytes), and there can be `MAX_REFS` (16,384) distinct targets. So
the worst case is about 1.2 GB. The registry itself is capped at 32 MiB. The doc comment says
that memory is "bounded by the number of live commits (the registry cap)", which hides this
factor. This was there before the phase (`collect_old` did not change), and a real store will not
come close.

**Fix:** In `Old`, keep only `(key, tree, parents)`. Read the commit again in the rewrite loop to
get `time`, `node` and `message` (each read is at most 74 KB). Or change the comment to give the
byte bound.

---

_Reviewed: 2026-12-02T06:15:18Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
