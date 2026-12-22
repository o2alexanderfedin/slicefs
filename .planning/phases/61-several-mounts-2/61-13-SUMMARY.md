---
phase: 61-several-mounts-2
plan: 13
subsystem: phase gates, docs sweep, FSKit CI
tags: [several-mounts, MULTI-03, MULTI-04, MULTI-06, MULTI-07, MULTI-08, gates, af:plain]
status: in-progress
---

# Phase 61 Plan 13: Final gates Summary

The phase PR closes #740.

(Work in progress: the gate table follows.)

## Task 1: sweep and docs checks

- Sweep: `grep -rniE 'more than one root|gc guard' docs README.md crates/slicefs-cli/src/cli.rs`: 0. `grep -rn '#740' docs README.md scripts crates`: 0 (the four E4 code comments of mount.rs and store_host.rs named the issue; they now say "E4 of Phase 61"). No page states the 30 s wait of the first mount point or the old one-answer signal text.
- run.sh line 11: the usage line of `multi-mount` names MULTI-01, 03, 04, 06, 07, 08 and what each step checks.
- docs-check on the final tree: `commands target/debug/slicefs` ok; `facts` troubleshooting (51 rows) ok; `facts` reporting-bugs (18 rows) ok; `selftest` ok; `index` ok; `pages` (13 changed pages) ok; `inbound` ok; `stale` (report only): commands.md 4, roots.md 3, all other changed pages 0.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| README.md | changed (61-08: the root list example output, the MOUNT column) | yes | ok |
| docs/design/limits.md | changed (61-01: GC beside all mounts; 61-13: stored once after the commit, #747) | yes | ok |
| docs/design/request-handling.md | changed (61-03: the collector row) | yes | ok |
| docs/design/store-format.md | changed (61-01, 61-07, 61-11) | yes | ok |
| docs/design/unsafe-review.md | changed (61-05, 61-10: entries and count lines) | yes | ok |
| docs/user/README.md | changed (61-05, 61-06, 61-07, 61-11) | yes | ok |
| docs/user/commands.md | changed (generated from the help of cli.rs: 61-03, 61-05, 61-06, 61-08, 61-09) | yes | ok |
| docs/user/config.md | changed (61-11: the key run_dir) | yes | ok |
| docs/user/limits.md | changed (61-01, 61-04, 61-05, 61-11; 61-13: stored once after the commit, #747) | yes | ok |
| docs/user/quick-start.md | changed (61-07: console output only) | yes | ok |
| docs/user/reporting-bugs.md | changed (61-09: the list of mounts) | yes | ok |
| docs/user/roots.md | changed (61-07, 61-08, 61-11) | yes | ok |
| docs/user/troubleshooting.md | changed (61-01, 61-05, 61-06, 61-07, 61-11) | yes | ok |

Each row comes from the af:plain table of its plan SUMMARY (61-01 to 61-11). The #747 sentences of 61-13 went through one af:plain pass; `same-facts` draft to final: ok; `pages` ok.
