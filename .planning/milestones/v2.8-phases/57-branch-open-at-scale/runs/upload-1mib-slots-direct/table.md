# First commit A/B

- runs: 12; commit: ab76c519 (dirty tree: False)
- machine: macos x86_64, 32 cores, Intel(R) Xeon(R) W-3245 CPU @ 3.20GHz, 206158430208 bytes RAM
- bytes: [1073741824]; backend: ['mem']

| delay ms | jobs | large slots | background uploads | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 40 | 1 | 8 | default | 256/512/1024 | 6005 [5977-6060] | 1025/1027 differs | 8 | 9 | 8 | 1024 | 1024 | 27.8-30.0 | 3 |
| 40 | 1 | 32 | default | 256/512/1024 | 2077 [1984-2181] | 1025/1027 differs | 30/32 differs | 31/33 differs | 30/32 differs | 1024 | 1024 | 29.4-30.8 | 3 |
| 40 | 4 | 8 | default | 256/512/1024 | 5970 [5958-5986] | 1025 | 8 | 9 | 8 | 1024 | 1024 | 27.7-29.8 | 3 |
| 40 | 4 | 32 | default | 256/512/1024 | 1673 [1670-1760] | 1025/1027 differs | 32 | 33 | 32 | 1024 | 1024 | 27.8-29.7 | 3 |

Ratio of the median first-commit time of 256/1024/4096 to the one of 4/8/32, at the same delay, jobs, large slots and background uploads.

| delay ms | jobs | large slots | background uploads | median ms 4/8/32 | median ms 256/1024/4096 | ratio |
|---|---|---|---|---|---|---|
