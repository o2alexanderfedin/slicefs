---
phase: 34-mount-write-log-owner-and-temporary-branches
plan: 07
subsystem: cli
tags: [mount, temp-branch, unmount, refs, rust]

requires:
  - phase: 34-mount-write-log-owner-and-temporary-branches
    provides: "34-06: make_temp_ref, StartArgs.commit/temp, the temp switch at mount start; 34-01: switch_head, write_switch_segment use"
provides:
  - "`Started::stop(self) -> StopReport` (`StopReport { temp: Option<TempEnd> }`, `TempEnd::{Removed { id, commit }, Kept { id }}`); no `must_use`, so the existing `started.stop();` calls stay clean"
  - "`mount_target::finish_temp`: at a clean unmount, one switch `RootUpdate` to the default branch with the temp ref left out; the lock file `roots/<temp>.lock` is removed; else the ref stays and `kept_note` goes to stderr"
  - "`mount::temp_end_line`; `run_mount(.., json)` prints `temp branch <id> removed; final commit <hash>` or one JSON line, before `mounted?`"
affects: [34-08]

actuals:
  tokens: 7000
  tasks: 2
  commits: 1

plan_head_before: 1dc1b28921c65e4b450c3fd9b3cc90bb324748ee
plan_head_after: 9c82f385c0dd85d41f093846b037e7ad553149ed

tech-stack:
  added: []
  patterns:
    - "A stop reads `is_shut_down()` and `head_commit()` before `drop(fs)`, then ends the temp ref under the store lock, before the root lock goes"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/mount_target.rs
    - crates/slicefs-cli/src/main.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/temp_branch_tests.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - docs/user/roots.md
    - docs/design/write-log.md

key-decisions:
  - "The kept-ref note has a cause slot and no end-time clause: the 24 h end time comes from the 34-08 sweep, which does not exist yet"
  - "The temp ref ID is carried as `temp_commit.map(|_| owner)` after the switch, not out of the match arm"
  - "The tree of the default branch is read with `content::open_read_only` (a read-only chunk store), the same reader the tests use"

requirements-completed: []

status: complete
---

# Phase 34 Plan 07: Temp branch end at unmount Summary

A clean unmount of a `--commit <hash> --temp` mount now removes the temp ref in one switch `RootUpdate`. The record names the default branch as the owner and leaves the temp ref out of the registry checkpoint. The mount also removes the lock file of the temp ref and prints `temp branch <id> removed; final commit <hash>` (one JSON line with `--json`). A stop with no shutdown, a scan with a write log, a head that is not the temp ref at the final commit, or a failed step keeps the ref for the crash rule, with a note on stderr.

## What was built

- **`mount.rs`:** `Started` gets `store: PathBuf` and `temp: Option<RefId>` (set by `start` for `--commit --temp`). `StopReport` and `TempEnd` derive `Debug, Clone, PartialEq, Eq` and have no `must_use`. `stop(self) -> StopReport` reads `fs.is_shut_down()` and `fs.meta().head_commit()` before `drop(fs)`, then calls `finish_temp`. After that, `RootLock::remove` runs for `Removed` and a plain drop runs otherwise, then `mount.lock` and the store lock go as before. `temp_end_line(end, json)`. `run_mount` gets `json` and prints the line after `stop` and before `mounted?`.
- **`mount_target.rs`:** `finish_temp(store, temp, shut_down, final_commit) -> TempEnd`, with `remove_temp` (the checks and the switch) and `kept_note`. Note text: `note: temporary branch {id} was kept: {cause}; the next mount replays a write log that it left; keep the branch with: slicefs root set {store} {id} kind branch`. The module doc names the second switch.
- **`main.rs`:** passes `json` to `run_mount`.
- **`cli.rs`:** the `--temp` help adds "A clean unmount removes the temporary branch and prints its final commit." (34-06 handoff 2).

## Tests

- `temp_branch_tests.rs` (13, was 10): `temp_mount_cleans_up` (SC3: the report, the head is main at M, an empty log, no T, the other refs unchanged including a tag, no lock file, `t.txt` in C and not in H, then `pin add <C> --name kept` + `gc` keep C, the next plain mount opens main with no temp ref; a branch mount reports `StopReport { temp: None }`), `a_temp_mount_with_no_write_cleans_up` (`Removed { commit: H }`: `shutdown` with no change makes no new commit), `a_temp_mount_that_did_not_shut_down_keeps_its_ref` (a) with a write and (b) with none.
- `mount::tests::temp_end_line_text_and_json`: the text, the exact JSON line (`{"final_commit":"<hex>","removed":true,"temp_branch":"<id>"}`, the text quoted in `roots.md`), and `None` for `Kept`.

### RED (recorded)

Compile RED, before any code: `error[E0432]: unresolved imports slicefs_cli::mount::StopReport, slicefs_cli::mount::TempEnd` and 4 x `error[E0609]: no field temp on type ()`. The unit test was written in the same step (no `temp_end_line`, no `TempEnd`).

### Mutations (each restored from a scratchpad copy and checked with `cmp`)

| Mutation | Result |
|---|---|
| No `shut_down` check | `a_temp_mount_that_did_not_shut_down_keeps_its_ref` case (b) (line 656): `Removed` where `Kept` is expected |
| Detach (owner NIL, head kept) in place of the switch to the default branch | `temp_mount_cleans_up`: `the head is main at its commit`; `a_temp_mount_with_no_write_cleans_up`: `the head is main` |
| No `apply_del` | `temp_mount_cleans_up`: `the temp ref is gone`; `a_temp_mount_with_no_write_cleans_up`: `no temp ref` |
| Plain drop of the root lock for `Removed` | `temp_mount_cleans_up`: `the lock file of the temp ref is gone` |
| `#[must_use]` on `StopReport` (GUARD) | `cargo check -p slicefs-cli --tests`: 43 x "unused `StopReport` that must be used", so `-D warnings` fails |

## Gates

Run once on the final tree, before the commit:

- `scripts/safety/clippy.sh`: `target/34-07-gate-clippy.log`, `EXIT=0` (`CLIPPY ... result=ok`, `UNSAFE ... result=ok`).
- Host `cargo test --workspace`: `target/34-07-gate-workspace.log`, `EXIT=0`, 104 `test result: ok`, 0 `FAILED`.
- Quick checks: `--test temp_branch_tests` (13 passed), `--lib mount::tests::temp_end_line` (1 passed), `grep -q 'removed; final commit' docs/user/roots.md`.
- Acceptance greps: `fn finish_temp` 1; `pub struct StopReport` 1; `must_use` above it 0; `fn a_temp_mount_that_did_not_shut_down_keeps_its_ref` 1; `removed; final commit` in roots.md 1; `final_commit` in roots.md 1. `fn temp_end_line` counts 2, not 1: the test name that the plan gives (`temp_end_line_text_and_json`) also matches. There is one function.
- Docker was not run (the plan gate is clippy and host tests; the PR runs Linux Docker and macOS CI). No mount on the host.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] `store_header_tests.rs`** used `.map(|s| s.stop())` as a `Result<(), String>`. The new return type broke the build. The closure now ends with `s.stop();`. This is the only caller that used the value of `stop`.

**2. [Wording] The kept-ref note** has a cause slot and leaves out the end-time clause of the plan ("the branch ends 24 h after that mount"). That clause is not true until the 34-08 sweep exists. The causes: `the mount did not end cleanly`, `the store has a write log of <n> record(s)`, `the head is not the last commit of the temporary branch`, `the store has no default branch`, and the text of a failed scan, open, read or switch write. **34-08 must add the end-time clause to the note and change the "no end time" sentence in roots.md "At the unmount"** (WINDOWS entry 4).

**3. [Docs beyond the file list]** `crates/slicefs-cli/src/cli.rs` (the `--temp` help, 34-06 handoff 2) and `docs/design/write-log.md` ("The owner of the log": the switch at the stop of a temp mount, why not `del_ref`, why not a detach).

**4. Commits.** One commit for both tasks: both change `mount.rs`, and the owner rule is to commit only on a green gate, which ran once on the final tree. The docs are in the same commit.

**5. Requirements.** TMP-01 is not marked complete: 34-08 lists it too.

## Doc changes

- `docs/user/roots.md`, "At the unmount" (34-06 handoff 1, WINDOWS entry 3 closed): what a clean unmount is (`slicefs unmount`, SIGTERM/SIGINT/SIGHUP, the macOS volume unmount); the last commit, the one root record to the default branch with the temp ref left out, no other ref changes, the lock file goes; the stdout line and the JSON line (quoted); the line also comes before a mount error; the final commit stays until the next GC, and `slicefs pin add <store> <hash>` keeps it; a background daemon prints to its own stdout, and `slicefs unmount` does not print the line (Pitfall 11); a stop that did not end cleanly keeps the ref and prints the note (quoted); a crash keeps it with no note; a kept ref has no end time in this version, with the keep and delete commands.
- `docs/design/write-log.md`: the switch at the stop of a temp mount.
- `cli.rs` `--temp` help.
- A second docs commit (after the review): `roots.md` says the next GC frees the final commit only if no other ref names it (a temp mount with no write ends at H, which `main` still names), and `write-log.md` names the three new stop tests. No code changed and no test reads the docs, so the green gate on the code stands. `commits` and `plan_head_after` above count the code commit only.

## Notes

- **Memory:** the stop reads one scan and one commit object; the registry is cloned once, as the switch at mount start does. No file or map grows with data size.
- **Store format:** no change, no migration.
- The no-write case gives `Removed { commit: H }`: the final commit of `shutdown` makes no new commit when nothing changed.

## Auth gates

None.

## Known Stubs

None.

## Threat Flags

None. T-34-18 (removal on a stop that was not clean) is mitigated and tested by `a_temp_mount_that_did_not_shut_down_keeps_its_ref` and the `shut_down` mutation. T-34-19 (lost hash) is mitigated: the line prints before `mounted?`, and the docs say how to keep stdout. T-34-20 (detached head) is mitigated: the switch names the default branch, and the detach mutation fails `temp_mount_cleans_up`.

## Self-Check: PASSED

The changed files exist, the commit `9c82f38` is an ancestor of HEAD and carries one Opus trailer (checked with `git log -1 --format=%B`), and the acceptance greps give the counts above.
