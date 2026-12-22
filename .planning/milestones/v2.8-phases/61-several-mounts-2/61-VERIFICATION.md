---
phase: 61-several-mounts-2
verified: 2026-12-22T07:31:08Z
status: passed
score: 6/6 must-haves verified (roadmap criteria; the 79 PLAN truths map to them or to named tests)
covered_files: [".github/workflows/ci.yml",".github/workflows/macos-mounts.yml",".planning/phases/61-several-mounts-2/61-01-PLAN.md",".planning/phases/61-several-mounts-2/61-01-SUMMARY.md",".planning/phases/61-several-mounts-2/61-02-PLAN.md",".planning/phases/61-several-mounts-2/61-02-SUMMARY.md",".planning/phases/61-several-mounts-2/61-03-PLAN.md",".planning/phases/61-several-mounts-2/61-03-SUMMARY.md",".planning/phases/61-several-mounts-2/61-04-PLAN.md",".planning/phases/61-several-mounts-2/61-04-SUMMARY.md",".planning/phases/61-several-mounts-2/61-05-PLAN.md",".planning/phases/61-several-mounts-2/61-05-SUMMARY.md",".planning/phases/61-several-mounts-2/61-06-PLAN.md",".planning/phases/61-several-mounts-2/61-06-SUMMARY.md",".planning/phases/61-several-mounts-2/61-07-PLAN.md",".planning/phases/61-several-mounts-2/61-07-SUMMARY.md",".planning/phases/61-several-mounts-2/61-08-PLAN.md",".planning/phases/61-several-mounts-2/61-08-SUMMARY.md",".planning/phases/61-several-mounts-2/61-09-PLAN.md",".planning/phases/61-several-mounts-2/61-09-SUMMARY.md",".planning/phases/61-several-mounts-2/61-10-PLAN.md",".planning/phases/61-several-mounts-2/61-10-SUMMARY.md",".planning/phases/61-several-mounts-2/61-11-PLAN.md",".planning/phases/61-several-mounts-2/61-11-SUMMARY.md",".planning/phases/61-several-mounts-2/61-12-PLAN.md",".planning/phases/61-several-mounts-2/61-12-SUMMARY.md",".planning/phases/61-several-mounts-2/61-13-PLAN.md",".planning/phases/61-several-mounts-2/61-13-SUMMARY.md","crates/slicefs-cli/src/cli.rs","crates/slicefs-cli/src/cmd/mount.rs","crates/slicefs-cli/src/config_file.rs","crates/slicefs-cli/tests/crash_inproc/hosts.rs","crates/slicefs-cli/tests/crash_inproc/main.rs","crates/slicefs-cli/tests/crash_inproc/two_roots.rs","crates/slicefs-cli/tests/ctl_spool_tests.rs","crates/slicefs-cli/tests/follow_tests.rs","crates/slicefs-cli/tests/fuse_mount_tests.rs","crates/slicefs-cli/tests/report_tests.rs","crates/slicefs-cli/tests/s3_front_tests.rs","crates/slicefs-cli/tests/signal_tests.rs","crates/slicefs-cli/tests/store_spec_tests.rs","crates/slicefs/src/app.rs","crates/slicefs/src/collector.rs","crates/slicefs/src/config.rs","crates/slicefs/src/ctl.rs","crates/slicefs/src/fuset_watch.rs","crates/slicefs/src/gc.rs","crates/slicefs/src/mount.rs","crates/slicefs/src/pins.rs","crates/slicefs/src/report.rs","crates/slicefs/src/roots.rs","crates/slicefs/src/signals.rs","crates/slicefs/src/store_host.rs","crates/slicefs/src/unmount.rs","crates/storage-engine/src/conformance/mod.rs","crates/storage-engine/src/conformance/model.rs","crates/storage-engine/src/conformance/sim.rs","crates/storage-engine/tests/each_step.rs","crates/storage-engine/tests/model.rs","crates/storage-engine/tests/siblings.rs","docs/design/limits.md","docs/design/request-handling.md","docs/design/store-format.md","docs/design/unsafe-review.md","docs/user/README.md","docs/user/commands.md","docs/user/config.md","docs/user/limits.md","docs/user/quick-start.md","docs/user/reporting-bugs.facts","docs/user/reporting-bugs.md","docs/user/roots.md","docs/user/troubleshooting.facts","docs/user/troubleshooting.md","scripts/docker-linux-test/gc-cut.sh","scripts/docker-linux-test/multi-mount.sh","scripts/docker-linux-test/run.sh","scripts/docker-linux-test/two-machine.sh","scripts/docs-quick-start.py","scripts/macos-mount-test/multi-mount.sh","scripts/storage-inventory.sh","scripts/time-inventory.sh"]
covered_digest: "v4:sha256:285268ea78c4fc817689148042eb910f25b2e0d3687941cb20d2b861f8d75ca5"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 61: Several mounts: GC cut, crash replay, unmount and root list. Verification report

**Phase goal:** With several roots mounted, GC, crash recovery, unmount and signals work for each root, and `slicefs root list` shows the mounts.
**Verified:** 2026-12-22T07:31:08Z, on `gsd/phase-61-several-mounts-2` at `ebe67ea6` (clean, same as origin)
**Status:** passed
**Re-verification:** No. This is the first verification.

## Method

I started from the six success criteria of ROADMAP.md Phase 61 and did not trust the SUMMARY files. For each criterion I read the code and the test bodies (not only the comment headers of the scripts). I ran named tests on this host. I checked the FSKit job on GitHub. I did not run the long Linux gates again. The launch message reported them, and I read the script bodies that they run. The table below shows the source of each piece of evidence.

Evidence that I made myself on this host (macOS):

- `cargo test -p slicefs --lib` with 6 named tests: `store_host::tests::gc_beside_two_roots_frees_nothing_they_use`, `store_host::tests::a_busy_mount_point_is_named`, `store_host::tests::a_new_branch_is_a_ref_at_once`, `roots::tests::the_mount_column_shows_the_mount_points_of_this_machine`, `report::tests::each_mount_with_a_live_lock_is_listed_with_its_role`, `signals::tests::a_second_signal_exits_while_the_first_stop_still_runs`. Result: 6 passed.
- `cargo test -p slicefs-cli --test crash_inproc -- --exact two_roots_replay_their_own_logs gc_between_the_crash_and_the_remount_of_a`. Result: 2 passed.
- `gh run view 50999397620` (macOS mounts, head SHA `ebe67ea620dc`): the step "Report check (fskit)" is success, and the step "Multi-mount check (fskit)" is success. The run itself is still in progress on its later step "Boost round trip (fskit)". That step is not a Phase 61 check. The two FSKit scripts have no SKIP path and no early `exit 0`. A failure prints `RESULT ...: FAIL` and exits 1. Thus a success of the step means PASS, not SKIP.
- `verify.artifacts` and `verify.key-links` on each of the 13 PLAN files: 22 of 22 artifacts pass, and 19 of 19 key links are verified.
- `docs-check.py summary` of 61-13-SUMMARY.md over `origin/develop..HEAD`: ok. The same check of 61-REVIEW.md over the review-fix range (`04f7631b..HEAD`): ok.
- The debt-marker scan (`grep -E -w 'TBD|FIXME|XXX'` and `grep -E -w 'TODO|HACK|todo!|unimplemented!'`) on the added lines of the 56 changed files found no marker.
- A second `cargo test -p slicefs --lib` run with 10 named tests for the extra PLAN truths (R1, R3, R4, R5, R8): `mount::tests::a_failed_start_renews_nothing`, `mount::tests::replay_keeps_its_lease`, `mount::join_tests::each_mount_has_its_ref_link_while_it_runs`, `mount::join_tests::an_older_mount_in_the_old_place_is_refused`, `store_host::tests::one_collector_per_store_process`, `the_collector_runs_on_when_the_first_root_ends`, `the_collector_stops_with_the_last_writable_root`, `a_bare_start_keeps_its_own_collector`, `unmount::tests::a_mount_point_with_a_space_chooses_only_its_own_server`, `app::tests::the_ctl_folder_of_a_url_store_is_keyed_by_the_store_not_by_the_local_dir`. Result: 10 passed.

Evidence that the launch message reported (not run again by me): `cargo test --workspace` on macOS (3273 passed). `run.sh all`, `pjdfstest`, `verify` (4 workers), `crash-inproc` (18 seeds) and `cli-test`. `two-machine` with `s3-one-store-process` and `gc-cut`. Coverage 95.49 (floor 95.00). After the review fixes: `run.sh multi-mount` and `SLICEFS_WORKERS=4 run.sh verify`. The branch has no PR yet, so GitHub has no `ci.yml` run for `ebe67ea6`. The 61-REVIEW.md fix status records the same Linux runs after the fixes.

## Goal achievement

### Observable truths (roadmap success criteria)

| # | Truth | Status | Evidence |
|---|---|---|---|
| 1 | A GC while roots A and B are mounted and written frees nothing that either root uses. The GC takes one consistent cut of all mounted roots. After it, each file of A and B reads back with the right hash, and `scrub` finds no damage. The guard of Phase 60 is gone (MULTI-03). | VERIFIED | Guard gone: no `roots_here`, `MORE_ROOTS_SKIP`, `root_count`, "interim guard" or "GC guard" in `crates/`, `scripts/` or `docs/` (removed in 254e5df5). `gc.rs:200-205` runs only the readers check, and the engine round is the cut. Engine proof: `storage-engine/tests/model.rs` `nothing_published_is_lost_with_sibling_hits` (it asserts that sibling hits happened), `each_step.rs` sibling modes, and `siblings.rs` cases (a condemn after a sibling hit keeps the pack, and so on). Process level: `store_host::tests::gc_beside_two_roots_frees_nothing_they_use` and `one_collector_per_store_process` (I ran the first: pass). Real mounts: `multi-mount.sh` step 5(a) (gc beside a writer in B, sha256 of every file, scrub). `gc-cut.sh` (R7): gc in another process with another `--local-dir`, beside an uncommitted durable pack of A and an uncommitted sibling hit of B, a read-only mount and a tag mount. Every sha256 matches, `scrub-after-gc-cut` passes, and the control step `gc-frees-dropped-pack` shows that the test can see a loss. It is in the `smoke` and `all` chains, and the S3 emulator runs it through `two-machine.sh`. |
| 2 | After a crash with both roots mounted, the next mount of each root replays its own write log and has its own state. The log of A is never replayed into B. The in-process crash suite and a Linux run cover this (MULTI-04). | VERIFIED | In-process: `crash_inproc/two_roots.rs` `assert_own_logs` asserts one `Replayed` line for each root that names its own branch, no line that names the other branch, no folder of the other root in the tree, and a clean scrub. I ran `two_roots_replay_their_own_logs` and `gc_between_the_crash_and_the_remount_of_a`: 2 passed. Linux `ci.yml:106` runs both by exact name. Linux real crash: `multi-mount.sh` step 6 (lines 391-412). It does `kill -9` of the store process. Then B alone must have `Replayed ... of the branch b2 (` and no `of the branch main (`. A joins and must have the opposite. GC runs between the crash and the remount. The sha256 of each file is checked and scrub runs. |
| 3 | The unmount of one mount point does not affect the others: they keep reading and writing, and the process ends after the last unmount (MULTI-06). | VERIFIED | `unmount.rs` waits only for the one mount lock of that mount point (`the_wait_for_one_mount_of_a_store_process_ends_with_its_lock`, `without_a_store_the_wait_is_for_the_one_mount`, `a_mount_point_with_a_space_finds_only_its_own_daemon`). Linux `multi-mount.sh` step 7 (lines 425-460): `unmount <A>` with no `--store` returns within 15 s, `store-process-lives`, B reads its sha256 and takes a new file (`b-works-after-a`), the last unmount ends client B and then the store process with status 0, and `ctl/` is clean. FSKit round 5 (`scripts/macos-mount-test/multi-mount.sh` lines 222-241, mount points with a space): the same assertions, and the last unmount returns only after process B has exited. This step succeeded at `ebe67ea6`. |
| 4 | A signal to the process (SIGTERM, SIGINT or SIGHUP) unmounts all mounts cleanly, with a final commit for each root (MULTI-06). | VERIFIED | `mount.rs:1944-1963` installs `on_stop`. It calls `store_host::signal_stop` (`store_host.rs:592`), which unmounts and stops each joined session and the own session, and returns the busy mount points. Unit tests: `a_busy_mount_point_is_named` (I ran it: pass), `a_signal_after_the_first_root_ended_stops_the_others`, `a_signal_stop_takes_no_join_and_ends_a_join_in_its_start`, and `signals::tests::a_second_signal_exits_while_the_first_stop_still_runs` (WR-01 fix, I ran it: pass). Linux `multi-mount.sh` step 8: for TERM, INT and HUP with `--commit-interval 0`, both processes end with status 0, and the log has the signal line. No branch keeps a writer. Each root mounted alone again has no `Replayed` line ("no final commit" fails the step), so the final commit of each root is proved. The step also checks the sha256, `signal-after-first-ended`, `signal-busy-named`, `second-signal-exits-at-once` (status 143, and B then replays its log) and `signal-to-joined-client`. FSKit round 6 (SIGTERM, no `Replayed` line, sha256) and round 7: success at `ebe67ea6`. |
| 5 | `slicefs root list` shows which roots are mounted, and at which mount point (MULTI-07). | VERIFIED | `roots.rs:216-218` adds a MOUNT column between FLAGS and PROPS. `mounts_of` gives the JSON `mounts` list. `roots::tests::the_mount_column_shows_the_mount_points_of_this_machine` asserts the column, the JSON `mounts` with access, the escaped control characters, `mounted` as the lease (not the column), and the pin list (I ran it: pass). `a_lease_with_no_local_mount_shows_no_mount_point` covers a lease with no local mount. Linux `multi-mount.sh` lines 227-233 (`root-list-mounts`, `root-list-mounts-json`, schema 2). E4 (#740) `a_new_branch_is_a_ref_at_once` (I ran it: pass) and `new-branch-is-a-ref` make a new branch visible at once. |
| 6 | `slicefs report` lists each mount of the store process (role, root and run facts) and its options, without paths (RPT-02) (MULTI-08). | VERIFIED | `report.rs` `MOUNT_KEYS` adds `role`, with `ref_kind` and `access` as the root facts. `branch` and `local_dir` are checked words (`BranchFrom`, `LocalDirFrom`), not names. An unknown or missing role gives `unknown`. `report::tests::each_mount_with_a_live_lock_is_listed_with_its_role` (I ran it: pass). `report_tests.rs` `report_lists_a_running_mount_without_private_data`, `report_has_no_private_data` and `report_json_has_no_private_data`. Linux `multi-mount.sh` lines 242-243: `mounts: 3`, roles `first joined joined`, a workers line for each mount, and `report-no-path` (no `$R` in the output). FSKit "Report check (fskit)": success at `ebe67ea6`. |

**Score:** 6/6 truths verified (0 present but with no behavior proof).

All six truths depend on behavior (GC safety, crash replay, unmount and signal order). Each one has a named behavioral test that I ran or that a reported gate runs. I read the body of each cited test and script step: `multi-mount.sh` steps 5(a), 6, 7, 8 (also `signal-to-joined-client`) and 9, `gc-cut.sh`, and FSKit rounds 5 to 7. None rests only on the presence of code.

### PLAN truths (79 in 13 plans)

I printed the `must_haves.truths` of all 13 PLAN files. Each one maps to a roadmap criterion above, or to a named test or check that I saw.

| Plans | Truths | Maps to |
|---|---|---|
| 61-01 | GC beside two written roots on Linux, guard gone, guard tests rewritten, docs without the guard, single root as before, FSKit steps | Truth 1; `multi-mount.sh` 5(a) body; grep of the guard names is empty; FSKit steps success at HEAD |
| 61-02 | Model with a shared sibling set, sibling hits above 0, each-step runs, collector cases in `siblings.rs` | Truth 1 (engine tests listed there) |
| 61-03 (R3) | One collector per store process, it lives while a writable root runs and stops with the last, a bare start keeps its own, GC beside writing roots on the manual clock | `one_collector_per_store_process`, `the_collector_runs_on_when_the_first_root_ends`, `the_collector_stops_with_the_last_writable_root`, `a_bare_start_keeps_its_own_collector`, `gc_beside_two_roots_frees_nothing_they_use` (all run: pass). IN-02 is an Info item below |
| 61-04 (R4) | Renewal from the branch open, a failed start renews nothing, two-root crash tests, GC between the crash and the remount, Linux kill -9 | Truth 2; `replay_keeps_its_lease`, `a_failed_start_renews_nothing` (run: pass) |
| 61-05, 61-06 | Unmount of one mount point, signals, busy names, second signal, signal to a joined client | Truths 3 and 4 |
| 61-07 (E4, R1) | First commit at the start, `ctl/mount-<id>.ref` links | `a_new_branch_is_a_ref_at_once`, `each_mount_has_its_ref_link_while_it_runs` (run: pass); `multi-mount.sh` `new-branch-is-a-ref` |
| 61-08 | MOUNT column, JSON `mounts`, `mounted` meaning, pin list | Truth 5 |
| 61-09 | Report entries, roles, no paths, `mounts.scope` | Truth 6 |
| 61-10 (R5) | FUSE-T server by exact argv, unsafe review, FSKit rounds, CI step time | `a_mount_point_with_a_space_chooses_only_its_own_server` (run: pass), `the_procargs2_parser_gives_argv_or_none`; FSKit steps success at HEAD |
| 61-11 (R8) | `ctl/` of a URL store in the run folder, the old place is still checked, D3 refuses another `--local-dir`, no test writes into the user state folder | `the_ctl_folder_of_a_url_store_is_keyed_by_the_store_not_by_the_local_dir`, `an_older_mount_in_the_old_place_is_refused` (run: pass), `the_run_folder_has_a_key_and_a_default`; `two-machine` `s3-one-store-process` (reported) |
| 61-12 (R7) | gc in another process beside the joined roots, files and scrub, then the pack is freed, folder and S3 | Truth 1 (`gc-cut.sh` body read) |
| 61-13 | No stale text, af:plain table, all gates, schemas unchanged, FSKit on the final HEAD, wall times | grep for `unmount failed (busy?)`, `#740`, `more than one root is mounted` and `GC guard` in `docs/` and `crates/*/src` is empty; `docs-check.py summary` ok; no change to the format or schema constants in the diff; FSKit steps success at `ebe67ea6`; gates as reported; wall times in 61-13-SUMMARY.md |

### Owner decisions (61-CONTEXT.md and the memory note of 2026-12-21)

| Decision | Status | Evidence |
|---|---|---|
| E1: the engine round is the cut, and the guard is removed | holds | Truth 1 |
| E2: MOUNT between FLAGS and PROPS, JSON `mounts`, schema 2, `mounted` keeps its meaning | holds | Truth 5; `roots.rs:218`; test asserts `mounted` false with a MOUNT entry |
| E3: `unmount <mp>` ends only that mount, a signal unmounts all with final commits, a second signal exits at once | holds | Truths 3 and 4; `second-signal-exits-at-once` (143) |
| E4 (#740): a mount on a branch with no commit makes its first commit at the start | holds | `a_new_branch_is_a_ref_at_once`; `multi-mount.sh` `new-branch-is-a-ref` |
| R8: `ctl/` of an `s3://` store in a per-user state folder | holds | `app.rs` `the_ctl_folder_of_a_url_store_is_keyed_by_the_store_not_by_the_local_dir`; `config_file.rs` `the_run_folder_has_a_key_and_a_default`; `two-machine` `s3-one-store-process` (reported) |

### Required artifacts

`verify.artifacts` on all 13 PLAN files: 22 of 22 pass (exit 0 for each plan). The main files are `gc.rs`, `store_host.rs`, `mount.rs`, `signals.rs`, `unmount.rs`, `roots.rs`, `report.rs`, `app.rs`, `config_file.rs`, the engine conformance model and tests, `crash_inproc/two_roots.rs`, `gc-cut.sh`, `multi-mount.sh` (Linux and FSKit) and `macos-mounts.yml`. Each one has real content, and the tests and the scripts use them. `run.sh` runs `multi-mount.sh` and `gc-cut.sh` in the `smoke` and `all` chains. `ci.yml` runs the two-root crash tests. `macos-mounts.yml` runs the FSKit multi-mount and report checks.

### Key link verification

`verify.key-links` on all 13 PLAN files: 19 of 19 links are verified (exit 0 for each plan). Links that I checked by hand: `mount.rs` `on_stop` -> `store_host::signal_stop` -> `signals::install`; `gc::gc_with` -> `collector::run_rounds_checked` with only the readers check; `roots` table -> `mounts_here` (ctl mount locks and `.ref` files); `report` -> `mounts_part` (lock IDs and records, no lock body and no `.ref`).

### Data-flow trace (level 4)

| Artifact | Data | Source | Real data | Status |
|---|---|---|---|---|
| `root list` MOUNT / `mounts` | mount points and access | `ctl::live_mounts` (live mount locks and `ctl/mount-<id>.ref`) | yes (Linux run shows `$R/a, $R/ro`) | FLOWING |
| `report` `mount.N.*` | role, ref kind, access, run facts | mount records of live locks | yes (Linux `mounts: 3`, roles) | FLOWING |

### Behavioral spot-checks

| Behavior | Command | Result | Status |
|---|---|---|---|
| GC beside two roots, busy mount named, new branch is a ref, MOUNT column, report roles, second signal | `cargo test -p slicefs --lib -- <6 names>` | 6 passed | PASS |
| Each root replays its own log after a crash, and GC runs between the crash and the remount | `cargo test -p slicefs-cli --test crash_inproc -- --exact two_roots_replay_their_own_logs gc_between_the_crash_and_the_remount_of_a` | 2 passed | PASS |
| FSKit multi-mount and report on HEAD | `gh run view 50999397620` | both steps success, head `ebe67ea6` | PASS |

### Probe execution

No PLAN declares a `probe-*.sh` file, and the repository has no `scripts/*/tests/probe-*.sh`. Not applicable.

### Requirements coverage

| Requirement | Source plans | Description | Status | Evidence |
|---|---|---|---|---|
| MULTI-03 | 61-01, 61-02, 61-03, 61-11, 61-12, 61-13 | A GC while both roots are mounted frees nothing that either root uses | SATISFIED | Truth 1 |
| MULTI-04 | 61-04, 61-13 | After a crash with both roots mounted, each root replays its own write log and has its own state | SATISFIED | Truth 2 |
| MULTI-06 | 61-05, 61-06, 61-10, 61-13 | The unmount of one mount point does not affect the others, and a signal unmounts all of them cleanly | SATISFIED | Truths 3 and 4 |
| MULTI-07 | 61-07, 61-08, 61-11, 61-13 | `slicefs root list` shows which roots are mounted, and where | SATISFIED | Truth 5 |
| MULTI-08 | 61-09, 61-13 | `slicefs report` lists each mount (role, root and run facts) and its options, with no paths | SATISFIED | Truth 6 |

Orphaned requirements: none. REQUIREMENTS.md maps exactly MULTI-03, MULTI-04, MULTI-06, MULTI-07 and MULTI-08 to Phase 61, and the plans claim all five.

### Anti-patterns found

| File | Line | Pattern | Severity | Impact |
|---|---|---|---|---|
| (none) | - | no TBD, FIXME, XXX, TODO, HACK, `todo!` or `unimplemented!` on added lines | - | - |

### Open items from the code review (Info, not gaps)

- **IN-02 (left open by design).** A short window exists where one store process can have two collector threads (after `CollectorUse::drop`, before the old thread ends). The engine `gc/state` owner makes the second one skip with `BUSY_NOTE`, so no data is at risk. A fix would make a joined mount wait for a GC round before it starts. This affects only the "one collector" invariant (R3), not MULTI-03.
- **WR-01 part not done.** A single unmount command has no time limit. E3 needs only the exit at the second signal, and that is fixed and tested. A wedged mount point can still slow the first-signal stop of the other mount points.
- **IN-06.** The in-process two-root crash test uses two writers of one `App`, not a store process with a joined root. The joined-root replay after a real crash of the store process is covered only by Linux `multi-mount.sh` step 6. That step is in the `smoke` and `all` chains. SC2 asks for "the in-process crash suite and a Linux run", and both exist.
- #749 (the sccache and rustup hang in the Docker build cache) is a build-cache issue. It is not from this phase.

### Human verification required

None. Each success criterion has a behavioral test. The FSKit step that must PASS (not SKIP) succeeded on HEAD.

### Gaps summary

No gaps. The Phase 60 guard is gone, and many tests show that GC beside several roots is safe: the engine model, the each-step runs, a process-level test, and the Linux and S3 R7 proof with a control step. Each root replays only its own log after a crash, in process and on Linux. Unmount of one mount point and signals to the store process behave as E3 says, on Linux and on FSKit at HEAD. `root list` and `report` show the mounts, and `report` prints no paths. Before the PR merges, the "Boost round trip (fskit)" step of run 50999397620 and the `ci.yml` checks of the PR must still go green under the merge rule (`gh pr checks N` exits 0). They are not Phase 61 checks.

---

_Verified: 2026-12-22T07:31:08Z_
_Verifier: Claude (gsd-verifier)_
