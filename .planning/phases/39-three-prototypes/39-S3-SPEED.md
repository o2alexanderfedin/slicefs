# Speed of A, B and C on an S3 test server (2026-12-03)

The owner asked for it. **The numbers are not used in a final score.**

VersityGW in Docker on one Mac. 10 ms is added to each blob and ref request.
Crash model ack, warm cache, full scale with no Boost tree, 2000 small writes.
Three rounds with random order. Other work used the Mac (load 4.2 to 72.9, median
33.5). 42 of 45 runs gave `status=ok`. The three runs of w2 for A were stopped at
1800 seconds. C is the version **before** the fixes of 39-FIX3-C.md.
This is not the speed of Amazon S3.

Median wall time in seconds (lowest to highest of three):

| Workload | A | B | C |
|---|---|---|---|
| w1 seed a tree | 90.9 (82.7-102.5) | 114.3 (111.5-117.4) | 80.3 (79.9-86.2) |
| w2 random reads | over 1800, 3 of 3 stopped | 520.4 (479.0-521.9) | 483.1 (469.9-530.3) |
| w3 small synced writes | 91.1 (81.5-98.6) | 94.2 (76.0-112.7) | 84.0 (77.0-95.0) |
| w4-full remove half, GC | 81.0 (79.3-82.6) | 43.1 (34.7-43.6) | 30.5 (27.1-31.6) |
| w4-online GC beside w3 | 122.8 (118.4-126.9) | 100.0 (79.0-149.9) | 94.3 (84.3-138.0) |

Median requests:

| Workload | A | B | C |
|---|---|---|---|
| w1 | 3992 | 5895 | 3955 |
| w2 | not known | 32793 | 32715 |
| w3 | 2240 | 2200 | 2161 |
| w4-full | 4608 | 2058 | 1549 |
| w4-online | 8816 | 4261 | 3709 |

Median peak memory of the process (macOS) in w1: A 387 MB, B 266 MB, C 415 MB.

The ranges of all three overlap in w3. Those of B and C overlap in w2 and
w4-online.
