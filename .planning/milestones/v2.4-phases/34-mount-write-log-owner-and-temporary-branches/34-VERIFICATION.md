---
phase: 34-mount-write-log-owner-and-temporary-branches
verified: 2026-12-01T12:33:10Z
status: passed
score: 4/4 must-haves verified
covered_files: [".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-01-PLAN.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-01-SUMMARY.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-02-PLAN.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-02-SUMMARY.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-03-PLAN.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-03-SUMMARY.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-04-PLAN.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-04-SUMMARY.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-05-PLAN.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-05-SUMMARY.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-06-PLAN.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-06-SUMMARY.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-07-PLAN.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-07-SUMMARY.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-08-PLAN.md", ".planning/phases/34-mount-write-log-owner-and-temporary-branches/34-08-SUMMARY.md", "README.md", "crates/slicefs-cli/src/cli.rs", "crates/slicefs-cli/src/filesystem.rs", "crates/slicefs-cli/src/handlers.rs", "crates/slicefs-cli/src/lib.rs", "crates/slicefs-cli/src/main.rs", "crates/slicefs-cli/src/mount.rs", "crates/slicefs-cli/src/mount_target.rs", "crates/slicefs-cli/src/roots.rs", "crates/slicefs-cli/tests/mount_roots_tests.rs", "crates/slicefs-cli/tests/store_header_tests.rs", "crates/slicefs-cli/tests/temp_branch_tests.rs", "docs/design/limits.md", "docs/design/store-format.md", "docs/design/write-log.md", "docs/user/limits.md", "docs/user/roots.md", "scripts/docker-linux-test/roots-smoke.sh", "scripts/docker-linux-test/run.sh"]
covered_digest: "v4:sha256:c1b4cf2f40b39d59823ed003baf9c043f9275b34b473dce5f4327eaa191e51e4"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 34: Mount, write-log owner and temporary branches - Verification Report

**Phase Goal:** A user can mount any branch or tag, no write is lost or applied to the wrong ref after a crash, and a commit can be mounted writable through a temporary branch that cleans itself up (#86)
**Verified:** 2026-12-01T12:33:10Z, on branch `feat/phase-34-mount-roots` at `996fde5`
**Status:** passed
**Re-verification:** No (initial verification)

The verdict comes from the code and from test runs made for this report, not from the SUMMARY files:
- `cargo test -p slicefs-cli --test temp_branch_tests --test mount_roots_tests`: `temp_branch_tests` 21 passed, `mount_roots_tests` 26 passed, 0 failed.
- Lib unit tests run by name: `handlers::tests::read_only*` (2), `mount_target::` (3), `mount::tests::a_tag_mount_starts_no_thread`, `mount::tests::ro_compat*` (5), `mount::tests::temp_end_line_text_and_json`, `cli::tests::test_mount*` (5). All passed.
- `scripts/docker-linux-test/run.sh roots-smoke` (Linux FUSE in Docker, not on the macOS host): EXIT=0; all 16 checked steps ok (plus 3 info lines).

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | `slicefs mount --root <ref>` mounts that branch writable; a tag mounts read-only (a write gives a read-only error); without `--root` the default branch is mounted | VERIFIED | `resolve_target` (`mount_target.rs:91`) takes `--root` through `Registry::resolve`, uses the default branch without it, and refuses a temp ref. `Target::is_writable` (`mount_target.rs:72`) is false for a tag or pin. `start` (`mount.rs:796-831`) uses the writable path or `load_read_only_at`, adds `MountOption::RO` (`mount.rs:878-880`) and calls `set_read_only` (`mount.rs:887`). The 13 handler guards return `EROFS` (`handlers.rs:195-757`). Tests: `mounts_the_named_branch` (`mount_roots_tests.rs:200`), `mounts_the_default_branch` (`:525`), `a_tag_mounts_read_only` (`:577`; RO option, EROFS on create and mkdir, no segment written, head unchanged), `a_pin_mounts_read_only` (`:643`), `handlers::tests::read_only_refuses_every_change_with_erofs` (`handlers.rs:1630`, 16 requests), `mount::tests::a_tag_mount_starts_no_thread` (`mount.rs:1868`). Kernel path: Docker steps `tag-write-refused` ("Read-only file system"), `tag-no-file` and `tag-line`. |
| 2 | After a `kill -9` on ref B with fsynced writes in its write log, `mount --root A` first replays B's log onto B and commits it; A mounts unchanged and B has every write | VERIFIED | `recover_pending_log` (`mount_target.rs:204-236`) opens the head of the scan (the log owner), streams `oplog::replay_log`, commits and syncs. `start` calls it before `resolve_target` and scans again (`mount.rs:771-783`). `switch_head` refuses a non-empty log (`mount_target.rs:257`). Tests: `crash_on_b_then_mount_a_replays_onto_b` (`mount_roots_tests.rs:268`): 300 KiB written on dev, crash, then `--root main`; main is unchanged at M, dev's target moves, `b.bin` is byte-equal on dev and absent from main, and a later dev mount reads it back. `crash_matrix` (`:311`; dev->main, dev->dev, dev->default, main->dev). The crash points: `crash_after_the_recovery_commit` (`:407`), `a_torn_switch_leaves_the_old_head` (`:437`), `crash_right_after_the_switch` (`:464`). `a_detached_head_with_a_log_is_replayed_then_kept` (`:362`), `a_tag_mount_replays_a_crash_log_first` (`:673`). Unit test `mount_target::tests::switch_refuses_a_pending_log` (`mount_target.rs:548`). |
| 3 | `slicefs mount <mp> --store S --commit <hash> --temp` mounts that commit through a new temporary branch; writes work and do not change the original commit or any branch; at unmount the temp branch is deleted and its final commit hash is printed | VERIFIED | CLI: `--commit` `requires = "temp"`, `conflicts_with = "root"` (`cli.rs:167`), and `--temp` `requires = "commit"` (`cli.rs:172`). `start` checks the flags and the 66-hex hash (`mount.rs:699-710`), then `make_temp_ref` (`mount_target.rs:362`, `put_ref` with protocol C). The switch to the temp ref comes before the first request (`mount.rs:810-817`). At stop: `finish_temp`/`remove_temp` (`mount_target.rs:457-497`) write one switch record to the default branch without the temp ref. `run_mount` prints `temp_end_line` after `stop` (`mount.rs:1223-1225`). Tests: `temp_mount_writes_to_a_new_temp_branch` (`temp_branch_tests.rs:376`; H and main unchanged, the temp ref moves), `temp_mount_cleans_up` (`:567`; `TempEnd::Removed`, head = main at M, no temp ref, other refs equal, lock file gone, final commit pinnable through `gc`), `a_temp_mount_with_no_write_cleans_up` (`:618`), `temp_refusals_write_nothing` (`:471`), `a_temp_mount_on_a_store_with_no_refs_is_refused` (`:521`), `a_temp_mount_needs_a_default_branch` (`:544`), `mount::tests::temp_end_line_text_and_json` (`mount.rs:2165`), `cli::tests::test_mount_commit_temp_parse` (`cli.rs:583`). Real FUSE: Docker `temp-write`, `temp-read`, `temp-line` (`temp branch 01a23191-... removed; final commit 1e311a9d...`), `temp-line-once`, `final-commit-new`, `no-temp-ref`, `main-unchanged`. |
| 4 | A temporary branch has a default TTL of 24 h; one left by a crashed mount is replayed onto itself at the next mount and committed, then gets a TTL of 24 h from that mount, and is reaped when the TTL ends (never while it is mounted); `root set <store> <temp> kind branch` promotes it and clears the TTL | VERIFIED | `TEMP_TTL_SECS = 86_400` (`mount_target.rs:53`). `sweep_temp_refs` (`mount_target.rs:412-430`) skips the owner, refs with an end time, and held refs. `start` runs it after `expiry::run_pass` with the same `now`, and not when `clock_behind` (`mount.rs:917-921`). `run_pass` skips the owner, the default and held refs (`expiry.rs:88-109`). Promote: the `"kind"` arm of `run_set` (`roots.rs:575-587`) sets `Branch` and removes `expires`; `run_unset` refuses `kind`. Tests: `crashed_temp_is_replayed_then_gets_a_ttl` (`temp_branch_tests.rs:679`; no TTL while mounted, crash, the next default mount replays onto T, `t.txt` is in T's tree, `expires` is in [t0, t1] + 86400, main unchanged), `ended_temp_is_reaped_unless_held` (`:707`), `orphan_temp_gets_a_ttl` (`:731`), `the_sweep_leaves_held_and_timed_refs` (`:759`), `a_crashed_temp_can_be_promoted_before_the_next_mount` (`:787`), `promote_turns_a_temp_into_a_branch` (`:176`), `promote_refusals_write_nothing` (`:216`), `unset_kind_is_refused` (`:252`), `a_clock_behind_gives_no_end_time_to_a_left_temp_ref` (`:839`), `a_clock_behind_gives_the_rescue_ref_no_end_time` (`:856`). |

**Score:** 4/4 truths verified (0 present but behavior-unverified)

Each of these truths depends on behavior (a state transition, or the order of crash recovery). Each one has passing behavioral tests that I ran myself, so none is marked VERIFIED on code presence alone.

Notes on how the evidence reaches the criteria:
- **SC2, the meaning of "kill -9":** the tests crash in-process: `flush_wal` (the writes are fsynced), then `Started::stop` with no `shutdown`. `stop_without_shutdown_leaves_the_write_log` (`mount_roots_tests.rs:156`) shows that this leaves the same on-disk state as a kill. CONTEXT [Tests] and 34-VALIDATION ("The kill -9 rounds with refs are Phase 36") put real-process `kill -9` rounds in Phase 36 (ROADMAP: "kill -9 rounds with the new commands").
- **SC4, two tests:** no single test runs replay -> TTL -> reap from start to end, because `start` has no clock input. `crashed_temp_is_replayed_then_gets_a_ttl` proves the replay and the 24 h `expires`. `ended_temp_is_reaped_unless_held` proves the reap of an ended temp ref and the skip of a held one. The `expires` property joins the two tests.
- **SC4, a deliberate change (CR-01 fix):** when the clock is behind the registry high-water time, the mount gives no end time. The ref keeps no TTL until a writable mount with a correct clock gives it 24 h. This keeps the locked intent ("keeps the crashed writes for 24 h"), and `roots.md` documents it.
- **The 34-01 truth "a pending log of B ... is refused"** was replaced by design in 34-03 (replay first). `refuse_foreign_log` stays as a guard, and `start` can no longer reach it.

### Plan must-haves (supporting)

The 4/4 score counts the ROADMAP criteria only. The PLAN truths are not scored one by one; the same test runs cover them (the 34-01 refusal truth was replaced by 34-03, see above). All 8 PLANs: `verify.artifacts` gave 18/18 artifacts passed (exit 0 for each plan), and `verify.key-links` gave 18/18 links verified (exit 0 for each plan). The PLANs have no `prohibitions` and no `<human-check>` blocks.

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs-cli/src/mount_target.rs` | Target, resolve_target, recover_pending_log, switch_head, rescue, make_temp_ref, sweep, finish_temp | VERIFIED | 588 lines, real logic. Each function is called from `mount.rs` `start` or `stop`. |
| `crates/slicefs-cli/src/mount.rs` | StartArgs.root/commit/temp, start order, StopReport, TempEnd, temp_end_line | VERIFIED | `mount.rs:585-590`, `639-674`, `689-969`, `982-1030`, `1223-1225` |
| `crates/slicefs-cli/src/handlers.rs` | EROFS guard | VERIFIED | 13 `is_read_only()` checks, before `logged()` |
| `crates/slicefs-cli/src/roots.rs` | promote `kind` arm, `unset kind` refusal | VERIFIED | `roots.rs:575-587`, `630` |
| `crates/slicefs-cli/src/filesystem.rs` | `final_commit_ok` (WR-01) | VERIFIED | `filesystem.rs:1280`, `3834`, `3845` |
| `crates/slicefs-cli/tests/mount_roots_tests.rs` | MNT-01/MNT-03 tests | VERIFIED | 26 tests, all pass |
| `crates/slicefs-cli/tests/temp_branch_tests.rs` | TMP-01/02/03 tests | VERIFIED | 21 tests, all pass |
| `scripts/docker-linux-test/roots-smoke.sh` | live tag and temp mount check | VERIFIED | Run by `run.sh roots-smoke`, `smoke` and `all`. EXIT=0 in this verification. |

### Key Link Verification

| From | To | Via | Status |
|------|----|-----|--------|
| `main.rs` `Cmd::Mount` | `mount.rs` `StartArgs` | root, commit, temp, json go to `run_mount` | WIRED |
| `mount.rs` `start` | `recover_pending_log` | called when the log is not empty, before resolve, then a second scan (`mount.rs:771-783`) | WIRED |
| `mount.rs` `start` | `rescue_detached_head` -> `make_temp_ref` -> `switch_head` | writable path, in this order (`mount.rs:803-817`) | WIRED |
| `mount.rs` `start` | `expiry::run_pass` -> `sweep_temp_refs` | writable mounts only; no sweep when the clock is behind (`mount.rs:917-921`) | WIRED |
| `Started::stop` | `finish_temp` | after `drop(fs)` and before the root lock is released; `remove()` of the lock file when the ref is removed (`mount.rs:1015-1026`) | WIRED |
| `run_mount` | stdout | `temp_end_line(end, json)` after `stop`, before `mounted?` (`mount.rs:1223-1225`) | WIRED (Docker `temp-line-once`) |
| `handlers.rs` | `filesystem.rs` | `fs.is_read_only()` before any change or log record | WIRED |
| `run.sh` | `roots-smoke.sh` | modes `roots-smoke`, `smoke`, `all` | WIRED |

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real data | Status |
|----------|------|--------|-----------|--------|
| unmount line | `final_commit` | `fs.meta().head_commit()`, read before the drop (`mount.rs:1017`), checked against the scan head in `remove_temp` (`mount_target.rs:482`) | yes (the Docker line shows a new hash, `final-commit-new` ok) | FLOWING |
| sweep `expires` | `now` | `Now::read()` once at the start (`mount.rs:917`) | yes (the test asserts the [t0, t1] + 86400 window) | FLOWING |
| `Ref:` line | target kind/name | registry entry from `resolve_target` | yes (Docker `tag-line` greps `tag, read-only`) | FLOWING |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| SC1 to SC4, integration | `cargo test -p slicefs-cli --test temp_branch_tests --test mount_roots_tests` | `mount_roots_tests` 26 passed, `temp_branch_tests` 21 passed, 0 failed | PASS |
| EROFS guard | `cargo test -p slicefs-cli --lib handlers::tests::read_only` | 2 passed | PASS |
| tag mount threads, ro_compat, unmount line | `--lib mount::tests::a_tag_mount_starts_no_thread`, `mount::tests::ro_compat`, `mount::tests::temp_end_line` | 1 + 5 + 1 passed | PASS |
| note texts, switch guard | `--lib mount_target::` | 3 passed | PASS |
| CLI flag rules | `--lib cli::tests::test_mount` | 5 passed | PASS |
| live kernel tag and temp mount | `scripts/docker-linux-test/run.sh roots-smoke` | EXIT=0, 16 steps ok (plus 3 info lines) | PASS |

### Probe Execution

No probe declared or applicable (no `scripts/*/tests/probe-*.sh` for this phase). The Docker smoke above is the phase's live check.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| MNT-01 | 34-01, 34-04, 34-05, 34-08 | `mount --root <ref>` mounts a branch writable, a tag read-only; default branch without `--root` | SATISFIED | SC1 |
| MNT-03 | 34-01, 34-02, 34-03 | the write log names its owner; crash on B then mount A replays onto B first | SATISFIED | SC2 |
| TMP-01 | 34-06, 34-07, 34-08 | `--commit <hash> --temp`; deleted at unmount, final hash printed | SATISFIED | SC3 |
| TMP-02 | 34-08 | 24 h TTL; a crashed temp branch is replayed, committed, gets 24 h, reaped at the end | SATISFIED | SC4 (with the clock-behind refinement) |
| TMP-03 | 34-02 | `root set <store> <temp> kind branch` promotes and clears the TTL | SATISFIED | SC4 promote tests |

No orphaned requirements: REQUIREMENTS.md maps exactly these five IDs to Phase 34, and each one is claimed by at least one plan.

### Docs vs code (`docs/user/roots.md`)

I checked every quoted message in the Phase 34 sections against the source string literals:
- `Mount a ref`, `A tag or a pin mount`, `The write log of a mount`, `A head that no ref names`, `Temporary branches` (with the refusal table), `At the unmount`, `The end time of a temp ref that a mount left`, `Keep a temporary branch`.
- Every message matches. The temp-mount refusal texts `registry change refused: ref <id>: target ... is not a commit` / `is not whole in the store` come from `crates/metadata/src/store.rs:421,432`.
- The JSON line `{"final_commit":...,"removed":true,"temp_branch":...}` is asserted exactly by `temp_end_line_text_and_json`.

The behavior claims also match the code:
- `mount` has no `--read-only` flag (`cli.rs` has only doc text with "read-only"). A tag or pin mount runs no expiry pass, no sweep and no rescue.
- The recovery happens before any refusal of `--root`, and it records `--hash`.
- The unmount line is printed before the mount error.
- A failed final commit keeps the ref and the process still exits 0.
- A clock that is behind gives no end time.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (phase diff `a549a31..HEAD`) | - | TBD/FIXME/XXX/TODO/HACK in added lines | none | The only hit is the test data `b"XXXXXXXXXX"` in `handlers.rs` (a write payload). It is not a marker. |
| `mount.rs` | 858-873 | The root lock of the mounted ref is taken after the rescue, temp `RefPut` and switch writes (review IN-01, skipped) | Info | It cannot happen today, because the exclusive store lock blocks every other holder. Phase 35 (`ctl/` on a mounted store) must take this point again. |
| `mount_target.rs` | 123-141 | `refuse_foreign_log` and its two texts cannot be reached from `start` (the log is empty when it runs) | Info | A guard kept on purpose. No test reaches its text. |
| `mount_target.rs` | 379-384 | The `kept_note` text says "the next writable mount gives the branch an end time", with no clock-behind exception | Info | `roots.md` documents the exception. The note text is only less precise. |

### Review findings (34-REVIEW.md -> 34-REVIEW-FIX.md)

REVIEW-FIX marks CR-01 and WR-01 as "requires human verification". I checked both myself:
- **CR-01** (an end time from a clock that is behind) is resolved. `rescue_detached_head` gives no end time when `now < high_water` (`mount_target.rs:316`), and `start` skips the sweep when `pass.clock_behind` (`mount.rs:919`). The failing-first tests `a_clock_behind_gives_no_end_time_to_a_left_temp_ref` and `a_clock_behind_gives_the_rescue_ref_no_end_time` pass in my run.
- **WR-01** (a failed final commit counted as a clean unmount) is resolved. `Started::stop` passes `final_commit_ok()` (`mount.rs:1016`), and `remove_temp` keeps the ref with the cause `the final commit failed` (`mount_target.rs:473-475`). The failing-first test `a_failed_final_commit_keeps_the_temp_ref` passes in my run.
- **IN-02, IN-03 and IN-04** are fixed (docs and the smoke script, checked above). IN-01 was skipped (see Anti-Patterns).

### Human Verification Required

None. 34-VALIDATION.md lists no manual-only checks. The live check is the automated Docker `roots-smoke`, and I ran it.

Info, not a gate:
- The real-kernel evidence covers Linux only. On macOS (FUSE-T/FSKit), the in-process `EROFS` guard and the `stop` path cover the same behavior, and owner policy forbids mounts on the macOS host.
- Real-process `kill -9` rounds belong to Phase 36.

### Gaps Summary

No gaps. All four ROADMAP success criteria and the five requirements are met in the code. Tests that I ran during this verification prove each one: 47 integration tests, 17 unit tests and the Linux FUSE smoke run. `docs/user/roots.md` matches the messages and behavior of the code. The open points (IN-01 for Phase 35, `kill -9` rounds for Phase 36) belong to later phases and do not block this phase's goal.

---

_Verified: 2026-12-01T12:33:10Z_
_Verifier: Claude (gsd-verifier)_

### Re-attestation (2026-12-02, milestone audit)

Later phases and the v2.4 audit text fixes changed files that this report covers. The v2.4 milestone audit (`.planning/v2.4-MILESTONE-AUDIT.md`) and its cross-phase integration check examined the code at `4ca4b27` and later: 32 of 32 requirements met, 12 of 12 flows pass. The digest below is refreshed for that code.
