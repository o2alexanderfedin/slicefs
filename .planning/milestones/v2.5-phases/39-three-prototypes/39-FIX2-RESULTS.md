# Phase 39: results after the last fix round (2026-12-03, commit 42b9857)

Small scale, debug build, macOS, loaded host. No speed was measured. The suite
is the strict one of `39-SUITE2.md`. `39-FIX-RESULTS.md` has the round before.

| Where | A | B | C |
|---|---|---|---|
| Fault world, 54 rows | 53 Pass, 1 NotRun | 54 Pass | 54 Pass |
| Real directory, no syncs, 16 rows | 16 Pass | 16 Pass | 16 Pass |
| VersityGW, 4 of 18 properties | 4 Pass | 4 Pass | 4 Pass |
| RustFS, 4 of 18 properties | 4 Pass | 4 Pass | 4 Pass |
| Source lines before this round | 4271 | 3548 | 4180 |
| Source lines now (agent count) | 4601 | 3908 | 4518 |
| Fix time of 120 minutes | 27 | 23 | 35 |

- The NotRun of A is `sweep_tolerance` under DirtyWindow. NotRun is not a pass.
- S3 ran `round_trip_dedup`, `root_after_objects`, `head_cas_race`, `fencing`.
- Whole short gate on 42b9857: 697 passed, 1 failed, 17 ignored; clippy clean.
  The failure was a request count of the stub in `bench`: the stub lists its
  notes of failed syncs twice for each ref change, so 4 requests and not 2. The
  expected number was changed, and that test file passes. The whole gate was not
  repeated.

## Open and recorded

- All: after a failed sync of an old session the new writer gets an error and
  must open again (owner point 7). A short window before the note stays unsafe
  in A and C (owner point 6).
- A: a log that lost its end looks like a crash; a damaged open pack or needed
  log record stops every open; N11 (space never freed); N5, N7, N12. N8, N9,
  N10, N13 are fixed with no test.
- B: N7 (a pack that is gone reads as "does not exist"), N6 and N16 (`head()`
  after a lost answer). N10, N11, N13, N15 are fixed with no test that shows the
  old bug. A short pack after a barrier with no commit is dropped as torn.
- C: N2 is open in part. A GC frees no space while an object of a pack that is
  not trusted cannot be read. N10 is fixed with no test.
- `bounded_memory` at small scale on S3 failed for C on macOS before this round
  (70.3 MB peak RSS, limit 67.1 MB). The G2 rule says peak RSS, so the test was
  not changed. The 1 GiB rule was not run. Owner question at the freeze.

Not run: the other 14 S3 properties, real syncs on a directory, full scale,
1 GiB, the create race, Linux, a real S3 service, power loss, any measurement.
