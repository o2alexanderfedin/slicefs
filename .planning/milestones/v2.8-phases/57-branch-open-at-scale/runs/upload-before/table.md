# First commit A/B

- runs: 24; commit: b535b229 (dirty tree: False)
- machine: macos x86_64, 32 cores, Intel(R) Xeon(R) W-3245 CPU @ 3.20GHz, 206158430208 bytes RAM
- bytes: [1073741824]; backend: ['mem']

| delay ms | jobs | large slots | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 1 | default | 4/8/32 | 3999 [3422-4169] | 34 | 1 | 2 | 1 | 98398 | 33 | 18.1-19.0 | 3 |
| 0 | 1 | default | 256/1024/4096 | 3639 [3338-3877] | 573 | 1 | 2 | 1 | 842 | 572 | 18.1-19.0 | 3 |
| 0 | 4 | default | 4/8/32 | 1957 [1846-2001] | 35 | 1 | 5 | 4 | 98779 | 34 | 18.2-19.0 | 3 |
| 0 | 4 | default | 256/1024/4096 | 3042 [2622-3066] | 577/579 differs | 1 | 5 | 4 | 846 | 576 | 18.2-19.0 | 3 |
| 40 | 1 | default | 4/8/32 | 5705 [5153-5882] | 34 | 1 | 2 | 1 | 98398 | 33 | 17.9-18.9 | 3 |
| 40 | 1 | default | 256/1024/4096 | 30741 [30374-30746] | 573 | 1 | 2 | 1 | 842 | 572 | 17.3-18.9 | 3 |
| 40 | 4 | default | 4/8/32 | 2380 [2205-2920] | 35 | 2 | 5 | 4 | 98779 | 34 | 17.2-18.4 | 3 |
| 40 | 4 | default | 256/1024/4096 | 30019 [29845-30282] | 577 | 1 | 5 | 4 | 846 | 576 | 14.8-18.4 | 3 |

Ratio of the median first-commit time of 256/1024/4096 to the one of 4/8/32, at the same delay, jobs and large slots.

| delay ms | jobs | large slots | median ms 4/8/32 | median ms 256/1024/4096 | ratio |
|---|---|---|---|---|---|
| 0 | 1 | default | 3999 | 3639 | 0.91 |
| 0 | 4 | default | 1957 | 3042 | 1.55 |
| 40 | 1 | default | 5705 | 30741 | 5.39 |
| 40 | 4 | default | 2380 | 30019 | 12.61 |
