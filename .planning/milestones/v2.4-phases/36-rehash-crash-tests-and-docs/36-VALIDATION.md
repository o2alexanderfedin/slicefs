---
phase: "36"
slug: "rehash-crash-tests-and-docs"
status: draft
nyquist_compliant: true
wave_0_complete: false
created: "2026-12-01"
---

# Phase 36 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust built-in test harness (libtest); `tempfile`; in-process opens through `slicefs_cli::mount::start` / `Started::stop` and `mount::load_store` (no FUSE mount on the host); `crash_load` unit tests (`[[example]] test = true`); Docker `crash.sh` for the `kill -9` rounds |
| **Config file** | none (workspace `Cargo.toml`, `.cargo/config.toml`) |
| **Shell setup** | `export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"` before every command; `</dev/null` on every command; `timeout 480` on each cargo call |
| **Quick run command** | one call per command: `cargo test -p slicefs-cli --test rehash_tests`, `--test scrub_report_tests`, `--lib scrub`, `--example crash_load` |
| **Crash runs** | `CRASH_ROUNDS=<n> scripts/docker-linux-test/run.sh crash kill` and `... crash stop`, one background job each, never on the macOS host; 36-03: 10 kill rounds; 36-04: 20 kill rounds and 5 stop rounds; CI (`crash.yml`) runs 50 of each on `main` and `ci/` branches |
| **Plan gate** | one background job per plan: `scripts/safety/clippy.sh`, host `cargo test --workspace`, Docker `run.sh test`; plus the crash runs in 36-03 and 36-04. Each step writes `target/36-NN-gate-<name>.log` with an `EXIT=` line |
| **Merge rule** | each plan is one PR and its final tree is mergeable alone into `develop` |

---

## Sampling Rate

- **After every task commit:** the quick command(s) of the task, each as its own call
- **After every plan:** the plan gate in the background
- **Before `/gsd-verify-work`:** the plan gates of 36-04 and 36-05 green
- **No sleeps in Rust tests**; the shell driver uses its step limits only

---

## Per-Requirement Verification Map

| Requirement / criterion | Behavior | Test file / check | Plan |
|-------------------------|----------|-------------------|------|
| OPS-01 / SC1 (rehash) | a live parent gets its new hash, parents first; a parent that is not live stays pruned | `rehash_tests.rs` `a_store_with_a_tag_rehashes_every_ref_to_sha256`, `a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it` | 36-01 |
| OPS-01 / SC1 (rehash) | a chain of three in reverse registry order; every ref reads and opens after the rehash | `rehash_tests.rs` `a_three_level_chain_is_rewritten_parents_first` | 36-01 |
| OPS-01 (rehash) | a moved parent gives a new child commit; rerun after each `Step` | `rehash_tests.rs` `a_moved_parent_gives_a_new_child_commit`, `crash_after_each_step_then_rerun` | 36-01 |
| OPS-01 / SC1 (scrub) | a tag-only bad chunk has a path under the tag; JSON `root: "ref"`, `ref` | `scrub_report_tests.rs` `a_tag_only_chunk_names_the_tag_path` | 36-02 |
| OPS-01 (scrub) | one walk per distinct tree; stop at the use cap | `scrub_report_tests.rs` `refs_on_one_tree_are_walked_once`; unit `scrub::tests::the_path_pass_stops_at_the_use_cap` | 36-02 |
| OPS-01 / SC1 (scrub) | a pruned parent is no finding | `scrub_report_tests.rs` `a_pruned_parent_gives_no_scrub_finding` | 36-02 (kept) |
| OPS-02 (oracle) | each rule of the ref oracle | `crash_load` unit tests in `examples/crash_load/refs.rs` | 36-03, 36-04 |
| OPS-02 / SC2 | kill rounds with create and delete, kill on sight, `live=yes` | `run.sh crash kill` with `CRASH_ROUNDS=10` | 36-03 |
| OPS-02 / SC2 | every command, the commit rule, a read-only mount of a ref, both modes, the run rule | `run.sh crash kill` (20 rounds), `run.sh crash stop` (5 rounds) | 36-04 |
| OPS-03 / SC3 | the layouts equal the bytes; each claim has a source | `xxd` dumps and the claim list in 36-05-SUMMARY; grep checks of the headings and links | 36-05 |

---

## Wave 0 Requirements

None: the test harness, the crash driver and `crash_load` exist.

---

## Manual-Only Verifications

| Behavior | Why manual | Check |
|----------|------------|-------|
| The 50-round CI runs of `crash.yml` with the ref actor | they run on `main` and `ci/` branches after the merge, not in a plan | read the next nightly run after the merge |

---

## Validation Sign-Off

- [x] Every task has an automated verify or a recorded run
- [x] Sampling continuity: no three tasks in a row without a check
- [x] No watch-mode flags
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
