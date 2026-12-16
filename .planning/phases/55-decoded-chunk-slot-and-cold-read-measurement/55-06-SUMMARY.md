---
phase: 55-decoded-chunk-slot-and-cold-read-measurement
plan: 06
subsystem: docs / read path measurement
status: complete
tags: [docs, cold-read, linux, macos, fskit, READ-05]
requires: [55-04, 55-05]
provides: [io-performance.md section 8.2b]
affects: []
tech-stack:
  added: []
  patterns: [each SliceFS row next to a direct read of the same file at the same time]
key-files:
  created: []
  modified:
    - docs/research/io-performance.md
decisions:
  - "The main tables of 8.2b use the default 4/8/32 KiB profile; the 16 MiB rows are only evidence that the slot works (owner, 2026-12-16)"
  - "The 16 MiB pools = false rows after R1 are marked as measured before the fix of plan 55-07 (no GitHub issue exists for that fix)"
  - "macOS 16 MiB memory growth and the slot hit rate of about 50% are known limits measured at 7437bf9c"
metrics:
  duration: "about 40 min"
  completed: 2026-12-16
estimate:
  tokens: 60000
  tasks: 2
actuals:
  tokens: 9000
  tasks: 2
  commits: 1
plan_head_before: 7437bf9c10af6a79c3dd0d45b8e81a88058c328e
plan_head_after: d728e155
---

# Phase 55 Plan 06: Cold reads after R1 on the page Summary

Section 8.2b of `docs/research/io-performance.md` gives the cold reads after R1. Each row sits next to a direct read of the same file at the same time. With the default 4/8/32 KiB profile, R1 lowers the writer-mount CPU a little (2.5 against 3.0 ms/MiB random, 3.8 against 4.2 text, the same in each round); the read-only mount and the `pools = false` rows are about equal, and the MiB/s differences are below the noise. The target of about 1 ms/MiB is not met. The 16 MiB rows show that the slot works: about 95% of the lookups hit on Linux. The page also has the first macOS FSKit baseline and its known limits.

## What changed on the page

- New `### 8.2b Cold reads after R1 (measured)`, after 8.2a:
  - Linux main table: the default 4/8/32 KiB profile, 8 rows (random/text, `pools` true/false, after R1/before). Each row has the direct MiB/s, the writer mount MiB/s and ms/MiB, the read-only mount MiB/s, ms/MiB and peak RSS, and the time ratio against the direct read.
  - Method list, comparison with 8.2 "Today, cold, 1 MiB" and 9.7 slice 1, and the target verdict for each corpus with both CPU numbers.
  - Secondary table "Evidence that the slot works (Linux, 16 MiB chunks)", with the slot counters, the 55-02 decode counts (1 against 128), and the note that the after/before gain is all of R1, not the slot only.
  - macOS main table (4/8/32 KiB, 4 rows) with method, then "Known limits on macOS with 16 MiB chunks (measured at commit `7437bf9c`)": a 4-row table, the memory growth with file size and the slot hit rate of about half.
- 8.3: the "no macOS baseline yet" sentence now points to 8.2b.
- 9.3: the "Today" cell of "Decoded chunk slot" describes the Phase 55 slot (one per inode, shared, only for a chunk larger than the request, 64 MiB for all files, on with both values of `pools`). The last part is the behavior after plan 55-07 on `feature/55-chunk-slot`, the merge target.
- 9.7: the slice 2 line points to 8.2b.
- The old rows of 2.1, 2.2, 8.2 and 9.7 are unchanged.

## Target verdict (after R1, `pools = true`)

| Platform | Profile | Corpus | Writer mount ms/MiB | Read-only mount ms/MiB | Target about 1 ms/MiB |
|---|---|---|---|---|---|
| Linux | 4/8/32 KiB | random | 2.5 | 2.3 | not met |
| Linux | 4/8/32 KiB | text | 3.8 | 3.5 | not met |
| Linux | 16 MiB (evidence only) | random | 3.2 | 2.4 | not met |
| Linux | 16 MiB (evidence only) | text | 4.4 | 4.2 | not met |
| macOS | 4/8/32 KiB | random | - | 1.4 | not met |
| macOS | 4/8/32 KiB | text | - | 3.1 | not met |

## Median script output

The script (`python3 -I`, kept in the scratchpad, not in the repo) reads the ROW and MROW lines and prints the median [min-max] of 3 rounds. `direct6` is the median over the six direct reads of a group. The page uses `d2_read` (the direct read right before the read-only read) and the median of the per-row `ro_tx`, from a second script with the same parser and half-up rounding.

Linux (`cold-read-linux-raw.txt`):

```
after 4/8/32 rand on | rw_read=499[497.1-521.4] rw_cpu=2.5[2.5-2.5] ro_read=589.9[237.5-673.7] ro_cpu=2.3[2-6.4] ro_hwm=13[13-13] direct6=3220.25[1207.5-3324.7] n=3
before 4/8/32 rand on | rw_read=463.8[333.8-475] rw_cpu=3[3-3.9] ro_read=594[589.9-615.4] ro_cpu=2.4[2.3-2.4] ro_hwm=14[14-15] direct6=3261.3[1319.6-3368.4] n=3
after 4/8/32 rand off | rw_read=481.2[337.3-482.1] rw_cpu=3.1[3-4.8] ro_read=583.1[356.5-589.9] ro_cpu=2.5[2.4-4.7] ro_hwm=13[13-14] direct6=3103.15[944.6-3324.7] n=3
before 4/8/32 rand off | rw_read=462.9[445.2-470.6] rw_cpu=3.2[3.1-3.3] ro_read=556.5[556.5-577.9] ro_cpu=2.6[2.6-2.7] ro_hwm=13[12-14] direct6=3240.5[1219-3324.7] n=3
after 4/8/32 text on | rw_read=417.6[395.7-423.8] rw_cpu=3.8[3.6-3.9] ro_read=455.5[309.6-456.3] ro_cpu=3.5[3.4-5.2] ro_hwm=13[12-13] direct6=2721.9[792.6-3324.7] n=3
before 4/8/32 text on | rw_read=390.2[373.2-396.9] rw_cpu=4.2[4-4.3] ro_read=399.4[296-413.6] ro_cpu=4.2[4-5.7] ro_hwm=14[14-14] direct6=3141.25[1000-3413.3] n=3
after 4/8/32 text off | rw_read=288.6[288.3-293.9] rw_cpu=6[5.9-6.1] ro_read=303.3[302.6-307.7] ro_cpu=5.7[5.7-5.7] ro_hwm=14[13-15] direct6=2214.05[1280-3282.1] n=3
before 4/8/32 text off | rw_read=291.2[279.8-294.9] rw_cpu=6[5.9-6.2] ro_read=305.5[206-310.7] ro_cpu=5.8[5.7-8.9] ro_hwm=14[14-14] direct6=3180.25[1347.4-3282.1] n=3
after 1024/4096/16384 rand on | rw_read=401.9[368.3-424.5] rw_cpu=3.2[3-3.8] ro_read=536.7[458-550.5] ro_cpu=2.4[2.4-3] ro_hwm=36[36-36] direct6=3122.4[2666.7-3413.3] n=3
before 1024/4096/16384 rand on | rw_read=62.3[55.7-70] rw_cpu=19.3[16.4-21.4] ro_read=71.4[58.9-72.7] ro_cpu=15.8[15.4-19.3] ro_hwm=66[63-66] direct6=3146.95[1910.4-3324.7] n=3
after 1024/4096/16384 rand off | rw_read=54.2[42.3-56] rw_cpu=33.9[33.2-44.3] ro_read=64.9[62.7-65.6] ro_cpu=28.4[28.2-29.5] ro_hwm=37[33-38] direct6=1946.3[951.7-3282.1] n=3
before 1024/4096/16384 rand off | rw_read=66.9[58.2-71.4] rw_cpu=17.1[16.3-20] ro_read=65.1[53.1-71.4] ro_cpu=17.7[15.8-21.7] ro_hwm=63[60-65] direct6=3220.25[1718.1-3368.4] n=3
after 1024/4096/16384 text on | rw_read=358.5[356.5-361.6] rw_cpu=4.4[4.4-4.5] ro_read=375.9[374.3-377.6] ro_cpu=4.2[4.2-4.3] ro_hwm=54[54-54] direct6=2977.15[2098.4-3282.1] n=3
before 1024/4096/16384 text on | rw_read=32.4[32.1-36] rw_cpu=33.5[30.1-34.1] ro_read=34.3[28-35.8] ro_cpu=31.3[30.1-38.5] ro_hwm=55[54-55] direct6=1978.25[833.9-3282.1] n=3
after 1024/4096/16384 text off | rw_read=20.1[16.2-21.5] rw_cpu=96.2[90.3-119.2] ro_read=20.1[19.7-22.4] ro_cpu=96.1[86.6-98.4] ro_hwm=54[53-54] direct6=1447.5[1098.7-2909.1] n=3
before 1024/4096/16384 text off | rw_read=34.7[32.2-35.3] rw_cpu=31[31-33.4] ro_read=34.3[32-35.8] ro_cpu=31.2[29.9-34] ro_hwm=55[55-58] direct6=1903.55[480.3-3506.8] n=3
```

Per-row ratios (`ro_tx`, median [min-max]), Linux 4/8/32: after rand on 4.75 [2.26-14], before rand on 5.64 [5.33-5.67], after rand off 2.76 [2.65-5.64], before rand off 5.82 [5.75-5.82], after text on 7.11 [2.56-7.29], before text on 7.82 [3.38-8.25], after text off 10.4 [10.29-10.85], before text off 10.43 [4.41-15.94]. Slot counters (hits/misses per round): 16 MiB rand on after 3985/230, 3983/232, 3986/229; text on after 3997/202 in all 3 rounds; pools off after 0/4215 (rand) and 0/4199 (text); 0 evictions.

macOS (`cold-read-macos-raw.txt`):

```
- 4/8/32 rand on | d_read=4767.2[4663-4857.7] ro_read=937.7[920.5-1069.3] ro_cpu=1.4[1.3-1.4] ro_maxrss=69[68-70] ro_peakfp=60[55-61] n=3
- 4/8/32 rand off | d_read=5300.2[5224.5-5400.8] ro_read=990.7[898.9-1032.3] ro_cpu=1.4[1.4-1.6] ro_maxrss=75[71-82] ro_peakfp=56[55-62] n=3
- 4/8/32 text on | d_read=5069.3[4507-5203.3] ro_read=843.8[769-880.6] ro_cpu=3.1[3-3.3] ro_maxrss=101[100-107] ro_peakfp=63[61-67] n=3
- 4/8/32 text off | d_read=5079.4[4876.2-5553.1] ro_read=910.7[792.1-918.2] ro_cpu=3.1[3-3.3] ro_maxrss=104[103-113] ro_peakfp=41[41-43] n=3
- 1024/4096/16384 rand on | d_read=5079.4[4857.7-5278.4] ro_read=646[560.8-667.2] ro_cpu=4.5[4.4-5.2] ro_maxrss=543[538-584] ro_peakfp=211[192-215] n=3
- 1024/4096/16384 rand off | d_read=5171.7[5069.3-5493.6] ro_read=477.5[469.1-485.6] ro_cpu=7.3[7.3-7.4] ro_maxrss=578[552-580] ro_peakfp=181[178-187] n=3
- 1024/4096/16384 text on | d_read=5378.2[5311.2-5412.3] ro_read=407.5[368.5-419.4] ro_cpu=8.2[8-9.1] ro_maxrss=584[552-603] ro_peakfp=216[212-226] n=3
- 1024/4096/16384 text off | d_read=4732[4189.9-5029.5] ro_read=226.9[221.8-235.5] ro_cpu=16.3[15.7-16.4] ro_maxrss=622[595-681] ro_peakfp=242[240-259] n=3
```

macOS `ro_tx`: 4/8/32 rand on 5.07 [4.46-5.18], rand off 5.27 [5.13-6.01], text on 5.91 [5.34-6.59], text off 6.05 [5.35-6.41]. Slot counters, 16 MiB pools on: rand 150/150, 137/163, 137/163; text 151/147, 143/155, 148/150.

## Checks

- `python3 -I scripts/docs-check.py pages docs/research/io-performance.md </dev/null`: `pages: ok`, exit 0.
- Acceptance greps: `^### 8.2b Cold reads after R1 (measured)` 1; `cold-read-linux-raw.txt` 1; `1024/4096/16384` 2; `| Today, cold, 1 MiB | 431 | 251 | 3.1-6.0 |` 1; `cold-read-macos-raw.txt` 1; `there is no macOS baseline yet` 0; `/usr/bin/time -l` 1; ``one slot per `FileReader` `` 0.
- No home paths, e-mail addresses, license text or names of other projects or users in the new text.
- Preconditions: `origin/develop` is an ancestor of HEAD; 24 `ROW build=after` lines and 24 `MROW` lines.
- `git merge-tree --write-tree HEAD feature/55-chunk-slot`: exit 0 (clean merge into the target).

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/research/io-performance.md | edit | yes | ok |

## Deviations from Plan

**1. [Owner decision] No quiet machine.** The plan asked for "the quiet machine and the load range". The page now says that the machine was not quiet, that each row has a direct read of the same file at the same time, and that the load is only information. The VM and host load ranges are on the page.

**2. [Owner decision] 4/8/32 KiB main table, 16 MiB only as slot evidence.** The plan asked for one 16-row Linux table and an 8-row macOS table. The Linux main table has the 8 rows of the default profile. The 16 MiB rows are in a secondary table titled "Evidence that the slot works", with the read-only mount only (the writer-mount numbers of those rows are in the raw file and above). The macOS main table has the 4 rows of the default profile. The 16 MiB rows are in a table of known limits.

**3. [Owner decision] Pools-off 16 MiB rows marked.** Linux and macOS 16 MiB `pools = false` rows after R1 carry "(a) Measured before the fix of plan 55-07", with what the fix changes. No GitHub issue exists for that fix, so the page names the plan.

**4. [Owner decision] macOS known limits.** The memory growth with the file size (peak footprint 83/180/212/237 MiB for 64/256/512/1024 MiB) and the slot hit rate of about half are on the page as known limits measured at `7437bf9c`, with "work on the fixes continues". The page says not to use the 16 MiB profile on macOS until the growth is fixed.

**5. [Rule 1] Slot gain wording.** The plan asked for "the slot gain" as 16 MiB pools on against off. At the measured commit, the off row also had the bug of deviation 3, and the before code kept a chunk per reader. So the page shows the slot through its counters and the 55-02 decode counts, and calls the after/before gain the gain of all of R1.

**6. [Rule 2] 9.3 cell.** The plan text said "off with `pools = false`". On the merge target (`feature/55-chunk-slot`, plan 55-07) the slot stays on with both values, so the cell says that.

**7. [Rule 1] Row load range.** The 55-04 SUMMARY gives 0.48-2.56 for the Docker VM load on the rows; 0.48 is the HOST line at the start. The ROW lines give 0.60-2.56, and the page uses that.

**8. One commit for both tasks.** Tasks 1 and 2 edit one page, and af:plain ran over the whole new section, so the page went in as one commit.

## Known Stubs

None.

## Commits

- d728e155 docs(55-06): cold reads after R1 in io-performance.md 8.2b
- fa854a3f docs(55-06): complete the cold-read rows plan
- (this commit) docs(55-06): writer-mount CPU gain as measured, row load range

## Self-Check: PASSED

- FOUND: docs/research/io-performance.md with `### 8.2b`
- FOUND: commit d728e155 on the branch
