# First commit A/B

- runs: 12; commit: ab76c519 (dirty tree: False)
- machine: macos x86_64, 32 cores, Intel(R) Xeon(R) W-3245 CPU @ 3.20GHz, 206158430208 bytes RAM
- bytes: [1073741824]; backend: ['mem']

| delay ms | jobs | large slots | background uploads | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 40 | 1 | 8 | default | 256/512/1024 | 5158 [4925-6315] | 213 | 8 | 10 | 9 | 1585 | 212 | 22.0-23.5 | 3 |
| 40 | 1 | 32 | default | 256/512/1024 | 4874 [4792-5006] | 213 | 8/9 differs | 11 | 10 | 1585 | 212 | 22.0-23.3 | 3 |
| 40 | 4 | 8 | default | 256/512/1024 | 2008 [1996-2015] | 186 | 10 | 13 | 12 | 1632 | 185 | 21.7-24.0 | 3 |
| 40 | 4 | 32 | default | 256/512/1024 | 2067 [1934-2444] | 186 | 10/13/17 differs | 14/16/21 differs | 13/15/20 differs | 1632 | 185 | 22.1-24.0 | 3 |

Ratio of the median first-commit time of 256/1024/4096 to the one of 4/8/32, at the same delay, jobs, large slots and background uploads.

| delay ms | jobs | large slots | background uploads | median ms 4/8/32 | median ms 256/1024/4096 | ratio |
|---|---|---|---|---|---|---|
