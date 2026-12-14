# Phase 39: brief for the last fix round

One agent for each of `proto-a`, `proto-b`, `proto-c`. The same rules for all.
This is the last round before the comparison. A bug that stays open is recorded
and counts.

- All rules of `39-FIX-BRIEF.md` hold, with the changes below.
- Read also `39-SUITE2.md`, `39-FIX-RESULTS.md`, your `39-FIX-<X>.md` and your
  `39-REVIEW2-<x>.md`.
- Order of work:
  1. The Fails of your prototype in `39-SUITE2.md`, data loss first.
  2. The blocker and high findings of your second review with no Fail.
  3. The warnings of your second review that can lose or damage data.
  4. The other warnings.
- The seven points below "Owner decision" in `39-SUITE2.md` are not rules. Do not
  add code only for them. List what your prototype does for each one.
- Equal time box: 2 hours of clock time. Stop at the end, also with Fails. If you
  end early, stop. Do not add features.
- Short tests only. Run the matrix rows of your prototype in the fault world and
  the tests of your own crate. The suite limit is not your concern.
- `39-FIX2-A.md`, `-B.md` or `-C.md`: start, end, lines of code before and after
  (`39-FIX-RESULTS.md` has the method), each of the 28 properties with its result
  per crash model, each finding of the second review with fixed / open / refuted
  and its test, and what was not run.
