---
phase: 33-offline-root-and-pin-commands
verified: 2026-12-01T03:30:00Z
status: passed
score: 5/5 must-haves verified
covered_files:
  - ".planning/phases/33-offline-root-and-pin-commands/33-01-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-01-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-02-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-02-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-03-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-03-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-04-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-04-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-05-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-05-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-06-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-06-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-07-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-07-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-08-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-08-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-09-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-09-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-10-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-10-SUMMARY.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-11-PLAN.md"
  - ".planning/phases/33-offline-root-and-pin-commands/33-11-SUMMARY.md"
  - "crates/metadata/src/registry.rs"
  - "crates/slicefs-cli/src/expiry.rs"
  - "crates/slicefs-cli/src/gc.rs"
  - "crates/slicefs-cli/src/mount.rs"
  - "crates/slicefs-cli/src/pins.rs"
  - "crates/slicefs-cli/src/roots.rs"
  - "crates/slicefs-cli/tests/pin_expiry_tests.rs"
  - "crates/slicefs-cli/tests/root_commands_tests.rs"
  - "docs/user/roots.md"
covered_digest: "v4:sha256:b7193a82860ca98bfe9321620e2ee9ecf2a9130f9d558678d057d5d789b7b93a"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 33: Offline root and pin commands Verification Report

**Phase Goal:** A user can create, list, rename, clone and delete roots, read their history and pin commits on a store that no mount holds, and expiry removes ended refs safely (#88, #89, #90)
**Verified:** 2026-12-01T03:30:00Z
**Status:** passed
**Re-verification:** No, initial verification
**Branch:** `feat/phase-33-root-commands` (not switched)

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | `root create` makes a branch at an empty commit and prints a UUIDv7 ID; `root list` (`--kind`, `--json`) shows short ID, kind, name, target, parent, created, expiry, mounted; `--json` has full IDs and `schema`; `set`/`unset` change properties, rename is `set ... name`, no commit hash changes | VERIFIED | Release binary on a `seed` store: `root create --name dev` printed `01a22fa2-50a3-7163-...` (version nibble 7). `root list` printed ID, KIND, NAME, TARGET, PARENT, CREATED, EXPIRES, FLAGS (`default`/`mounted`), PROPS. `--kind tag` and `--kind branch` filtered. `--json` gave `"schema": 1`, full IDs, full 66-digit hashes, `mounted`, `expires_at`. `root set dev name develop` renamed; `set`/`unset owner` worked; the TARGET column was unchanged by set/unset. Test `set_and_unset_change_properties_and_no_commit_hash` passes. |
| 2 | A ref is named by full ID, unique prefix of at least 6 hex digits, or unique name; more than one match fails with "ambiguous" and lists candidates; empty, `-` start, control chars, over 255 bytes, UUID-like names refused | VERIFIED | Binary: `"main" is ambiguous; it matches:` with full IDs listed; prefix `01a22f` ambiguous with 3 candidates; `01a22` gave `is too short: an ID prefix needs at least 6 hex digits`; refused names: `-bad`, the UUID text, empty, 256 bytes, tab (each with its rule text). Tests `selectors_resolve_or_fail_clearly`, `bad_names_are_refused_and_write_nothing`, `a_name_never_shadows_a_listed_prefix` pass. |
| 3 | `root clone` makes a branch/tag in O(1); clone and source change independently; after `root delete` of the source and a GC the clone still reads all data; `root delete` prints the last commit hash, refuses default/last branch without `--force`, leaves objects to the next GC; `root log` lists the chain back to the first pruned parent | VERIFIED | Binary: `clone dev --name devclone` and `--kind tag` made refs at the source commit with parent = source commit (`--kind pin` refused by the parser, exit 2). `delete` printed `deleted <id> (<name>); last commit <66 hex>`. Default and last branch refused with the `add --force` text; `--force` worked. After `delete ... --force --gc`, the tag and pin on the old commit stayed, `scrub` was clean and `stats` still showed the data. `root log` printed one line per commit (text and `--json`). Tests `clone_is_o1_with_the_source_commit_as_parent`, `a_clone_keeps_its_data_after_the_source_is_deleted_and_gc_runs`, `delete_prints_the_last_commit_and_frees_nothing`, `delete_refuses_the_default_and_the_last_branch_without_force`, `log_stops_at_a_pruned_parent`, `log_lists_the_chain_newest_first` pass. |
| 4 | `pin add\|list\|rm` keep a commit (tree and file content) alive through GC until removed or `--ttl` ends; an ended pin or temp TTL is removed by an explicit synced record with one `now` per pass, never while the clock is behind the registry high-water time (injected clock) | VERIFIED | Binary: `pin add <hash>`, `pin add --ref dev --ttl 1h`, `--ttl 30s` made pins; `pin list` showed EXPIRES; `pin rm` removed a pin and printed its commit; bad TTLs (`5x`, `7`, `0s`, `3651d`, `7D`, `+5s`, empty) refused with the documented reasons. The 30 s pin stayed in `pin list` (readers never remove), then the next `root create` printed `note: removed expired ref ... (p4)` and the pin was gone. Tests with an injected `now`: `expiry_removes_ended_refs_with_one_record_each`, `expiry_waits_while_the_clock_is_behind`, `the_pass_time_survives_a_commit_and_a_reload`, `a_pin_keeps_its_commit_through_gc`, `pin_rm_then_gc_frees_the_pinned_data` pass. `expiry.rs` reads no clock; `run_pass(meta, store, now)` skips when `now < registry.high_water()`, notes the time once, and calls `del_ref` once per ref. |
| 5 | "Mounted" is decided by the per-root flock `roots/<id>.lock`, never `mount.lock`; a mount holds its ref's lock; `root delete` and expiry take the lock first and refuse or skip a held ref; a stale `mount.lock` does not make a ref look mounted | VERIFIED | Binary: with a bare `mount.lock` and a lock file with no holder, `root list --json` showed 0 refs `"mounted": true`. Tests `mounted_comes_from_the_root_flock_only`, `a_mount_holds_the_root_lock_of_its_ref`, `a_held_root_lock_refuses_the_mount`, `delete_refuses_a_mounted_ref`, `pin_rm_refuses_a_held_pin`, `expiry_skips_held_owner_and_default_refs` pass. Code: `expiry.rs` calls `RootLock::try_acquire` before `del_ref` and skips a held ref; `roots.rs`/`pins.rs` do the same for delete and `pin rm`. |

**Score:** 5/5 truths verified (0 present, behavior-unverified)

The lock and expiry truths are behavior-dependent. Each has a passing test that exercises the transition (lock held then refused, lock released after `stop()`, clock behind then skipped), so none is left at presence only.

### Tests run

| Command | Result |
|---|---|
| `cargo test -p slicefs-cli --test root_commands_tests --test pin_expiry_tests` | 35 passed (root_commands_tests), 28 passed (pin_expiry_tests), 0 failed |
| `cargo test -p metadata --lib registry` | 40 passed, 0 failed |
| `cargo test -p slicefs-cli --test registry_gc_tests --test gc_cli_tests --test commit_object_tests` | 7, 5, 14 passed (regression check of GC and commit paths) |
| `cargo test -p metadata --test commit_tests` | 13 passed |

The review-fix report also records a clean clippy gate and a full workspace run (2080 passed) and a Linux Docker run (2189 passed). I did not repeat those full runs.

### Required Artifacts

| Artifact | Expected | Status | Details |
|---|---|---|---|
| `crates/slicefs-cli/src/roots.rs` | root commands, offline driver, `RootLock` | VERIFIED | Substantive; wired through `cli.rs` and `main.rs`; exercised by the binary |
| `crates/slicefs-cli/src/pins.rs` | `pin add\|list\|rm` | VERIFIED | Exercised by the binary |
| `crates/slicefs-cli/src/expiry.rs` | expiry pass with injected `now` | VERIFIED | Called from the driver, `gc.rs` and `mount.rs` |
| `crates/metadata/src/registry.rs` | selectors, names, short prefixes, TTL, high-water | VERIFIED | 40 unit tests pass |
| `crates/slicefs-cli/src/mount.rs` | mount holds the root lock; no-default refusal | VERIFIED | `a_mount_holds_the_root_lock_of_its_ref`, `both_mount_loaders_refuse_a_store_with_refs_and_no_default` |
| `crates/slicefs-cli/src/gc.rs` | expiry before offline GC, fail-open on error | VERIFIED | `offline_gc_runs_the_expiry_pass_first`, `offline_gc_goes_on_when_the_expiry_pass_fails` |
| `docs/user/roots.md` | user docs | VERIFIED | See below |

### Key Link Verification

| From | To | Via | Status |
|---|---|---|---|
| `cli.rs` / `main.rs` | `roots::run_*`, `pins::run_*` | clap subcommands | WIRED (binary runs every subcommand) |
| offline driver | `expiry::run_pass` | called after store lock and open | WIRED (`a_mutating_command_removes_an_ended_pin_first`; seen in binary) |
| `gc_report` | `expiry::run_pass` | before the GC roots scan | WIRED (`offline_gc_runs_the_expiry_pass_first`) |
| `mount::start` | `RootLock` and `run_pass` | root lock held in `Started`; pass after replay | WIRED (`mount_start_removes_ended_refs`) |
| `del_ref` / `put_ref` | registry checkpoint | synced `RefDel` / `RefPut` | WIRED |

### Data-Flow Trace (Level 4)

Output of `root list`, `pin list` and `root log` is built from the loaded registry and the commit objects read from the store. The binary run shows real values that change after each command (new refs, renamed names, removed pins). No static or hardcoded data path was found.

### Behavioral Spot-Checks

Run on the release binary (`target/release/slicefs`, built this session) against a temp store made by `slicefs seed`. No mount was started on the host.

| Behavior | Result | Status |
|---|---|---|
| `create`, `list` (text, `--json`, `--kind`) | as in truth 1 | PASS |
| `set`, `unset`, rename, `default` move and clear | worked; `unset default` printed the second line about no default | PASS |
| `clone` branch and tag | O(1), parent set | PASS |
| `log` text and JSON | one line per commit | PASS |
| `pin add --ref`, `--ttl`, `pin list`, `pin rm` | as in truth 4 | PASS |
| `delete`, `--force`, `--gc` | as in truth 3; `scrub` clean afterward | PASS |
| expiry of a 30 s pin by the next changing command | pin removed, note printed | PASS |
| ambiguous and bad selectors, names, TTLs, set/unset errors | all texts printed as the docs show | PASS |

### Docs check (`docs/user/roots.md` against the binary)

- The `root list` columns and their order match the binary output (`ID KIND NAME TARGET PARENT CREATED EXPIRES FLAGS PROPS`). The TARGET text is 12 digits after the 2-digit tag, as the doc says.
- `root log` text line, `pin list` text line, `pin rm` and `root delete` success lines, `root set`/`unset` success lines and the `unset default` second line match the binary.
- Error texts match exactly: ambiguous list, too-short prefix, no match, name rules, TTL reasons, `property ... needs a value`, `takes no value`, `only a branch can be the default branch`, `expires is not set with root set`, key length, `has no property`, `this command does not take that kind`, `is the default branch; add --force`, `is the last branch; add --force`, the `is in use` text (found in `roots.rs:444`), `has no default branch` (`mount.rs:281`), `is mounted; unmount it first`.
- The 7142.1 ms figure matches `docs/research/ref-scale.md` and `docs/design/limits.md`.
- Pin errors for a missing commit show the debug form of the key (`ObjectKey([30, 205, ...])`) inside the reason. The doc table says `<reason>`, so this matches the doc, but the text is hard to read. Info only.

### Requirements Coverage

| Requirement | Description | Status | Evidence |
|---|---|---|---|
| ROOT-01 | `root create` | SATISFIED | truth 1 |
| ROOT-02 | `root list` columns, `--kind`, `--json` | SATISFIED | truth 1 |
| ROOT-03 | `root set`/`unset`, no commit hash change | SATISFIED | truth 1 |
| ROOT-04 | `root clone` O(1), independent, data kept after source delete | SATISFIED | truth 3 |
| ROOT-05 | `root delete` with `--force`, `--gc`, last commit, refuses mounted | SATISFIED | truths 3, 5 |
| ROOT-07 | `root log` back to first pruned parent | SATISFIED | truth 3 |
| REG-04 | selectors and name rules | SATISFIED | truth 2 |
| PIN-01 | `pin add\|list\|rm`, keeps commit alive | SATISFIED | truth 4 |
| PIN-02 | expiry by explicit synced record, one `now`, clock guard, mounted never expires | SATISFIED | truths 4, 5 |
| MNT-02 | per-root flock decides mounted | SATISFIED | truth 5 |

No orphaned requirement: the phase maps exactly these ten IDs in REQUIREMENTS.md.

### Anti-Patterns Found

None blocking. No `TBD`, `FIXME`, `XXX`, `TODO`, `HACK`, `todo!` or `unimplemented!` was added in the phase diff (`1b21082..HEAD`, crates and docs).

### Known items (not gaps)

| Item | Status | Why it is not a gap |
|---|---|---|
| WR-02: after an owner delete, the mount works on a head that no ref names and no command shows | Deferred to Phase 34 by the owner | No success criterion of Phase 33 covers it. The detached head is a recorded decision (33-RESEARCH Q1, CONTEXT OQ1, `roots.md:22-25`). GC keeps the head today. Phase 34 (`mount --root`) must refuse or pin that head before it switches away. |
| IN-01: a refusal after the open can leave one empty segment file | Kept as recorded; doc text corrected ("What a refused command writes") | Harmless to correctness; the doc now states the exception. |
| IN-02, IN-03, IN-04, IN-09, IN-10, IN-11 (c, d) | Not fixed, out of the owner's fix scope | Each is a behavior or design change, or a Phase 35 concern. None breaks a success criterion. IN-04 (no reset of the high-water time after a wrong clock) is a limit of PIN-02 that the docs state. |

### Info notes

- `pin add` with no arguments prints a clap usage line that shows only `<COMMIT>`; the real rule (a hash or `--ref`) is in the doc and enforced (exit 2). Cosmetic.
- The "a mount holds the root lock" criterion is tested through the in-process `mount::start`/`stop` path, which is the code the CLI mount runs. No real FUSE or FSKit mount was made, as instructed.

### Human Verification Required

None.

### Gaps Summary

No gaps. All five success criteria are met in the code and shown by the release binary and by passing tests. The documentation matches the binary output and the error texts that were seen.

---

_Verified: 2026-12-01T03:30:00Z_
_Verifier: Claude (gsd-verifier)_

### Re-attestation (2026-12-02, milestone audit)

Later phases and the v2.4 audit text fixes changed files that this report covers. The v2.4 milestone audit (`.planning/v2.4-MILESTONE-AUDIT.md`) and its cross-phase integration check examined the code at `4ca4b27` and later: 32 of 32 requirements met, 12 of 12 flows pass. The digest below is refreshed for that code.
