---
phase: 29-scrub-damage-report
plan: 02
subsystem: slicefs-cli scrub, metadata gc, metadata store
status: complete
tags: [scrub, damage-report, snapshots, xattr, exit-codes, "#159", "#210"]
requires: [29-01]
provides:
  - "metadata::store::for_each_referenced_lenient (crate-private), DictMetadataStore::for_each_spilled_xattr"
  - "scrub path pass over the live root and each snapshot, spilled xattrs, unreadable metadata entries"
  - "slicefs_cli::scrub::{ERROR_CAP, MAX_DEPTH}, FileUse.xattr, FileUse.incomplete"
  - "slicefs_cli::cli::SCRUB_EXIT_HELP and the scrub --help text"
affects: [29-03, docs/user/scrub.md]
tech-stack:
  added: []
  patterns:
    - "strict walk = lenient walk with a `bad` callback that returns the error"
    - "a test seam: a private Caps struct, scrub() uses the consts"
key-files:
  created:
    - .planning/phases/29-scrub-damage-report/runs/gate-29-02.log
  modified:
    - crates/metadata/src/store.rs
    - crates/metadata/src/gc/mod.rs
    - crates/slicefs-cli/src/scrub.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/scrub_report_tests.rs
decisions:
  - "ERROR_CAP = 1,000 for the errors lines and for the unreadable metadata entries; the last errors line is (N more error(s) not listed)"
  - "Caps has 5 fields: bad, paths, errors, depth, dir_batch (depth and dir_batch are for the tests)"
  - "A directory that is also a parent on the path (a loop) is an unreadable metadata entry with incomplete: true, as the depth guard"
  - "Each spilled xattr value is its own use (its own seq number)"
  - "A manifest whose walk fails with no hit gives one entry; the listing is not tried (it reads the same nodes)"
  - "FileUse.xattr and FileUse.incomplete are not in the JSON when they are None or false"
requirements: [SCRB-01, SCRB-02, SCRB-03, SCRB-04]
metrics:
  duration: "about 30 min"
  completed: 2026-11-28
estimate:
  tokens: 140000
  tasks: 2
actuals:
  tokens: 17000
  tasks: 2
  commits: 2
plan_head_before: 4fda09833208e7191d625d89e3961a19d155af57
plan_head_after: 0cc1e77167d68d1db23cad58595901868765f611
---

# Phase 29 Plan 02: Scrub damage report, every root and every kind of damage Summary

`slicefs scrub` now walks the live root and each snapshot in version order. It names the paths of spilled xattr values with the xattr name, and it goes on after a bad manifest or a bad map tree. A metadata node that it cannot read is an `unreadable metadata` entry at the path where the walk stops. A depth cap, a loop check and an error cap limit the walk and the report. `scrub --help` gives the exit status block.

## What was built

- **`store.rs`**
  - `for_each_referenced_lenient(io, root, f, bad)`. An error of one manifest listing goes to `bad`, then the walk goes on with the next leaf entry. An error of one map tree walk goes to `bad`, then the walk goes on with the next map. A root record that cannot be read is still an error of the whole root.
  - `for_each_referenced` is now the lenient form with `&mut Err` as `bad`. The GC walk is strict as before, and the GC tests pass with no change.
  - `DictMetadataStore::for_each_spilled_xattr(ino, f)`: a scan of the xattr range of `ino` that reads each entry in the callback and gives the name and key of each spilled value. Inline values are skipped. It keeps no list of names.
- **`gc/mod.rs`**
  - `scrub_objects` uses the lenient walk. Each `bad(e)` is a `Walk` find.
  - A sorter push error is kept in a `RefCell`. While it is set, `bad` returns `Err` with no find, so the walk stops and `scrub_objects` returns `Err` (exit 2).
  - A new test: when `gc_tmp_dir` is a regular file, `scrub_objects` returns `Err` and gives no find.
- **`scrub.rs`**
  - The path pass runs on every root: the live root, then each snapshot sorted by `version`. `corrupted_roots` counts the snapshots too.
  - The spilled xattr values of each inode that the walk reaches are tested: the root directory, each directory and each other entry. A hit records `xattr: <name>`.
  - These read errors are `unreadable metadata` entries (`object: null`, one file entry, `files_total: 1`), not `errors` lines:
    - `load_from_root` (path `/`, `incomplete`)
    - a directory read (`incomplete`, the frame is dropped)
    - `manifest_of`
    - a manifest walk or listing with no hit
    - a content or xattr value walk with no hit
    - the xattr scan
  - Guards: `MAX_DEPTH` (4096), and a directory whose inode is already on the path (a loop). Each gives an `incomplete` entry, and the walk does not go into that directory.
  - `ERROR_CAP` (1,000) caps the `errors` lines (then one `(N more error(s) not listed)` line) and the metadata entries (then `damaged_truncated`).
  - Text output: `snapshot <v>: <path>`, ` (xattr <name>)`, ` (listing incomplete below here)`, and `metadata` in place of the ID.
  - The `Caps` seam: `scrub()` calls the private `scrub_with(store, json, CAPS)`.
- **`cli.rs`**
  - The `Scrub` doc comment of the plan.
  - `pub const SCRUB_EXIT_HELP`, with `#[command(after_help = SCRUB_EXIT_HELP)]`. Clap prints it with `-h` and with `--help`.
- **Tests**
  - Unit tests in `scrub.rs`: hard link, spilled xattr, the walk past a bad manifest, the bad directory tree with the error cap, the bad and path caps, directory batches, depth and loop.
  - Integration tests in `scrub_report_tests.rs` on the real binary: the snapshot case, no store (also with `--json`), a legacy store, the clean JSON case, and the help text. The file now has 6 tests.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 944fb10 | feat(29-02): scrub walks each snapshot, xattrs and bad metadata |
| 2 | 0cc1e77 | feat(29-02): scrub --help gives the exit status, tests of exit 0 and 2 |

## Verification

- Before the Task 1 commit:
  - `RUST_STABLE=stable scripts/safety/clippy.sh` gave `CLIPPY result=ok` and `UNSAFE files=35 tokens=153 result=ok`, rc=0.
  - `cargo test --workspace` gave 1873 passed, 0 failed, 15 ignored, rc=0.
- Before the Task 2 commit, on the final tree:
  - The clippy gate gave rc=0.
  - `cargo test --workspace` gave 1877 passed, 0 failed, 15 ignored, rc=0.
  - `retry_tests` did not fail in either run.
- `cargo test -p slicefs-cli --test scrub_report_tests`: 6 passed.
- `cargo test -p slicefs-cli --lib scrub`: 21 passed.
- `cargo test -p metadata --lib gc::`: 10 passed.
- `cargo test -p slicefs-cli --test store_header_tests`: 11 passed.
- Grep gates on HEAD:
  - `pub fn for_each_spilled_xattr`: 1
  - `unreadable metadata` in scrub.rs: 13
  - `SCRUB_EXIT_HELP` in cli.rs: 2
  - `rc=[1-9]` in the gate log: 0
  - host paths in the gate log: 0
- A check of the test: with the `bad` callback of `scrub_objects` made strict for a short time, `scrub_goes_on_after_a_damaged_manifest` failed. The code was then put back. So the test proves that the walk goes on (T-29-06).
- Gate log `runs/gate-29-02.log` has these sections: `== cargo test --workspace`, `== clippy`, `== scrub_report_tests`, `== scrub --help`, `== shellcheck` (not available).

## Deviations from Plan

1. **[Rule 2 - Correctness] A loop check in addition to `MAX_DEPTH`.**
   - Why: with the depth cap only, a loop in damaged metadata walks 4096 levels. If the loop has more than one branch, the count of paths grows exponentially.
   - What: a directory whose inode is already on the walk path is not entered. It gives the same entry shape as the depth guard: the path, `incomplete: true`, and no descent.
   - Cost: the check reads only the stack (at most `MAX_DEPTH` frames), so no new state is added (rule 12). A unit test covers it.
   - (Task 1, 944fb10.)
2. **[Test seam] `Caps` has `depth` and `dir_batch` in addition to `bad`, `paths` and `errors`.** The depth guard and the batch resume are tested with small values (a depth of 2, a batch of 3), and the tests stay fast. 29-01 asked for a test above `DIR_BATCH`. A real directory of 1,025 files through a per-op WAL was not tried (it may be slow), so the test uses a batch of 3 on 10 files and a subdirectory in the middle. It also runs with the real `DIR_BATCH`.
3. **Damage helper.** The unit test helper does not use the "+100" flip. It tries each copy of the ID bytes in the `.pack` files and flips the first payload byte after it. It keeps the flip only if a fresh read-only open reads that ID as `Corrupt`; otherwise it puts the byte back. A copy of the ID in the payload of a parent node or of the root record is thus not damaged.
4. **TDD order.**
   - Task 1: the tests and the code were written together, and the first run was green. The only RED evidence is the check of `scrub_goes_on_after_a_damaged_manifest` with a strict `bad` callback (see Verification).
   - Task 2: the help text was written before a RED run, so no RED run was done. Before the change, the help test cannot compile (`SCRUB_EXIT_HELP` does not exist). The first run with the change failed (clap drops the period at the end of the `<STORE>` help), and that test assertion was then fixed.
5. **Branch check.** The generic per-commit allow-list wants `agent-*` branches. Rule 1 of 29-EXEC-RULES.md names `exec/29-02`, so each commit asserted `HEAD == exec/29-02`.

No change outside `files_modified`.

## Decisions (rule 15)

- `ERROR_CAP = 1_000`, used for the `errors` lines and for the metadata entries (Scan, [Bad set]). Above it, the errors are counted and the last line is `(N more error(s) not listed)`. A metadata entry above the cap sets `damaged_truncated`.
- Each spilled xattr value is its own use, with its own sequence number. So an xattr value that shares a bad object with the file content of the same path gives its own `files` entry, with `xattr` set (Scan, [Path pass]).
- When the walk of a manifest fails with no hit, there is one entry, and the listing is not tried: it reads the same nodes and would fail again.
- The metadata entries come after the bad-object entries in `damaged` (Output, [JSON]).
- `xattr` and `incomplete` are not in the JSON when they are `None` or `false`. So a plain file entry keeps the form `{root, version, path}` of 29-01 (Output, [JSON]).
- The detail text names the step: `metadata tree: ..`, `directory (inode N): ..`, `manifest of inode N: ..`, `manifest <id16>: ..`, `file content <id16>: ..`, `xattr value <id16>: ..`, `xattr scan (inode N): ..`, `directory deeper than N levels: not walked`, `directory loop: inode N is also a parent directory: not walked`.
- Help: clap does not wrap the paragraph of the doc comment, so `--help` prints it as one long line. The interfaces did not ask for a wrap. `SCRUB_EXIT_HELP` has lines below 80 characters, and the test checks this.

## Known Stubs

None.

## Threat Flags

None. The plan adds no new file writes and no new inputs. T-29-06 to T-29-09 have tests:
- T-29-06: the walk past a bad manifest, and the bad directory tree.
- T-29-07: the depth guard and the loop guard, the error cap, and the bad and path caps.
- T-29-08: exit 2 and exit 0 on the real binary, and the temp folder `Err`.
- T-29-09: the GC tests pass with no change.

## Notes for plan 29-03

- **Doc text to copy:** `slicefs_cli::cli::SCRUB_EXIT_HELP` is the exit status block for `docs/user/scrub.md`. The `Scrub` doc comment is the summary paragraph.
- **JSON fields for the doc:**
  - `damaged[].object` is `null` for `error: "unreadable metadata"`.
  - `files[].xattr` is there only for an xattr value.
  - `files[].incomplete` is there only when it is true.
  - `errors` has at most `ERROR_CAP` lines plus one count line.
- **Text lines for the doc:**
  - `live: <path>` or `snapshot <v>: <path>`, then ` (xattr <name>)` or ` (listing incomplete below here)`.
  - A metadata entry shows `metadata` in place of the short ID.
- **Cost for the doc:** the path pass runs only after damage. It walks every root, so a store with K snapshots reads the directories and manifests K+1 times. Identical roots are walked again too.
- **Not fixed (main.rs is outside this plan):** the `--json` error line is `eprintln!("{{\"error\": \"{e}\"}}")`, and it does not escape the message. A store path with a `"` or a `\` gives JSON that does not parse. The warning line of a mounted store has the same form.
- **Not fixed:** a damaged tree with no loop, where many directory entries point to one subdirectory (a DAG), can still give many paths, up to the depth cap. Assumption (not verified): only a crafted store can do this. A guard needs a visited set, and rule 12 does not allow one.
- **Cost for the doc, xattrs:** the path pass also does one xattr range scan per inode per root, in addition to the manifest reads.
- **Guards for the doc:** the depth guard and the loop guard act only when the path pass runs (after a bad object or a stopped walk). A loop in a store where every object reads well is not reported.
- **Count in the stderr line:** `scrub found damage: N bad object(s), M error(s)` takes M from `errors.len()`. Above `ERROR_CAP`, M is the cap plus one (the count line), and M never counts the metadata entries. The code was not changed.
- `docs/research/gc-memory.md` still names `collect_content_keys` (from the 29-01 notes).
- The duplicate of 29-01 is still there: a `Walk` of a value that is also in the bad set gives an `errors` line and a `damaged` entry.

## Self-Check: PASSED

- FOUND: crates/metadata/src/store.rs (`pub fn for_each_spilled_xattr`)
- FOUND: crates/slicefs-cli/src/scrub.rs (`unreadable metadata`)
- FOUND: crates/slicefs-cli/src/cli.rs (`SCRUB_EXIT_HELP`)
- FOUND: crates/slicefs-cli/tests/scrub_report_tests.rs (6 tests, the snapshot case)
- FOUND: .planning/phases/29-scrub-damage-report/runs/gate-29-02.log
- FOUND: 944fb10 (ancestor of HEAD)
- FOUND: 0cc1e77 (ancestor of HEAD)
