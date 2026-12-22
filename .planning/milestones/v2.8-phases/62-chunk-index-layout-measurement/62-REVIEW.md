---
phase: 62-chunk-index-layout-measurement
reviewed: 2026-12-18T00:00:00Z
depth: standard
files_reviewed: 11
files_reviewed_list:
  - benchmarks/index-bench/Cargo.toml
  - benchmarks/index-bench/layouts.sh
  - benchmarks/index-bench/src/layouts.rs
  - benchmarks/index-bench/src/main.rs
  - benchmarks/index-bench/src/mapped.rs
  - benchmarks/index-bench/src/sharded.rs
  - benchmarks/index-bench/src/store.rs
  - benchmarks/index-bench/table.py
  - benchmarks/index-bench/tests/layouts.rs
  - scripts/docker-linux-test/index-bench.sh
  - scripts/docker-linux-test/run.sh
findings:
  critical: 0
  warning: 4
  info: 8
  total: 12
  necessity: 0
status: issues_found
---

# Phase 62: Code Review Report

**Reviewed:** 2026-12-18
**Depth:** standard
**Files Reviewed:** 11
**Status:** issues_found

## Summary

Scope: the bench code of phase 62 (`benchmarks/index-bench/`, `scripts/docker-linux-test/`). `Cargo.lock` was left out as a lock file. Nothing under `crates/` or `vendor/` changed. I did not run the bench.

What I checked, and found sound:

- **Counters.** Read and write counts (`Files`), the pass deltas, `ns` per op, the `/proc/self/stat` field index (majflt = field 12, `nth(12 - 3)` after the last `)`), `read_bytes` of `/proc/self/io`, and the `cgroup_stat("anon ")` / `("file ")` keys (the trailing space avoids `anon_thp` and `file_mapped`). The unit conversions are right: ns, ms, bytes, MiB, and docker `m` = MiB.
- **Run order.** The engine rule in `index::unsettled` makes run counts at least halve, so sorting files by length gives the true run order. Equal-length files with unequal counts cannot occur while `--in-ram` is at least 64. The newest-first order of `Mapped` and `StoreRun` is therefore correct.
- **mmap.** `Map` is read-only and shared, and it is unmapped on drop. Every site that unlinks a mapped file drops the maps first (`drop(layouts)` before the shard stage, `drop(mapped)` before the store model and the merge). No truncation path exists, so no SIGBUS path. Slicing is bounds-checked. The `madvise` failure path unmaps.
- **Docker cleanup.** Containers and the volume are removed by exact names that contain `$$`. The busy check stops two helpers from running at once. I found no path that deletes another container or volume. The emulator container and its anonymous volume are removed by exact name.
- **Waits.** The bench run has `timeout`. The cargo build and test steps have `timeout 2400`. The emulator ready-loop is 60 x 0.5 s. `curl` has `--max-time`. The only unbounded loop is the miss search in `store.rs::shard0_ids`, and it ends with probability 1.

Nothing is a BLOCKER. The four warnings below can make a published number mean something other than its column title says.

## Warnings

### WR-01: per-layout `resident` bytes come from the shared page cache, so they do not describe the layout

**File:** `benchmarks/index-bench/src/layouts.rs:450-458`, `benchmarks/index-bench/src/mapped.rs:318-338`
**Issue:** `Mapped::resident` calls `mincore` on a map of the run files. `mincore` reports whether a file page is in the kernel page cache. It does not report what this map touched. The same pages are in the cache because of the build writes, the `current` layout (pread), and the other mapped layout. `resident()` runs after all layouts and all passes. The data confirms it: in `runs/10000000-free-r1.json`, `mapped` and `mapped-checked` have identical `resident` values (`data` 534773760 of 542187520 bytes, `side` 17825792 = `side_bytes`). So the table columns "resident B" and "resident side / side bytes" show one shared number under two layout names. They are not a per-layout working set. The numbers say something only under a cap, and then they show what the whole run left in the cache. `62-VERIFICATION.md` already uses the share only as "the cap took effect".
**Fix:** Either rename the columns and say in the docs that they show the cgroup page cache after the passes, for the layouts together. Or measure per layout. Drop the cache before each layout, or use an `madvise(MADV_DONTNEED)` / `posix_fadvise(DONTNEED)` reset. Then call `mincore` right after that layout's passes and before the next layout runs. The second way needs a cold-cache step that the plan does not have. The rename is the cheap fix.

### WR-02: `reads_per_op` has a different meaning for `current` and for the mapped layouts

**File:** `benchmarks/index-bench/src/layouts.rs:350-352` and `434-436`, `benchmarks/index-bench/table.py:165-167`
**Issue:** For `current`, `counts().0` is `Files::reads`. That counts `pread` calls that reached the scratch. Filter parts and fence pages that the `PageCache` serves are not counted. For `mapped` and `mapped-checked`, `counts().0` is `Stat::pages`. That counts every filter part, fence page and block touched, whether or not it was in memory. The two are in the same table columns "reads/hit" and "reads/miss". A reader will compare 0.2 reads for `current` with 3.5 for `mapped` as if both counted I/O. The doc comment says "reads (or pages)", but the table header and `HEAD` do not. The counters are exact, but the comparison between layouts is not like for like.
**Fix:** Give the mapped layouts a second counter in the JSON (`pages_touched`), and keep `reads` for syscalls only (0 for the mapped layouts). Or rename the table columns to "preads (current) / pages touched (mapped)". For a real I/O comparison, `read_bytes` and `major_faults` (already in the table) are the right columns, so state that in the header text.

### WR-03: `shard0_ids` takes its hits only from the oldest half of the ids, so "shard 0 before merge" GET counts are a worst case, not a typical one

**File:** `benchmarks/index-bench/src/store.rs:416-436`
**Issue:** Hits are `id(i)` for `i = 0, step, 2*step ...`, stopped when `b` ids of shard 0 are found. With `step = n / (2*b*s)` and one in `s` ids in shard 0, the walk stops near `i = n/2`. The run sizes at least halve, so ids `i < n/2` are in the oldest and largest run. The reader tries the newest run first, so every hit in this set goes through all newer filters and then ends in the oldest run. The "all" batches (`batches()`) use ids spread over `0..n`. Rows of the same table (`scope` = "all" and "shard 0 before merge") are then not drawn from the same population. The GETs "before merge" are overstated relative to "all", and the gain "after merge" looks larger than it is for uniform hits. The miss set has no such bias. The doc comment describes the walk but does not say what it does to the result.
**Fix:** Choose the shard-0 hits by a stride over the whole range, scanning all of `0..n` in a fixed stride for ids of shard 0 and keeping an evenly spaced subset. For example, collect the candidate hits first, then take `k * len / b`. Or use a stride of `s * n / (b * s)` over `0..n`, and stop only when `i >= n`. If the shortfall is real (fewer than `b` hits), report it (see IN-08).

### WR-04: reuse of old state without a check: `HOST.txt`, `<ids>.cap` and an existing JSON

**File:** `benchmarks/index-bench/layouts.sh:107`, `67`, `88`
**Issue:** The generator is built to resume, but three things are reused with no check that the settings are the same:
1. `HOST.txt` is written only if it is missing. If the owner re-runs with another `IB_*` knob or another Docker VM size, `HOST.txt` still shows the first values. The "Method facts" section of `tables.md` prints it as the knobs of the runs.
2. `<ids>.cap` is computed once and reused for every later run in that directory, also after the bench code or `--in-ram` / `--cache` change.
3. A case with a JSON is skipped. The JSON is written without a temp file and rename (`layouts.rs:742`, `fs::write`). A run killed during the write, or `timeout` during `drop(tmp)` of the work folder at 100M, can leave a JSON next to a failing outcome. After the owner deletes the `.outcome` file as the script text says, the case is skipped as done.
**Fix:** Write `HOST.txt` to a new file per invocation, or compare the knob line and stop on a difference. Store the knob values and commit in the `.cap` file (a second line) and recompute or stop when they differ. Write the JSON to `NAME.json.tmp` and `rename` it, and skip a case only when both the JSON and an outcome with `exit=0` exist.

## Info

### IN-01: S3 endpoint guard can be passed with a user-info part

**File:** `benchmarks/index-bench/src/store.rs:45`
**Issue:** The guard `endpoint.starts_with("http://127.0.0.1:")` accepts `http://127.0.0.1:80@other-host/`. The host there is `other-host`, and the test keys would go to it. The value comes from the operator's environment, so this is not a remote risk, but the guard does not do what its message says.
**Fix:** Parse the URL and compare the host, or reject any `@` in the value: `|| endpoint.contains('@')`.

### IN-02: `heap` of `current` includes the bench's own growing JSON records

**File:** `benchmarks/index-bench/src/layouts.rs:655-661`, `668-675`
**Issue:** `last_heap[i]` is the live heap right after the last pass of layout `i`. At that moment `records` (the `json!` values of all earlier passes, for all layouts) are live, and they are in `CUR`. The `current` heap is the live heap less `base` less the tables, so it contains a few KB of bench data. This is small against a 16 MiB cache (`heap` 17754917 at 10M), but the text says the heap bytes are exact.
**Fix:** Subtract the heap that `records` and the `println!` buffers hold, or measure `CUR` into `last_heap` before `records[i].push`, and say in the doc comment that the value has a few KB of tolerance.

### IN-03: `tables.md` is truncated when `table.py` fails

**File:** `benchmarks/index-bench/layouts.sh:46`
**Issue:** `python3 ... > "$1/tables.md"` opens the output first. When `table.py` raises (a `KeyError` on a JSON with a missing key is possible, since it reads `v["machine"]["os"]` and `v["args"]["ids"]` directly), the old `tables.md` is already empty.
**Fix:** Write to `tables.md.new` and `mv` it on success.

### IN-04: a leaked or stale container blocks the helper, and a stale `-run` container makes a wrong outcome line

**File:** `scripts/docker-linux-test/index-bench.sh:58-62`, `124-129`
**Issue:** The busy check lists only running containers. If a previous helper was killed with SIGKILL, its running container blocks all new runs until someone removes it by hand (it ends by itself after the timeout, up to 5400 s). A stopped `-run` container with the same `$$` (PID reuse) makes `docker run --name "$R"` fail with exit 125, and `docker inspect` then reads the old container's `OOMKilled`. Also, bash delays the INT/TERM trap until the foreground `docker run` ends when the signal goes to the script only.
**Fix:** Run `docker rm -f "$R" "$B" >/dev/null 2>&1 || true` before the first use of each name. Add `-k 30` to the inner `timeout` so a stuck bench is killed after the TERM. Start `docker run` in the background and `wait` for it, so the trap can run.

### IN-05: merge time is cut to whole milliseconds in the shard JSON

**File:** `benchmarks/index-bench/src/sharded.rs:207-210`, `245`
**Issue:** `ms_f64` is used for the store model, but the JSON field `full_merge.ms` is `ms_f64 as u64`. At 10M ids with 256 shards a shard-0 merge takes a few ms, so the table median has a large rounding error, and it differs from `store.merge.local_ms`, which has decimals.
**Fix:** Write `ms_f64` into the JSON (`"ms": ms_f64`) and keep the integer only for the print line.

### IN-06: `layouts.sh` resolves a relative `OUT` against the repo root

**File:** `benchmarks/index-bench/layouts.sh:41`, `124-125`
**Issue:** The script does `cd "$REPO"` before it uses `$out`, so `layouts.sh linux results` writes to `<repo>/results`, not to `./results` of the caller. `smoke`, `emulator` and `table` have the same effect. The owner could write results into the repo tree without noticing.
**Fix:** Make `out` absolute before the `cd`: `out=$(mkdir -p "$2" && cd "$2" && pwd)`, or say in the usage text that OUT is relative to the repo root.

### IN-07: emulator mode needs a `timeout` command that stock macOS does not have

**File:** `benchmarks/index-bench/layouts.sh:165`
**Issue:** `timeout` is not part of macOS. On this machine it resolves to `~/.local/bin/timeout`. On a stock system the call exits 127, and the trap then removes the container, so the failure is clean but late (after the cargo build and the container start). It does not wait without a limit.
**Fix:** Check `command -v timeout || command -v gtimeout` at the start of `emulator`, or run the host bench with a bound set in the bench itself.

### IN-08: `shard0_ids` can return fewer than `B` hits with no message

**File:** `benchmarks/index-bench/src/store.rs:419-426`
**Issue:** The hit loop stops at `i >= n`. With a large first batch size or many shards (for example `--batch 100000` first, S = 256, n = 10M) it stops with fewer than `B` hits, while the miss loop always reaches `B`. The `size` field shows the real count, so the row is honest, but the hit and miss rows of one scope then have different sizes, and the "first batch size" is the first value in the user's list, not the smallest or largest.
**Fix:** Print a warning to stderr when `hit.len() < b`, or take the batch size for shard 0 from `min(batches)` and say so in the docs.

---

_Reviewed: 2026-12-18_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
