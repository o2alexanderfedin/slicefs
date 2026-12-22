# First commit A/B

- runs: 6; commit: ab76c519 (dirty tree: False)
- machine: macos x86_64, 32 cores, Intel(R) Xeon(R) W-3245 CPU @ 3.20GHz, 206158430208 bytes RAM
- bytes: [1073741824]; backend: ['mem']

| delay ms | jobs | large slots | background uploads | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 40 | 4 | default | default | 4/8/32 | 2513 [2438-2792] | 35 | 2 | 5 | 4 | 98779 | 34 | 23.0-24.7 | 3 |
| 40 | 4 | default | default | 256/1024/4096 | 4008 [3994-4010] | 577 | 8/9 differs | 11 | 10 | 846 | 576 | 23.0-24.7 | 3 |

Ratio of the median first-commit time of 256/1024/4096 to the one of 4/8/32, at the same delay, jobs, large slots and background uploads.

| delay ms | jobs | large slots | background uploads | median ms 4/8/32 | median ms 256/1024/4096 | ratio |
|---|---|---|---|---|---|---|
| 40 | 4 | default | default | 2513 | 4008 | 1.60 |
