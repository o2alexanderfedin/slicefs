# First commit A/B

- runs: 12; commit: 9b8f7f3b (dirty tree: False)
- machine: macos x86_64, 32 cores, Intel(R) Xeon(R) W-3245 CPU @ 3.20GHz, 206158430208 bytes RAM
- bytes: [1073741824]; backend: ['mem']

| delay ms | jobs | large slots | background uploads | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 40 | 1 | default | default | 4/8/32 | 7871 [6722-8985] | 34 | 1 | 2 | 1 | 98398 | 33 | 39.7-52.4 | 3 |
| 40 | 1 | default | default | 256/1024/4096 | 4658 [4656-4831] | 573 | 8 | 10 | 9 | 842 | 572 | 39.7-46.2 | 3 |
| 40 | 4 | default | default | 4/8/32 | 3876 [3040-3908] | 35 | 2 | 5 | 4 | 98779 | 34 | 42.1-49.9 | 3 |
| 40 | 4 | default | default | 256/1024/4096 | 4156 [4141-4208] | 577 | 8 | 11/13 differs | 10/12 differs | 846 | 576 | 41.0-52.4 | 3 |

Ratio of the median first-commit time of 256/1024/4096 to the one of 4/8/32, at the same delay, jobs, large slots and background uploads.

| delay ms | jobs | large slots | background uploads | median ms 4/8/32 | median ms 256/1024/4096 | ratio |
|---|---|---|---|---|---|---|
| 40 | 1 | default | default | 7871 | 4658 | 0.59 |
| 40 | 4 | default | default | 3876 | 4156 | 1.07 |
