# Phase 47: Discussion Log

**Date:** 2026-12-10
**Mode:** `--auto` (owner not present). Each answer comes from #389, #227, #230 (and their 2026-12-10 status comments), ROADMAP.md, REQUIREMENTS.md and the code on `develop`. For human reference only; CONTEXT.md is the record.

| Area | Question | Selected | Reason |
|---|---|---|---|
| Phase 46 gate | Which plans wait for Phase 46? | Only the GC wiring plan | The in-process crash suite is the gate of GC wiring changes (ROADMAP gates) |
| Collector API | What does the trait get? | A `CollectStep` that runs one engine round; no delete | #389 "only the engine deletes" |
| Collector API | One method or a schedule object? | One method for one round | Both callers stay simple; a collector can skip |
| Collector access | How does the mount get it? | `App::collector()` and one accessor trait in the `MountServices` bounds | Test fakes give their own |
| Mount test | How to show "no pack deleted"? | In-process `mount::start`, non-zero interval, `ManualClock` advance, pack count | No FUSE, no real sleep |
| Index design | Which option of #227? | Option 1 + option 3 (filter and fences in parts in the scratch file, bounded cache); option 2 as fallback | Scratch file, so no format change |
| Index budget | Where is the RAM budget? | A `Tuning` field | `Tuning` already gives store sizes through `App` |
| Memory test | How to measure the peak? | The index reports its bytes; the test keeps the peak; bench confirms with a counting allocator | Deterministic and fast |
| Benchmark | `benchmarks/index-bench` is gone | Make a new small one; baseline first | The criterion names it; a baseline is needed for the margin |
| Margins | RAM and lookup margins | NOT decided: named constants + `checkpoint:decision` for the owner | ROADMAP: owner values |
| Sharding note | Build a parallel walk prototype? | No; item 2 "later" with trigger | Owner rule: no work before it is needed |

## Deferred
- Parallel GC walk, shards across nodes, index shards by id prefix (triggers in the note).
