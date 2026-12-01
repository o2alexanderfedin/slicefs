---
phase: 35-root-commit-and-live-operations
plan: 01
subsystem: cli
tags: [root-commit, commit-message, write-log-recovery, expiry, offline]
status: complete

requires:
  - phase: 34
    provides: recover_pending_log (replay of a crash log onto its owner), RecoverOpts
  - phase: 33
    provides: with_offline_store, open_offline, Offline::finish, selectors, expiry::run_pass
provides:
  - "DictMetadataStore::begin_commit_with(message), finish_commit_outcome -> CommitOutcome { root, commit, new }"
  - "recover_pending_log returns Option<Recovered { line, outcome }> and prints nothing; RecoverOpts.message"
  - "slicefs root commit <store> [<ref>] [-m MSG] on a store that no mount holds (run_commit)"
  - "expiry::has_ended_ref (moved from gc.rs ended_ref_exists)"
  - "cli::DEFAULT_COMPRESSION"
affects: [35-02, 35-03, 35-04]

actuals:
  tokens: 13900
  tasks: 3
  commits: 3
plan_head_before: ff3ac7e5482f28fdfc68e30667f3c01fffc1c8cc
plan_head_after: 9903224f25b26139e7041fea46a10892bef137f3

tech-stack:
  added: []
  patterns:
    - "A commit carries its message in PreparedCommit and returns its own CommitOutcome; never read head_commit() after a commit to get 'my' hash"
    - "The caller of recover_pending_log picks the stream of the Replayed line (mount: stdout; root commit: stderr)"

key-files:
  created:
    - crates/slicefs-cli/tests/root_commit_tests.rs
  modified:
    - crates/metadata/src/store.rs
    - crates/metadata/tests/commit_tests.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/mount_target.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/expiry.rs
    - crates/slicefs-cli/src/gc.rs
    - docs/user/roots.md
    - docs/design/write-log.md

key-decisions:
  - "begin_commit_with refuses a message over MAX_MESSAGE with MetaError::Corrupted(\"commit refused: ...\") before commit_lock (no new MetaError variant); run_commit refuses it earlier, before any open"
  - "Offline root commit runs the expiry pass only when expiry::has_ended_ref is true, so a commit with nothing to do opens nothing"
  - "Offline recovery uses mount defaults: PerOp write log, NODE_CACHE_BYTES, zstd level of DEFAULT_COMPRESSION, DirtyConfig::default(), recorded hash"
  - "root commit JSON is one line {ref, commit, new, tag} with no schema field (as root create)"

patterns-established:
  - "CommitOutcome.new decides the no-change note and the JSON new field, only when the log owner is the selected ref"

requirements-completed: []  # ROOT-06 stays open: --snapshot (35-02) and the online commit (35-04) are not done yet

coverage:
  - id: D1
    description: "A commit carries its message and gives its caller its own commit key; an equal tree gives the head and no new commit; a message over MAX_MESSAGE is refused, not a panic"
    requirement: ROOT-06
    verification:
      - kind: unit
        ref: "crates/metadata/tests/commit_tests.rs#a_commit_with_a_message_stores_it, an_unchanged_tree_gives_the_head_and_no_new_commit, a_message_over_the_limit_is_refused"
        status: pass
  - id: D2
    description: "Offline root commit replays a crash log of the ref and commits it with -m; the printed hash holds the writes (SC2)"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#offline_commit_replays_the_log_of_the_ref_then_commits"
        status: pass
  - id: D3
    description: "No log and no ended ref: prints the target, writes nothing, also with -m (note) (SC1)"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs#offline_commit_with_nothing_to_do_writes_nothing"
        status: pass
  - id: D4
    description: "Default branch, no-default refusal, tag/pin refusal, limit before any write, empty message, a log of another ref, JSON one line after a replay, expiry pass only for an ended ref"
    requirement: ROOT-06
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/root_commit_tests.rs (6 tests: commit_without_a_ref_takes_the_default_branch, commit_refuses_a_tag_and_a_pin, a_message_over_the_limit_is_refused_before_any_write, offline_commit_of_another_ref_replays_its_owner_first, commit_json_stays_one_line_after_a_replay, commit_runs_the_expiry_pass_only_for_an_ended_ref)"
        status: pass

duration: 38min
completed: 2026-12-01
---

# Phase 35 Plan 01: Offline root commit Summary

**`slicefs root commit <store> [<ref>] [-m MSG]` on an unmounted store: it replays a crash log onto its owner through `recover_pending_log`, commits it with the message (carried in `PreparedCommit`, with a `CommitOutcome` for the caller), and prints the 66-digit hash. With nothing to do, it opens nothing.**

## Performance

- Duration: about 38 min (13:56 to 14:34 UTC). Most of it was the two full-workspace gates and the Docker gate.
- Tasks: 3 of 3
- Files: 11 (1 created, 10 modified)

## Accomplishments

- `store.rs`: `PreparedCommit.message`, `begin_commit_with` (limit check before `commit_lock`; an empty message is none), `CommitOutcome { root, commit, new }`, `finish_commit_outcome`. `begin_commit()` = `begin_commit_with(None)`. `finish_commit` keeps its signature.
- `mount_target.rs`: `RecoverOpts.message`. `recover_pending_log` commits with `begin_commit_with` and `finish_commit_outcome`, prints nothing, and returns `Option<Recovered { line, outcome }>`. `mount::start` prints the line on stdout as before (research F15). `owner_words` is now `pub(crate)`.
- `cli.rs`: `RootCmd::Commit { store, target: Option<REF>, message: -m/--message }`, `DEFAULT_COMPRESSION`, `test_root_commit_parse`.
- `roots.rs`: `run_commit` in the order of research Pattern 2. Every refusal comes before any write. `lock_for_change` is shared with `with_offline_store` (the text is not changed). The module doc lists the commands that exist.
- `expiry::has_ended_ref` replaces `gc.rs`'s private `ended_ref_exists` (same rule). `gc` calls it.
- Docs: `roots.md` has a new `root commit` section (output, JSON, notes, errors, durability, mounted store), plus "After a crash" and "When the pass runs". `write-log.md` has "The recovery by `root commit`" and the stream of the `Replayed` line.

## Task Commits

1. Task 1 (tracer): `9949459`, feat(35-01): root commit replays a crash log and commits it with its message
2. Task 2: `4f59bca`, feat(35-01): root commit rules - no change writes nothing, kinds, default branch
3. Task 3: `9903224`, docs(35-01): the recovery by root commit in the write-log design

## TDD

- Task 1 RED, metadata: `cargo test -p metadata --test commit_tests --no-run` did not compile. It gave 6 x E0599 "no method named `begin_commit_with`" and 5 x E0599 "no method named `finish_commit_outcome`". GREEN: 16 passed.
- Task 1 RED, CLI: not run as a separate step. The test and the parse test were written before the code, but I built them only after `RootCmd::Commit` existed. The first run then failed for a reason in the test: stderr also has the chunk-store sync lines (see the deviations). GREEN: 1 passed; `--lib cli` 38 passed.
- Task 2 RED: 7 of 8 failed. `give the ref` (the default branch did not exist yet), the tag was committed (no kind check), and the no-change note was missing. Without the CLI limit check, the limit case failed on "a refused command writes nothing": the recovery made a new segment file `segment-000003.seg` (16 bytes) before the store refused the message. GREEN: 8 passed.
- Tracer gate: the Task 1 `<verify>` ran again inside the full workspace gate before Task 2. It passed.

## Mutation checks (each restored, `cmp` OK)

| Mutation | Named test | Result |
|---|---|---|
| `if true \|\| expiry::has_ended_ref(..)` (open and finish with nothing to do) | offline_commit_with_nothing_to_do_writes_nothing | FAILED |
| CLI length check `&& false` | a_message_over_the_limit_is_refused_before_any_write | FAILED. The store still refuses, but only after the recovery opened a new segment, so the listing assert fails. |
| `RefKind::Branch \| RefKind::Temp \| RefKind::Tag` | commit_refuses_a_tag_and_a_pin | FAILED |
| `message,` for every log owner (Task 1 step 6) | offline_commit_of_another_ref_replays_its_owner_first | FAILED |
| store `begin_commit_with` limit check `&& false` | metadata a_message_over_the_limit_is_refused | FAILED ("a message over the limit is refused") |

## Gate results

- Before the Task 1 commit: `scripts/safety/clippy.sh` EXIT=0 (CLIPPY result=ok, UNSAFE result=ok). `cargo test --workspace` EXIT=0: 105 `test result: ok`, 0 FAILED.
- Before the Task 2 commit: clippy EXIT=0. Workspace EXIT=0: 105 ok, 0 FAILED.
- Task 3 changes markdown only, so the Task 2 gate covers its Rust tree.
- Docker on the final tree (`9903224`): `run.sh test` EXIT=0 (106 ok, 0 FAILED, including the vendored fuser lib). `run.sh roots-smoke` EXIT=0 (all checks ok).
- Logs: `target/35-01-t1-*.log`, `target/35-01-t2-*.log`, `target/35-01-gate-docker.log`, `target/35-01-gate-smoke.log`.

## Deviations from Plan

1. **[Owner rule] The gate runs before each commit.** The plan says to commit after the quick tests. The owner rule says to commit only after the workspace tests and clippy pass. I ran clippy and `cargo test --workspace` before each code commit, and Docker once on the final tree.
2. **[Owner rule: docs in the same commits] Task 3 is split.** The `roots.md` section, "After a crash", "When the pass runs" and the `roots.rs` module doc went into the Task 2 commit, because their texts are final there. `write-log.md` is the Task 3 commit. "Two commands need one mount first" in "After a crash" was no longer correct, because `root commit` also replays. It now says "a replay of the log first, by one mount or by `root commit`".
3. **[Rule 1 - test] The replay logs its syncs on stderr.** `open_node_store` sets `chunk_store::retry::LOG_SYNCS`, as it does for a mount. So the stderr of `root commit` with a replay also has `[t=..][pack] sync ...` lines. The tests find the `Replayed` line line by line (`replayed_line`). The behavior is not changed (smallest change); see the handoff.
4. **The return shape.** `recover_pending_log` returns `Option<Recovered>` (`None` for an empty log), not a struct with an `Option` outcome. The meaning is the same, and every field has a reader.
5. **Extra parse cases.** `test_root_commit_parse` also checks `-m msg` with no REF (`target: None`), `-m -x`, and `-r -m ""`.
6. **Store-level limit error.** `MetaError` has no input-error variant, so the error is `Corrupted("commit refused: the message is N bytes; a commit message is at most 65536 bytes")`. This follows the existing `commit refused: ...` refusal in `begin_commit`.

## Doc changes

- `docs/user/roots.md`: new `## slicefs root commit <store> [<ref>] [-m MSG]` with JSON output and errors. It quotes the exact code texts: the limit, the no-default, the kind, the no-change note, the other-log note and "has ended; the expiry pass removed it". Also "When the pass runs" (`root commit` runs the pass only for an ended ref) and "After a crash".
- `docs/design/write-log.md`: step 2 of the mount start (the `Replayed` line is returned, and the mount prints it on stdout), and `### The recovery by root commit`.
- `cli.rs` help of `Commit` and `-m` (checked against `slicefs root commit --help`). `roots.rs` module doc.
- No "-ing" verb forms in the new text ("anything" and "nothing" are nouns).

## Known Stubs

- None. The JSON field `tag` is always `null`. 35-02 (`--snapshot`) fills it.

## Handoff to the next plans

- 35-02 (`--snapshot`): add it to `run_commit` after the target is known. Today the pass branch opens with `open_offline` only when `has_ended_ref` is true. A snapshot needs the open as well (research Pattern 2: `if --snapshot or has_ended_ref`). Then set `Committed.tag`.
- 35-03: the mounted-store refusal text is in `lock_for_change` (one place for every root and pin command and `root commit`).
- 35-04: use `begin_commit_with` / `finish_commit_outcome` for `commit_timer::commit_now`. `CommitOutcome.new` drives the no-change note.
- Observation (not fixed): `root commit` with a replay prints the chunk-store sync log lines on stderr, as a mount does. If that is not wanted for a CLI command, `open_node_store` could take a flag. That would be a separate change.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/root_commit_tests.rs, crates/metadata/src/store.rs (`pub struct CommitOutcome`, `fn begin_commit_with`), crates/slicefs-cli/src/roots.rs (`fn run_commit`)
- FOUND commits: 9949459, 4f59bca, 9903224 (ancestors of HEAD)
- Acceptance greps: begin_commit_with 1, CommitOutcome 1, run_commit 1, `println!("{}", recovery_line` 0, DEFAULT_COMPRESSION 2, has_ended_ref 1, ended_ref_exists 0, "the message is not stored" in roots.rs 1, roots.md heading 1, write-log.md "root commit" >= 1, "in later plans" 0
