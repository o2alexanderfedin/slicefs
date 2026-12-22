# First commit A/B

- runs: 24; commit: e1c47970 (dirty tree: False)
- machine: macos x86_64, 32 cores, Intel(R) Xeon(R) W-3245 CPU @ 3.20GHz, 206158430208 bytes RAM
- bytes: [268435456]; backend: ['dir']

| delay ms | jobs | large slots | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 1 | default | 4/8/32 | 1792 [1788-1839] | 10 | 1 | 2 | 1 | 24658 | 9 | 16.3-17.6 | 3 |
| 0 | 1 | default | 256/1024/4096 | 9902 [9892-10238] | 143 | 1 | 2 | 1 | 220 | 142 | 16.3-17.7 | 3 |
| 0 | 4 | default | 4/8/32 | 1113 [1095-1192] | 11 | 2 | 4/5 differs | 3/4 differs | 24686 | 10 | 16.9-17.7 | 3 |
| 0 | 4 | default | 256/1024/4096 | 10427 [10421-10515] | 153 | 1/2 differs | 5 | 4 | 210 | 152 | 16.7-17.9 | 3 |
| 40 | 1 | default | 4/8/32 | 2439 [2228-2464] | 10 | 1 | 2 | 1 | 24658 | 9 | 17.3-17.9 | 3 |
| 40 | 1 | default | 256/1024/4096 | 16956 [16649-17043] | 143/145 differs | 1 | 2 | 1 | 220 | 142 | 15.9-17.9 | 3 |
| 40 | 4 | default | 4/8/32 | 1556 [1442-1738] | 11 | 2 | 3/4/5 differs | 2/3/4 differs | 24686 | 10 | 15.9-17.6 | 3 |
| 40 | 4 | default | 256/1024/4096 | 17643 [17560-17754] | 153 | 1/2 differs | 5 | 4 | 210 | 152 | 15.2-17.4 | 3 |

Ratio of the median first-commit time of 256/1024/4096 to the one of 4/8/32, at the same delay, jobs and large slots.

| delay ms | jobs | large slots | median ms 4/8/32 | median ms 256/1024/4096 | ratio |
|---|---|---|---|---|---|
| 0 | 1 | default | 1792 | 9902 | 5.53 |
| 0 | 4 | default | 1113 | 10427 | 9.37 |
| 40 | 1 | default | 2439 | 16956 | 6.95 |
| 40 | 4 | default | 1556 | 17643 | 11.34 |
