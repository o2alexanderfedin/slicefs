# Phase 60: deferred items

Items found during the execution of Phase 60 that are outside the scope of the plan that found them.

## Deferred Items

### 60-02: item 1

- **Item:** Flake #662 seen again: `tag-cache.sh` round 2 sent 6 read requests and 2 readdir requests (getattr 0, lookup 0) in the first `run.sh smoke`. The run came while a full workspace clippy ran on the macOS host. `run.sh tag-cache` alone and the second `run.sh smoke` passed. Dropped pages and a dropped listing, with entries and attributes kept, look like memory reclaim in the Docker VM.
- **Why not fixed here:** Issue #662 is open; a public comment is the owner's call. No change of 60-02 touches the cache path of a tag mount.
  status: acknowledged

### 60-02: item 2

- **Item:** `cargo clippy` on the default nightly toolchain finds two `nonminimal_bool` errors in benchmarks/prolly-bench/src/whole.rs (lines 318 and 413). The CI pin 1.100.0 is clean.
- **Why not fixed here:** From before Phase 60; not in the files of this phase.
  status: acknowledged

### 60-02: item 3

- **Item:** `slicefs unmount <first mount point>` while another root of the store is mounted: the first process lives on (D1), so the wait for the daemon without `--store` runs to its 30 s limit (Research Pattern 7, A4).
- **Why not fixed here:** Plan 60-03 owns the unmount of one mount of a store process. Status after 60-03: solved for `unmount --store` (it waits for the per-mount lock and not for the store process while that serves other mounts); the form with no `--store` still waits 30 s (Phase 61, MULTI-06).
- **Status:** resolved
- **Resolution:** resolved in Phase 61 (61-05: `unmount <mountpoint>` with no `--store` waits for that one mount)

### 60-04: item 4

- **Item:** `slicefs root commit <store> <branch>` (and `root commit` with no ref) of a mounted branch that has no commit yet (a new branch that the mount made) fails with `no ref matches "<name>"`: the branch is not in the ref map until its first commit. A single mount of a new branch has the same behavior (probe in a unit test: `start` of `fresh2`, then a commit request of `fresh2` and of no ref, both refused). With two or more roots mounted the no-ref form is refused too (D4(a)), so a root on a new branch cannot be committed by request at all until its first timed commit or its unmount. Filed as #740 (not fixed in Phase 60).
- **Why not fixed here:** From before Phase 60; not the commit routing of 60-04. multi-mount.sh now clones `b2` from `base` before the mount of B, so B mounts a branch that is a ref.
- **Status:** resolved
- **Resolution:** resolved in Phase 61 (#740 closed: the mount makes the first commit of a new branch)

### 60-03: item 5

- **Item:** A first mount that loses the race for `ctl/` (PD-13 (a)) leaves a temp branch that its start made until the expiry pass removes it, and it printed its `Workers:` and `Allocator:` lines before it joins.
- **Why not fixed here:** Rare race; the same temp branch leak happened before Phase 60 when `prepare` failed.
  status: acknowledged

### 60-03: item 6

- **Item:** The lines of a join whose start fails reach the client as notes of the error, so they all go to stderr (a single mount prints its stdout lines on stdout).
- **Why not fixed here:** The error reply has no line list; schema 1 stays.
  status: acknowledged

### 60-03: item 7

- **Item:** `s3.path_style` and `s3.allow_http` count as given (D3) only when they are on: `Config` has no unset state for these two bools.
- **Why not fixed here:** A `Config` change is a public API change; owner call if it matters.
  status: acknowledged
