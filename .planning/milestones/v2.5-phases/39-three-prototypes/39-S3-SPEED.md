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

## C before and after the fixes of 39-FIX3-C.md

Same settings. Old and new took turns in random order: five rounds on a local
directory after one warm-up, three rounds on the S3 test server. All 90 runs gave
`status=ok`. Load 11.5 to 221.9, median 25.8.

Median wall time in seconds (lowest to highest):

| Workload | Disk, old | Disk, new | S3, old | S3, new |
|---|---|---|---|---|
| w1 | 9.0 (8.0-11.7) | 9.4 (8.1-15.2) | 75.2 (72.1-81.6) | 75.6 (68.7-80.7) |
| w2 | 3.9 (2.8-5.4) | 4.3 (3.0-4.8) | 506.1 (488.1-513.3) | 544.4 (499.3-559.6) |
| w3 | 69.4 (65.0-70.9) | 71.6 (69.9-83.8) | 84.0 (77.6-114.8) | 87.6 (77.4-168.2) |
| w4-full | 1.7 (1.7-1.9) | 1.8 (1.6-2.1) | 28.7 (28.6-30.9) | 29.9 (26.6-31.9) |
| w4-online | 76.0 (69.0-82.0) | 71.7 (70.8-82.0) | 77.9 (76.3-96.3) | 80.0 (75.9-87.0) |

- The ranges of old and new overlap in every row.
- The counts of syncs and requests are the same or lower. Disk w3 used more CPU
  (median 0.99 s old, 1.49 s new), which is small next to its wall time.
- The disk numbers are higher than in 39-QUICK-SPEED.md, because the Mac had
  more other work.
