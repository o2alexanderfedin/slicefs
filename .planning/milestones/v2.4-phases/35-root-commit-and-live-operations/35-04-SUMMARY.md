---
phase: 35-root-commit-and-live-operations
plan: 04
subsystem: cli
tags: [root-commit, ctl-spool, live-operations, commit-timer, snapshot, durability, no-wal]
status: complete

requires:
  - phase: 35-03
    provides: the ctl spool (Op, Reply, handle, serve_once, send, mode), the request thread joined in shutdown()
  - phase: 35-02
    provides: roots::snapshot_tag, expiry::notes, PassReport.notes
  - phase: 35-01
    provides: begin_commit_with, finish_commit_outcome, CommitOutcome { root, commit, new }, the run_commit texts
provides:
  - "commit_timer::commit_now(fs, gate, message) -> Result<Option<CommitOutcome>, MetaError>: the commit of the timer and the unmount, with a message, Ok(None) after the start of a shutdown"
  - "SliceFsFilesystem::commit_cut_begin_with(message), commit_cut_finish_outcome(cut), has_open_writes()"
  - "ctl::Op::Commit { sel, message, snapshot, name }, ctl::Reply::Committed { ref, commit, new, tag }, the complete commit handler"
  - "ctl::read_only_refusal(fs, store): the read-only text for a tag or pin mount (for 35-05..35-07)"
  - "the handler result is (Result<Reply, String>, notes): notes travel with an error reply too"
  - "ctl::send stops when none of <id>.req, <id>.running and <id>.res is there"
  - "roots::check_commit_args, committable, ended_text, print_committed: one set of texts and one printer for offline and online root commit"
affects: [35-05, 35-06, 35-07, 35-08]

estimate:
  tokens: 110000
actuals:
  tokens: 14200
  tasks: 3
  commits: 2
plan_head_before: e1871bbc831ab32a65a184f58af1160e49d7bacf
plan_head_after: 2221493470425fca34e57928825256a6bf8acf3e

tech-stack:
  added: []
  patterns:
    - "A request handler returns (Result<Reply, String>, notes); serve_once puts the notes in the response for both outcomes"
    - "Online root commit fast path: !has_uncommitted_changes() && !has_open_writes() replies the target and writes nothing; every other case runs commit_now"
    - "A client of a spool request checks its files in the order of the server's steps (.req, .running, .res); each step makes the next file before the last one goes"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/commit_timer.rs
    - crates/slicefs-cli/src/filesystem.rs
    - crates/slicefs-cli/src/ctl.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/root_commit_tests.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs
    - docs/user/roots.md

key-decisions:
  - "Online root commit runs the expiry pass on the mount with --snapshot, and else only when a ref has ended (the offline rule of 35-01); not on a tag or pin mount"
  - "The client prints the notes of the reply, then the no-change note, then the output, through one printer (print_committed) for both modes"
  - "A missing owner entry is read as no ref: the text `the mount has no ref; give the ref: slicefs root commit <store> <ref>`"
  - "The send hang fix reuses the server-gone text: the mount that took the request ended, and the request may or may not have run"
  - "requirements-completed: ROOT-06 only. LIVE-01 and LIVE-02 stay open until 35-05..35-07 move the other changing commands"

patterns-established:
  - "Texts that offline and online share live in roots.rs as functions (check_commit_args, committable, ended_text); the server calls them, so the texts cannot drift (Pitfall 7)"

requirements-completed: [ROOT-06]

coverage:
  - id: D1
    description: "Online root commit commits the mounted ref and replies only after the sync; a stop with no shutdown and no flush_wal keeps the commit, with the file and the message"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#online_commit_is_durable_at_the_reply_flush_on_fsync, online_commit_is_durable_at_the_reply_per_op"
        status: pass
    human_judgment: false
  - id: D2
    description: "Under --wal-strategy no-wal the online commit is durable at the reply (SC4); the in-process stop shows the records reached the kernel, not the sync (Pitfall 2)"
    requirement: LIVE-02
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#online_commit_under_no_wal_is_durable"
        status: pass
    human_judgment: false
  - id: D3
    description: "commit_now after shutdown gives Ok(None) and the head does not move (F2, T-35-17)"
    requirement: ROOT-06
    verification:
      - kind: unit
        ref: "crates/slicefs-cli/src/commit_timer.rs#commit_now_after_shutdown_gives_none"
        status: pass
    human_judgment: false
  - id: D4
    description: "No change writes nothing (also with an open write handle that has no write, and with -m: the no-change note); a change that leaves the tree as it was keeps the hash; the writes of an open file after a commit go into the next commit (F3)"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#online_commit_with_no_change_writes_nothing, online_commit_of_a_cancelled_change_keeps_the_hash, online_commit_takes_the_writes_of_an_open_file"
        status: pass
    human_judgment: false
  - id: D5
    description: "Another ref: its target, no write; a tag mount refuses root commit of the tag by its kind and --snapshot with the read-only text, and writes nothing"
    requirement: LIVE-02
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#online_commit_of_another_ref_writes_nothing, online_commit_on_a_tag_mount"
        status: pass
    human_judgment: false
  - id: D6
    description: "--snapshot online tags the reply commit in the same request; the tag stays after the unmount; the notes of the pass travel in the reply (F5, F10)"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#online_snapshot_tags_the_reply_commit, online_commit_returns_the_notes_of_the_pass"
        status: pass
    human_judgment: false
  - id: D7
    description: "The client stops when its request files are gone (35-03 handoff)"
    requirement: LIVE-01
    verification:
      - kind: unit
        ref: "crates/slicefs-cli/src/ctl.rs#send_stops_when_its_request_is_gone"
        status: pass
    human_judgment: false

duration: 38min
completed: 2026-12-01
---

# Phase 35 Plan 04: Online `root commit` Summary

**On a mounted store, `root commit` goes to the mount. The mount commits its own ref with the commit of the commit timer and the unmount (`commit_timer::commit_now`), and replies only after the sync, also under `no-wal`. With no change it writes nothing. It takes the writes of open files. `--snapshot` makes its tag in the same request. The notes of the expiry pass come back in the reply.**

## Performance

- Duration: about 38 min (16:03 to 16:41 UTC). Most of it was the two workspace gates and the Docker gate.
- Tasks: 3 of 3 (the Task 3 docs are in the Task 1 and Task 2 commits; see the deviations)
- Files: 8 modified

## Accomplishments

- `commit_timer.rs`: the private `commit` takes a message and returns the `CommitOutcome` too. The new `pub fn commit_now(fs, gate, message)` is the shutdown-checked commit (`Ok(None)` before and after the gate). `timed_commit` and `commit_unless_shut_down` keep their signatures and pass `None`.
- `filesystem.rs`:
  - `commit_cut_begin_with(message)` holds the old body. `commit_cut_begin()` calls it with `None`.
  - `commit_cut_finish_outcome(cut)` holds the old body. `commit_cut_finish` maps its result to `.root`.
  - `has_open_writes()`: true for a cell that is not retired and not clean (`is_clean`). It locks one cell at a time.
- `ctl.rs`:
  - `Op::Commit { sel, message, snapshot, name }` and `Reply::Committed { ref, commit, new, tag }`.
  - `handle` gets the store path. It returns `(Result<Reply, String>, notes)`, so an error reply keeps the notes of the pass.
  - The commit handler does its steps in this order: the arguments again, the ref (or the mounted ref), the kind, the read-only refusal of `--snapshot`, the expiry pass, the commit or the fast path, and the tag.
  - `read_only_refusal` and the `ENDING` text.
  - `send` stops when none of the request files is there.
- `roots.rs`:
  - The shared texts `check_commit_args`, `committable` and `ended_text`, and the one printer `print_committed`.
  - `run_commit` sends `Op::Commit` on a mounted store. The interim refusal of `root commit` is gone, so 7 `not_online_yet(` call sites stay.
- `cli.rs`: the help of `root commit`.

## Task Commits

1. Task 1 (tracer), with the `send` fix and its docs: `0d39c18`, feat(35-04): root commit on a mounted store commits the mounted ref and replies after the sync
2. Task 2, with the Task 3 docs: `2221493`, feat(35-04): the rules of online root commit: no change writes nothing, open files, tag mounts, --snapshot and the notes of the pass

## TDD

- Task 1 RED (`target/35-04-t1-red.log`): the 3 `online_` tests failed with exit code 1 and `<store> is mounted, and root commit does not run on a mounted store yet; unmount the store first`. `--lib commit_timer` did not compile: E0425 `cannot find function commit_now`. GREEN: 3 passed (`online_`), then 5 passed (`--lib commit_timer`) and 7 passed (`--lib ctl::`).
- Task 2 RED (`target/35-04-t2-red.log`): 5 of 10 `online_` tests failed.
  - `online_snapshot_tags_the_reply_commit` and `online_commit_on_a_tag_mount` failed on the Task 1 interim text for `root commit --snapshot`.
  - `online_commit_returns_the_notes_of_the_pass` failed because stderr had no note.
  - `online_commit_with_no_change_writes_nothing` failed because the segments changed (Task 1 always committed).
  - `online_commit_of_a_cancelled_change_keeps_the_hash` (the plan form: create and unlink) got a new hash (see the deviations).
  - Two tests passed before the change, as expected: `online_commit_takes_the_writes_of_an_open_file`, because Task 1 always committed, and `online_commit_of_another_ref_writes_nothing`. Mutation 4 covers the first one.
  - GREEN: `root_commit_tests` 23 passed, `ctl_spool_tests` 10 passed, `--lib ctl::` 7 passed.
- Tracer gate: the Task 1 `<verify>` ran again inside the workspace gate before the Task 1 commit, and it passed.

## Mutation checks (each restored, `cmp` OK)

| # | Mutation | Named test | Result |
|---|---|---|---|
| 1 | The handler replies the owner's target with no commit (`if false && id == owner ..`) | online_commit_is_durable_at_the_reply_flush_on_fsync | FAILED at the `file_in(.., "live.txt")` assert: `None` (the file is not in the replied commit) |
| 2 | `send` without the gone check | ctl::tests::send_stops_when_its_request_is_gone | FAILED: `send stopped: Timeout` (the client waits for ever) |
| 3 | `commit_now` with no shutdown check | commit_timer::tests::commit_now_after_shutdown_gives_none | FAILED: `Ok(Some(..))`, a commit after the final commit |
| 4 | Fast path on `!has_uncommitted_changes()` alone | online_commit_takes_the_writes_of_an_open_file | FAILED: `a new commit` (h2 == h1) |
| 5 | The server prints the notes itself (`eprintln!`), not in the reply | online_commit_returns_the_notes_of_the_pass | FAILED: the client stderr has no note |
| 6 | No read-only check before the snapshot | online_commit_on_a_tag_mount | FAILED: another text (`registry change refused: this store has no write log`) |

## Gate results

- Before the Task 1 commit: `scripts/safety/clippy.sh` EXIT=0 (CLIPPY result=ok, UNSAFE result=ok). `cargo test --workspace` EXIT=0: 106 `test result: ok`, 0 FAILED. Logs: `target/35-04-t1-{clippy,workspace}.log`.
- Plan gate on the final tree (the Task 2 tree). All four parts ended before the `2221493` commit. Logs: `target/35-04-gate-{clippy,workspace,docker,smoke}.log`.
  - Clippy: EXIT=0 (CLIPPY result=ok, UNSAFE result=ok).
  - Workspace: EXIT=0, 106 `test result: ok`, 0 FAILED.
  - Docker `run.sh test`: EXIT=0, 107 ok, 0 FAILED.
  - Docker `run.sh roots-smoke`: EXIT=0, 16 checks `ok`, no failure.

## Deviations from Plan

1. **[Rule 1 - test] The plan's cancelled change is not a cancelled change.** `online_commit_of_a_cancelled_change_keeps_the_hash` in the plan form (create and unlink `tmp.txt`) got a new hash: `unlink_logged` calls `touch_dir(parent)`, so the times of the root folder change and the tree is not equal. Research F3 Evidence 1 assumed it. The test now has two steps:
   - `modify_inode(ino, |_| ())` moves the change counter and leaves the tree equal. The reply is the old hash, `root log` has no new line, and the segments change (one root record).
   - Create and unlink give a new hash.
   `roots.md` says this. The plan's doc text "a change that cancels itself (a file made and removed) gives the same hash" would be false, so it is not used.
2. **[Rule 2 - correctness] Notes travel with an error reply.** `serve_once` dropped the notes of an error (`Vec::new()`). An error after the pass (the ended-ref text, a failed pass, the ending text, a failed tag) would lose the note of a durable removal. The handler now returns `(Result<Reply, String>, notes)`. The `ctl.rs` unit test `requests_are_answered_in_id_order` was changed to the new shape.
3. **[Rule 3] The handler gets the store path** from `start_server`, for `run_pass` and the texts.
4. **[Owner rule: docs in the same commits] Task 3 has no commit of its own** (35-03 precedent). The Task 1 commit has the docs that Task 1 makes true: the `root commit` mounted-store text, the list of commands, the gone request and the `Commit` help. It also has an interim text for `--snapshot` online, which Task 2 removed. The Task 2 commit has the rest.
5. **The Task 1 handler has the kind check** (`roots::committable`). Without it, an intermediate commit would reply the tag's target for `root commit` on a tag mount. In Task 1, `--snapshot` online gave `not_online_yet(store, "root commit --snapshot")`. Task 2 replaced that.
6. **The `Commit` help** also changed "Without REF: the default branch" to "(on a mounted store: the mounted ref)", because the old sentence is false online.
7. **`ctl_spool_tests.rs` (not in `files_modified`)**: `every_changing_command_on_a_mounted_store_gives_the_interim_text` has 7 cases now. `root commit` runs on a mounted store.
8. **The `send` fix (35-03 handoff, orchestrator)**: it reuses the server-gone text. That text is true here: the mount that took the request ended, and the request may or may not have run.
9. **[Owner rule] The gate ran before each code commit**, not only once at the end.

## Doc changes

- `docs/user/roots.md`:
  - The `root commit` intro: "(on a mounted store: the mounted ref)". The paragraph with the interim text is replaced.
  - New `### On a mounted store` under `root commit`:
    - the seven steps of the mount;
    - the commit of the mounted ref (the same commit as the timer and the unmount; the reply after the sync under each `--wal-strategy`, also `no-wal`);
    - no change writes nothing (the definition of a change);
    - open files: streamed bytes are in the commit, and RAM-only bytes are not (F16);
    - a change that leaves the tree as it was (one root record), and a file that you make and then remove (a new commit);
    - the timer race with `-m`;
    - another ref;
    - tag and pin mounts, with the read-only text;
    - the ending text and the no-ref text;
    - the wait bound (three commits for the commit; one running commit and one sync for each ref change; never the rest of a GC).
  - "When the mount ends first": the client also stops when none of its request files is there.
  - "The commands that run on a mounted store": `root commit` joins `root list` and `pin list` and leaves the interim list. The section also has the read-only text, with the sentence that a tag or pin mount changes no ref.
  - "When the pass runs": the mount runs the pass of `root commit` with the same rule, and the command prints the notes.
- `cli.rs`: the help of `Commit`. The last sentence is replaced with the plan's text, and "Without REF" says what happens on a mounted store. `must not be mounted` now occurs 7 times.
- No "-ing" verb forms in the new text. The words that end in "ing" are the nouns "nothing" and "anything", the quoted code text `the mount is ending`, and the file name `<id>.running`. Every quoted text equals the code.

## Known Stubs

None.

## Threat Flags

None beyond the plan's register. T-35-14..T-35-19 each have their mitigation and a test (T-35-19: the server calls `check_commit_args` again, and the store refuses too). These paths have no test, and the claims rest on the code only:
- the syncs under `per-op` and `no-wal`. An in-process stop with no shutdown keeps every record that reached the kernel, so those two tests pass also with a missing sync (research Pitfall 2). Only the `flush-on-fsync` test shows a sync at the reply. No test covers a loss of the page cache: the `sync_all` calls in `finish_inner`, `per_op.rs` and `buffered.rs` cover it, and Phase 36 (OPS-02) adds the `kill -9` rounds;
- the ending text when a shutdown starts during a request (`commit_now` gives `Ok(None)`; the unit test covers `commit_now` itself);
- the no-ref text (a mount with owner NIL);
- the ended-ref text online (the pass removed the selected ref) and the notes of a failed pass;
- `--snapshot` online during a GC (`put_ref` protocol C gives `GcRunning`). 35-08 parks a GC.

## Fast path and a commit in its finish

The no-change fast path reads `has_uncommitted_changes()` and then the registry, with no `commit_lock`. That is safe: `finish_inner` stores `committed_changes` (`store.rs:1548`) after `install_root` and after it sets `r.head` and `r.registry`. A reader that sees the new count locks `refs` after the writer unlocked it, so it sees the new head. While a timer or GC-start commit is still in its finish, the count is the old one. The request then takes `commit_now` and waits for `commit_lock`, so it never replies an old head for a change that is not synced.

## Handoff to the next plans

- 35-05..35-07: add one `Op` kind each in `ctl::handle`. The handler returns `(Result<Reply, String>, notes)`. Put the notes of the pass in `notes` before any `?`. Use `ctl::read_only_refusal(fs, store)` for every change on a tag or pin mount (`fs.is_read_only()`). The texts of a command that runs in both modes should be functions in `roots.rs`, so the server and the offline path share them (see `check_commit_args`, `committable`, `ended_text`).
- `not_online_yet(` has 7 call sites: roots.rs create, set, unset, clone and delete, and pins.rs add and rm. The `ctl_spool_tests` interim test has 7 cases.
- `roots.md` "The commands that run on a mounted store" has the read-only text and the sentence "in this release, `root commit --snapshot`". Each plan adds its own commands there.
- `send` stops when its request files are gone, so a client no longer waits for ever after an unmount and a new mount inside one poll.
- The doc of `expiry::run_pass` (the `meta` parameter) still names only an offline command, offline `gc` and the mount start. The request server of a writable mount calls it now too. The module doc is correct. Fix the comment in the next plan that edits `expiry.rs`.
- Observation (not fixed): `has_open_writes` is true while an overlay has extents. Such extents stay after a commit (they are logged again, not hashed). So `root commit` on a mount with an open, changed old file writes a root record each time, with the same hash.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/src/commit_timer.rs (`pub fn commit_now` 1), crates/slicefs-cli/src/filesystem.rs (`fn commit_cut_begin_with` 1, `fn has_open_writes` 1), crates/slicefs-cli/src/ctl.rs (`Op::Commit` 2, `a read-only mount changes no ref` 1), crates/slicefs-cli/tests/root_commit_tests.rs (`fn online_commit_under_no_wal_is_durable` 1, `fn online_commit_takes_the_writes_of_an_open_file` 1, `fn online_commit_returns_the_notes_of_the_pass` 1)
- `not_online_yet(` in roots.rs + pins.rs: 7. `roots.md`: `a read-only mount changes no ref` 2, `the mount is ending` 1. `must not be mounted` in cli.rs: 7.
- FOUND commits: 0d39c18, 2221493 (ancestors of HEAD). `git rev-list --count e1871bb..HEAD` = 2.
- Commit trailers: both commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, and no commit names another model.
