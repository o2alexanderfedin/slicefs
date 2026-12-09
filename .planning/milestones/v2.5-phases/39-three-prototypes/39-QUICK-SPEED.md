# Quick speed comparison of A, B and C (2026-12-03)

The owner asked for this run before the PREREG freeze, to get an early answer.
The plan was: no measurement before the freeze. **These numbers are not used in
the final score.** The rule text in PREREG.md did not change.

Local disk of one Mac, dirty crash model, warm cache, real syncs, full scale
with no Boost tree, 2000 small writes. One warm-up round (not used), then five
rounds. A, B and C took turns in random order. Other projects used the Mac
(load 10.7 to 40.5, median 24.3). All 90 runs ended with rc=0 and `status=ok`.
Program: `lab-bench-protos` in `crates/matrix`, on develop `6e55949`.

Median wall time in seconds (lowest to highest of five runs):

| Workload | A | B | C |
|---|---|---|---|
| w1 seed a tree | 5.94 (4.54-8.54) | 36.73 (34.86-38.28) | 6.31 (5.68-7.01) |
| w2 random reads | 4.15 (2.33-4.35) | 2.02 (1.45-3.80) | 2.09 (1.39-2.84) |
| w3 small synced writes | 45.82 (45.50-47.82) | 49.40 (47.74-57.86) | 49.28 (48.73-50.22) |
| w4-full remove half, GC | 1.43 (1.21-1.51) | 4.46 (3.79-5.05) | 1.15 (0.96-1.52) |
| w4-online GC beside w3 | 48.06 (44.90-48.22) | 52.33 (50.77-53.10) | 50.25 (48.16-52.59) |

Median counts:

| Count | A | B | C |
|---|---|---|---|
| w1 fs syncs | 66 | 1549 | 134 |
| w1 uploads | 0 | 1565 | 0 |
| w2 bytes read | 2.16 GB | 1.16 GB | 1.16 GB |
| w3 fs syncs | 2121 | 2283 | 2280 |
| w4-full fs syncs | 42 | 129 | 31 |
| w4-full GC bytes copied | 102 MB | 195 MB | 198 MB |
| w4-full peak RAM | 143 MB | 229 MB | 124 MB |
| w4-full CPU s | 0.46 | 2.10 | 0.55 |

What the numbers support:

- B loses w1 and w4-full: its five runs are all slower than all runs of A and C.
- Likely cause in w1, not proven: one synced upload per stream above
  `small_stream` (256 KiB). It does not explain w4-full.
- The ranges of A and C overlap in w1 and w2. C is slower than A in w3 in all
  runs (median +7.6%). The cause of that is not known.

Not measured: S3, Linux, a cold cache, the Boost tree, NVMe, and today's SliceFS.
