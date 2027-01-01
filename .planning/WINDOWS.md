---
schema_version: 1
open_count: 5
waived_count: 0
fixed_count: 4
total_count: 9
last_updated: 2026-12-30T02:41:46.201Z
---

# Broken Windows Ledger

> Cross-phase defect register. With `workflow.windows_enforce` enabled, `/gsd-ship` blocks while `open_count > 0`.
> Waive with `gsd-tools windows waive <id> "<reason>"` (reason required).
> Mark fixed with `gsd-tools windows fixed <id>`.

| id | phase | kind | file | line | description | status | reason | recorded_at | resolved_at |
|----|-------|------|------|------|-------------|--------|--------|-------------|-------------|
| 1 | 19 | unrun-verify | .planning/phases/19-fine-grained-locks/19-11-PLAN.md |  | 19-11 Task 3: the #21 body checks against gh issue view 21 (same locks >=1, old writer step 0, no licensing or home paths) wait for the orchestrator to apply the staged body | open |  | 2026-11-22T11:33:17.310Z |  |
| 2 | 19 | deviation | crates/slicefs-cli/src/filesystem.rs |  | 19-14: hard_cap() is limit + limit/GROW_DIV + 2*REBASE_STEP, not the planned limit + 2*REBASE_STEP; a switch above the cap pays one large gate step (owner choice) | open |  | 2026-11-22T21:23:38.007Z |  |
| 3 | 34 | deviation | docs/user/roots.md |  | roots.md 'At the unmount' (34-06 interim: unmount keeps the temp ref) becomes false at 34-07; 34-07 must replace it and add the unmount clause to the --temp help in cli.rs | fixed |  | 2026-12-01T09:48:10.784Z | 2026-12-01T10:24:38.253Z |
| 4 | 34 | deviation | docs/user/roots.md |  | 34-07: roots.md 'At the unmount' says a kept temp ref (a mount that did not end cleanly) has no end time, and the kept-ref note has no end-time clause; 34-08 (sweep_temp_refs) must change both texts | fixed |  | 2026-12-01T10:24:38.716Z | 2026-12-01T11:16:09.123Z |
| 5 | 41 | skipped-test | crates/slicefs-cli/tests/temp_branch_tests.rs |  | 41-20: a_crashed_temp_mount_is_removed_by_the_expiry_sweep is ignored (needs plan 41-35 liveness proof); the sweep, root keep and root delete treat the lease of a killed temp mount as live | open |  | 2026-12-06T01:09:22.023Z |  |
| 6 | 57 | unmet-truth | crates/slicefs/tests/branch_open_gets.rs |  | 57-10: root create after gc is bounded but not equal at about 100 and 5,000 packs (snapshot GETs 4 vs 7-9; table reads 2, 3 at 40,007 packs); BOPEN-01 waits for the owner | open |  | 2026-12-19T14:32:31.123Z |  |
| 7 | 57 | unrun-verify | scripts/safety/coverage.sh |  | 57-11 coverage gate gave no number: exit 100, slicefs-cli collector_tests a_second_collector_is_skipped_with_a_note hit its 60 s real-time watchdog under host load (#712); needs one rerun on a quiet host | open |  | 2026-12-19T21:56:13.570Z |  |
| 8 | 72 | skipped-test | crates/slicefs-cli/tests/stress_harness.rs |  | short_one_file_drop_every_1 is ignored (red until 72-05: sites B, C and D get the fallback) | fixed |  | 2026-12-29T23:57:47.330Z | 2026-12-30T01:54:09.791Z |
| 9 | 72 | unmet-truth | crates/slicefs-cli/tests/stress_harness.rs |  | 72-05: short_one_file_drop_every_3_after_1 makes no step on one file (steps_dropped 0, step_fallbacks 0 in most runs): one-file mode shares one cell between the workers, so the locked path under a writer, fsync and release mix on one file is not driven by that case; the many-files case (short_many_files_drop_every_3_after_1, about 10 drops and 20 locked steps per run) and the 72-01 spike carry T-72-15 | fixed |  | 2026-12-30T02:12:57.673Z | 2026-12-30T02:41:46.201Z |

````json
[
  {
    "id": 1,
    "kind": "unrun-verify",
    "phase": "19",
    "file": ".planning/phases/19-fine-grained-locks/19-11-PLAN.md",
    "line": null,
    "description": "19-11 Task 3: the #21 body checks against gh issue view 21 (same locks >=1, old writer step 0, no licensing or home paths) wait for the orchestrator to apply the staged body",
    "status": "open",
    "reason": "",
    "recorded_at": "2026-11-22T11:33:17.310Z",
    "resolved_at": null,
    "milestone": "v2.2"
  },
  {
    "id": 2,
    "kind": "deviation",
    "phase": "19",
    "file": "crates/slicefs-cli/src/filesystem.rs",
    "line": null,
    "description": "19-14: hard_cap() is limit + limit/GROW_DIV + 2*REBASE_STEP, not the planned limit + 2*REBASE_STEP; a switch above the cap pays one large gate step (owner choice)",
    "status": "open",
    "reason": "",
    "recorded_at": "2026-11-22T21:23:38.007Z",
    "resolved_at": null,
    "milestone": "v2.2"
  },
  {
    "id": 3,
    "kind": "deviation",
    "phase": "34",
    "file": "docs/user/roots.md",
    "line": null,
    "description": "roots.md 'At the unmount' (34-06 interim: unmount keeps the temp ref) becomes false at 34-07; 34-07 must replace it and add the unmount clause to the --temp help in cli.rs",
    "status": "fixed",
    "reason": "",
    "recorded_at": "2026-12-01T09:48:10.784Z",
    "resolved_at": "2026-12-01T10:24:38.253Z",
    "milestone": "v2.4"
  },
  {
    "id": 4,
    "kind": "deviation",
    "phase": "34",
    "file": "docs/user/roots.md",
    "line": null,
    "description": "34-07: roots.md 'At the unmount' says a kept temp ref (a mount that did not end cleanly) has no end time, and the kept-ref note has no end-time clause; 34-08 (sweep_temp_refs) must change both texts",
    "status": "fixed",
    "reason": "",
    "recorded_at": "2026-12-01T10:24:38.716Z",
    "resolved_at": "2026-12-01T11:16:09.123Z",
    "milestone": "v2.4"
  },
  {
    "id": 5,
    "kind": "skipped-test",
    "phase": "41",
    "file": "crates/slicefs-cli/tests/temp_branch_tests.rs",
    "line": null,
    "description": "41-20: a_crashed_temp_mount_is_removed_by_the_expiry_sweep is ignored (needs plan 41-35 liveness proof); the sweep, root keep and root delete treat the lease of a killed temp mount as live",
    "status": "open",
    "reason": "",
    "recorded_at": "2026-12-06T01:09:22.023Z",
    "resolved_at": null,
    "milestone": "v2.5"
  },
  {
    "id": 6,
    "kind": "unmet-truth",
    "phase": "57",
    "file": "crates/slicefs/tests/branch_open_gets.rs",
    "line": null,
    "description": "57-10: root create after gc is bounded but not equal at about 100 and 5,000 packs (snapshot GETs 4 vs 7-9; table reads 2, 3 at 40,007 packs); BOPEN-01 waits for the owner",
    "status": "open",
    "reason": "",
    "recorded_at": "2026-12-19T14:32:31.123Z",
    "resolved_at": null,
    "milestone": "v2.8"
  },
  {
    "id": 7,
    "kind": "unrun-verify",
    "phase": "57",
    "file": "scripts/safety/coverage.sh",
    "line": null,
    "description": "57-11 coverage gate gave no number: exit 100, slicefs-cli collector_tests a_second_collector_is_skipped_with_a_note hit its 60 s real-time watchdog under host load (#712); needs one rerun on a quiet host",
    "status": "open",
    "reason": "",
    "recorded_at": "2026-12-19T21:56:13.570Z",
    "resolved_at": null,
    "milestone": "v2.8"
  },
  {
    "id": 8,
    "kind": "skipped-test",
    "phase": "72",
    "file": "crates/slicefs-cli/tests/stress_harness.rs",
    "line": null,
    "description": "short_one_file_drop_every_1 is ignored (red until 72-05: sites B, C and D get the fallback)",
    "status": "fixed",
    "reason": "",
    "recorded_at": "2026-12-29T23:57:47.330Z",
    "resolved_at": "2026-12-30T01:54:09.791Z",
    "milestone": "v2.10"
  },
  {
    "id": 9,
    "kind": "unmet-truth",
    "phase": "72",
    "file": "crates/slicefs-cli/tests/stress_harness.rs",
    "line": null,
    "description": "72-05: short_one_file_drop_every_3_after_1 makes no step on one file (steps_dropped 0, step_fallbacks 0 in most runs): one-file mode shares one cell between the workers, so the locked path under a writer, fsync and release mix on one file is not driven by that case; the many-files case (short_many_files_drop_every_3_after_1, about 10 drops and 20 locked steps per run) and the 72-01 spike carry T-72-15",
    "status": "fixed",
    "reason": "",
    "recorded_at": "2026-12-30T02:12:57.673Z",
    "resolved_at": "2026-12-30T02:41:46.201Z",
    "milestone": "v2.10"
  }
]
````
