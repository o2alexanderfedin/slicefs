---
status: awaiting_human_verify
trigger: "GitHub issue #686: after a power loss during `slicefs rehash --to H SRC DST`, the same command again does not always finish the copy (power-loss points 105-113 of 115)"
created: 2026-12-16T00:00:00Z
updated: 2026-12-16T00:00:00Z
audit_acknowledged:
  milestone: v2.7
  at: 2026-12-17
  status: awaiting_human_verify
---

## Current Focus

bug_class: Bohrbug (deterministic; each point repeats with PL_ONLY=N, and each in-process crash test fails every run)
hypothesis: confirmed, three causes (see Resolution.root_cause); the first fix for class 3 (end the lease on a rerun) was not enough, see Evidence of point 113
next_action: owner checks the PR; the power-loss result is in the PR body
reasoning_checkpoint:
  hypothesis: "(1) the open of the rerun takes over the dead lease of the branch of the copy and finish_tag publishes the dead run's sys/rehash-done (other mark), so the rerun's own write_done gets NameTaken; (2) rehash-tmp is removed after the done tag and the Dst::Done path does no cleanup; (3) the branch of the copy is closed after the done tag, so a crash there leaves the lease of the dead run in a done copy, and an open with no lock-file proof waits expire"
  confirming_evidence:
    - "red on develop: crash at the swap of the done tag, rerun error 'the name is taken, or was used before'; after it the copy IS done and a second rerun says 'done already'"
    - "red on develop: crash at Step::Done leaves rehash-tmp after 'done already'"
    - "red on develop: the lease of the dead run stays after the rerun; a mount of a copied directory waited the full expire (60 s virtual)"
    - "red on the first fix: power-loss point 113 (dev 86 -> 88 across the remount) and in process rehash_crash_after_the_done_tag_leaves_no_lease (a rerun into a copied directory keeps the lease)"
  falsification_test: "a done copy with a lease of the run after any crash point, or a rerun that fails after a crash at any point"
  fix_rationale: "never written: remove rehash-tmp and close the branch of the copy before the done tag, and make the tag through a writer with no branch, so a done copy has no lease of the run and no rehash-tmp; the tolerance of the same done tag and tidy_done stay for copies that an older build left"
  blind_spots: "a dead lease of a branch made by copy_refs (open_branch_from has no lease proof) is not ended; a LazyFS remount with another device number at an unfinished point makes the rerun wait expire (hypothesis for points 104 and 105, not observed)"
  candidate_causes:
    - "code: finish_tag on takeover vs create-once write_done (engine + rehash)"
    - "code: order of the done tag, the cleanup and the close (rehash)"
    - "environment: lease proof is the device and inode of the journal lock file, lost by cp -a, a move, or a remount with another device number (liveness)"
  and_gate: "class 3 yes: it needs the dead lease (code) AND an open with no proof (environment); on the same path and device the open proves death at once. Classes 1 and 2: no, one cause each"

## Symptoms

expected: after a crash at any step, the same `slicefs rehash` command finishes the copy; the done copy has no rehash-tmp and mounts with the source files
actual: |
  points 105-107: every rerun fails "chunk store I/O: the name is taken, or was used before" after "rehash: refs: 1 more refs copied"
  points 108-111: the rerun says "is done already" and leaves DST/rehash-tmp
  points 112-113: the copy is done and scrub is clean, but a mount of main fails; `root list` shows main with a writer, flag mounted
errors: "slicefs rehash error: chunk store I/O: the name is taken, or was used before"
reproduction: PL_ONLY=<point> scripts/power-loss/run.sh (branch fix/stale-handrun-scripts)
started: since the copy model of rehash (Phase 41) / the power-loss port of #664

## Eliminated

## Evidence

- timestamp: 2026-12-16
  checked: crates/slicefs/src/rehash.rs copy_and_switch, header::write_done
  found: after copy_refs come changed_refs, then write_done (tag sys/rehash-done through the branch writer), remove_tmp, hook(Done), close
  implication: the rerun output "refs: 1 more refs copied" then NameTaken puts the error in write_done, not in copy_refs

- timestamp: 2026-12-16
  checked: storage-engine writer.rs make_tag, take_branch, finish_tag
  found: make_tag first swaps the branch lease with committing=(sys/rehash-done, commit), then create_tag; take_branch (open of a branch with a dead lease) calls finish_tag, which creates the tag of the dead writer
  implication: class 1 = the rerun's open_copy_target finishes the dead run's done tag (other mark); the rerun's own write_done then hits NameTaken

- timestamp: 2026-12-16
  checked: rehash.rs Dst::Done branch of rehash_report_with
  found: it only deletes the temp holder and returns; remove_tmp runs only in the normal path, after write_done
  implication: class 2 = a crash between the done tag and remove_tmp leaves rehash-tmp for good (no writable open happens in the check)

- timestamp: 2026-12-16
  checked: chunk-store engine.rs Drop for ChunkStore; liveness.rs Alive::of; store.rs Tuning::default
  found: a clean drop closes the writer (the HookStop tests never leave a lease); a SIGKILL does. The lease proof is boot id + dev/inode of the journal lock file; expire default is 15 min
  implication: class 3 = the done copy keeps the dead rehash lease on main; a mount of a copied directory (new inode, no proof) waits up to 15 min, so the script's mount fails. Nothing ends that lease, the Done path does not touch it

- timestamp: 2026-12-16
  checked: in-process crash backend (rehash_tests.rs mod rehash_crash), crash at the swap of Space::Name key sys%2frehash-done
  found: rerun fails "the name is taken, or was used before"; the copy is done after it, and a second rerun prints "is done already"
  implication: class 1 confirmed; the issue's "can never finish" is too strong: a second rerun reports done, but the promised first rerun fails

- timestamp: 2026-12-16
  checked: crash fired at the start of Step::Done (hook moved to right after write_done), with and without stop_after
  found: with stop: rehash-tmp stays after "done already"; without stop (close fails): the lease of the dead run stays on the branch of the copy after the rerun; a mount of a copied directory waits the full expire; tags-only source keeps its holder (BranchBusy)
  implication: classes 2 and 3 confirmed; the old HookStop tests missed class 3 because a clean drop closes the writer

- timestamp: 2026-12-16
  checked: fix applied; cargo test rehash_tests (64 tests), cargo test -p slicefs-cli rehash (85 binaries), clippy 1.100.0 -D warnings on slicefs + slicefs-cli, time/storage inventory gates, fault ledger --strict
  found: all green after a_rehash_copy_is_refused_until_sys_rehash_done was adjusted (its stop at Done now leaves rehash-tmp, which the rerun removes)
  implication: no regression in the rehash suite; local nightly clippy flags an unrelated irrefutable let in multi_handle_posix.rs, the CI pin does not

- timestamp: 2026-12-16
  checked: power-loss points 105 and 104 in Docker while two other containers (one a FUSE test) ran on the same OrbStack VM
  found: both reruns stopped after "rehash: checks passed" (killed by timeout 120); no device probe ran in those two runs. Later runs of 104, 105, 108 and 112 passed, with the journal lock at the same dev/inode before and after the LazyFS remount (probe added in the scratch copy of the script only)
  implication: hypothesis, not observed for these two runs: the open of the copy had no lease proof and waited expire

- timestamp: 2026-12-16
  checked: full power-loss loop with the first fix (end the dead lease in the Done path)
  found: 114 of 115 pass; point 113 fails "files of the copy after the rerun differ"; its probe shows dev 86 before and 88 after the remount (inode the same)
  implication: observed: the lease proof (boot id + dev + inode of the journal lock file) can change across a LazyFS remount; inferred: another mount on the VM took the old device minor. With no proof, end_dead_branches keeps the lease, and the mount of a copy of the directory waits expire. Ending the lease on a rerun is not enough

- timestamp: 2026-12-16
  checked: new test rehash_crash_after_the_done_tag_leaves_no_lease (crash at Step::Done, copy the directory, rerun into the copy, mount the copy on a ManualClock) on the first-fix code
  found: red: the lease stays in the moved copy after the rerun
  implication: point 113 reproduced in process; fix direction "never written": close the branch of the copy before the done tag, and make the tag through a writer with no branch

- timestamp: 2026-12-16
  checked: power-loss after the reorder: single points 108-113 (a loop with 121 points), then the full loop (120 points)
  found: 108-113 pass (the done tag now sits at 112-113, copy unfinished). Full loop: 119 of 120 pass; the fail is point 120 "after the end": the run with no kill got SIGKILL at call 120. The clean reference run made 119 calls, the point-120 run 120; the extra call is "fsync dst/pack" for a new pack shard folder (pack/fc/); in the clean run the first copy pack fell in the same shard folder as the header pack (pack/77/)
  implication: the count of sync calls of one run varies by one with the random pack shard, so "after the end" can fail in the harness; not a rehash failure (every crash point passed)

- timestamp: 2026-12-16
  checked: second full power-loss loop after the reorder
  found: POWERLOSS points=121 ok=121 fail=0 copy_none=34 copy_unfinished=79 copy_done=8 (120 sync calls in the clean run); no device number change in this run
  implication: every crash point of the copy is finished by the same command again

## Resolution

root_cause: "(1) points 105-107: the crash is in the publish of the done tag (step 5), not in copy_refs; the lease of the branch of the copy holds the tag (committing), the open of the rerun ends the dead lease and finish_tag makes the tag, and the rerun's own write_done gets NameTaken; (2) points 108-111: rehash-tmp was removed after the done tag, and the Dst::Done path of a rerun did no cleanup; (3) points 112-113: the branch of the copy was closed after the done tag, so a crash there left the lease of the dead run in a done copy; an open without the lock-file proof (a copied directory, or a remount with another device number) waits expire"
fix: "the run removes rehash-tmp and closes the branch of the copy before the done tag, and makes the tag through a writer with no branch (open::open_copy_front), so a done copy never has a lease of the run; a failed write_done counts as done when sys/rehash-done names the same object (header::done_tag_of_rehash); a rerun into a done copy runs tidy_done (best-effort end of a dead lease with RefMap::end_dead_branches, delete_holder, remove rehash-tmp) for copies that an older build left"
verification:
  target_test: { result: pass, tests: "rehash_tests.rs mod rehash_crash (7 tests: 2 red on develop, 1 red on the first fix, 3 build the states of an older build by hand and went red by hand mutation, 1 guards the crash in the close and passed before the reorder), header::tests::the_done_tag_of_rehash_names_the_done_object, crash_after_each_step_then_rerun" }
  mutation_check: { result: pass, reason_if_skipped: "Stryker does not apply to Rust; done by hand", mutant_killed: "tolerance removed, end_dead_branches removed, remove_tmp in tidy_done removed: each made its test fail; the old order (close after the tag) made rehash_crash_after_the_done_tag_leaves_no_lease fail" }
  no_op_deletion: { result: pass, deletion_justified_by_rca: true, note: "remove_tmp and the close move before the done tag; nothing is deleted" }
  adjacent_tests: { result: pass, suites_run: [rehash_tests, "cargo test -p slicefs-cli rehash", hash_change_tests, engine_layout_tests, store_header_tests, boundary_salt_tests, raw_objects_tests, lease_tests, "slicefs --lib"] }
  revert_and_reconfirm: { result: pass, bug_returned_on_revert: true, fixed_on_reapply: true, note: "red-first runs of the same tests on the code before each fix, not git stash" }
  guardrail_verdict: accepted
oracle_type: specified (the module doc of rehash.rs promises that the same command finishes the copy after a crash at any step)
files_changed: [crates/slicefs/src/rehash.rs, crates/slicefs/src/header.rs, crates/slicefs/src/open.rs, crates/slicefs-cli/tests/rehash_tests.rs]
