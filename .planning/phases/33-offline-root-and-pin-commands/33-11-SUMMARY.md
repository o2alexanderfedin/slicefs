---
phase: 33-offline-root-and-pin-commands
plan: 11
subsystem: docs
tags: [bench, docs, ref-scale, roots, pins, IN-04]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-01..10: the root and pin commands, the mount root lock, the expiry hooks, docs/user/roots.md"
provides:
  - "The ignored bench case raw_hash_verify and one release run of it on 1,000,000 files (IN-04)"
  - "docs/research/ref-scale.md section Raw-hash ref verify, cited by docs/design/limits.md and docs/user/roots.md"
  - "docs/user/roots.md as the complete user guide of the root and pin commands"
  - "No public doc says that no command makes a tag"
affects: []

actuals:
  tokens: 9000
  tasks: 2
  commits: 2

plan_head_before: f7270c08d96ca9d3bc2de5fec254a761e6e3134f
plan_head_after: d239286676264a324d717f63aca60c6a0d477867

tech-stack:
  added: []
  patterns:
    - "ref_scale_bench.rs: one shared store setup (build_bench) for both ignored cases"

key-files:
  created: []
  modified:
    - crates/metadata/tests/ref_scale_bench.rs
    - docs/research/ref-scale.md
    - docs/design/limits.md
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/user/upgrade.md
    - README.md

key-decisions:
  - "The page docs/user/roots.md was written by 33-05..10 from the code; this plan checked its messages against the code and added only what was missing"

requirements-completed: [ROOT-01, ROOT-02, ROOT-03, ROOT-04, ROOT-05, ROOT-07, REG-04, PIN-01, PIN-02, MNT-02]

status: complete
---

# Phase 33 Plan 11: The raw-hash verify bench and the user docs Summary

The verify that `pin add <hash>` runs costs 7142.1 ms on a 1,000,000-file state (a ref at the head: 19.9 ms), measured once in release, and `docs/user/roots.md` is the one user page of all root and pin commands.

## What was built

- **`ref_scale_bench.rs`:** the ignored case `raw_hash_verify`. It builds the same store as `ref_scale` (the setup moved into `build_bench`; `ref_scale` is unchanged in behavior), makes commit A and then commit B (B is the head), and times `put_ref` of a tag at A (verify path) and at B (no walk). It prints one `os=.. arch=.. files=.. objects=.. bulk_store_s=..` line and then the whole table in one `say`, so the header is the end marker. The store folder is never printed. The module doc has the run command.
- **`docs/research/ref-scale.md`:** the section `## Raw-hash ref verify` (question, short answer, method, table, caveat that the 30290 objects share content, and the note that `pin add --ref` takes no walk).
- **`docs/design/limits.md`:** the raw-hash bullet gives the time and links the section. The "no command makes a tag" sentence names `slicefs root` and `slicefs pin`.
- **`docs/user/roots.md`:** see Docs below.
- **`README.md`, `docs/user/limits.md`, `docs/user/upgrade.md`:** the stale sentence is replaced; the README feature line and the limits page link `roots.md`; the README quick start has `slicefs root list ./my-store`.

## The bench numbers

One release run, `FILES=1000000`, log `target/raw-hash-verify-bench.log` (not committed). The run took 9.85 s in the test and finished at once; the 20 minute figure in the module doc belongs to `ref_scale`, not to this case.

```
os=macos arch=x86_64 files=1000000 objects=30290 bulk_store_s=2.48

| files | objects | raw-hash put_ref ms | head put_ref ms |
|---|---|---|---|
| 1000000 | 30290 | 7142.1 | 19.9 |
test result: ok. 1 passed
```

Every number in the new section of `ref-scale.md`, in `limits.md` and in `roots.md` is in this log. The fixture's files share content, so the `contains` part is small; the docs say so. One run; no mean.

## Tests

- Smoke run (debug, `FILES=3000`): table printed (raw-hash 102.1 ms, head 20.8 ms; not recorded in docs).
- `cargo test -p metadata --test ref_scale_bench`: 2 ignored.
- `cargo test --workspace` (host): 2071 passed, 0 failed, 17 ignored (33-10: 16 ignored; +1 is `raw_hash_verify`).
- `scripts/safety/clippy.sh`: clean, unsafe gate ok.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2180 passed, 0 failed, 17 ignored.
- Doc gates of Task 2 (all ten command names, no "No command makes a tag", `read-only mount`, `docs/user/roots.md` in the README, `roots.md` in limits, no `/Users/` or `/home/`, no licence text, no email address): pass.
- The gates ran once on the final tree, before the two commits. No product code changed.

## Check of roots.md against the code

I took the message texts of the page (about 40 fragments) and searched the code for each. All are in `crates/slicefs-cli/src/*.rs` or `crates/metadata`; the few with no direct hit are built by `format!` (key and value limits, the three `stays:` notes, the delete refusals) and the format strings match. The flags in `cli.rs` match (`--force`, `--gc`, `--kind`, `--name` with hyphen values). `seed` names its branch `main` and makes it the default (`seed.rs`). The page needed no correction of a false claim.

## Deviations from Plan

- **[Doc scope] The page was not rewritten.** The task text says to write `roots.md` as a new file; 33-05..10 had written it. I kept it and added: the title "Branches, tags and pins" (was "Roots and refs"), a section "What a ref is" (parts, default branch, the `seed` branch, a mount opens the head, #86), the measured time in "How the target is checked", and three sections: "Space and GC", "After a crash", "Exit status". The read-only limit was already there and matches the code.
- **[Rule 2 - stale text] `docs/user/upgrade.md`** also said "no command makes a tag yet". It is not in the plan file list; I fixed it, because the plan goal is that no public doc says it.
- **[Bench] The two commits are by file, not by the pure task split:** the first commit holds the `docs/design/limits.md` change of both tasks (the bench number and the stale sentence), because the file is one.
- **The release run was short** (9.85 s), so no 540 s polls were needed. The log was read once, after the background job reported exit 0.

## Docs

- `docs/user/roots.md`: new intro and "What a ref is"; "Space and GC"; "After a crash"; "Exit status"; the measured time with a link to `ref-scale.md`.
- `docs/research/ref-scale.md`, `docs/design/limits.md`, `docs/user/limits.md`, `docs/user/upgrade.md`, `README.md`: as above.
- New text uses short sentences; no home folder path, no email address, no licence text.

## Known Stubs

None.

## Threat Flags

None. T-33-34 is mitigated (the bench prints no folder; the doc gate finds no home path). T-33-35 is mitigated (each number is in the kept log).

## Commits

- 33a4541 feat(33-11): measure the raw-hash ref verify on a 1,000,000-file state (IN-04)
- d239286 docs(33-11): roots.md is the user guide of the root and pin commands; no doc says that no command makes a tag

Both end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, as the task says, not the harness reminder's model.

## Self-Check: PASSED

- FOUND: `fn raw_hash_verify` (1), `## Raw-hash ref verify` (1), `docs/user/roots.md`.
- FOUND commits: 33a4541, d239286 on `feat/phase-33-root-commands`.
