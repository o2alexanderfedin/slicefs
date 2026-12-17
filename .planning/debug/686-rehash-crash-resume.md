---
status: verifying
trigger: "GitHub issue #686: after a power loss during `slicefs rehash --to H SRC DST`, the same command again does not always finish the copy (power-loss points 105-113 of 115)"
created: 2026-12-16T00:00:00Z
updated: 2026-12-16T00:00:00Z
---

## Current Focus

bug_class: Bohrbug (deterministic; each point repeats with PL_ONLY=N, and each in-process crash test fails every run)
hypothesis: confirmed, three causes (see Resolution.root_cause)
reasoning_checkpoint:
  hypothesis: "(1) the open of the rerun takes over the dead lease of the branch of the copy and finish_tag publishes the dead run's sys/rehash-done (other mark), so the rerun's own write_done gets NameTaken; (2) the Dst::Done path never removes rehash-tmp; (3) the Dst::Done path never ends the lease that a run killed after the done tag leaves on the branch of the switch"
  confirming_evidence:
    - "red test rehash_crash_in_the_done_tag_is_finished_by_a_rerun: rerun error 'the name is taken, or was used before'; after it the copy IS done and a second rerun says 'done already'"
    - "red tests ..._leaves_no_rehash_tmp_after_a_rerun and crash_after_each_step_then_rerun (Step::Done): rehash-tmp left after 'done already'"
    - "red test ..._in_the_close_leaves_no_lease_after_a_rerun: lease Some(writer) after the rerun; probe: a mount of a copied directory waited the full expire (60 s virtual) with 'waiting up to 60 s for it to renew'"
    - "red test ..._with_tags_only_leaves_no_holder_after_a_rerun: delete_holder gets BranchBusy on the dead lease, holder stays"
  falsification_test: "if the rerun fails for another reason after the done tag is made tolerant, or the lease stays after end_dead_branches, the hypothesis is wrong"
  fix_rationale: "(1) a live sys/rehash-done that names the same object (done\\n, kind K_CHUNK) is the done tag of this copy, so write_done is idempotent for it; (2) remove rehash-tmp in the Done path; (3) end the dead lease of the branch of the switch (host branch, holder_branch) with RefMap::end_dead_branches before delete_holder, as Phase 53 does for the source"
  blind_spots: "a dead lease of a branch made by copy_refs (open_branch_from has no lease proof) is not ended; a moved copy whose run was killed and never rerun still waits expire at its first mount"
  candidate_causes:
    - "code: finish_tag on takeover vs create-once write_done (engine + rehash)"
    - "code: Done path does no cleanup (rehash)"
    - "environment: lease proof is the inode of the journal lock file, lost by cp -a / a move (liveness)"
  and_gate: "class 3 yes: it needs the dead lease (code) AND an open with no proof (environment: a copied directory); on the same path the open proves death at once. Classes 1 and 2: no, one cause each"
next_action: implement the three fixes in crates/slicefs/src/rehash.rs and crates/slicefs/src/header.rs, then run the red tests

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
  found: both reruns stopped after "rehash: checks passed" (killed by timeout 120); a later run of point 104 passed with the journal lock at the same dev/inode before and after the LazyFS remount
  implication: the lease proof is boot id + dev + inode of the journal lock file; a LazyFS remount keeps the boot id, and a FUSE mount elsewhere on the VM can take the old device minor, so the open of the copy has no proof and waits expire (15 min). Point 104 is outside #686 (it passed in the issue run), so this is a flake of the test setup, not of the fix

## Resolution

root_cause: "(1) points 105-107: the crash is in the publish of the done tag (step 5), not in copy_refs; the lease of the branch of the copy holds the tag (committing), the open of the rerun ends the dead lease and finish_tag makes the tag, and the rerun's own write_done gets NameTaken; (2) points 108-111: the Dst::Done path of a rerun did no cleanup, so rehash-tmp stayed; (3) points 112-113: a crash in the close leaves the lease of the dead run on the branch of the done copy, nothing ended it, and an open without the lock-file proof (a copied directory) waits expire"
fix: "write_done that fails counts as done when sys/rehash-done names the same object (header::done_tag_of_rehash); a rerun into a done copy runs tidy_done: RefMap::end_dead_branches on the host branch and holder_branch, then delete_holder, then remove rehash-tmp; the Step::Done hook now comes right after the done tag"
verification: "4 new in-process crash tests (rehash_tests.rs mod rehash_crash) red before, green after; crash_after_each_step_then_rerun red at Done before, green after; full rehash suite and gates green; power-loss points: see the PR"
oracle_type: specified (the module doc of rehash.rs promises that the same command finishes the copy after a crash at any step)
files_changed: [crates/slicefs/src/rehash.rs, crates/slicefs/src/header.rs, crates/slicefs-cli/tests/rehash_tests.rs]
