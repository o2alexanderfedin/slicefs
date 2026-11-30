# Phase 29: Scrub damage report - Context

**Gathered:** 2026-11-28 (autonomous run; owner not asked — every choice below is CLI output or internal code and can be undone; no users yet, so the JSON shape is not a published contract)
**Status:** Ready for planning

<domain>
## Phase Boundary

`slicefs scrub` names the damage: for each bad object, the paths (live root and each snapshot) of the files that use it, as text and as `--json`, with exit codes 0/1/2, and with memory that does not grow with the object count (SCRB-01..04, #159, the scrub part of #210). Docs: `docs/user/scrub.md`, and `slicefs scrub --help` that matches it.

Not in this phase: repair of a bad object, GC mark memory (#207, done), online (mounted) scrub beyond today's warning, the limits page (Phase 30).

</domain>

<decisions>
## Implementation Decisions

### Facts found in the code (constraints, not choices)
- `crates/slicefs-cli/src/scrub.rs` today: step 1 reads each root node; step 1b calls `metadata::gc::collect_content_keys` (a `Vec` of all content keys of all roots, #210) and keeps a `HashSet` of every object ID it read (O(objects) RAM); step 2 reloads the live root and counts saturated refcounts.
- The GC mark (`crates/metadata/src/gc/mod.rs`, `fn mark`) already streams: content keys go to the external sorter (`ChunkStore::gc_sorter`, in `<store>/gc-tmp`, in RAM up to 4 MiB), are read back sorted without duplicates, and each file is walked with `chunk_store::file::for_each_file_object` (one node path in RAM). Map-tree nodes are visited by `for_each_referenced`.
- `main.rs` maps every scrub error to `exit(1)`; there is no exit 2 today.
- `--json` exists and prints `ScrubReport` (roots_verified, corrupted_roots, status, mounted, errors, saturated_blocks).
- Directory entries are a range scan of `dir_data` by directory inode (store format 8); hard links are separate entries with the same inode.

### Scan (SCRB-01, memory)
- [Verify pass] Reuse the streaming walk of the GC mark: content keys through the external sorter, read back sorted and unique; every object ID of the walk (manifest nodes and chunks) through a second external sorter, read back sorted and unique, and each is read (CRC + hash) once. No `Vec` of all keys, no `HashSet` of all objects. Metadata tree nodes are checked as they are read by the walk. — reversible
- [Bad set] The bad objects found go into an in-RAM set with a cap (for example 10,000). Above the cap, scrub keeps counting but stops recording, and the report says the list is cut. The bad set is the only per-object state in RAM. — reversible
- [Path pass] Only if the bad set is not empty: walk each root (live, then each snapshot in version order) from the root directory with a depth-first walk over `dir_data` range scans (RAM: one path of directories and one reply of names per level, not the whole tree). For each regular file, stream its objects with `for_each_file_object` and test each against the bad set; at the first hit, record the path and which bad objects it uses. Xattr spilled values are checked the same way and reported as `path` + xattr name. A metadata node that cannot be read is reported as damage of the directory or file it belongs to (the path to it, and "listing incomplete below here"). — reversible
- [Hard links] Each name of a file is its own path in the list. — reversible
- [Cost] The path pass reads every manifest again (no chunk data); it runs only after damage is found. Recorded in the doc. — reversible

### Output (SCRB-01..03)
- [Text] Today's summary lines, then a section per bad object: its short ID, the error (missing, damaged CRC, hash mismatch, I/O), and the paths per root (`live:` and `snapshot <version>:`). — reversible
- [JSON] One object: the fields of today's `ScrubReport`, plus `damaged: [{object, error, files: [{root: "live" | "snapshot", version, path, xattr?}]}]` and `damaged_truncated: bool`. — reversible (no users yet)
- [Exit codes] 0 clean; 1 damage found (any bad object or bad metadata node); 2 scrub could not run (store not found, legacy store, header refused, segments fail to load, the sorter's temp dir cannot be made, a panic is not caught — stays as Rust prints it). `--help` and the doc list them. — reversible
- [Mounted] Keep today's warning; no other change. — reversible

### Tests
- [Shared chunk] A Rust test makes a store with two files that share a chunk (same content), plants damage in that chunk on disk (flip a byte in its pack record), runs scrub, and checks: both paths listed (text and JSON), exit status 1. Also a snapshot case: the same chunk under the live root and a snapshot gives both roots. Also a clean store gives exit 0 and an unreadable store gives exit 2. — reversible
- [Memory] Extend `scripts/gc-memory/` with a scrub row (the script already makes stores of N files with `slicefs seed` and reads peak memory). Run 30k and 300k files once (short runs; the owner does not want hours of runs now); pass if the scrub peak at 300k is about the same as at 30k (the #210 rule, at a 10x step). Record the numbers in `docs/research/gc-memory.md`. The 1M row is left for a later run by hand. — reversible

### Docs (SCRB-04)
- [Docs] `docs/user/scrub.md`: when to run scrub (after a crash, a disk error, before a backup is removed, from time to time), run time (it reads every stored object once; give a measured MB/s from the memory runs), the output (text and JSON fields), the exit codes, what to do after damage (restore the listed files from a backup, delete the bad copies, run GC; a snapshot that uses a bad object stays bad until it is deleted). `slicefs scrub --help` gives the same exit codes and one line per option. Plain STE English.

### Claude's Discretion
- The exact cap of the bad set, the struct names, how to share code with the GC mark (a new walk function in `metadata::gc` or in `scrub.rs`), the text layout.
- Whether step 2 (reload of the live root for saturated refcounts) stays as is; it must not hold a whole map in RAM (it does not under store format 8).

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `metadata::gc::mark` / `for_each_referenced` / `ChunkStore::gc_sorter` (external sorter with `push`, `finish_or_stop`, `reader().next_rec()`).
- `chunk_store::file::for_each_file_object` (one node path in RAM).
- `scripts/gc-memory/run.sh` + `measure.sh` (Docker, `slicefs seed`, peak memory per step).
- The scrub tests in `crates/slicefs-cli/src/scrub.rs` (`write_segment_store`).

### Integration Points
- `crates/slicefs-cli/src/scrub.rs`, `crates/slicefs-cli/src/main.rs` (exit codes), `crates/slicefs-cli/src/cli.rs` (`Scrub` help), `crates/metadata/src/gc/mod.rs`.

</code_context>

<specifics>
## Specific Ideas

- Done when (issue #159): a test plants a bad chunk that two files share, and scrub lists both files and exits 1. The doc exists.

</specifics>

<deferred>
## Deferred Ideas

- A repair command (re-fetch a bad object from a second store or a backup).
- Scrub of a mounted store with the live write log.
- A resume point for a long scrub.

</deferred>
