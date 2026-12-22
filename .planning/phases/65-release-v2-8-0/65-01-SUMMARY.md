---
phase: 65-release-v2-8-0
plan: 01
subsystem: release
tags: [release, version, release-notes, safety-gates]
status: complete
requires: [develop b465d4f9 (Phases 57-64 merged)]
provides: [workspace version 2.8.0, docs/releases/whats-new.md for v2.8.0, local gate results]
affects: [65-02 develop->main and release.yml run, 65-03 formula and README]
key-files:
  created:
    - .planning/phases/65-release-v2-8-0/65-01-PLAN.md
    - .planning/phases/65-release-v2-8-0/65-01-SUMMARY.md
  modified:
    - Cargo.lock
    - crates/*/Cargo.toml (12)
    - benchmarks/*/Cargo.toml (3)
    - docs/releases/whats-new.md
    - docs/user/config.md
    - docs/user/install.md
decisions:
  - "tsan gate FAILED once (flusher_tests watchdog at 60 s, no TSan report); not re-run for a green result; issue #761 opened the same day"
  - "kani first run stopped by a stalled rustup self-update download (killed by PID); re-run passed"
  - "mount.unmount_limit docs: the limit does not bound the final commit; s3:// stores need a longer outer stop timeout"
metrics:
  completed: 2026-12-22
  duration: about 85 min
actuals:
  tokens: 9000
  tasks: 4
  commits: 9
plan_head_before: 126c0abec382dba07a382eedfb6f8d1ef0fd22d9
plan_head_after: 728936e627a8811eeebe60183de920f49882a7a4
---

# Phase 65 Plan 01: v2.8.0 prep (version, release text, local gates) Summary

Workspace version 2.8.0 in 15 crates and `Cargo.lock`, a fact-checked af:plain release text for v2.8.0, a docs fix on `mount.unmount_limit` and the Docker stop timeout, and the local gate run. All gates pass except tsan, which failed once on the 60 s watchdog of one flusher test (no TSan report; issue #761).

## Commits

| Hash | Message |
|---|---|
| 14c9983e | docs(65-01): plan for the v2.8.0 release prep |
| 7ed25aeb | chore(65-01): version 2.8.0 |
| 303cae84 | docs(65-01): release text of v2.8.0 |
| d19c2f63 | docs(65-01): release text: correct facts against v2.7.0 |
| bac0935a | docs(65-01): the unmount limit does not bound the final commit |
| ef117461 | docs(65-01): summary of the v2.8.0 prep: version, release text, gates |
| f2d84126 | docs(65-01): release text: the #608 limit line agrees with the stop section |
| 728936e6 | docs(65-01): summary update, Linux clippy, AppBuilder::share_dedup name |

## check-version.sh

| Mode | Result |
|---|---|
| `tag v2.8.0` | `VERSION tag ok version=v2.8.0` |
| `members` | `VERSION members ok version=2.8.0` |
| `free v2.8.0` | `VERSION free ok version=v2.8.0` (no tag, no release) |
| `binary v2.8.0 target/debug/slicefs` | `VERSION binary ok version=v2.8.0` |
| `--self-test` | ok, 20 cases |

`cargo check --workspace --locked`: ok. `Cargo.lock` changes only the 15 workspace versions.

## Gates

The code gates (clippy, loom, miri, tsan, deadlock, kani, coverage, inventories, audit) ran on the code of 7ed25aeb; the later commits change docs and planning files only. selftest and the docs checks ran on the later docs trees (d19c2f63 to f2d84126). The host runs are macOS x86_64 (clippy macOS, loom, miri, tsan, deadlock, kani); coverage and Linux clippy ran in the Linux Docker image. Host: macOS x86_64, 32 CPUs, load average 80 to 175 from other work during the whole run.

| Gate | Command | Result |
|---|---|---|
| clippy (macOS) | `scripts/safety/clippy.sh` (1.100.0) | ok, 84 s (`CLIPPY os=Darwin toolchain=1.100.0 result=ok`) |
| clippy (Linux) | `scripts/safety/clippy.sh` in the `slicefs-fusetest` image (run.sh has no clippy mode; same volumes as run.sh) | ok, 151 s (`CLIPPY os=Linux toolchain=1.100.0 result=ok`, `UNSAFE ... result=ok`) |
| unsafe count | `scripts/safety/unsafe-count.sh` (also in clippy.sh) | ok, files=37 tokens=181 |
| loom | `scripts/safety/model.sh` | ok, 357 s (chunk-store 1, slicefs 11 models) |
| miri | `scripts/safety/miri.sh` | ok, 711 s |
| tsan | `scripts/safety/tsan.sh` (macOS) | **FAIL**, 1294 s: 9 of 10 entries ok with 0 reports; `flusher_tests` fail (reports=0, SIGABRT from the 60 s test watchdog in `dirty_total_stays_bounded_with_parallel_writers`). Issue #761 |
| deadlock | `scripts/safety/deadlock.sh` | ok, 285 s (max_inflight=4 in each mode) |
| kani | `scripts/safety/kani.sh` | first run stopped (see Deviations); re-run ok, 392 s, 9 harnesses SUCCESSFUL |
| coverage | `scripts/safety/coverage.sh` (Docker) | ok, 1757 s: tests workspace=95.46, floor 95.00; merged 95.47 |
| time inventory | `scripts/time-inventory.sh --self-test` and `--gate` | ok |
| storage inventory | `scripts/storage-inventory.sh --self-test` and `--gate` | ok |
| fault ledger | `scripts/fault-ledger.sh --strict` | ok |
| facts | `docs-check.py facts` (troubleshooting 52 rows, reporting-bugs 18 rows) | ok (two old line hints only: F51, R18) |
| audit | `audit-check.sh --planted` / `--gate` (cargo-audit 0.23.0, installed to the scratchpad with `cargo install --locked cargo-audit --version 0.23.0`) | ok / ok: 0 vulnerabilities, 3 allowed `unsound` warnings (anyhow RUSTSEC-2026-0190, rand RUSTSEC-2026-0097, rustix RUSTSEC-2026-0486) |
| release scripts | `scripts/release/selftest.sh` | ok, `SELFTEST ok files=28` |
| docs | `docs-check.py selftest`, `pages` (with whats-new.md), `index`, `commands target/debug/slicefs` | ok |
| notes | `make-notes.sh --self-test` | ok, 108 cases |

### The tsan failure

- Log line: `TSAN target=flusher_tests result=fail reports=0 secs=84 passed=0 exit=101`; the test had run more than 60 s, then SIGABRT.
- The same TSan binary, this test alone: ok in 46.94 s and 51.13 s, with normal `BOUND` lines and flusher stats (`timeouts: 0`, `errors: 0`). Not a hang: under TSan on this host the test needs most of its 60 s watchdog, and in the gate the other 27 tests of the binary run at the same time.
- The test is unchanged since v2.7.0. The nightly Safety run on GitHub (Linux) passed `tsan` on 2026-12-22.
- Not fixed here (a test-design change, outside the scope of a version/notes PR). Issue #761 has the evidence and two cures that do not raise the watchdog.

## Release notes size

- `make-notes.sh v2.8.0 <sha> pr`: measured, 16,809 bytes.
- `dry-run` form with the `SAFETY-REPORT.md` and bench table of the v2.7.0 release body as stand-ins: about 43,084 bytes (estimate). Limit: 120,000 bytes.
- `whats-new.md`: 13,635 bytes, no heading of level 1 or 2, no version number of this release.

## Deviations from Plan

1. **[Rule 1 - Bug] Release text facts.** A review of the first text found claims that were not true against v2.7.0 (gc exit 3 "before 0": v2.7.0 had no index step; the known-limits line; the journal wait rule; missing breaking API items). Fixed in d19c2f63.
2. **[Coordinator request] `mount.unmount_limit` does not bound the final commit.** `config.md`, `install.md` and `whats-new.md` said a stop with the default of 5 s ends in Docker's 10 s. The code (`store_host::signal_stop`: bounded session stop, then `destroy` does the final commit) does not bound the commit. Fixed in bac0935a: folder store fits; `s3://` store needs a longer outer stop timeout (`docker stop -t 60`, `stop_grace_period`, `TimeoutStopSec`); fsync-confirmed writes stay in the write log and are replayed; the lease stays (link to machine-id.md, which says when the next mount can take the branch). The comment of `store_host::UNMOUNT_LIMIT` makes the same Docker claim; it is code, so it was left for a later change.
3. **[Rule 3] kani first-time setup stalled.** `cargo kani setup` ran `rustup toolchain install`, and rustup started a self-update download (1.29.3 to 1.29.4) that hung for more than 11 minutes on an open connection. The rustup process was ended by PID; kani failed. The re-run did the setup and passed. The rustup self-update is a side effect of the setup on this machine.
4. **cargo-audit** was not installed on this machine. It was installed at the pinned version of release.yml into the scratchpad, not into `~/.cargo/bin`.
5. **[Rule 1] API name.** The release text named `App::share_dedup`; the method is on `AppBuilder`. Corrected in the final commit of this plan.
6. **Linux clippy** was added after the first gate run: the Phase 64 stop code has Linux-only parts that a macOS clippy does not compile.

Not changed: the doc comment of `store_host::UNMOUNT_LIMIT` still says that a whole stop fits in Docker's 10 s (code comment; for a later change). The lease text does not say "the lease waits for its expiry": `machine-id.md` says that the same machine takes the branch at once after a kill, so the text links that page instead.

## Not run

- The Linux-only gates other than coverage and clippy (`run.sh all`, the Linux FUSE smoke) are not in the v2.7.0 local gate list and did not run here; release.yml runs them.
- The nightly Safety run of 2026-12-22 on develop had a `clippy` failure (`UNSAFE mismatch crates/slicefs/src/unmount.rs code=5 doc=1`). On this head, `unsafe-count.sh` passes, so later commits fixed it.

## Self-Check: PASSED

- FOUND: .planning/phases/65-release-v2-8-0/65-01-PLAN.md, docs/releases/whats-new.md, docs/user/config.md, docs/user/install.md
- FOUND commits: 14c9983e, 7ed25aeb, 303cae84, d19c2f63, bac0935a, ef117461, f2d84126
- API facts checked in code: `AppBuilder::share_dedup` (app.rs, in `impl AppBuilder`), `backend` and `backend::dir` are `pub mod`, `collector` is `pub mod`. The release text first named it `App::share_dedup`; corrected to `AppBuilder::share_dedup` (Deviations 5).
- The `s3://` final commit claim: `Tuning::background_uploads` doc (store.rs): `flush`, and so each commit, returns only when each sealed pack is durable; on S3 that is the upload.
