# Phase 60: deferred items

Items found during the execution of Phase 60 that are outside the scope of the plan that found them.

| Found in | Item | Why not fixed here |
|---|---|---|
| 60-02 | Flake #662 seen again: `tag-cache.sh` round 2 sent 6 read requests and 2 readdir requests (getattr 0, lookup 0) in the first `run.sh smoke`. The run came while a full workspace clippy ran on the macOS host. `run.sh tag-cache` alone and the second `run.sh smoke` passed. Dropped pages and a dropped listing, with entries and attributes kept, look like memory reclaim in the Docker VM. | Issue #662 is open; a public comment is the owner's call. No change of 60-02 touches the cache path of a tag mount. |
| 60-02 | `cargo clippy` on the default nightly toolchain finds two `nonminimal_bool` errors in benchmarks/prolly-bench/src/whole.rs (lines 318 and 413). The CI pin 1.100.0 is clean. | From before Phase 60; not in the files of this phase. |
| 60-02 | `slicefs unmount <first mount point>` while another root of the store is mounted: the first process lives on (D1), so the wait for the daemon without `--store` runs to its 30 s limit (Research Pattern 7, A4). | Plan 60-03 owns the unmount of one mount of a store process. |
| 60-04 | `slicefs root commit <store> <branch>` (and `root commit` with no ref) of a mounted branch that has no commit yet (a new branch that the mount made) fails with `no ref matches "<name>"`: the branch is not in the ref map until its first commit. A single mount of a new branch has the same behavior (probe in a unit test: `start` of `fresh2`, then a commit request of `fresh2` and of no ref, both refused). | From before Phase 60; not the commit routing of 60-04. multi-mount.sh now clones `b2` from `base` before the mount of B, so B mounts a branch that is a ref. |
