---
phase: 35-root-commit-and-live-operations
plan: 08
subsystem: cli
tags: [live-operations, ctl-spool, online-gc, flock, roots-smoke, docs]
status: complete

requires:
  - phase: 35-07
    provides: every root and pin command on a mounted store; Park, objects_of, assert_whole, gc_once, clone_of_main, move_main
provides:
  - "header::Flock: an open file whose drop unlocks the flock before the close; used by the store lock, the root lock, the server lock and the probes"
  - "matrix(Phase::Mark | Phase::Sweep): every root and pin command against a parked GC of the mount"
  - "ctl::WrongServer (tests only): a server that answers with a reply of the wrong kind"
  - "roots-smoke.sh block 3: live root commit and root create under the Linux kernel"
  - "docs/user/roots.md: How long a request waits"
affects: []

estimate:
  tokens: 85000
actuals:
  tokens: 9400
  tasks: 4
  commits: 4
plan_head_before: e2141946a9d3b7cbd6eedf97f3f623607b69c523
plan_head_after: b5b939b6c8ab70c5af07724ddf4440de39f19841

tech-stack:
  added: []
  patterns:
    - "A flock holder unlocks before it closes the handle (header::Flock), so a copy of the handle in a child process does not keep the lock"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/header.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/ctl.rs
    - crates/slicefs-cli/src/pins.rs
    - crates/slicefs-cli/src/expiry.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs
    - scripts/docker-linux-test/roots-smoke.sh
    - scripts/docker-linux-test/run.sh
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/design/store-format.md

key-decisions:
  - "The cause of the ctl_spool_tests flake is a lock that a close alone does not free: a child process that another thread spawns keeps a copy of the handle until its exec ends. Each flock holder now unlocks before the close."
  - "The 250 ms retries of the store lock, the root lock and the server lock stay; their comments no longer name a child process as the reason"
  - "Per-command deadline in the GC matrix stays 10 s (measured 222 to 762 ms per command on an idle host)"

requirements-completed: [LIVE-01, ROOT-06]

coverage:
  - id: D1
    description: "Flake cause: a copy of the lock handle does not keep the store lock, the root lock or the server lock after the drop"
    requirement: LIVE-01
    verification:
      - kind: unit
        ref: "header.rs#a_copy_of_the_handle_does_not_keep_the_store_lock, roots.rs#a_copy_of_the_handle_does_not_keep_the_root_lock, ctl.rs#a_copy_of_the_handle_does_not_keep_the_server_lock"
        status: pass
    human_judgment: false
  - id: D2
    description: "SC3: every root and pin command returns within 10 s with its exact outcome while a GC is parked in the mark; new refs read after that GC and one more; scrub exits 0"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#every_command_returns_while_a_gc_is_parked_in_the_mark"
        status: pass
    human_judgment: false
  - id: D3
    description: "SC3: the same matrix while a GC is parked at the start of its sweep"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#every_command_returns_while_a_gc_is_parked_in_the_sweep"
        status: pass
    human_judgment: false
  - id: D4
    description: "Amendment: root commit and pin add --ref between two parts of a partitioned GC return, and their objects stay"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#create_between_two_parts_of_a_partitioned_gc"
        status: pass
    human_judgment: false
  - id: D5
    description: "SC1, SC3 live under the Linux kernel: root commit -m live, root create --name live2, root list, root log, ctl/ clean after the unmount"
    requirement: ROOT-06
    verification:
      - kind: e2e
        ref: "scripts/docker-linux-test/roots-smoke.sh (target/35-08-gate-smoke.log)"
        status: pass
    human_judgment: false
  - id: D6
    description: "Each 'the mount gave a reply that is not ...' arm refuses a reply of the wrong kind"
    requirement: LIVE-01
    verification:
      - kind: unit
        ref: "roots.rs#a_reply_of_the_wrong_kind_is_refused, pins.rs#a_reply_of_the_wrong_kind_is_refused"
        status: pass
    human_judgment: false

duration: 70min
completed: 2026-12-01
---

# Phase 35 Plan 08: The phase proof Summary

**Every root and pin command returns with its exact outcome while a real GC of the mount is parked in the mark or in the sweep, and no object of a new ref is lost. A live `root commit` and `root create` work under the Linux kernel. The user guide names each wait that remains. The `ctl_spool_tests` flake had a real cause in production code: a lock that a close alone does not free while a child process holds a copy of the handle. Each lock holder now unlocks before the close.**

## The flake (extra task, first commit)

- **Repro before the fix:** 3 parallel copies of the `ctl_spool_tests` binary, 4 rounds, load 17 to 25: 7 `is in use` failures in 12 runs, all at the first take of the store lock after `seeded()`. A run of 8 parallel copies gave 0 `is in use` and only deadline trips of overload, so it is not a valid instrument.
- **Probe (scratch program, not in the repo):** one thread takes and drops a flock on a folder in a loop, 4 threads spawn `slicefs --version`. With a close only: 259 of 11,092 re-locks found the lock busy, and one spawn call took 2.06 s. With an unlock before the close: 0 of 11,422.
- **Cause:** a `flock` belongs to the open file handle. A child process that another thread starts gets a copy of each open handle and keeps it until its exec ends (also with `O_CLOEXEC`). A drop of a `File` only closes it, so the copy keeps the lock. The 250 ms retry could not cover a spawn of 2 s on a busy host.
- **Fix:** `header::Flock(File)`, whose drop calls `unlock()` before the close. The store lock (`StoreLock`), the root lock (`RootLock`), the server lock (`ctl::Prepared`) and the probes (`RootLock::is_held`, `ctl::server_live`) hold their file in a `Flock`. An unlock of a handle with no lock does nothing, so a failed take and a probe drop safely. The test helper `take_server_lock` returns a guard (`Held`) that unlocks the same way.
- **RED** (`target/35-08-flake-red.log`): the three new tests failed (`is in use` for the store lock, `the lock is free after the drop` for the root lock, `no server after the drop` for the server lock). **GREEN** (`target/35-08-flake-green.log`): 5 passed (with `a_relock_is_not_refused_while_another_thread_spawns_processes` and `try_acquire_existing_creates_nothing`).
- **Repro after the fix:** the same 3 x 4 runs: 0 `is in use`. The remaining failures of that run (load 35 to 39) were 3 trips of the 10 s client deadline and 2 trips of the 5 s "the GC parked" wait in the GC tests, all with an empty stderr: overload. See Open decisions.
- **Gate before the commit:** clippy EXIT=0, workspace EXIT=0 (109 `test result: ok`, 0 FAILED), `target/35-08-flake-{clippy,workspace}.log`.

## Accomplishments

- `ctl_spool_tests.rs`:
  - `matrix(Phase)`: before the GC, `main` moves off `h_raw` (a write and `root commit`), then the clone `c1` and the pin `p1`; the test asserts that no ref names `h_raw`. The GC parks in the mark slot or the sweep slot of `gc_online_paced`. Then 12 commands, each with its own 10 s deadline and its tag in each failure message: `root list`, `pin list`, `root create --name g1` (branch A: works), `root set main color blue`, `root unset main color`, `root clone main --name g2`, `root delete c1`, a write and `root commit -m during`, `root commit --snapshot --name g3`, `pin add --ref main --name g4`, `pin add <h_raw>` (refused with the `GcRunning` text), `pin rm p1`. The GC is released at the drop of `go` and joined. Then the registry checks (main at the new commit, the property gone, `c1` and `p1` gone, `g2` at the commit before the GC, `g3` and `g4` at the new commit), every object of g1 to g4 reads after the GC and after one more, a clean unmount, and `slicefs scrub` exits 0.
  - `every_command_returns_while_a_gc_is_parked_in_the_mark` and `..._in_the_sweep`: one call each.
  - Amendment: `create_between_two_parts_of_a_partitioned_gc` also writes a file and runs `root commit` and `pin add --ref main` in the `before_part` hook, each within 10 s; the pin is at the new commit, and its objects read after the GC and one more.
  - `gc_client` (a client with the 10 s deadline that prints its time) and `commit_hash` (66 hex digits).
- `ctl::WrongServer` (tests only) and two tests `a_reply_of_the_wrong_kind_is_refused` (roots.rs: list, create, set, unset, clone, delete, commit; pins.rs: pin add, pin rm). All nine arms now have a test.
- `expiry::run_pass` doc: `meta` can be the mount whose request server runs a change (`ctl::change`).
- `roots-smoke.sh` block 3 and the `run.sh` usage line.

## Task Commits

1. Flake fix: `189391e`, fix(35-08): a lock is unlocked before its handle closes, so a child process cannot keep it
2. Task 1 and Task 2: `b677ab5`, test(35-08): every root and pin command returns while a GC is parked in the mark or the sweep; the waits named for the user
3. Handoff tests: `d63077e`, test(35-08): each command refuses a reply of the wrong kind from the mount
4. Task 3: `b5b939b`, test(35-08): a live root commit and root create under the Linux kernel in roots-smoke; the lock release in the design doc

## TDD

- Task 1 passed at once (`target/35-08-t1.log`), as the plan expected. Forced RED (`target/35-08-t1-mutation.log`): the request thread waits in `handle` while `gc_state().active`; the mark test failed with `root list: the client ran for more than 10s`. Restored (`git diff --quiet` on `ctl.rs`).
- Task 2: both matrix tests twice in a row (`target/35-08-t2-run{1,2}.log`): 2 passed each time, 11.15 s and 11.57 s. Per command 222 to 699 ms (run 1) and 223 to 762 ms (run 2), 24 commands each.
- Handoff tests (`target/35-08-wrong-reply.log`): 2 passed, 3.28 s.

## Gate results (on the final tree, `target/35-08-gate-*.log`)

- Clippy: EXIT=0 (CLIPPY result=ok, UNSAFE result=ok).
- Workspace: EXIT=0, 109 `test result: ok`, 0 FAILED.
- Docker `run.sh test`: EXIT=0, 110 `test result: ok`, 0 FAILED.
- Docker `run.sh roots-smoke`: EXIT=0, 25 steps `ok`, no FAIL. The live block: `live-write`, `live-hash`, `live-list`, `live-create`, `unmount`, `daemon-exit`, `live-log`, `live2-kept`, `ctl-clean` all `ok`; `live-commit: 1ec9d1ea...24130`.
- The gate ran once on the final tree; commits 2 to 4 were made from it in order. Commits 2 and 3 differ from the gated tree only in test code and docs.

## Docs sweep (Task 3)

Each Phase 35 message in `docs/user/roots.md` and its source line:

| Doc text (fixed part) | Source |
|---|---|
| `temp branch <id> removed; final commit <hash>` | `mount.rs:685` |
| `temp branch <id> was made a branch while mounted; it stays; final commit <hash>` | `mount.rs:689` |
| `<store> is in use: another command (gc, seed, rehash, root or pin) runs now, or a mount starts or stops now; retry when it ends` | `ctl.rs:537` |
| `... a GC is running and target <hash> is not the head and no ref names it; retry after the GC` | `metadata/src/store.rs:462` |
| `... the GC state changed before the write of the ref to target <hash> (a GC began or ran); retry later` | `metadata/src/store.rs:474` |
| `deleted <id> (<name>); last commit <hash>` | `roots.rs:1030` |
| `GC: <outcome>` | `roots.rs:1034` |
| `deleted <id>; last commit <hash>; but the GC failed: <reason>` | `roots.rs:954` |
| `note: ref <id> has no change since commit <hash>; the message is not stored` | `roots.rs:1215` |
| `note: the write log of ref <id> was replayed and committed with no message` | `roots.rs:1302` |
| `<store> is mounted read-only (ref <id>, a <kind>); ...` | `ctl.rs:371` |
| `the mount is ending; its final commit holds the writes; ...` | `ctl.rs:362` |
| `the mount has no ref; give the ref: slicefs root commit <store> <ref>` | `ctl.rs:412` |
| `the message is <n> bytes; a commit message is at most 65536 bytes` | `roots.rs:1184` (`MAX_MESSAGE` = 64 * 1024, `metadata/src/commit.rs:40`) |
| `the store has no default branch; give the ref: slicefs root commit <store> <ref>` | `roots.rs:1280` |
| `ref <id> is a tag: a tag or a pin names a fixed commit and takes no commit; ...` | `roots.rs:1198` |
| `ref <id> has ended; the expiry pass removed it` | `roots.rs:1207` |
| `removed pin <id>; commit <hash>` | `pins.rs:168` |
| `the mount of <store> ended before it answered request ...` | `ctl.rs:575` |
| `note: removed expired ref <id> (<name>)` | `expiry.rs:170` |
| `ref <id> is mounted; unmount it first` | `pins.rs:135`, `roots.rs:874` |
| `<store>/ctl is not a directory; remove it, then mount again` | `ctl.rs:169` |

Claims checked against the code:

| Claim | Function |
|---|---|
| The requests run one at a time, the oldest ID first | `ctl::serve_once` (sort of the IDs, one thread `slicefs-ctl`) |
| `.req` to `.running` to `.res.tmp` to `.res`, then `.running` removed | `ctl::serve_once` |
| The unmount stops the request thread before the final commit and waits for the request in flight | `SliceFsFilesystem::stop_ctl`, `shutdown` |
| `root commit` online: the steps 1 to 7 in their order | `ctl::commit` |
| A change runs the expiry pass, then the act; each removal of the pass is one synced record | `ctl::change`, `expiry::run_pass` |
| `pin add` of a hash that no ref names: refused during a GC before the read of the state; else read with no lock, at most two times | `DictMetadataStore::put_ref` |
| `root delete --gc` waits for a GC that runs, then its own | `online_gc::request_gc_mode` |
| `root list` and `pin list` copy the registry of the mount | `ctl::handle` (`Op::List`) |
| `root commit` offline with nothing to do does not open the store to write (write-log.md) | `roots::run_commit` doc and body |

Scope of the sweep: the code-block texts of all of `roots.md`, the inline backticked texts of all of `roots.md` (each message part found in `crates/slicefs-cli/src` or `crates/metadata/src`, or composed by a format such as `ref {id} is {what}; add --force to delete it` at `roots.rs:898`), the JSON lines (`root commit`: `Committed` with `#[serde(rename = "ref")]`, `roots.rs:1166`; `root delete`: `Deleted`, `roots.rs:857`; `pin add`: `Pinned`, `pins.rs:29`; the unmount lines: `serde_json::json!` with sorted keys, `mount.rs:683-688`), and the prose of the sections on a mounted store, `root commit` on a mounted store, `--snapshot` (`snapshot_tag`, `roots.rs:839`), `root delete` on a mounted store and the design passages in `store-format.md` and `write-log.md`. The prose of "Keep a temporary branch", the promote case of "At the unmount", "The owner branch and the default branch", "How the target is checked" and "root create during a GC" was read but not traced line by line to its function in this plan (35-05, 35-06 and 35-07 wrote and checked them). The sweep found no text that differs from the code; the one fault found was in the new waits text of this plan (deviation 9). The F11 check (`must not be mounted`, `later release`, `not_online_yet`, `does not run on a mounted store yet`) finds 0 lines.

## Deviations from Plan

1. **[Extra task, handoff] The flake fix is in production code**, with a test per lock holder (Rule 1: a lock stayed held after its drop). The 250 ms retries stay.
2. **[Handoff] The wrong-reply tests** cover all nine arms, not only the three of 35-07. They use an in-crate fake server, not the binary.
3. **Tasks 1 and 2 share one commit** (`b677ab5`): the sweep test is one call of `matrix`, and the docs of Task 2 are in the same commit. The tracer gate of Task 1 was its test run plus the forced RED; the full gate ran once on the final tree.
4. **The `--snapshot` command in the matrix has no `-m`**: it runs after `root commit -m during`, so it has no change and prints the same hash; the test asserts that.
5. **The waits section names one more wait than the plan:** the expiry pass of a change adds one commit and one sync for each ended ref that it removes (`ctl::change`).
6. **`docs/design/store-format.md`** gained one item in "Store lock": each lock holder unlocks before it closes the handle (`header::Flock`). It is in the Task 3 commit, not in the flake commit.
7. **Requirements:** LIVE-01 is marked complete now (35-08 is the last plan that has it). ROOT-06 was already marked complete before this plan; `mark-complete` changed only LIVE-01.
8. **The commit message of `b677ab5` says 13 commands; the matrix runs 12** (24 timings over the two tests). History is not rewritten.
9. **Doc fix after review:** the `pin add <commit>` item of "How long a request waits" first said that a second read comes when a GC runs during the first read, and that during a GC the command does not read. `put_ref` reads a second time only when a GC begins and ends during the first read; a GC that begins during a read and still runs at its end gives the `GcRunning` refusal after the read. Fixed in the final docs commit.

## Known Stubs

None.

## Threat Flags

None beyond the plan's register. T-35-33: the matrix checks g1 to g4 after the GC and one more, and scrub, in the mark and in the sweep. T-35-34: 10 s per command and the forced RED. T-35-35: the docs sweep tables above and the F11 grep.

## Not done

- Coverage was not measured (the floor is 95.00 at the release gate). The new production code is `header::Flock` (covered by three unit tests); the nine wrong-reply arms now have tests.
- The repro after the flake fix ran once (3 copies x 4 rounds), not twice. The deterministic unit tests and two clean workspace runs back it.
- The full gate ran once, on the final tree. Commits 2 to 4 were not gated one by one; they differ from the gated tree only in test code, docs and scripts.

## Open decisions

- **Deadline exposure under overload.** With 3 test binaries at once and load 35 to 39, the GC tests sometimes trip the 10 s client deadline or the 5 s "the GC parked" wait, with an empty stderr. On an idle host a command takes 0.2 to 0.8 s. The matrix has 12 commands with this deadline, so it is more exposed than the older GC tests. Options: keep 10 s (the SC3 bound of the plan), or a larger bound only for the test runs under load. Not changed here.
- **The 250 ms lock retries** now guard only against a real holder that ends at that moment. They can go in a later change.

## Self-Check: PASSED

- Files: all modified files exist; this SUMMARY exists.
- Commits: `189391e`, `b677ab5`, `d63077e`, `b5b939b` are ancestors of HEAD; `git rev-list --count e214194..HEAD` = 4.
- No commit deletes a file.
