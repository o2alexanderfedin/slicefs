# Phase 56: deferred items

Items found during the phase that are out of its scope. They are not fixed here.

## 1. clippy error on the default (nightly) toolchain of the host in multi_handle_posix.rs

- **Found by:** 56-05 (Task 2 verify), recorded by 56-07.
- **Where:** `crates/slicefs-cli/tests/multi_handle_posix.rs:58`, the `if let metadata::wal::Record::Op(bytes) = r && matches!(..)` let chain in `release_records`.
- **What:** `cargo clippy -p slicefs-cli --tests -- -D warnings` on the default toolchain of the host (`nightly-2026-02-11`, `clippy 0.1.95`; checked with `rustup show active-toolchain` and `cargo clippy -V` by 56-07) exits 101 with `leading irrefutable pattern in let chain`.
- **Not caused by Phase 56:** no plan of Phase 56 changed this file (last change 8e8df8cc).
- **The gate is clean:** the pinned toolchain of the clippy gate (`1.100.0`, `.github/workflows/safety.yml:42`, `scripts/safety/clippy.sh:22`) gives exit 0.
- **Next step:** fix it when the pinned toolchain moves to a version that reports it, or in a small separate change.
  status: acknowledged

## 2. The stress binary is slower than the baseline (closed 2026-12-17, PR #695)

- **What:** the median `finished in` of the default `stress_harness` binary is 18.54 s (20 runs, 56-08) against the 16.19 s baseline of 56-05 (real time, before the manual clock). The truth "not slower" of 56-08 is not met and not proved.
- **Why it is open:** the runs were on a host with load average 11 to 27 (other builds), and one setting spreads by up to 2x. The cause is not isolated (see 56-08-SUMMARY "Unmet truth").
- **Next step (old):** measure again on a quiet host: the wall time of setup, the worker phase and the verify of each run. Do not cut the ops of a timed run below its baseline to hide the cost.
- **Result (2026-12-17):** an interleaved A/B on one busy host found the cause (research_notes/stress-harness-ab). On the manual clock, a 250 ms commit interval in virtual time made 2 to 4 times more commit passes than the real-time runs, and each pass stops all workers. The binary took 1.2 times as long (run1: B/A 1.195, B slower in 10 of 10 pairs). PR #695 sets a commit interval for each run: one-file mode of `serialize_off_target` keeps 250 ms (5 passes; the workers wait for the commit gate there), the other timed runs use 1 s or 500 ms. The number of ops does not change. The final A/B (run6-ag, 4 blocks, 8 pairs): wall median 15.75 s (A, `e8b89382`) against 15.68 s (G, `431af6d3`), median pair ratio 0.976, G slower in 1 of 8 pairs. Not slower beyond the noise.
  status: acknowledged
