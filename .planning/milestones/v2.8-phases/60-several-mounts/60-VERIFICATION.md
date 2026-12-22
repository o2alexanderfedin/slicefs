---
phase: 60-several-mounts
verified: 2026-12-21T15:31:06Z
status: passed
score: 13/13 must-haves verified (2 gaps closed after the report)
covered_files: [".github/workflows/macos-mounts.yml", ".planning/phases/60-several-mounts/60-01-PLAN.md", ".planning/phases/60-several-mounts/60-01-SUMMARY.md", ".planning/phases/60-several-mounts/60-02-PLAN.md", ".planning/phases/60-several-mounts/60-02-SUMMARY.md", ".planning/phases/60-several-mounts/60-03-PLAN.md", ".planning/phases/60-several-mounts/60-03-SUMMARY.md", ".planning/phases/60-several-mounts/60-04-PLAN.md", ".planning/phases/60-several-mounts/60-04-SUMMARY.md", ".planning/phases/60-several-mounts/60-05-PLAN.md", ".planning/phases/60-several-mounts/60-05-SUMMARY.md", ".planning/phases/60-several-mounts/60-06-PLAN.md", ".planning/phases/60-several-mounts/60-06-SUMMARY.md", ".planning/phases/60-several-mounts/60-07-PLAN.md", ".planning/phases/60-several-mounts/60-07-SUMMARY.md", ".planning/phases/60-several-mounts/60-08-PLAN.md", ".planning/phases/60-several-mounts/60-08-SUMMARY.md", "README.md", "crates/chunk-store/src/engine.rs", "crates/slicefs-cli/src/cli.rs", "crates/slicefs-cli/src/cmd/mount.rs", "crates/slicefs-cli/tests/collector_tests.rs", "crates/slicefs-cli/tests/fuse_mount_tests.rs", "crates/slicefs/src/app.rs", "crates/slicefs/src/collector.rs", "crates/slicefs/src/ctl.rs", "crates/slicefs/src/filesystem.rs", "crates/slicefs/src/fuset_watch.rs", "crates/slicefs/src/gc.rs", "crates/slicefs/src/lease.rs", "crates/slicefs/src/lib.rs", "crates/slicefs/src/mount.rs", "crates/slicefs/src/mount_target.rs", "crates/slicefs/src/opener.rs", "crates/slicefs/src/roots.rs", "crates/slicefs/src/store_host.rs", "crates/slicefs/src/unmount.rs", "crates/storage-engine/src/conformance/model.rs", "crates/storage-engine/src/lib.rs", "crates/storage-engine/src/store.rs", "crates/storage-engine/src/writer.rs", "crates/storage-engine/tests/siblings.rs", "docs/design/limits.md", "docs/design/storage-many-writers.md", "docs/design/store-format.md", "docs/user/commands.md", "docs/user/limits.md", "docs/user/reporting-bugs.facts", "docs/user/reporting-bugs.md", "docs/user/roots.md", "docs/user/troubleshooting.facts", "docs/user/troubleshooting.md", "scripts/docker-linux-test/multi-mount.sh", "scripts/docker-linux-test/run.sh", "scripts/macos-mount-test/multi-mount.sh", "scripts/storage-inventory.sh", "scripts/time-inventory.sh"]
covered_digest: "v4:sha256:acf3d45f593f928feeb239a11c583e16fa5012fa72d56b890c58e8676bef9ce8"
behavior_unverified: 0
overrides_applied: 0
gaps:
  - truth: "SC1 (MULTI-01): roots A and B are served by one process, and a test passes on Linux through scripts/docker-linux-test/run.sh and on macOS FSKit"
    status: partial
    reason: "The product behaviour holds (one process, own content, both systems). But the Linux check is not reliable: in 3 runs of `run.sh multi-mount` on HEAD, run 1 printed `b-joined-line: FAIL` and `RESULT multi-mount: FAIL`; runs 2 and 3 printed PASS. The b.log of the failed run is gone (the container ended), so the cause is probable, not proved: the step reads b.log one time, at once after `mountpoint -q` sees the mount; the join thread answers the client only in the `ready` closure that `serve` calls after the session is made (crates/slicefs/src/mount.rs, `ready` near line 2400), and the client polls the spool each 200 ms (`ctl::POLL`). So the mount can be visible before the client printed its line. The step is in `run.sh smoke` and `all` (CI gate). Owner rule: a flake seen once is fixed now."
    artifacts:
      - path: "scripts/docker-linux-test/multi-mount.sh"
        issue: "line 81 `step b-joined-line 5 grep -q ...` and line 113 `step ro-joined-line 5 grep -q ...` read the log one time with no wait; the `5` is only a kill bound of grep"
    missing:
      - "Poll for the mounted line with a bound (for example up to 10 s, as scripts/macos-mount-test/multi-mount.sh does for b-mounted-line), for both b-joined-line and ro-joined-line"
      - "Print b.log (and ro.log) when the step fails, so a next failure shows its cause"
      - "Then run `run.sh multi-mount` several times (for example 5) and record PASS each time; open or comment an issue for the flake as the owner rule asks"
  - truth: "Plan 60-08: every changed docs page went through af:plain and has a row in the af:plain table of the SUMMARY (`docs-check.py summary` passes)"
    status: failed
    reason: "`python3 -I scripts/docs-check.py summary .planning/phases/60-several-mounts/60-08-SUMMARY.md origin/develop HEAD` prints `FAIL docs/design/storage-many-writers.md changed and has no row in the af:plain table` and exits 1. The page changed in review-fix commit dbdf98c7 (CR-02 paragraph), after 60-08. Owner rule: every docs page that is written goes through af:plain. dbdf98c7 also changed docs/design/store-format.md; that page has a 60-08 row, but no record shows that the later text went through af:plain."
    artifacts:
      - path: "docs/design/storage-many-writers.md"
        issue: "new paragraph near line 391 with no af:plain row"
      - path: ".planning/phases/60-several-mounts/60-08-SUMMARY.md"
        issue: "af:plain table has no row for storage-many-writers.md"
    missing:
      - "Run the new paragraphs of storage-many-writers.md and store-format.md (from dbdf98c7) through af:plain, add the rows, and make `docs-check.py summary` exit 0"
human_verification:
  - test: "Owner question 1 of 60-REVIEW.md (WR-02): for an s3:// store, `slicefs gc` with another --local-dir than the store process sees no ctl/ and counts 0 mounts"
    expected: "Owner says: keep (documented in docs) or refuse"
    why_human: "One-way product choice about the interim guard (SC5); the code fails open in this one case by design; docs/user/limits.md (line 177) and docs/design/limits.md (lines 122-123) say that `slicefs gc` must use the same `--local-dir` as the mounts"
  - test: "Owner question 2 of 60-REVIEW.md (WR-02): on a file system with no flock, `slicefs gc` is always refused once ctl/ has a lock file"
    expected: "Owner accepts this fail-safe, or asks for another rule"
    why_human: "Product choice; no test can decide it"
  - test: "Owner question 3 of 60-REVIEW.md (CR-02): the fast answer of the renew thread to a GC round runs only for stores in a folder; an s3:// mount keeps the fixed renew time"
    expected: "Owner accepts the fixed renew time for URL stores (a GET of gc/state each 2 s would cost money)"
    why_human: "Cost and behaviour choice for URL stores"
---

# Phase 60: Several mounts (part 1) Verification Report

**Phase Goal:** Roots A and B of one store can be mounted at the same time and are served by one process, each with its own commit gate, write log and lock.
**Verified:** 2026-12-21T15:31:06Z
**Status:** gaps_found
**Re-verification:** No (initial verification)

HEAD is later than the 8 SUMMARYs (the review fixes CR-01 to WR-08 came after). All checks below ran on HEAD `cac3e4cb`. Claims in SUMMARY and 60-REVIEW.md were not used as evidence.

## Goal Achievement

### Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | SC1 (MULTI-01): first `mount` is the store process; a later `mount` of the same store joins it; writes are correct, each root reads its own content; test passes on Linux (`run.sh`) and macOS FSKit | ✗ FAILED (gap, partial: behaviour holds, Linux check flaky) | macOS: `scripts/macos-mount-test/multi-mount.sh` on this host printed `RESULT multi-mount-fskit: PASS` (process A 2 go-nfsv4 children, process B 0; B line `(backend: fskit, ...)`; sha256 per root; unmount of B keeps A). Linux: `run.sh multi-mount` 3 runs: FAIL (only `b-joined-line`), PASS, PASS. Process A holds 2 `/dev/fuse` fds, B holds 0; sha256 of each file ok. `run.sh cli-test fuse_mount_tests`: 6 passed (incl. `two_roots_of_one_store_share_one_process`). Unit `two_roots_in_one_host_keep_their_own_files` ok. The one failure is a probable race in the check (see Gaps). |
| 2 | SC2 (MULTI-01): a file written in both roots is stored once | ✓ VERIFIED | Linux step 2d: `stored-once bytes: after A 33809332, after B 33810338` (growth 1006 bytes for 16 MiB). Unit `store_host::tests::stored_once` (growth with sharing small, without sharing > 90 % of 4 MiB: real control). `storage-engine --test siblings`: 5 passed (`durable_pack_of_a_sibling_gives_a_hit`, `ram_pack_gives_no_hit`, `b_commit_names_the_pack_of_a`, ...). |
| 3 | SC3 (MULTI-02): a commit of A held on the manual clock does not stop writes to B | ✓ VERIFIED | `commit_of_a_does_not_stop_b`: ManualClock; A's timed commit is parked at `Pause::CommitGateReleased` (it holds the head and commit locks of A); while parked, B does create + 1 MiB write + fsync + commit on a thread with a 30 s fail bound; then A goes on. `the_gate_of_a_is_not_the_gate_of_b`: A queued on its exclusive gate, B writes and fsyncs. Both pass. |
| 4 | SC4 (MULTI-05): second writable mount of the same root fails with a clear message; read-only tag/snapshot runs beside the writable mounts | ✓ VERIFIED | Linux CLI: second writable `main` exits 1 with `root main is already mounted writable at <A> by the store process of this store`; tag `base` mount joins, reads seed, write gives `Read-only file system`; `--read-only` of main joins (A holds 3 fuse fds). Units `a_second_writable_mount_of_a_root_names_its_mount_point` (also with `--force-takeover`; lease and head unchanged), `a_join_of_a_branch_that_another_join_starts_is_refused` (WR-03 race), `read_only_roots_run_beside_two_writable_roots` (tag, pin and read-only beside a and b). |
| 5 | SC5: while more than one root is mounted, no GC runs, by timer or by request; a test shows it | ✓ VERIFIED | Timer: `no_gc_with_two_roots` (0 rounds while two roots, rounds after B ends), `a_tag_root_beside_a_writable_root_stops_gc`, `read_only_first_then_writable`; round that runs is stopped: `a_failed_check_stops_the_round_that_runs`. Request: `gc_is_refused_while_two_roots_are_mounted`, `gc_is_refused_beside_two_read_only_mounts_alone`; Linux `gc-refused-two-roots`, `gc-refused-ro-then-writable`, `gc-refused-two-read-only` ok, and `gc-runs-one-root: ok` / `gc-runs-no-mount: ok` in all 3 runs (#741 cause fixed). Owner questions on the s3:// and no-flock cases are listed under Human Verification. |
| 6 | Gate: one root alone works as before; format-11 fixture check and Linux pjdfstest pass | ✓ VERIFIED | `run.sh fixture-v11` exit 0 (fixture, v1, fixture-clone: sha256sum, listing, read-only, unmount ok). `run.sh pjdfstest`: `Files=237, Tests=8792 ... Result: PASS`. Single-root steps of `multi-mount.sh` step 4 (each root alone again) pass; `a_bare_start_makes_a_private_host` ok. |
| 7 | D1: first mount is the store process, a later mount joins and stays in the foreground until its own mount ends; first process lives until the last mount ends; single mount and embedding program unchanged | ✓ VERIFIED | `the_role_of_a_mount_follows_the_locks_of_ctl`, `a_bare_start_makes_a_private_host` ok. Linux: process B runs with 0 fuse fds and ends status 0 after `unmount --store` of B; A lives on and takes a new file; A ends status 0 at its own unmount. macOS same (`b-exit`, `a-new-file`, `a-exit`). |
| 8 | D2: `Op::Mount` under ctl schema 1; older release gives "older release" text; new local-only `ctl/mount-<id>.lock`/`.end`; nothing new in the shared store | ✓ VERIFIED | `ctl.rs:109 SCHEMA = 1` (unchanged); `the_mount_op_and_its_reply_have_snake_case_names`, `an_older_store_process_gives_the_older_release_text` ok. The test text uses the prefix `request <id> does not parse:` that the old `read_request` on origin/develop makes (`ctl.rs:540` of develop), so the detection matches the real old server; on origin/develop `serve_once` writes that error as the `.res` reply (`Outcome::Error`), so the client gets it. Linux `ctl-clean`: after the unmounts, `ctl/` holds only `server.lock` and `mounted.lock`. |
| 9 | D3: a join with another whole-store value is refused; message names option, running value, new value | ✓ VERIFIED | Linux `c-refused-commit-interval`: `--commit-interval: the store process has 30, this mount has 10`, exit 1, not mounted. Units `check_store_options_names_each_value_that_differs`, `a_join_with_another_whole_store_value_is_refused` ok. (Known limit in deferred-items.md: `s3.path_style`/`s3.allow_http` count only when on.) |
| 10 | D4 (a) no-ref commit refused with several roots; (b) tag and pin count for the guard; (c) stored once after A is durable; (d) message names the mount point | ✓ VERIFIED | (a) `a_commit_with_no_ref_is_refused_while_several_roots_are_mounted` + Linux `commit-no-ref-refused`, `commit-b2`, `log-b2`. (b) `a_tag_root_beside_a_writable_root_stops_gc`; `StoreHost::root_count` counts every registry entry (tag, pin, read-only), `store_host.rs:308-317`. (c) truth 2 + `ram_pack_gives_no_hit`. (d) truth 4. |
| 11 | Store format 11 and ctl schema 1 unchanged | ✓ VERIFIED | `storage-engine/src/snapshot.rs:124 FORMAT = 11`; `ctl.rs:109 SCHEMA = 1`; no diff line changes either constant. The ctl serde changes are additive: new variants `Op::Mount` and `Reply::Mounted`, new types `MountRoot` (`#[serde(default)]`), `StoreOption`, `Line`; `Op::Commit` and the other variants are unchanged. New `.end` JSON has its own `END_SCHEMA = 1` (local file in `ctl/`). `docs/design/store-format.md` now says all `ctl/` files are local and the store format does not change. `lease.rs` change only reads `gc/state` (`collector_seq`) and renews more often during a round; no new shared object. |
| 13 | Plan 60-08: phase gates and docs records (help = commands.md, fact checks, af:plain table, inventories, clippy, tests) | ✗ FAILED (gap) | Pass on HEAD: `docs-check.py commands`, `pages`, `index`, both `facts`; `time-inventory.sh --gate` and `storage-inventory.sh --gate` exit 0; `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings` exit 0; `cargo test -p slicefs --lib` 653 passed; pjdfstest and fixture-v11 pass. Fail: `docs-check.py summary` (storage-many-writers.md has no af:plain row). Not re-run by this verifier (too long for one bounded call): all slicefs-cli test files on macOS, `run.sh all`, coverage floor. |
| 12 | Public text (docs, help, issues) has no home paths, e-mails, license talk or work-side project names | ✓ VERIFIED | Grep of all added lines outside `.planning/` and of issues #92, #740, #741: no hits. `docs-check.py pages` (all changed pages) ok; `commands target/release/slicefs` ok (commands.md equals --help); `index` ok; `facts` for troubleshooting (51 rows) and reporting-bugs (17 rows) ok. |

**Score:** 11/13 truths verified (0 present, behavior-unverified)

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/store_host.rs` | store process, registry, per-root gate, guard count | ✓ VERIFIED | 1549 lines new; used by `mount.rs` (`HostRole`, `start_in`, `guard_of`) |
| `crates/slicefs/src/ctl.rs` | `Op::Mount`, Responder, mount locks, `roots_here`, `refuse_more_roots` | ✓ VERIFIED | used by `gc.rs` and `collector.rs` |
| `crates/slicefs/src/mount.rs` | role choice, join thread, D3/D4 checks | ✓ VERIFIED | |
| `crates/storage-engine/src/store.rs`, `writer.rs` | sibling lookup of durable packs | ✓ VERIFIED | `App::share_dedup` default on, wired through `opener.rs` |
| `crates/slicefs/src/fuset_watch.rs` | watcher ends only its own FUSE-T server | ✓ VERIFIED | macOS: A server count 2 -> 1 after unmount of B |
| `scripts/docker-linux-test/multi-mount.sh` | Linux check | ⚠️ FLAKY | lines 81 and 113 race (gap) |
| `scripts/macos-mount-test/multi-mount.sh` | FSKit check, no SKIP | ✓ VERIFIED | no skip path; PASS on this host |

### Key Link Verification

| From | To | Via | Status |
|------|----|-----|--------|
| second `slicefs mount` | store process | `ctl::join` -> spool -> `Op::Mount` -> `MountJoiner` | WIRED (Linux and macOS runs). `verify.key-links` of 60-02 reports 3/4: the pattern `StoreHost::open` is not in the code; the host is made by `StoreHost::prepare` (`mount.rs:1351`) after `choose_role`, so the link exists under another name |
| collector timer of a root | guard | `guard_of` -> `roots_here` + `StoreHost::root_count` | WIRED (`no_gc_with_two_roots`) |
| `slicefs gc` | guard | `gc_report` -> `refuse_more_roots` | WIRED (Linux gc steps) |
| writer of B | packs of A | `Writer::locate` -> `Siblings` | WIRED (stored-once bytes) |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| FSKit two roots, one process | `WORK=<scratch> bash scripts/macos-mount-test/multi-mount.sh` (release build of HEAD) | `RESULT multi-mount-fskit: PASS` | ✓ PASS |
| Linux two roots | `scripts/docker-linux-test/run.sh multi-mount` x3 | FAIL (b-joined-line), PASS, PASS | ✗ FLAKY |
| Linux in-binary FUSE test | `run.sh cli-test fuse_mount_tests` | 6 passed | ✓ PASS |
| Format-11 fixture | `run.sh fixture-v11` | exit 0 | ✓ PASS |
| pjdfstest | `run.sh pjdfstest` | 8792 tests, Result: PASS | ✓ PASS |
| 24 named unit tests | `cargo test -p slicefs --lib -- <24 names>` | running 24 tests, 24 passed | ✓ PASS |
| Sibling lookup | `cargo test -p storage-engine --test siblings` | 5 passed | ✓ PASS |
| slicefs lib suite | `cargo test -p slicefs --lib` (one run) | 653 passed | ✓ PASS |
| clippy | `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings` | exit 0 | ✓ PASS |
| inventories | `time-inventory.sh --gate`, `storage-inventory.sh --gate` | exit 0, exit 0 | ✓ PASS |
| af:plain table | `docs-check.py summary 60-08-SUMMARY.md origin/develop HEAD` | FAIL storage-many-writers.md | ✗ FAIL |

### Requirements Coverage

| Requirement | Description | Status | Evidence |
|-------------|-------------|--------|----------|
| MULTI-01 | A and B mounted at once, one process, correct writes, stored once | ✓ SATISFIED (Linux check flaky, see gap) | truths 1, 2 |
| MULTI-02 | commit of A does not stop writes to B | ✓ SATISFIED | truth 3 |
| MULTI-05 | second writable mount refused clearly; read-only snapshot beside | ✓ SATISFIED | truth 4 |

No orphaned requirements: REQUIREMENTS.md maps only MULTI-01, -02, -05 to Phase 60; MULTI-03/04/06/07/08 map to Phase 61.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| `scripts/docker-linux-test/multi-mount.sh` | 81, 113 | one-shot read of a log line that the client prints after the mount is visible | 🛑 Blocker (CI-gated flake) | `run.sh smoke`/`all` can fail with no product fault |

No `TBD`/`FIXME`/`XXX`/`TODO`/`HACK`/`todo!`/`unimplemented!` in added code or scripts.

### Decision Coverage

No trackable decisions in CONTEXT.md (the gate skipped: no `<decisions>` block). D1 to D4 were checked by hand: truths 7 to 10.

### Accepted limits (not counted)

#740 (a new branch is not a ref until its first commit); the items of deferred-items.md; the 30 s wait of `slicefs unmount <first mount point>` without `--store` while other roots run (owner-deferred to Phase 61, MULTI-06). Review findings IN-01, IN-03 and IN-05 were skipped by the executor and are info level.

### Human Verification Required

Three owner questions from 60-REVIEW.md have no answer yet (frontmatter `human_verification`): the s3:// `--local-dir` case of the GC guard, the no-flock fail-safe, and the fixed renew time for URL stores. They do not block the criteria as written, but the owner must decide them.

### Gaps Summary

The code delivers the goal: one process serves several roots on Linux FUSE and on macOS FSKit, each root has its own gate, log and lock, a commit of A does not stop B, a second writable mount is refused with the mount point, data written in both roots is stored once, and the interim GC guard holds by timer and by request. Format 11 and ctl schema 1 are unchanged, and the gates (fixture-v11, pjdfstest) pass.

Gap 1: the Linux multi-mount check, which SC1 names and which runs in the CI smoke gate, failed 1 of 3 runs on HEAD at `b-joined-line`. The cause is a race in the script (it reads the client log once, while the client prints its line up to one spool poll after the mount is visible). The same pattern is at `ro-joined-line`. The fix is a bounded poll for the line, a log print on failure, then repeated runs.

Gap 2: `docs-check.py summary` fails. The review fix dbdf98c7 changed docs/design/storage-many-writers.md (and store-format.md) after plan 60-08, and the af:plain table has no row for storage-many-writers.md. The owner rule asks that each written docs page goes through af:plain.

Plans: all 8 PLANs have `must_haves`; none has `prohibitions` or `<human-check>` blocks. `verify.artifacts` passes for all 8 plans; `verify.key-links` passes for all except one name-only miss in 60-02 (see Key Link Verification). The plan truths are covered by rows 1 to 13 and the spot-checks.

---

_Verified: 2026-12-21T15:31:06Z_
_Verifier: Claude (gsd-verifier)_

## Gaps closed after this report

1. Flaky `b-joined-line` / `ro-joined-line`: `multi-mount.sh` now waits up to 5 s for the
   joined line and prints the log on failure (28f10f84). `run.sh multi-mount`: 7 of 7 PASS.
2. Missing af:plain record: the review-fix text of `storage-many-writers.md` and
   `store-format.md` went through af:plain, and 60-08-SUMMARY.md has the row (3618805f).
   `docs-check.py summary` on 60-08-SUMMARY.md: ok; `pages`: ok.

Owner questions 1-3 of the review were decided as reversible defaults (keep as built).
