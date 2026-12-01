---
phase: 35-root-commit-and-live-operations
plan: 02
subsystem: cli
tags: [root-commit, snapshot, tag, expiry, notes, offline]
status: complete

requires:
  - phase: 35-01
    provides: run_commit (offline root commit), Committed JSON line with a tag field, expiry::has_ended_ref
  - phase: 33
    provides: with_offline_store, open_offline, Offline::finish, validate_name, expiry::run_pass
provides:
  - "slicefs root commit <store> [<ref>] [-m MSG] [--snapshot [--name N]] offline: a tag at the printed commit, also with no change"
  - "roots::run_locked (the offline driver after the lock), roots::snapshot_tag (35-04 calls it on the mount)"
  - "expiry::PassReport.notes; run_pass prints nothing; expiry::PassFailed (error plus the report up to the error); expiry::notes"
affects: [35-04, 35-05]

estimate:
  tokens: 70000
actuals:
  tokens: 8989
  tasks: 3
  commits: 2
plan_head_before: 5b567f025a163e9e99dd3dba62fa36893de3f753
plan_head_after: f87a905e65d903426798a013309843aaf77a9854

tech-stack:
  added: []
  patterns:
    - "A command that must hold the store lock before the driver (root commit: the replay) calls run_locked with its lock"
    - "The expiry pass returns its notes, also on failure (PassFailed.report); the caller prints them right after the pass"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/expiry.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/gc.rs
    - crates/slicefs-cli/tests/root_commit_tests.rs
    - docs/user/roots.md
    - docs/design/write-log.md

key-decisions:
  - "The snapshot tag has parent = its target, as a tag of root clone --kind tag; text output is two lines (hash, tag ID); JSON fills the tag field"
  - "--snapshot always runs the expiry pass (it makes a ref, so it goes through run_locked); without --snapshot root commit keeps the 35-01 rule (the pass only for a ref that it can remove)"
  - "run_pass keeps a Result: Err is PassFailed { report, error }, so a failed pass still gives the notes of its durable removals, and the callers in pin_expiry_tests and temp_branch_tests stay unchanged"

patterns-established:
  - "expiry::notes(&pass) gives the notes of an Ok or an Err pass; every caller prints them before it handles the result"

requirements-completed: []  # ROOT-06 stays open: the online commit (35-04) marks it

coverage:
  - id: D1
    description: "--snapshot --name makes a tag at the printed commit (after a replay), with the commit as target and parent; root log of the tag shows the message"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#snapshot_makes_a_tag_at_the_printed_commit"
        status: pass
  - id: D2
    description: "--snapshot with no change tags the target of the ref; a tag with no name"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#snapshot_with_no_change_tags_the_target"
        status: pass
  - id: D3
    description: "--name without --snapshot is exit 2 and writes nothing; a bad name is refused before the replay"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#name_needs_snapshot, a_bad_snapshot_name_is_refused_before_any_write"
        status: pass
      - kind: unit
        ref: "crates/slicefs-cli/src/cli.rs#test_root_commit_parse"
        status: pass
  - id: D4
    description: "JSON: one line whose tag is the ID of the new tag"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#snapshot_json_has_the_tag"
        status: pass
  - id: D5
    description: "The pass returns its notes in order and prints nothing; a clock behind gives one note; the callers print them with the texts of today"
    requirement: ROOT-06
    verification:
      - kind: unit
        ref: "crates/slicefs-cli/src/expiry.rs#notes_are_returned_not_printed, a_clock_behind_gives_one_note"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/pin_expiry_tests.rs (28 tests, unchanged)"
        status: pass

duration: 28min
completed: 2026-12-01
---

# Phase 35 Plan 02: root commit --snapshot and the expiry notes Summary

**`slicefs root commit <store> [<ref>] --snapshot [--name N]` on an unmounted store makes a tag at the commit that it prints, through the one offline driver (`run_locked`, so the expiry pass runs first). The expiry pass now returns its notes in `PassReport.notes` and prints nothing; each caller prints them on stderr with the same texts.**

## Performance

- Duration: about 28 min (14:43 to 15:11 UTC). Most of it was the two workspace gates and the Docker gate.
- Tasks: 3 of 3 (Task 3, the docs, is in the Task 1 commit; see the deviations)
- Files: 8 modified

## Accomplishments

- `cli.rs`: `RootCmd::Commit` has `--snapshot` and `--name N` (`requires = "snapshot"`, `allow_hyphen_values`). The help of `Commit` names `--snapshot`. `test_root_commit_parse` checks `--snapshot`, `--snapshot --name n`, `--name -x`, and that `--name n` alone is `MissingRequiredArgument`.
- `roots.rs`:
  - `with_offline_store` is now the checks, the lock, then `run_locked(store, &lock, decide, act)`. The body is not changed.
  - `snapshot_tag(meta, commit, name, now)` writes one `RefPut` of a tag. The commit is its target and its parent, and it has `name` only when a name is given.
  - `run_commit` checks the name before any open, so a bad name never reaches the replay. With `--snapshot`, it runs `run_locked` after the replay, with the held lock:
    - `decide` gets the ref by its ID again. A ref that the pass removed gives `ref {id} has ended; the expiry pass removed it`.
    - `act` makes the tag at that target.
  - Output with `--snapshot`: line 1 is the hash and line 2 is the tag ID. In JSON, `tag` is the ID.
- `expiry.rs`:
  - `PassReport.notes` holds the five note texts, which did not change. `run_pass` prints nothing.
  - A failed pass returns `PassFailed { report, error }`, whose `Display` is the error text. `expiry::notes(&pass)` gives the notes of either result.
  - The module doc says who prints the notes.
- Callers print the notes on stderr right after the pass, before they handle the result: `run_locked` (also when the second `decide` refuses, or the pass fails), the `root commit` pass of 35-01, `mount::start` (before the sweep) and offline `gc` (inside its closure).

## Task Commits

1. Task 1 (tracer) + Task 3 docs: `0d2f006`, feat(35-02): root commit --snapshot makes a tag at the printed commit
2. Task 2: `f87a905`, feat(35-02): the expiry pass returns its notes, and each caller prints them

## TDD

- Task 1 RED: 5 of 13 failed. `unexpected argument '--snapshot' found` / `'--name' found`; in `name_needs_snapshot` the exit code was 2, but the reason was `unexpected argument 'x'` and stderr did not name `--snapshot`. `--json root commit <store> --snapshot` failed with `no ref matches "--snapshot"`, because the REF positional took it. After the change, clap matches the known flag first. GREEN: 13 passed; `--lib cli` 38 passed.
- Task 2 RED: `cargo test -p slicefs-cli --lib expiry` did not compile: 2 x E0308 (mismatched types). This RED was against the `(report, result)` pair shape, which I then dropped. The final shape is `Result<PassReport, PassFailed>` (see the deviations), and the tests changed to `.unwrap()` on it. No separate RED was recorded for the final shape. GREEN: 2 passed; `pin_expiry_tests` 28 passed, with no change to the file.
- Tracer gate: the Task 1 `<verify>` ran again in the full workspace gate before the Task 1 commit. It passed.

## Mutation checks (each restored, `cmp` OK)

| Mutation | Named test | Result |
|---|---|---|
| The name check moved after the replay | a_bad_snapshot_name_is_refused_before_any_write | FAILED ("the log is still there") |
| The tag at the target from the scan before the replay | snapshot_makes_a_tag_at_the_printed_commit | FAILED at line 399: the tree of the tag target has no `crash.txt` (the assert before the `row["target"]` check) |
| The driver (`run_locked`) prints no note (`.take(0)`) | pin_expiry_tests: a_mutating_command_removes_an_ended_pin_first, a_mutating_command_skips_expiry_while_the_clock_is_behind, a_command_on_a_ref_that_just_expired_sees_it_gone, a_command_removes_an_ended_pin_beside_a_pending_log, a_bad_stored_expires_value_never_stops_the_store | 5 FAILED |

## Gate results

- Before the Task 1 commit: `scripts/safety/clippy.sh` EXIT=0 (CLIPPY result=ok, UNSAFE result=ok). `cargo test --workspace` EXIT=0: 105 `test result: ok`, 0 FAILED. Logs: `target/35-02-t1-*.log`.
- Plan gate on the final tree (the Task 2 tree, uncommitted while it ran): clippy EXIT=0. Workspace EXIT=0: 105 ok, 0 FAILED. Docker `run.sh test` EXIT=0: 106 ok, 0 FAILED. Docker `run.sh roots-smoke` EXIT=0: 16 checks `ok`, no failure. Logs: `target/35-02-gate-{clippy,workspace,docker,smoke}.log`.

## Deviations from Plan

1. **[Rule 2 - correctness] A failed pass keeps its notes.** The plan kept `Result<PassReport, _>` and put the notes in `PassReport`. With that shape, a pass that fails after a removal would drop the note of a durable removal (T-35-05). Before this change, `eprintln!` had already printed it. So `Err` is now `PassFailed { report, error }`, and `expiry::notes` gives the notes of either result. I first tried a `(PassReport, Result)` pair. That broke `run_pass(..).unwrap()` in `pin_expiry_tests.rs` and `temp_branch_tests.rs`, and the plan keeps those files unchanged. With `PassFailed` (Debug + Error), both files compile and pass with no change.
2. **[Owner rule: docs in the same commits] Task 3 has no commit of its own.** The `roots.md` text for `--snapshot`, the `Commit` help, and the `write-log.md` no-write rule went into the Task 1 commit, because the texts were final there. Task 2 changes no user-visible text, so it has no doc change.
3. **[Owner rule] The gate ran before each code commit.** The plan runs the gate once at the end. Clippy and the workspace tests ran before the Task 1 commit. The full four-step gate ran on the Task 2 tree before the Task 2 commit (Docker finished after the commit; no file changed in between).
4. **More doc text than the plan lists.** `--snapshot` makes these texts false, so they changed in the same commit:
   - In `roots.md`: step 2 of `root commit` ("With `--snapshot`, the pass always runs"), a new step 3 for the tag, "When there is no log ... and you do not give `--snapshot`", `tag` in the JSON section, `the name <name> is refused: <rule>` in Errors, and "When the pass runs".
   - `write-log.md`: "no `--snapshot`" in the no-write rule.
   - The doc of `Committed.tag` (it said "none in this release").

## Doc changes

- `docs/user/roots.md`:
  - The heading is now `## slicefs root commit <store> [<ref>] [-m MSG] [--snapshot [--name N]]`.
  - New `### --snapshot`: a tag at the printed commit, also with no change; the target and the parent, as `root clone --kind tag`; the name rules of `root create`; two output lines; `--name` needs `--snapshot` (exit code 2); the expiry pass runs first; the name check comes before the replay.
  - Also changed: the steps, the no-write rule, the JSON `tag`, the errors (`the name <name> is refused: <rule>`), and "When the pass runs".
- `docs/design/write-log.md`: "With no log, no ref that has reached its end time and no `--snapshot` ...".
- `cli.rs`: the help of `Commit` (checked with `slicefs root commit --help`), and `--snapshot` / `--name`.
- No "-ing" verb forms in the new text.

## Known Stubs

None.

## Threat Flags

None. `--name` is checked by `validate_name` before any write (T-35-04, tested). For T-35-05, the notes of a pass that fails after a removal reach stderr through `PassFailed.report`. That path has no test: a failure in the middle of the pass is hard to cause, and the plan does not ask for a test. The claim rests on the code only.

## Handoff to the next plans

- 35-04 (online commit): call `roots::snapshot_tag(fs.meta(), commit, name, now)` on the mount after the commit returns. Return the `PassReport.notes` of the server's pass in the reply, and use `expiry::notes(&pass)` so a failed pass keeps them. Mark ROOT-06 there.
- 35-05 (decide/act over `Ctx`): `run_locked` is the part of the driver after the lock. A context type can wrap it.
- Names can repeat. Neither `root create`, `root clone` nor `--snapshot --name` checks that a name is unused (the same rule as before).

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/src/roots.rs (`fn snapshot_tag` 1, `fn run_locked` 1), crates/slicefs-cli/src/cli.rs (`requires = "snapshot"` 1), crates/slicefs-cli/src/expiry.rs (`pub notes: Vec<String>` 1, uncommented `eprintln!` 0), crates/slicefs-cli/tests/root_commit_tests.rs (`fn snapshot_makes_a_tag_at_the_printed_commit` 1), docs/user/roots.md (`--snapshot [--name N]` 1)
- FOUND commits: 0d2f006, f87a905 (ancestors of HEAD); `git rev-list --count 5b567f0..HEAD` = 2
