# Phase 60: deferred items

Items found during the execution of Phase 60 that are outside the scope of the plan that found them.

| Found in | Item | Why not fixed here |
|---|---|---|
| 60-02 | Flake #662 seen again: `tag-cache.sh` round 2 sent 6 read requests and 2 readdir requests (getattr 0, lookup 0) in the first `run.sh smoke`. The run came while a full workspace clippy ran on the macOS host. `run.sh tag-cache` alone and the second `run.sh smoke` passed. Dropped pages and a dropped listing, with entries and attributes kept, look like memory reclaim in the Docker VM. | Issue #662 is open; a public comment is the owner's call. No change of 60-02 touches the cache path of a tag mount. |
| 60-02 | `cargo clippy` on the default nightly toolchain finds two `nonminimal_bool` errors in benchmarks/prolly-bench/src/whole.rs (lines 318 and 413). The CI pin 1.100.0 is clean. | From before Phase 60; not in the files of this phase. |
| 60-02 | `slicefs unmount <first mount point>` while another root of the store is mounted: the first process lives on (D1), so the wait for the daemon without `--store` runs to its 30 s limit (Research Pattern 7, A4). | Plan 60-03 owns the unmount of one mount of a store process. |
