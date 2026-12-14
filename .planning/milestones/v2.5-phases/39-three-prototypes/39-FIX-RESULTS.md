# Phase 39: results after the equal fix round (2026-12-03, commit 1968876)

Small scale, debug build, macOS, loaded host. No speed was measured.

| Where | A | B | C |
|---|---|---|---|
| Fault world, 54 rows | 53 Pass, 1 NotRun | 54 Pass | 54 Pass |
| Real directory, no syncs, 16 rows | 16 Pass | 16 Pass | 16 Pass |
| VersityGW, 4 of 18 properties | 4 Pass | 4 Pass | 4 Pass |
| RustFS, 4 of 18 properties | 4 Pass | 4 Pass | 4 Pass |
| Source lines (no empty, no comment lines) | 4271 | 3548 | 4180 |
| Fix time of 120 minutes | 65 | 49 | 64 |

- The NotRun of A is `sweep_tolerance` under DirtyWindow: local files have no
  blob list. NotRun is not a pass.
- S3 ran `round_trip_dedup`, `root_after_objects`, `head_cas_race`, `fencing`.
- The line counts use one method for all three, with unit tests included. They
  differ from the method in some summaries.
- Whole short gate: 661 passed, 2 failed, 17 ignored. Both failures were tests
  of A that expected NotRun where A passes now. They were changed, and that
  test file passes (82). The whole gate was not repeated.

Not run: the other 14 S3 properties, real syncs on a directory, full scale,
1 GiB, the create race, Linux, a real S3 service, power loss, any measurement.
