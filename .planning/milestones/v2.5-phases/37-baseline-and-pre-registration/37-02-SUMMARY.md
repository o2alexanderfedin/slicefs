---
phase: 37-baseline-and-pre-registration
plan: 02
subsystem: testing
tags: [inventory, storage-call-sites, memio-switches, bash, awk, pre-registration]

requires: []
provides:
  - "scripts/storage-inventory.sh: the storage call-site and MemIo switch inventory as a regenerable, deterministic listing"
  - "inventory.generated.tsv: the committed raw listing (148 files, 22 switches, 250 switch sites) that INVENTORY.md reviews"
affects: [37-04, 41, 42, 44]

actuals:
  tokens: 21000
  tasks: 2
  commits: 2

plan_head_before: f88bfc04b9009fcb65dcce2ab0b53b3a3d95c1ad
plan_head_after: 9cae7d1df6987039d503c1b92d52214d074b66e5

tech-stack:
  added: []
  patterns:
    - "inventory as a script: grep and awk do the scan, a human reviews the output (CONTEXT [Inventory])"
    - "one awk program per file; the pattern goes in through ENVIRON (BSD awk and mawk safe)"
    - "a closed list of MemIo names: a new pub fn in neither list stops the script"

key-files:
  created:
    - scripts/storage-inventory.sh
    - .planning/phases/37-baseline-and-pre-registration/inventory.generated.tsv
  modified: []

key-decisions:
  - "Test regions are found by brace depth after #[cfg(test)], for any item (mod block, impl, struct, fn, use), not only for mod name {"
  - "Role names are fixed in role_of; hits that only look like storage (mutex try_lock, FUSE statfs names, fd flags) keep the role not-storage and stay in the listing"
  - "A hit in pack_io.rs is always class excluded-packio, also inside an inline test block"
  - "total switches= is the number of switch names (22); sites= is the number of real call sites (a switch with no site gets one placeholder line that is not counted)"
  - "Observers print in sorted name order; switches print in sorted name order, then file, then line"

requirements-completed: []

coverage:
  - id: D1
    description: "The script lists every storage hit with class, file:line and role; no prod file has the role unclassified"
    requirement: "BASE-02"
    verification:
      - kind: integration
        ref: "bash scripts/storage-inventory.sh | awk -F'\\t' '$1==\"file\" && $4>0 && $3==\"unclassified\"' | wc -l == 0"
        status: pass
    human_judgment: false
  - id: D2
    description: "Every pub fn of impl MemIo is one of 22 switches or 11 observers; a new pub fn makes the script exit 1; all 22 switches have at least one site"
    requirement: "BASE-02"
    verification:
      - kind: integration
        ref: "bash scripts/storage-inventory.sh (rc 0); negative fixture with an added pub fn gives rc 1 and 'new MemIo pub fn not classified'"
        status: pass
    human_judgment: false
  - id: D3
    description: "The 14 helper sites resolve one level to the test fns that call the helper; none is unresolved"
    requirement: "BASE-02"
    verification:
      - kind: integration
        ref: "awk -F'\\t' '$1==\"switch\" && $7==\"unresolved\"' inventory.generated.tsv | wc -l == 0"
        status: pass
    human_judgment: false
  - id: D4
    description: "The D8 local-by-contract names are all found (14 names, none missing), including the punch probe in pack_io.rs"
    requirement: "BASE-02"
    verification:
      - kind: integration
        ref: "grep -c '^check<TAB>[^<TAB>]*<TAB>missing' inventory.generated.tsv == 0"
        status: pass
    human_judgment: false
  - id: D5
    description: "The output is byte-identical on the macOS host (BSD awk) and in the Linux image (mawk), and equals the committed listing"
    requirement: "BASE-02"
    verification:
      - kind: integration
        ref: "docker run slicefs-fusetest bash scripts/storage-inventory.sh | cmp - inventory.generated.tsv"
        status: pass
    human_judgment: false
  - id: D6
    description: "The role of each file and the meaning of the not-storage hits need a human read in plan 37-04"
    verification: []
    human_judgment: true
    rationale: "The script classifies by path and by a read of the matched lines; the reviewed INVENTORY.md is the human check"

duration: 40min
completed: 2026-12-02
status: complete
---

# Phase 37 Plan 02: Storage inventory script Summary

**`scripts/storage-inventory.sh` lists 250 production storage hits in 148 files with a class and a role, all 22 MemIo switches with 250 call sites (14 helper sites resolved to their tests), 11 observers and 14 D8 cross-checks; the output is byte-identical on macOS and in the Linux image.**

## Performance

- **Duration:** 40 min
- **Tasks:** 2 (1 tracer, 1 auto)
- **Files created:** 2 (no product code changed)
- **Run time of the script:** about 9 s on the host (loaded), about 3 s in the Linux image

## Accomplishments

- Task 1 (tracer): the whole path for a narrow pattern and one switch (`hold_syncs`): sorted walk, class by path, test regions by brace depth, `hit`, `file`, `switch` and `total` records, committed listing, regenerate and diff. The 8 production `std::fs` lines of `wal/mod.rs` after its inline test code are kept (Pitfall 5 of the research).
- Task 2: the full research pattern, the role table, the closed lists of 22 switches and 11 observers, one-level helper resolution, the D8 cross-check, and the Linux run.
- Totals at the commit: `prod=250 test=1261 bench=74 excluded=37 files=148 switches=22 sites=250`. Per-switch site counts match the research table (for example `hold_syncs` 32, `crash` 69, `flip` 18, `set_fail_reads` 20). Switch sites: 236 are in `#[test]` fns, 14 are in helpers, 0 are production code.
- The `excluded-packio` class lists the 37 hits of `pack_io.rs`, so the punch probe is visible (`check probe_punch found crates/chunk-store/src/pack_io.rs:361`).

## Task Commits

1. **Task 1: narrow pattern and one switch, end to end (tracer)** - `b9605bb` (feat)
2. **Task 2: full pattern set, 22 switches, 11 observers, helpers, D8 cross-check, Linux** - `9cae7d1` (feat)

**Plan metadata:** the commit that holds this SUMMARY (docs: complete plan)

## Decisions Made

Reversible choices, decided here (the owner sees them in INVENTORY.md at plan 37-04):

- **Test regions:** any item that follows `#[cfg(test)]` is a test region, found by brace depth (strings, char literals and trailing comments are cut before the count). Reason: `wal/mod.rs` has `#[cfg(test)] struct Parker` and `#[cfg(test)] impl Parker`, not only `mod name {`. The script stops with an error when the braces of a file do not balance.
- **Comment lines:** a line that starts with `//` is skipped. A trailing ` //` comment is cut before the pattern is tried. Block comments are not handled (none matched).
- **Roles:** wal, segment, mount-lock, rehash, extsort, packio, header-format, roots-lock, ctl, gc-spool, gc, scratch, mount, seed, stats, dead-crate, bench (the plan list); and, from a read of the matched lines of the other prod files: `packio-user` (chunk-store `lib.rs`, `run.rs`: `read_at`/`write_at`/`set_len` through a PackIo handle; the only direct call is `std::fs::remove_dir_all` at `lib.rs:1703`), `packio-wrapper` (`retry.rs`), `memio` (`mem.rs`), `statfs-space` (`filesystem.rs`, `gc_pacing.rs`: `libc::statvfs` and `statfs` of the store directory), `not-storage` (`lock_stats.rs`, `sync.rs`, `metadata/src/store.rs`: mutex `try_lock`; `fuse_callbacks.rs`, `handlers.rs`: FUSE `statfs` names; `signals.rs`: `fcntl` on an fd; `fuset_watch.rs`, `backend.rs`, `alloc_tune.rs`). Non-prod files get `test-code` or `bench` when the path table has no entry.
- **Class of pack_io.rs hits:** always `excluded-packio`.
- **Counts in `total`:** `switches=` counts names (22), `sites=` counts call sites.
- **Wide pattern noise:** the wide pattern also matches mutex `try_lock`, `statfs` names and `tempfile`. These hits stay in the listing with the role `not-storage` (31 prod hits). Plan 37-04 decides what INVENTORY.md says about them. Nothing is dropped.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing critical] A `struct Flock` check for the D8 flock type**
- **Found during:** Task 2 (D8 cross-check)
- **Issue:** The plan truth names "the flock type", but the plan list of D8 names has `TryLockError` and no flock type. The first sorted hit of `TryLockError` is a mutex `TryLockError` in `chunk-store/src/lock_stats.rs`, which does not prove that the file lock type is covered.
- **Fix:** Added the name `struct Flock` to `D8_NAMES`; it is found at `crates/slicefs-cli/src/header.rs:759`. The 13 names of the plan stay.
- **Files modified:** scripts/storage-inventory.sh
- **Committed in:** 9cae7d1

**2. [Rule 2 - Missing critical] Reverse check of the MemIo lists**
- **Found during:** Task 2 (impl MemIo check)
- **Issue:** The plan stops the script for a new pub fn that is in neither list. A renamed or removed switch would stay in the list and produce a switch record with no site and a wrong mem.rs line.
- **Fix:** The script also exits 1 with `listed MemIo name not in impl MemIo: <name>` when a listed name is not a pub fn of `impl MemIo`.
- **Files modified:** scripts/storage-inventory.sh
- **Committed in:** 9cae7d1

**3. [Rule 3 - Blocking] Switch list passed to awk on one line**
- **Found during:** Task 2
- **Issue:** The SWITCHES list spans several lines, and `awk -v` rejects a newline in the value (BSD awk: "newline in string").
- **Fix:** The script passes `$(echo $SWITCHES)` (one line) to awk.
- **Files modified:** scripts/storage-inventory.sh
- **Committed in:** 9cae7d1

**4. [Rule 3 - Process] Plan head ledger**
- The ledger file `gsd-plan-head-before-37-02` was written before the first commit, and `plan_head_before` is measured from it (HEAD at the start, `f88bfc0`). `git rev-list --count` gives 2.

---

**Total deviations:** 4 (2 Rule 2, 2 Rule 3/process). **Impact:** none on scope; the script is stricter than the plan text.

## Issues Encountered

- The Linux image has mawk, and the host has BSD awk. The script uses only constructs that both accept (bracket forms for braces, no `-v` for the regex, no interval expressions). The first Linux run was identical to the host output.
- The script takes about 9 s on a loaded host. The helper resolution scans each file once per helper and is cached.

## Known Stubs

None.

## Threat Flags

None. The script only reads files; it prints repo-relative paths. The listing has no text that starts with `/Users/` or `/home/`.

## Next Phase Readiness

Plan 37-04 can write INVENTORY.md from `inventory.generated.tsv`. `check-phase37.sh inventory` reads the `file` record (fields 2 to 4: path, role, prod count) and the `switch` record (field 2: name). The script gives them in the format that check expects. `check-phase37.sh scripts` passes. All helper sites resolve in the same file, so no cross-file helper needs a hand check. The 14 helper sites and the `crash` sites of other types (the receiver is not checked) are left to the review in plan 37-04.

## Self-Check: PASSED

- `scripts/storage-inventory.sh` and `inventory.generated.tsv` exist.
- Commits `b9605bb` and `9cae7d1` are in the history of HEAD.
- Output of a new run equals the committed listing (rc 0); the Docker run gives an identical file (`cmp`).
- Acceptance: 22 distinct switches, 11 observers, `check probe_punch` found in `pack_io.rs`, 0 unclassified prod files, `observer len` 1 and `switch len` 0, 0 missing D8 names.
- `git diff --name-only f88bfc0..HEAD` lists only the two planned files.
