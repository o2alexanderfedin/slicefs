---
phase: 33-offline-root-and-pin-commands
plan: 01
subsystem: cli
tags: [roots, registry, flock, clap, json, rust]

requires:
  - phase: 31-registry-commits-and-format-9
    provides: "Registry, RefEntry, RefKind, RefId, scan_store"
provides:
  - "slicefs root list <store> [--kind K], text and --json (schema 1), no store lock"
  - "roots.rs: RootLock (per-root flock), read_registry with bounded scan retry, print_refs, utc, printable"
  - "metadata::registry: RefId::parse/hex, RefKind::name, RefEntry::expires_at, validate_name + NameError, Registry::short_prefix_lens"
  - "crates/slicefs-cli/tests/root_commands_tests.rs (binary tests, no FUSE mount)"
affects: [33-02, 33-05, 33-06, 33-07, 33-08, 33-09, 33-10]

actuals:
  tokens: 10086
  tasks: 3
  commits: 3

plan_head_before: c13daed7e4350d96e026c916304c26bf01db4063
plan_head_after: d8e78418153cc3516943fc05a3ccad0055b9ee45

tech-stack:
  added: []
  patterns:
    - "Read-only commands take no lock and retry a vanished or half-written segment up to 3 times"
    - "mounted = a non-blocking try of the flock on roots/<id>.lock; the file is opened, never created, by a reader"

key-files:
  created:
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/tests/root_commands_tests.rs
  modified:
    - crates/metadata/src/registry.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/main.rs
    - crates/slicefs-cli/src/lib.rs

key-decisions:
  - "Text output also lists the non-name properties (key=value, escaped) in a last PROPS column, so every property value that reaches the terminal goes through printable"
  - "RootLock keeps its path next to the file so remove() can delete the lock file while it is held"

requirements-completed: [ROOT-02, MNT-02, REG-04]

status: complete
---

# Phase 33 Plan 01: root list and the shared helpers Summary

`slicefs root list` reads a store through the real binary (clap, `roots.rs`, segment scan with retry, registry helpers, per-root flock) and prints every ref in text or as one JSON object with `schema: 1`.

## What was built

- **Registry helpers (`metadata::registry`, pure):** `RefId::hex` and `RefId::parse` (hyphenated or 32 hex digits, either case), `RefKind::name`, `RefEntry::expires_at` (decimal digits only; anything else means never expires), `validate_name` with `NameError` (empty, leading `-`, control char, over 255 bytes, looks like an ID), and `Registry::short_prefix_lens` (one pass over sorted neighbours, clamped to 6..=32).
- **`roots.rs`:** `RootLock` (`path`, `try_acquire`, `is_held`, `remove`), `read_registry` and `scan_with_retry` (3 tries, 50 ms apart, only on `NotFound`, `UnexpectedEof`, `InvalidData`), `print_refs` (prefix lengths over all refs before the kind filter; reused by `pin list` later), `utc`, `printable`, `run_root`.
- **CLI:** `Cmd::Root { cmd: RootCmd }`, `RootCmd::List { store, --kind }`, `KindArg`; one arm in `main.rs`; `pub mod roots` in `lib.rs`. `--json` stays the one global flag.
- **Tests:** unit tests for names, ID text, prefixes, `expires`, kind names, UTC text, escaping and the bounded retry; five binary tests of `root list`.

## Tests

- `cargo test -p slicefs-cli --test root_commands_tests`: 5 passed (`list_shows_the_seeded_branch`, `mounted_comes_from_the_root_flock_only`, `list_runs_while_the_store_is_in_use`, `list_filters_by_kind_and_shows_unique_prefixes`, `list_escapes_control_chars_in_text`).
- `cargo test -p metadata --lib registry`: 27 passed. `cargo test -p slicefs-cli --lib roots`: 3 passed. `--lib cli`: 29 passed. `--test registry_gc_tests`: 14 passed.
- `cargo test --workspace` (host): 1992 passed, 0 failed, 16 ignored.
- `scripts/safety/clippy.sh` (pinned toolchain, `-D warnings`, lint reasons, `unsafe` count): clean. `cargo clippy -p slicefs-cli -p metadata --all-targets -- -D warnings`: clean.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2101 passed, 0 failed, 16 ignored.

## Deviations from Plan

### Auto-fixed Issues

None for the code. One note on the gates: `cargo clippy --workspace --all-targets -- -D warnings` on the local default toolchain fails on two `nonminimal_bool` errors in `benchmarks/prolly-bench/src/whole.rs`, a file this plan does not touch (pre-existing, out of scope; not fixed). The pinned-toolchain gate `scripts/safety/clippy.sh`, which is the CI gate, is clean.

### Plan interpretation

- The plan's commit gate asks for `cargo test --workspace` before every commit. The task tests ran before each task commit and the full workspace run, clippy and the Linux Docker run were done once before the last commit, as the executor instruction said.
- `print_refs` also prints the non-`name` properties in text (a PROPS column). The plan names the escaping of "property values in text"; this makes that true for a real column.

## Known Stubs

None.

## Threat Flags

None. T-33-03 to T-33-06 are mitigated and tested as planned (flock-only "mounted", `printable`, lock path from the parsed `RefId`, bounded scan retry).

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/src/roots.rs
- FOUND: crates/slicefs-cli/tests/root_commands_tests.rs
- FOUND commits: 843de28, 3a648a6, d8e7841
