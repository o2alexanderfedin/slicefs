<!-- generated:summary begin -->
| Operation | Data | Linux direct | Linux SliceFS | Linux time ratio | macOS direct | macOS SliceFS | macOS time ratio |
|---|---|---|---|---|---|---|---|
| Cold write (new data, fsync) | random (MiB/s) | 460 | 35 | **18.75 [3.01-26.70]** | 1,126 | 94 | **12.24 [5.67-13.87]** |
| Cold write (new data, fsync) | text (MiB/s) | 456 | 40 | **11.27 [1.22-75.72]** | 1,182 | 79 | **15.77 [12.16-17.85]** |
| Warm write (same data, new name, fsync) | random (MiB/s) | 329 | 33 | **10.61 [5.55-11.29]** | 886 | 256 | **3.89 [2.53-4.36]** |
| Warm write (same data, new name, fsync) | text (MiB/s) | 357 | 100 | **3.09 [0.86-7.59]** | 1,070 | 275 | **4.07 [2.72-6.04]** |
| Overwrite in place (same data, fsync) | random (MiB/s) | 947 | 49 | **19.12 [4.88-32.46]** | 1,355 | 108 | **12.62 [6.84-17.85]** |
| Overwrite in place (same data, fsync) | text (MiB/s) | 859 | 46 | **14.14 [2.28-45.83]** | 1,290 | 98 | **13.50 [11.88-16.06]** |
| Cold read | random (MiB/s) | 1,125 | 325 | **3.29 [2.74-3.98]** | 4,577 | 699 | **6.32 [5.19-7.59]** |
| Cold read | text (MiB/s) | 875 | 265 | **3.33 [1.97-4.89]** | 4,571 | 633 | **7.09 [5.04-9.54]** |
| Warm read (again at once) | random (MiB/s) | 5,632 | 474 | **10.14 [5.46-18.65]** | 4,548 | 4,310 | **1.03 [0.95-1.17]** |
| Warm read (again at once) | text (MiB/s) | 5,886 | 293 | **20.34 [18.81-31.63]** | 4,540 | 4,497 | **1.01 [0.69-1.18]** |
| Snapshot of 2 files (direct: full copy) | random (seconds) | 2.22 | 6.43 | **2.48 [0.44-12.08]** | 0.49 | 1.45 | **2.85 [2.43-3.01]** |
| Snapshot of 2 files (direct: full copy) | text (seconds) | 2.00 | 10.66 | **7.41 [0.84-17.63]** | 0.51 | 1.46 | **3.01 [0.23-8.36]** |
| Small files: copy in, then sync | tree (files/s) | 2,298 | 1,160 | **2.13 [0.20-7.08]** | 1,257 | 18 | **66.57 [49.02-88.17]** |
| Small files: cold read | tree (files/s) | 12,992 | 2,879 | **4.85 [3.81-5.64]** | 16,432 | 170 | **115.26 [56.57-421.19]** |
| Small files: warm read | tree (files/s) | 45,073 | 2,597 | **16.15 [14.36-19.54]** | 14,409 | 436 | **38.23 [31.71-55.24]** |
| Space on disk, MiB: 2 files, right after the fsync (SliceFS: with the write log) | random | 512 | 1,024 | **2.00** | 512 | 1,040 | **2.03** |
| Space on disk, MiB: 2 files, right after the fsync (SliceFS: with the write log) | text | 512 | 864 | **1.69** | 512 | 880 | **1.72** |
| Space on disk, MiB: one copy of the data (direct: 1 file; SliceFS: the store after the unmount, which holds 2 files and a snapshot) | random | 256 | 260 | **1.01** | 256 | 260 | **1.01** |
| Space on disk, MiB: one copy of the data (direct: 1 file; SliceFS: the store after the unmount, which holds 2 files and a snapshot) | text | 256 | 102 | **0.40** | 256 | 102 | **0.40** |
| Space on disk, MiB: 2 files + snapshot | random | 1,024 | 260 | **0.25** | 1,024 | 260 | **0.25** |
| Space on disk, MiB: 2 files + snapshot | text | 1,024 | 102 | **0.10** | 1,024 | 102 | **0.10** |
| Space on disk, MiB: tree copy | tree | 47 | 12 | **0.26** | 47 | 13 | **0.27** |
<!-- generated:summary end -->

<!-- generated:detail-linux begin -->
| Operation | Data | Direct | SliceFS | Time ratio | CPU direct, ms/unit | CPU SliceFS, ms/unit | CPU ratio | SliceFS peak RSS, MiB |
|---|---|---|---|---|---|---|---|---|
| Cold write (new data, fsync) | random (MiB/s) | 460 [118-1,016] | 35 [18-39] | 18.75 [3.01-26.70] | 2.24 | 20.92 | 9.3 | 81 |
| Cold write (new data, fsync) | text (MiB/s) | 456 [57-1,128] | 40 [15-47] | 11.27 [1.22-75.72] | 2.30 | 22.99 | 10.0 | 82 |
| Warm write (same data, new name, fsync) | random (MiB/s) | 329 [189-755] | 33 [30-67] | 10.61 [5.55-11.29] | 2.74 | 20.48 | 7.5 | 82 |
| Warm write (same data, new name, fsync) | text (MiB/s) | 357 [83-736] | 100 [96-121] | 3.09 [0.86-7.59] | 1.75 | 9.49 | 5.4 | 82 |
| Overwrite in place (same data, fsync) | random (MiB/s) | 947 [226-1,354] | 49 [34-65] | 19.12 [4.88-32.46] | 1.05 | 15.84 | 15.1 | 113 |
| Overwrite in place (same data, fsync) | text (MiB/s) | 859 [93-1,103] | 46 [22-76] | 14.14 [2.28-45.83] | 0.94 | 21.31 | 22.7 | 114 |
| Cold read | random (MiB/s) | 1,125 [692-1,174] | 325 [206-406] | 3.29 [2.74-3.98] | 0.89 | 4.75 | 5.4 | 13 |
| Cold read | text (MiB/s) | 875 [627-1,169] | 265 [239-318] | 3.33 [1.97-4.89] | 1.20 | 6.30 | 5.3 | 12 |
| Warm read (again at once) | random (MiB/s) | 5,632 [2,246-5,953] | 474 [319-577] | 10.14 [5.46-18.65] | 0.18 | 3.59 | 20.2 | 13 |
| Warm read (again at once) | text (MiB/s) | 5,886 [5,565-6,095] | 293 [176-316] | 20.34 [18.81-31.63] | 0.17 | 5.85 | 34.4 | 12 |
| Snapshot of 2 files (direct: full copy) | random (seconds) | 2.22 [1.83-2.88] | 6.43 [0.81-23.54] | 2.48 [0.44-12.08] | 2.13 | 4.57 | 2.1 | 113 |
| Snapshot of 2 files (direct: full copy) | text (seconds) | 2.00 [1.08-2.66] | 10.66 [1.82-30.74] | 7.41 [0.84-17.63] | 1.51 | 3.95 | 2.6 | 98 |
| Small files: copy in, then sync | tree (files/s) | 2,298 [113-9,170] | 1,160 [577-1,812] | 2.13 [0.20-7.08] | 0.18 | 0.69 | 3.9 | 27 |
| Small files: cold read | tree (files/s) | 12,992 [10,862-14,713] | 2,879 [2,171-2,958] | 4.85 [3.81-5.64] | 0.08 | 0.32 | 4.2 | 12 |
| Small files: warm read | tree (files/s) | 45,073 [37,913-52,573] | 2,597 [2,418-3,359] | 16.15 [14.36-19.54] | 0.02 | 0.35 | 15.0 | 12 |
<!-- generated:detail-linux end -->

<!-- generated:cpu-linux begin -->
| Operation | Data | Direct client | SliceFS client | SliceFS daemon | Unit |
|---|---|---|---|---|---|
| Cold write (new data, fsync) | random | 2.24 [0.94-8.02] | 1.65 [1.07-2.64] | 18.50 [14.22-21.33] | ms/MiB |
| Cold write (new data, fsync) | text | 2.30 [0.76-16.90] | 1.82 [1.20-2.64] | 21.07 [17.46-33.01] | ms/MiB |
| Warm write (same data, new name, fsync) | random | 2.74 [1.15-5.19] | 1.18 [0.64-1.83] | 19.77 [8.48-26.80] | ms/MiB |
| Warm write (same data, new name, fsync) | text | 1.75 [0.96-5.38] | 1.48 [0.80-1.65] | 7.95 [7.38-8.75] | ms/MiB |
| Overwrite in place (same data, fsync) | random | 1.05 [0.60-3.83] | 0.91 [0.68-1.36] | 14.98 [13.16-26.48] | ms/MiB |
| Overwrite in place (same data, fsync) | text | 0.94 [0.71-8.59] | 0.77 [0.63-0.96] | 20.51 [11.95-31.13] | ms/MiB |
| Cold read | random | 0.89 [0.85-1.45] | 0.59 [0.56-0.62] | 4.16 [3.12-7.07] | ms/MiB |
| Cold read | text | 1.20 [0.86-1.59] | 0.55 [0.46-0.63] | 5.74 [4.88-6.21] | ms/MiB |
| Warm read (again at once) | random | 0.18 [0.17-0.45] | 0.68 [0.64-0.71] | 2.91 [2.23-4.30] | ms/MiB |
| Warm read (again at once) | text | 0.17 [0.16-0.18] | 0.68 [0.62-0.92] | 5.18 [4.45-9.26] | ms/MiB |
| Snapshot of 2 files (direct: full copy) | random | 2.13 [1.49-2.37] | 0.02 [0.02-0.06] | 4.55 [1.07-6.41] | ms/MiB |
| Snapshot of 2 files (direct: full copy) | text | 1.51 [0.30-3.79] | 0.03 [0.01-0.05] | 3.93 [2.27-9.41] | ms/MiB |
| Small files: copy in, then sync | tree | 0.18 [0.09-0.71] | 0.23 [0.16-0.24] | 0.46 [0.36-0.57] | ms/file |
| Small files: cold read | tree | 0.08 [0.07-0.09] | 0.10 [0.09-0.12] | 0.22 [0.21-0.29] | ms/file |
| Small files: warm read | tree | 0.02 [0.02-0.03] | 0.11 [0.08-0.13] | 0.24 [0.20-0.26] | ms/file |
<!-- generated:cpu-linux end -->

<!-- generated:space-linux begin -->
| Data | State | Logical data, MiB | Direct, MiB | SliceFS, MiB | SliceFS / direct |
|---|---|---|---|---|---|
| random | 2 files, after fsync (SliceFS: with the write log) | 512 | 512.0 | 1,024.0 | 2.00 |
| random | 2 files + a snapshot (SliceFS: after unmount) | 1,024 | 1,024.0 | 259.8 | 0.25 |
| text | 2 files, after fsync (SliceFS: with the write log) | 512 | 512.0 | 864.1 | 1.69 |
| text | 2 files + a snapshot (SliceFS: after unmount) | 1,024 | 1,024.0 | 101.8 | 0.10 |
| tree | tree, after sync (SliceFS: with the write log) | - | 47.2 | 39.7 | 0.84 |
| tree | tree, after unmount | - | 47.2 | 12.4 | 0.26 |
<!-- generated:space-linux end -->

<!-- generated:tree-linux begin -->
| Operation | Direct files/s | SliceFS files/s | Direct MiB/s | SliceFS MiB/s | Time ratio | Direct CPU ms/file | SliceFS CPU ms/file |
|---|---|---|---|---|---|---|---|
| Small files: copy in, then sync | 2,298 | 1,160 | 22.7 | 11.4 | 2.13 [0.20-7.08] | 0.176 | 0.689 |
| Small files: cold read | 12,992 | 2,879 | 128.2 | 28.4 | 4.85 [3.81-5.64] | 0.077 | 0.320 |
| Small files: warm read | 45,073 | 2,597 | 444.6 | 25.6 | 16.15 [14.36-19.54] | 0.024 | 0.355 |
<!-- generated:tree-linux end -->

<!-- generated:info-linux begin -->
```text
== run-linux.sh date=2026-12-17T00:27:16Z
COMMIT e122c6b1 (code; tree b66e3c2f)
CMD scripts/bench/vs-direct/run-linux.sh 
CMD inner: scripts/docker-linux-test/run.sh cold-read scripts/bench/vs-direct/linux-in.sh /out 
HOSTOS Darwin 25.2.0 26.2 cpus=32
DOCKER server=29.8.2 os=OrbStack kernel=7.2.12-orbstack-00394-gbecdd6130068 ncpu=32 mem=16837275648
DATA made
DATA params mib=256 seed=slicefs-bench-1 tree=usr/include:4000
DATA 3e5f3c8015daa3a456ac3303d238e25c6640f670eb4fb08eec3bf580192b6b1a  rand.bin
DATA ccc62aa5790ab95b2c344154fed1b68ca456e255e4f9049cd64a2bcfc972bdc4  text.bin
DATA e0a26a35b5f9d5fb1f3a519df1b2e373b8d4390039aa456636c4c6da200ea63e  tree.tar
DATA tree files=3943 apparent_kib=39830 dirs=194
== timing rows: rounds=4 mib=256 quick=0 date=2026-12-17T00:29:05Z
HOST plat=linux nproc=32 kernel=7.2.12-orbstack-00394-gbecdd6130068 load=5.92 3.40 3.12 2/833 3742 mem_kib=16442652
HOST plat=linux workfs=overlayfs backing=overlay 459G
HOST plat=linux store_profile=default(4/8/32) compression=default pools=default
LOAD samples: 33; first: LOAD host 00:27:17 { 25.64 28.23 38.87 }; last: LOAD host 00:43:19 { 22.68 25.08 30.83 }
failed rows: 0
```
<!-- generated:info-linux end -->

<!-- generated:detail-macos begin -->
| Operation | Data | Direct | SliceFS | Time ratio | CPU direct, ms/unit | CPU SliceFS, ms/unit | CPU ratio | SliceFS peak RSS, MiB |
|---|---|---|---|---|---|---|---|---|
| Cold write (new data, fsync) | random (MiB/s) | 1,126 [684-1,261] | 94 [86-121] | 12.24 [5.67-13.87] | 0.79 | 13.81 | 17.5 | 440 |
| Cold write (new data, fsync) | text (MiB/s) | 1,182 [981-1,286] | 79 [62-85] | 15.77 [12.16-17.85] | 0.81 | 17.98 | 22.2 | 440 |
| Warm write (same data, new name, fsync) | random (MiB/s) | 886 [780-1,231] | 256 [202-353] | 3.89 [2.53-4.36] | 0.80 | 9.38 | 11.7 | 440 |
| Warm write (same data, new name, fsync) | text (MiB/s) | 1,070 [842-1,274] | 275 [187-324] | 4.07 [2.72-6.04] | 0.87 | 9.41 | 10.8 | 440 |
| Overwrite in place (same data, fsync) | random (MiB/s) | 1,355 [780-1,480] | 108 [74-127] | 12.62 [6.84-17.85] | 0.69 | 15.54 | 22.6 | 440 |
| Overwrite in place (same data, fsync) | text (MiB/s) | 1,290 [1,185-1,333] | 98 [74-109] | 13.50 [11.88-16.06] | 0.70 | 16.39 | 23.3 | 440 |
| Cold read | random (MiB/s) | 4,577 [4,000-4,830] | 699 [582-931] | 6.32 [5.19-7.59] | 0.21 | 5.82 | 27.3 | 72 |
| Cold read | text (MiB/s) | 4,571 [3,241-4,741] | 633 [479-694] | 7.09 [5.04-9.54] | 0.21 | 9.30 | 44.5 | 114 |
| Warm read (again at once) | random (MiB/s) | 4,548 [4,129-4,923] | 4,310 [4,063-4,741] | 1.03 [0.95-1.17] | 0.21 | 0.22 | 1.0 | 72 |
| Warm read (again at once) | text (MiB/s) | 4,540 [3,200-5,120] | 4,497 [4,339-4,655] | 1.01 [0.69-1.18] | 0.21 | 0.21 | 1.0 | 114 |
| Snapshot of 2 files (direct: full copy) | random (seconds) | 0.49 [0.44-0.68] | 1.45 [1.23-1.64] | 2.85 [2.43-3.01] | 0.31 | 0.77 | 2.5 | 440 |
| Snapshot of 2 files (direct: full copy) | text (seconds) | 0.51 [0.42-6.38] | 1.46 [1.23-4.50] | 3.01 [0.23-8.36] | 0.33 | 0.81 | 2.5 | 440 |
| Small files: copy in, then sync | tree (files/s) | 1,257 [738-1,573] | 18 [15-20] | 66.57 [49.02-88.17] | 0.66 | 28.73 | 43.5 | 76 |
| Small files: cold read | tree (files/s) | 16,432 [12,572-19,675] | 170 [30-237] | 115.26 [56.57-421.19] | 0.07 | 7.41 | 105.9 | 33 |
| Small files: warm read | tree (files/s) | 14,409 [12,653-19,675] | 436 [229-472] | 38.23 [31.71-55.24] | 0.08 | 3.14 | 41.3 | 33 |
<!-- generated:detail-macos end -->

<!-- generated:cpu-macos begin -->
| Operation | Data | Direct client | SliceFS client | SliceFS daemon | FUSE-T processes | Unit |
|---|---|---|---|---|---|---|
| Cold write (new data, fsync) | random | 0.79 [0.76-0.90] | 0.79 [0.72-0.88] | 8.24 [7.07-8.75] | 4.77 [4.06-5.08] | ms/MiB |
| Cold write (new data, fsync) | text | 0.81 [0.75-0.90] | 0.77 [0.72-0.88] | 12.66 [11.84-14.49] | 4.57 [4.22-5.04] | ms/MiB |
| Warm write (same data, new name, fsync) | random | 0.80 [0.77-0.93] | 0.84 [0.74-0.92] | 4.00 [3.63-4.30] | 4.53 [3.95-5.00] | ms/MiB |
| Warm write (same data, new name, fsync) | text | 0.87 [0.75-0.92] | 0.82 [0.74-0.84] | 4.00 [3.79-4.14] | 4.57 [4.22-4.61] | ms/MiB |
| Overwrite in place (same data, fsync) | random | 0.69 [0.64-0.79] | 0.70 [0.63-0.80] | 10.18 [8.87-12.81] | 4.67 [4.18-5.70] | ms/MiB |
| Overwrite in place (same data, fsync) | text | 0.70 [0.68-0.72] | 0.74 [0.70-0.79] | 11.05 [9.26-12.89] | 4.59 [4.18-5.51] | ms/MiB |
| Cold read | random | 0.21 [0.20-0.23] | 0.35 [0.32-0.37] | 1.58 [1.52-1.64] | 3.85 [3.63-4.53] | ms/MiB |
| Cold read | text | 0.21 [0.20-0.22] | 0.35 [0.33-0.36] | 4.41 [4.30-4.49] | 4.55 [4.41-4.69] | ms/MiB |
| Warm read (again at once) | random | 0.21 [0.20-0.23] | 0.22 [0.20-0.23] | 0.00 [0.00-0.00] | 0.00 [0.00-0.00] | ms/MiB |
| Warm read (again at once) | text | 0.21 [0.19-0.23] | 0.21 [0.20-0.22] | 0.00 [0.00-0.00] | 0.00 [0.00-0.04] | ms/MiB |
| Snapshot of 2 files (direct: full copy) | random | 0.31 [0.27-0.41] | 0.04 [0.04-0.04] | 0.71 [0.64-0.78] | 0.02 [0.00-0.04] | ms/MiB |
| Snapshot of 2 files (direct: full copy) | text | 0.33 [0.27-0.37] | 0.04 [0.03-0.05] | 0.75 [0.61-0.84] | 0.02 [0.00-0.10] | ms/MiB |
| Small files: copy in, then sync | tree | 0.66 [0.60-0.84] | 1.51 [1.35-1.64] | 3.09 [2.79-3.39] | 24.13 [21.06-27.21] | ms/file |
| Small files: cold read | tree | 0.07 [0.06-0.08] | 0.32 [0.26-0.38] | 0.68 [0.56-1.06] | 6.42 [5.26-7.47] | ms/file |
| Small files: warm read | tree | 0.08 [0.06-0.08] | 0.19 [0.18-0.23] | 0.35 [0.33-0.40] | 2.60 [2.49-2.92] | ms/file |
<!-- generated:cpu-macos end -->

<!-- generated:space-macos begin -->
| Data | State | Logical data, MiB | Direct, MiB | SliceFS, MiB | SliceFS / direct |
|---|---|---|---|---|---|
| random | 2 files, after fsync (SliceFS: with the write log) | 512 | 512.0 | 1,040.0 | 2.03 |
| random | 2 files + a snapshot (SliceFS: after unmount) | 1,024 | 1,024.0 | 259.8 | 0.25 |
| text | 2 files, after fsync (SliceFS: with the write log) | 512 | 512.0 | 880.0 | 1.72 |
| text | 2 files + a snapshot (SliceFS: after unmount) | 1,024 | 1,024.0 | 101.8 | 0.10 |
| tree | tree, after sync (SliceFS: with the write log) | - | 47.2 | 15.4 | 0.33 |
| tree | tree, after unmount | - | 47.2 | 12.7 | 0.27 |
<!-- generated:space-macos end -->

<!-- generated:tree-macos begin -->
| Operation | Direct files/s | SliceFS files/s | Direct MiB/s | SliceFS MiB/s | Time ratio | Direct CPU ms/file | SliceFS CPU ms/file |
|---|---|---|---|---|---|---|---|
| Small files: copy in, then sync | 1,257 | 18 | 12.4 | 0.2 | 66.57 [49.02-88.17] | 0.661 | 28.735 |
| Small files: cold read | 16,432 | 170 | 162.0 | 1.7 | 115.26 [56.57-421.19] | 0.070 | 7.414 |
| Small files: warm read | 14,409 | 436 | 142.1 | 4.3 | 38.23 [31.71-55.24] | 0.076 | 3.139 |
<!-- generated:tree-macos end -->

<!-- generated:info-macos begin -->
```text
== run-macos.sh date=2026-12-16T23:50:26Z rounds=4 mib=256 quick=0
COMMIT e122c6b1 (code; tree 55c101d9)
CMD scripts/bench/vs-direct/run-macos.sh 
HOST plat=macos os=26.2 kernel=25.2.0 cpus=32 cpu=Intel(R)_Xeon(R)_W-3245_CPU_@_3.20GHz mem_mib=196608 load=28.95
HOST plat=macos fuset=org.fuse-t.core.1.2.9 org.fuse-t.fskit.1.2.9 org.fuse-t.1.0.54  backend=fskit purge=no workfs=APFS
HOST plat=macos store_profile=default(4/8/32) compression=default pools=default
DATA params mib=256 seed=slicefs-bench-1 tree=usr/include:4000
DATA 3e5f3c8015daa3a456ac3303d238e25c6640f670eb4fb08eec3bf580192b6b1a  rand.bin
DATA ccc62aa5790ab95b2c344154fed1b68ca456e255e4f9049cd64a2bcfc972bdc4  text.bin
DATA e0a26a35b5f9d5fb1f3a519df1b2e373b8d4390039aa456636c4c6da200ea63e  tree.tar
DATA tree files=3935 apparent_kib=39735
LOAD samples: 74; first: LOAD host 23:50:20 { 29.55 37.58 39.99 }; last: LOAD host 00:26:54 { 23.26 28.06 39.07 }
failed rows: 0
```
<!-- generated:info-macos end -->

<!-- generated:break-linux-cold_read-rand begin -->
**Linux: Cold read, random data**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.889 | measured |
| Wall time, SliceFS | - | - | 3.123 | measured |
| **Gap to direct (wall)** | - | - | **2.234** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.887 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.594 | measured |
| Daemon CPU, all steps | 100% | 13.8% | 4.160 | measured |
| - Pack I/O, copies and metadata | 67.3% | 13.1% | 2.800 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 13.1% | 0.0% | 0.547 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 10.2% | 0.2% | 0.425 | derived: share x daemon CPU |
| - Other (no step matched) | 4.7% | 0.5% | 0.194 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 2.9% | 0.0% | 0.122 | derived: share x daemon CPU |
| - Index lookup | 1.6% | 0.0% | 0.065 | derived: share x daemon CPU |
| - Compression or decompression (zstd) | 0.2% | 0.0% | 0.007 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.400 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.350 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::fuse_callbacks::MountedFs>::run::<<slicefs::fuse_callbacks::MountedFs as fuser::` 36%, `storage_engine::reader::read_located_into` 34%, `<chunk_store::file::FileReader>::read_into` 8%, `<storage_engine::writer::Writer>::get_many_with` 6%.

Profile samples: 578 (Linux perf, on CPU only).
<!-- generated:break-linux-cold_read-rand end -->

<!-- generated:break-macos-cold_read-rand begin -->
**macOS: Cold read, random data**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.219 | measured |
| Wall time, SliceFS | - | - | 1.465 | measured |
| **Gap to direct (wall)** | - | - | **1.246** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.213 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.348 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 3.848 | measured |
| Daemon CPU, all steps | - | 6.3% | 1.582 | measured |
| - FUSE round trip and kernel (request receive, dispatch) | 53.6% | 0.1% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 18.5% | 5.7% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 17.6% | 0.1% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 3.7% | 0.0% | - | sample: on CPU or in a system call |
| - Thread hand-off (futex, scheduler) | 3.3% | 0.0% | - | sample: on CPU or in a system call |
| - Index lookup | 1.8% | 0.0% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 1.5% | 0.4% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `storage_engine::reader::read_located_into` 76%, `Nt5a::raw_vec::RawVecInner::finish_grow::chunk_store` 4%, `slicefs::fuset_watch::is_mounted` 4%, `Nt5a::raw_vec::RawVecInner::finish_grow::storage_engine` 2%.

Profile samples: 788 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-cold_read-rand end -->

<!-- generated:break-linux-cold_read-text begin -->
**Linux: Cold read, text data**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 1.203 | measured |
| Wall time, SliceFS | - | - | 3.771 | measured |
| **Gap to direct (wall)** | - | - | **2.568** | measured |
| Client CPU, direct (user + kernel) | - | - | 1.199 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.555 | measured |
| Daemon CPU, all steps | 100% | 5.6% | 5.742 | measured |
| - Compression or decompression (zstd) | 34.0% | 0.2% | 1.951 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 29.2% | 0.4% | 1.677 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 22.6% | 4.7% | 1.297 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 7.4% | 0.0% | 0.425 | derived: share x daemon CPU |
| - Other (no step matched) | 2.4% | 0.4% | 0.140 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 2.0% | 0.0% | 0.117 | derived: share x daemon CPU |
| - Index lookup | 1.9% | 0.0% | 0.112 | derived: share x daemon CPU |
| - Reply to the kernel | 0.4% | 0.0% | 0.022 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.400 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.350 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `storage_engine::reader::read_located_into` 17%, `<storage_engine::writer::Writer>::get` 16%, `<slicefs::filesystem::SliceFsFilesystem>::read_root_out` 12%, `<storage_engine::writer::Writer>::get_many_with` 10%.

Profile samples: 1027 (Linux perf, on CPU only).
<!-- generated:break-linux-cold_read-text end -->

<!-- generated:break-macos-cold_read-text begin -->
**macOS: Cold read, text data**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.219 | measured |
| Wall time, SliceFS | - | - | 1.580 | measured |
| **Gap to direct (wall)** | - | - | **1.361** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.209 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.346 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 4.551 | measured |
| Daemon CPU, all steps | - | 9.0% | 4.414 | measured |
| - Compression or decompression (zstd) | 51.5% | 0.0% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 21.5% | 0.0% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 11.3% | 0.2% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 10.7% | 8.0% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 1.7% | 0.8% | - | sample: on CPU or in a system call |
| - Index lookup | 1.3% | 0.0% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 1.3% | 0.0% | - | sample: on CPU or in a system call |
| - Thread hand-off (futex, scheduler) | 0.6% | 0.0% | - | sample: on CPU or in a system call |
| - Reply to the kernel | 0.1% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `N::storage_engine::reader::Decode::put` 67%, `slicefs::fuset_watch::is_mounted` 9%, `storage_engine::reader::read_located_into` 7%, `N::storage_engine::codecs::Codecs::decompress_into` 3%.

Profile samples: 1239 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-cold_read-text end -->

<!-- generated:break-linux-warm_read-rand begin -->
**Linux: Warm read, random data**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.178 | measured |
| Wall time, SliceFS | - | - | 2.148 | measured |
| **Gap to direct (wall)** | - | - | **1.971** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.178 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.684 | measured |
| Daemon CPU, all steps | 100% | 22.2% | 2.910 | measured |
| - Pack I/O, copies and metadata | 41.2% | 21.8% | 1.199 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 24.1% | 0.0% | 0.701 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 24.1% | 0.0% | 0.701 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 4.6% | 0.0% | 0.135 | derived: share x daemon CPU |
| - Index lookup | 2.8% | 0.0% | 0.081 | derived: share x daemon CPU |
| - Other (no step matched) | 2.8% | 0.5% | 0.081 | derived: share x daemon CPU |
| - Compression or decompression (zstd) | 0.5% | 0.0% | 0.013 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.400 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.350 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::fuse_callbacks::MountedFs>::run::<<slicefs::fuse_callbacks::MountedFs as fuser::` 42%, `storage_engine::reader::read_located_into` 31%, `<chunk_store::file::FileReader>::read_into` 6%, `<metadata::pmap::MapTree<u64, slicefs_traits::key::ObjectKey>>::read_with_generation` 4%.

Profile samples: 216 (Linux perf, on CPU only).
<!-- generated:break-linux-warm_read-rand end -->

<!-- generated:break-macos-warm_read-rand begin -->
**macOS: Warm read, random data**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.221 | measured |
| Wall time, SliceFS | - | - | 0.232 | measured |
| **Gap to direct (wall)** | - | - | **0.012** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.213 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.217 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 0.000 | measured |
| Daemon CPU, all steps | - | 13.3% | 0.000 | measured |
| - Other (no step matched) | 86.7% | 13.3% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 13.3% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `slicefs::fuset_watch::is_mounted` 100%.

Profile samples: 15 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-warm_read-rand end -->

<!-- generated:break-linux-warm_read-text begin -->
**Linux: Warm read, text data**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.170 | measured |
| Wall time, SliceFS | - | - | 3.412 | measured |
| **Gap to direct (wall)** | - | - | **3.242** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.170 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.678 | measured |
| Daemon CPU, all steps | 100% | 6.8% | 5.176 | measured |
| - Compression or decompression (zstd) | 47.2% | 0.0% | 2.442 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 17.0% | 6.1% | 0.882 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 14.1% | 0.5% | 0.732 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 10.2% | 0.0% | 0.529 | derived: share x daemon CPU |
| - Other (no step matched) | 3.9% | 0.2% | 0.203 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 3.9% | 0.0% | 0.203 | derived: share x daemon CPU |
| - Index lookup | 3.4% | 0.0% | 0.176 | derived: share x daemon CPU |
| - Reply to the kernel | 0.2% | 0.0% | 0.009 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.400 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.350 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::fuse_callbacks::MountedFs>::run::<<slicefs::fuse_callbacks::MountedFs as fuser::` 20%, `storage_engine::reader::read_located_into` 20%, `<chunk_store::file::FileReader>::read_into` 15%, `<metadata::pmap::MapTree<u64, slicefs_traits::key::ObjectKey>>::read_with_generation` 10%.

Profile samples: 587 (Linux perf, on CPU only).
<!-- generated:break-linux-warm_read-text end -->

<!-- generated:break-macos-warm_read-text begin -->
**macOS: Warm read, text data**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.221 | measured |
| Wall time, SliceFS | - | - | 0.223 | measured |
| **Gap to direct (wall)** | - | - | **0.002** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.213 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.207 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 0.000 | measured |
| Daemon CPU, all steps | - | 25.0% | 0.000 | measured |
| - Other (no step matched) | 100.0% | 25.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `slicefs::fuset_watch::is_mounted` 100%.

Profile samples: 8 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-warm_read-text end -->

<!-- generated:break-linux-cold_write-rand begin -->
**Linux: Cold write (new data), random**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 2.348 | measured |
| Wall time, SliceFS | - | - | 29.191 | measured |
| **Gap to direct (wall)** | - | - | **26.844** | measured |
| Client CPU, direct (user + kernel) | - | - | 2.238 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.648 | measured |
| Daemon CPU, all steps | 100% | 28.3% | 18.496 | measured |
| - Pack I/O, copies and metadata | 29.7% | 12.4% | 5.494 | derived: share x daemon CPU |
| - Write log (WAL) and fsync | 25.7% | 13.9% | 4.761 | derived: share x daemon CPU |
| - Compression or decompression (zstd) | 23.7% | 0.5% | 4.375 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 8.1% | 0.0% | 1.492 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 5.6% | 0.3% | 1.032 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 3.2% | 0.0% | 0.597 | derived: share x daemon CPU |
| - Other (no step matched) | 2.3% | 1.3% | 0.423 | derived: share x daemon CPU |
| - Index lookup | 1.5% | 0.0% | 0.273 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 0.3% | 0.0% | 0.050 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.812 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.200 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<metadata::wal::journal::JournalLog>::append` 15%, `<slicefs::oplog::Record>::encode` 15%, `<slicefs::filesystem::SliceFsFilesystem>::write_in_cell` 11%, `<slicefs::fuse_callbacks::MountedFs as fuser::Filesystem>::write` 10%.

Profile samples: 1488 (Linux perf, on CPU only).
<!-- generated:break-linux-cold_write-rand end -->

<!-- generated:break-macos-cold_write-rand begin -->
**macOS: Cold write (new data), random**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.893 | measured |
| Wall time, SliceFS | - | - | 10.604 | measured |
| **Gap to direct (wall)** | - | - | **9.711** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.791 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.793 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 4.766 | measured |
| Daemon CPU, all steps | - | 3.2% | 8.242 | measured |
| - Thread hand-off (futex, scheduler) | 42.2% | 0.0% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 19.3% | 0.7% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 13.8% | 0.8% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 10.1% | 1.1% | - | sample: on CPU or in a system call |
| - Compression or decompression (zstd) | 8.8% | 0.4% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 3.4% | 0.0% | - | sample: on CPU or in a system call |
| - Chunking (FastCDC) | 1.7% | 0.1% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 0.5% | 0.0% | - | sample: on CPU or in a system call |
| - Index lookup | 0.3% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `metadata::wal::journal::JournalLog::drain_held` 21%, `slicefs::filesystem::SliceFsFilesystem::stream_step_in` 13%, `zstd::bulk::compressor::Compressor::compress` 12%, `core::ptr::drop_in_place::slicefs::content::Stream` 10%.

Profile samples: 7157 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-cold_write-rand end -->

<!-- generated:break-linux-cold_write-text begin -->
**Linux: Cold write (new data), text**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 3.256 | measured |
| Wall time, SliceFS | - | - | 24.703 | measured |
| **Gap to direct (wall)** | - | - | **21.447** | measured |
| Client CPU, direct (user + kernel) | - | - | 2.299 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.820 | measured |
| Daemon CPU, all steps | 100% | 19.0% | 21.074 | measured |
| - Compression or decompression (zstd) | 59.2% | 0.6% | 12.480 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 15.7% | 8.8% | 3.318 | derived: share x daemon CPU |
| - Write log (WAL) and fsync | 13.0% | 8.4% | 2.738 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 3.6% | 0.1% | 0.769 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 3.5% | 0.0% | 0.748 | derived: share x daemon CPU |
| - Other (no step matched) | 1.9% | 1.0% | 0.400 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 1.8% | 0.0% | 0.379 | derived: share x daemon CPU |
| - Index lookup | 0.7% | 0.0% | 0.147 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 0.4% | 0.0% | 0.095 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.812 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.200 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<metadata::wal::journal::JournalLog>::append` 17%, `<slicefs::filesystem::SliceFsFilesystem>::write_in_cell` 15%, `<chunk_store::file::FileWriter>::write` 12%, `<slicefs::oplog::Record>::encode` 12%.

Profile samples: 2001 (Linux perf, on CPU only).
<!-- generated:break-linux-cold_write-text end -->

<!-- generated:break-macos-cold_write-text begin -->
**macOS: Cold write (new data), text**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.850 | measured |
| Wall time, SliceFS | - | - | 12.693 | measured |
| **Gap to direct (wall)** | - | - | **11.844** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.811 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.766 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 4.570 | measured |
| Daemon CPU, all steps | - | 2.1% | 12.656 | measured |
| - Thread hand-off (futex, scheduler) | 35.9% | 0.0% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 22.5% | 0.4% | - | sample: on CPU or in a system call |
| - Compression or decompression (zstd) | 20.4% | 0.2% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 9.4% | 0.7% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 7.2% | 0.7% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 1.9% | 0.0% | - | sample: on CPU or in a system call |
| - Chunking (FastCDC) | 1.6% | 0.1% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 0.8% | 0.0% | - | sample: on CPU or in a system call |
| - Index lookup | 0.4% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `metadata::wal::journal::JournalLog::drain_held` 13%, `zstd::bulk::compressor::Compressor::compress` 12%, `alloc::sync::Arc::vec::Vec::drop_slow::storage_engine` 10%, `Nt14s::writer::Writer::put_as` 9%.

Profile samples: 8469 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-cold_write-text end -->

<!-- generated:break-linux-warm_write-rand begin -->
**Linux: Warm write (duplicate data), random**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 3.066 | measured |
| Wall time, SliceFS | - | - | 30.309 | measured |
| **Gap to direct (wall)** | - | - | **27.242** | measured |
| Client CPU, direct (user + kernel) | - | - | 2.744 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.176 | measured |
| Daemon CPU, all steps | 100% | 43.3% | 19.766 | measured |
| - Write log (WAL) and fsync | 33.7% | 17.3% | 6.658 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 28.3% | 19.7% | 5.588 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 10.1% | 0.2% | 2.001 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 8.2% | 0.0% | 1.621 | derived: share x daemon CPU |
| - Other (no step matched) | 8.2% | 6.1% | 1.621 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 8.0% | 0.0% | 1.587 | derived: share x daemon CPU |
| - Index lookup | 3.5% | 0.0% | 0.690 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.812 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.200 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::filesystem::SliceFsFilesystem>::write_in_cell` 21%, `<metadata::wal::journal::JournalLog>::append` 12%, `<[&[u8]] as alloc::slice::Concat<u8>>::concat` 10%, `<chunk_store::file::FileWriter>::write` 10%.

Profile samples: 573 (Linux perf, on CPU only).
<!-- generated:break-linux-warm_write-rand end -->

<!-- generated:break-macos-warm_write-rand begin -->
**macOS: Warm write (duplicate data), random**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 1.129 | measured |
| Wall time, SliceFS | - | - | 4.031 | measured |
| **Gap to direct (wall)** | - | - | **2.902** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.803 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.842 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 4.531 | measured |
| Daemon CPU, all steps | - | 6.0% | 4.004 | measured |
| - Thread hand-off (futex, scheduler) | 62.2% | 0.0% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 18.1% | 1.6% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 6.1% | 0.9% | - | sample: on CPU or in a system call |
| - Chunking (FastCDC) | 4.3% | 0.1% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 3.9% | 0.0% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 3.9% | 3.2% | - | sample: on CPU or in a system call |
| - Index lookup | 0.8% | 0.0% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 0.8% | 0.1% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `metadata::wal::journal::JournalLog::drain_held` 20%, `slicefs::filesystem::SliceFsFilesystem::stream_step_in` 19%, `core::ptr::drop_in_place::slicefs::content::Stream` 12%, `other` 12%.

Profile samples: 3121 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-warm_write-rand end -->

<!-- generated:break-linux-warm_write-text begin -->
**Linux: Warm write (duplicate data), text**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 3.650 | measured |
| Wall time, SliceFS | - | - | 10.027 | measured |
| **Gap to direct (wall)** | - | - | **6.377** | measured |
| Client CPU, direct (user + kernel) | - | - | 1.754 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.480 | measured |
| Daemon CPU, all steps | 100% | 36.2% | 7.949 | measured |
| - Write log (WAL) and fsync | 47.7% | 18.0% | 3.795 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 21.4% | 15.2% | 1.698 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 9.7% | 0.2% | 0.772 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 7.6% | 0.0% | 0.605 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 5.5% | 0.0% | 0.437 | derived: share x daemon CPU |
| - Other (no step matched) | 5.5% | 2.9% | 0.437 | derived: share x daemon CPU |
| - Index lookup | 2.3% | 0.0% | 0.180 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 0.3% | 0.0% | 0.026 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.812 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.200 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::oplog::Record>::encode` 16%, `<slicefs::filesystem::SliceFsFilesystem>::write_in_cell` 14%, `<metadata::wal::journal::JournalLog>::append` 14%, `<slicefs::fuse_callbacks::MountedFs as fuser::Filesystem>::write` 12%.

Profile samples: 618 (Linux perf, on CPU only).
<!-- generated:break-linux-warm_write-text end -->

<!-- generated:break-macos-warm_write-text begin -->
**macOS: Warm write (duplicate data), text**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.938 | measured |
| Wall time, SliceFS | - | - | 3.701 | measured |
| **Gap to direct (wall)** | - | - | **2.764** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.871 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.816 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 4.570 | measured |
| Daemon CPU, all steps | - | 3.1% | 4.004 | measured |
| - Write log (WAL) and fsync | 67.2% | 1.0% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 19.1% | 1.1% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 4.6% | 0.8% | - | sample: on CPU or in a system call |
| - Thread hand-off (futex, scheduler) | 3.3% | 0.0% | - | sample: on CPU or in a system call |
| - Chunking (FastCDC) | 2.1% | 0.1% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 2.1% | 0.1% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 1.1% | 0.0% | - | sample: on CPU or in a system call |
| - Index lookup | 0.5% | 0.0% | - | sample: on CPU or in a system call |
| - Reply to the kernel | 0.0% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `metadata::wal::journal::JournalLog::drain_held` 25%, `other` 21%, `alloc::sync::Arc::vec::Vec::drop_slow::storage_engine` 13%, `slicefs::fuset_watch::is_mounted` 7%.

Profile samples: 6001 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-warm_write-text end -->

<!-- generated:break-linux-tree_copy-tree begin -->
**Linux: Small files: copy in**

| Item | Share of daemon CPU | Of which memory work | ms/file | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 1.085 | measured |
| Wall time, SliceFS | - | - | 0.874 | measured |
| **Gap to direct (wall)** | - | - | **-0.212** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.176 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.228 | measured |
| Daemon CPU, all steps | 100% | 20.5% | 0.459 | measured |
| - Compression or decompression (zstd) | 23.6% | 6.2% | 0.108 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 16.9% | 7.0% | 0.078 | derived: share x daemon CPU |
| - Write log (WAL) and fsync | 16.5% | 4.9% | 0.076 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 15.4% | 0.0% | 0.070 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 14.0% | 0.0% | 0.064 | derived: share x daemon CPU |
| - Other (no step matched) | 8.9% | 2.1% | 0.041 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 2.1% | 0.4% | 0.010 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 1.7% | 0.0% | 0.008 | derived: share x daemon CPU |
| - Index lookup | 0.4% | 0.0% | 0.002 | derived: share x daemon CPU |
| - Reply to the kernel | 0.4% | 0.0% | 0.002 | derived: share x daemon CPU |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<zstd::bulk::compressor::Compressor>::compress` 30%, `<storage_engine::writer::Writer>::store_in` 21%, `<storage::journal::FileJournal as storage::Journal>::append` 10%, `<slicefs::oplog::Record>::encode` 8%.

Profile samples: 762 (Linux perf, on CPU only).
<!-- generated:break-linux-tree_copy-tree end -->

<!-- generated:break-macos-tree_copy-tree begin -->
**macOS: Small files: copy in**

| Item | Share of busy daemon samples | Of which memory work | ms/file | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.840 | measured |
| Wall time, SliceFS | - | - | 55.052 | measured |
| **Gap to direct (wall)** | - | - | **54.212** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.661 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.515 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 24.133 | measured |
| Daemon CPU, all steps | - | 0.3% | 3.086 | measured |
| - Write log (WAL) and fsync | 97.6% | 0.0% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 1.2% | 0.1% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 0.5% | 0.0% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 0.4% | 0.1% | - | sample: on CPU or in a system call |
| - Compression or decompression (zstd) | 0.2% | 0.0% | - | sample: on CPU or in a system call |
| - Chunking (FastCDC) | 0.1% | 0.0% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 0.1% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `N::core::iter::adapters::flatten::FlatMap::slice::iter::Iter::chunk_store::sync::Mutex::st` 20%, `slicefs::fuset_watch::is_mounted` 20%, `N::metadata::store::DictMetadataStore::lookup_name` 10%, `chunk_store::file::FileWriter::put_node` 10%.

Profile samples: 3480 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-tree_copy-tree end -->

<!-- generated:break-linux-tree_cold_read-tree begin -->
**Linux: Small files: cold read**

| Item | Share of daemon CPU | Of which memory work | ms/file | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.077 | measured |
| Wall time, SliceFS | - | - | 0.347 | measured |
| **Gap to direct (wall)** | - | - | **0.270** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.077 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.099 | measured |
| Daemon CPU, all steps | 100% | 5.3% | 0.221 | measured |
| - FUSE round trip and kernel (request receive, dispatch) | 29.6% | 0.9% | 0.065 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 25.4% | 0.0% | 0.056 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 20.6% | 3.3% | 0.045 | derived: share x daemon CPU |
| - Other (no step matched) | 13.3% | 1.1% | 0.029 | derived: share x daemon CPU |
| - Compression or decompression (zstd) | 7.5% | 0.0% | 0.017 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 1.8% | 0.0% | 0.004 | derived: share x daemon CPU |
| - Index lookup | 1.5% | 0.0% | 0.003 | derived: share x daemon CPU |
| - Reply to the kernel | 0.4% | 0.0% | 0.001 | derived: share x daemon CPU |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<fuser::channel::ChannelSender>::send` 17%, `<metadata::pmap::MapTree<u64, slicefs_traits::key::ObjectKey>>::read_with_generation` 7%, `<slicefs::fuse_callbacks::MountedFs as fuser::Filesystem>::release` 7%, `<slicefs::fuse_callbacks::MountedFs>::run::<<slicefs::fuse_callbacks::MountedFs as fuser::` 7%.

Profile samples: 548 (Linux perf, on CPU only).
<!-- generated:break-linux-tree_cold_read-tree end -->

<!-- generated:break-macos-tree_cold_read-tree begin -->
**macOS: Small files: cold read**

| Item | Share of busy daemon samples | Of which memory work | ms/file | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.063 | measured |
| Wall time, SliceFS | - | - | 5.887 | measured |
| **Gap to direct (wall)** | - | - | **5.824** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.070 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.316 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 6.421 | measured |
| Daemon CPU, all steps | - | 12.0% | 0.677 | measured |
| - FUSE round trip and kernel (request receive, dispatch) | 53.4% | 2.6% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 21.4% | 6.4% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 19.5% | 2.6% | - | sample: on CPU or in a system call |
| - Thread hand-off (futex, scheduler) | 3.4% | 0.0% | - | sample: on CPU or in a system call |
| - Reply to the kernel | 1.5% | 0.4% | - | sample: on CPU or in a system call |
| - Index lookup | 0.4% | 0.0% | - | sample: on CPU or in a system call |
| - Compression or decompression (zstd) | 0.4% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `N::metadata::store::DictMetadataStore::lookup_name` 22%, `prolly::tree::get_in` 12%, `slicefs::fuset_watch::is_mounted` 12%, `fuser::channel::ChannelSender::send` 9%.

Profile samples: 266 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).
<!-- generated:break-macos-tree_cold_read-tree end -->

<!-- generated:syscalls-linux begin -->
| Run | Unit | Total calls/unit | read | writev | write | pread64 | pwrite64 | fsync | fdatasync | futex | Other | fsync+fdatasync wall, ms/unit |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| cold_read.rand | MiB | 81.4 | 14.2 | 8.0 | 0.0 | 16.5 | 0.0 | 0.0 | 0.0 | 28.6 | 14.1 | 0.000 |
| cold_read.text | MiB | 74.4 | 13.9 | 8.0 | 0.0 | 16.8 | 0.0 | 0.0 | 0.0 | 27.1 | 8.6 | 0.000 |
| cold_write.rand | MiB | 33.6 | 4.0 | 2.0 | 0.5 | 0.0 | 2.0 | 0.1 | 0.0 | 6.6 | 18.3 | 3.706 |
| cold_write.text | MiB | 33.1 | 4.0 | 2.0 | 0.3 | 0.0 | 2.0 | 0.0 | 0.0 | 6.7 | 18.0 | 10.213 |
| direct_cold_read.rand | MiB | 2.2 | 1.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.2 | 0.000 |
| direct_cold_read.text | MiB | 2.2 | 1.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.2 | 0.000 |
| direct_cold_write.rand | MiB | 2.2 | 1.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.2 | 1.465 |
| direct_cold_write.text | MiB | 2.2 | 1.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.2 | 1.693 |
| tree_cold_read | file | 39.1 | 9.5 | 5.3 | 0.0 | 3.1 | 0.0 | 0.0 | 0.0 | 16.7 | 4.5 | 0.000 |
| tree_copy | file | 50.6 | 11.4 | 6.1 | 0.0 | 0.0 | 8.1 | 0.0 | 0.0 | 19.1 | 5.8 | 0.145 |
| warm_read.rand | MiB | 81.0 | 13.9 | 8.0 | 0.0 | 16.5 | 0.0 | 0.0 | 0.0 | 28.6 | 14.0 | 0.000 |
| warm_read.text | MiB | 73.5 | 13.6 | 8.0 | 0.0 | 16.8 | 0.0 | 0.0 | 0.0 | 26.8 | 8.3 | 0.000 |
| warm_write.rand | MiB | 29.8 | 4.1 | 2.0 | 0.0 | 0.0 | 2.0 | 0.0 | 0.0 | 6.6 | 15.1 | 21.122 |
| warm_write.text | MiB | 29.5 | 4.0 | 2.0 | 0.1 | 0.0 | 2.0 | 0.0 | 0.0 | 6.4 | 14.9 | 3.716 |
<!-- generated:syscalls-linux end -->

