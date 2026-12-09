# Phase 37: Baseline and pre-registration - Research

**Researched:** 2026-12-02
**Domain:** Measurement method, repo inventory and pre-registration documents for a storage-backend comparison. No product code changes. Output is three documents plus run scripts.
**Confidence:** MEDIUM. The code facts (commands, switch list, call sites, precedent) are read directly (HIGH). The run times of several jobs are estimates (LOW to MEDIUM) and the first plan task must measure them. The A/A formulas and the p99 meaning are proposals that the CONTEXT does not define.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

#### Scoring rule (D11, D7, D3)
- No-bench-loss tolerance: median within 2% and p99 within 5% of the baseline; if the A/A noise floor is larger, the limit is 2 x the A/A spread. 10 warm runs and 5 cold runs per bench. Counts (syncs, requests by kind, bytes, GC copy bytes, peak RAM) are compared before wall time. — **Reversibility:** one-way — frozen in PREREG.md before the first prototype measurement; a change is a dated amendment.
- Hard gates (pass/fail): conformance suite passes on all 3 backends, memory bound holds, GC safe, NVMe N2 and N4 hold, local bench within tolerance, workspace coverage at least 95%. The weighted score decides among the designs that pass. Weights from D7: bench 35%, crash semantics 20%, NVMe 2.0 fit 20%, backend fit 15%, code impact 10%. Tie-break: higher bench score, then smaller code impact. — **Reversibility:** one-way — frozen in PREREG.md.
- D3 head record: freeze a rule, not a shape. Keep today's shape (registry checkpoint inside `head`) unless the S3 bench shows one ref change costs more than one request; then the checkpoint becomes an object that `head` points to by content key. — **Reversibility:** one-way — the rule is frozen; the shape is decided by the measurement.

#### Design rules (D5, D6, D8)
- D5: the store format changes only if the design the ADR picks needs it, in its own PR, with an `incompat` flag in FORMAT. No format change for tidiness. — **Reversibility:** costly — a format change touches the on-disk layout and the crash tests.
- D6: the host never trusts a device result alone. Sampled host re-verify of "verified" results and bit-exact host replay of a sample of ingest ("chunked") results. The device is never the only verifier of scrub. A wrong device result must be caught before any delete (N4). — **Reversibility:** one-way — it is a data-integrity contract in the trait and the scoring.
- D8: local by contract: gc-tmp, extsort, rehash-tmp, `ctl/`, the `gc.*` spool, flock locks, the punch probe. `mount.lock` becomes the writer fence and the exists-then-write race is fixed. FORMAT moves behind the trait because it is store identity. The split itself is scored. — **Reversibility:** costly — it sets what each prototype must cover.

#### Decided autonomously
- [Baseline runs] Q: 'Where does each run happen?' → Selected: '`chunk-bench` and `index-bench` on the macOS host and in Docker Linux; the Boost mount run and `crash_load` only in Docker (mount only in Docker)' — it only changes run scripts.
- [Baseline runs] Q: 'How is a cold cache made?' → Selected: 'Linux: drop the page cache in a privileged Docker container before each cold run. macOS: no sudo for purge, so a cold run is the first run on a new store directory, and the document says so' — the method is written down and can be measured again.
- [Documents] Q: 'Where do the three documents go?' → Selected: 'In the Phase 37 directory as BASELINE.md, INVENTORY.md and PREREG.md' — moving a file is cheap.
- [Inventory] Q: 'How is the inventory made?' → Selected: 'A script `scripts/storage-inventory.sh` does the grep, then a human-checked review; Phase 44 (QUAL-04) runs the same script' — only a script and a document.
- [D9] Q: 'Sync or async trait?' → Selected: 'Sync traits; the S3 backend has a private multi-thread tokio runtime inside it; local FS takes no thread hop. Phase 39 confirms' — the research marks it reversible and the prototypes test it before the ADR.
- [D10] Q: 'Which S3 test server and CI lane?' → Selected: 'VersityGW 1.11.0 main, RustFS 1.0.7 second; the create-race gate test uses `aws-sdk-s3` (D4), not `object_store`; fault-mock lane on each PR; emulator lane on `main` and by hand' — the research marks it reversible.

### Claude's Discretion
None.

### Deferred Ideas (OUT OF SCOPE)
None — discussion stayed within phase scope.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| BASE-01 | Baseline of the unmodified code before any prototype code: `chunk-bench`, `index-bench`, the Boost mount run, `crash_load`, test wall times and coverage, cold and warm cache, A/A noise floor, host state | Section "Bench commands and run times", "Cold cache", "Counts and peak RAM", "A/A procedure". Key gap: no Docker Boost script exists (Pitfall 1). |
| BASE-02 | Inventory of every storage call site outside `PackIo` (each `std::fs` use, by file) and every `MemIo` fault switch with the tests that use it | Section "Inventory" with the switch table (all in `mem.rs`, not `pack_io.rs`), the call-site counts and a script draft. |
| BASE-03 | Pre-registration frozen before the first prototype measurement: criteria, weights, hard gates, workloads, run counts, noise rule, tie-break, D3, D5, D6, D8-D11; a later change is a dated amendment | Section "Pre-registration", precedent v2.3 Phase 25 / 26-01, section outline, amendment rule and the checks. |
</phase_requirements>

## Project Constraints (from CLAUDE.md and owner memory)

There is no `./CLAUDE.md` in the repo [VERIFIED: `ls` of the repo root, no such file]. The global `~/.claude/CLAUDE.md` says "Avoid doing things with little to no value" and has only the graphify entry. Owner rules from the auto-memory that bind this phase:

- **Mount only inside Docker, never on the macOS host.** Host `cargo test --workspace` is safe: `fuse_mount_tests.rs` has `#![cfg(target_os = "linux")]` and the header says "Never built on macOS: no mount there from tests." [VERIFIED: crates/slicefs-cli/tests/fuse_mount_tests.rs:11-19]
- **Always pass a mode to `run.sh`.** Long runs go in the background with a log; each foreground call stays under 600 s. Never `pkill -f`, `pgrep -f`, `killall`. No reboot. [owner brief for this task]
- **Commit trailer is `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` on every commit, also by agents on other models.** This overrides the harness attribution reminder that names Sonnet. Check with `git log -1 --format=%B`. [CITED: memory file commit-trailer-opus.md]
- **Parallel or background agents use their own git worktree**, never the shared main tree. [CITED: memory use-worktrees-for-agents.md]
- **A huge `target/debug/deps` slows every test binary start** (16 s each at 840k files). The main tree now has 173,189 entries in `target/debug/deps` [VERIFIED: `ls target/debug/deps | wc -l` = 173189]. Run host test timing in a fresh worktree with its own `target/`, and record the entry count. [CITED: memory huge-target-dir-slow-tests.md]
- **Keep test and CI waits short**; the Boost mount run only by hand, on main, or on `ci/**`. The baseline Boost run is "by hand" and is allowed. [CITED: memory test-time-budget.md]
- **No work before needed**; no store backward compatibility needed. Do not add a migration or compatibility section to PREREG beyond D5.
- **No license talk in public GitHub text.** Not relevant to local docs, but keep it out of any PR text.

## Summary

Phase 37 is a measurement-and-paperwork phase: three documents (BASELINE.md, INVENTORY.md, PREREG.md), a few scripts, and long background runs. Almost all of the elapsed time is machine time (about 10 to 14 hours of serial runs plus the Boost job) not authoring time, so the plan must be built around a **serial, resumable, background driver with raw logs committed**, the way v2.3 Phase 25 did (`runs/layout/`, `prereg.txt` with `decide_py_commit=` and `bench_commit=`) [VERIFIED: .planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/prereg.txt].

Six findings change the plan, in order of impact. (1) **No Docker Boost run exists.** `scripts/macos-mount-test/boost-test.sh` is macOS-only (`stat -f`, `sysctl vm.loadavg`, BSD `ps`, FSKit `.fseventsd`) and `run.sh` has no boost mode; the CONTEXT rule "mount only in Docker" therefore needs a new script and a new `run.sh` mode plus a Boost fetch, with a pilot run for timing. (2) **The host is not idle**: load average 25 to 32 on 32 threads during this research, and the arena spikes measured an A/A wall-time noise of 11 to 32 % under similar load [CITED: docs/research/arena-spikes.md:21-23]. With the owner's rule ("limit is 2 x the A/A spread") wall-time limits will be 22 to 64 %, so the decision will rest on counts and CPU time; PREREG must say so and must define "idle". (3) **`MemIo` lives in `crates/chunk-store/src/mem.rs`, not `pack_io.rs`** (CONTEXT code note is wrong on the file). (4) **No listed bench prints a p99, no bench prints syncs or requests**, and "A/A spread" has no formula; PREREG must define them operationally (proposals below, tagged `[ASSUMED]`, for the owner to confirm). (5) `/usr/bin/time`, `fio`, `strace` are **not in the Docker image**; peak RAM comes from a `python3` `getrusage` wrapper or `VmHWM`, and sync counts from an `LD_PRELOAD` shim modelled on `scripts/power-loss/plshim.c` (gcc is in the image). (6) The baseline compares **product benches**, while the Phase 40 hard gate "local bench within tolerance" judges **lab prototypes**; PREREG must say which baseline each gate uses (Open Question 3).

**Primary recommendation:** Write and commit the analysis rule as code (`scripts/baseline/tolerance.py` with `--self-test`, like `decide.py`) and the PREREG formulas **before** the first baseline run, run everything through one serial background driver that records host state per run, and freeze PREREG.md with a `PREREG.freeze` record before Phase 38 creates `labs/`.

## Architectural Responsibility Map

This phase has no runtime tiers; the tiers are where each measurement runs and who owns the evidence.

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| chunk-bench, index-bench (no mount) | macOS host and Docker Linux VM | — | CONTEXT: both places; no mount involved |
| Boost mount run, crash_load | Docker Linux VM (FUSE with `/dev/fuse`) | — | CONTEXT: mount only in Docker |
| Cold cache (drop_caches) | Docker VM (privileged sibling container) | macOS: not possible without sudo | `sudo -n true` fails here: "a password is required" [VERIFIED: shell probe] |
| Test wall time, coverage | Docker `test` and `coverage` modes | macOS host `cargo test --workspace` in a fresh worktree | Docker mode is the CI number; host is the second OS |
| Run orchestration and raw logs | Host shell driver (background, log file) | Git (committed raw logs) | Resumable; follows `runs/` precedent |
| Order and freeze evidence | Git history | `PREREG.freeze` record | Success criterion 3 says "git history shows the order" |
| Inventory | Script `scripts/storage-inventory.sh` | Human review in INVENTORY.md | Phase 44 re-runs the same script |

## Standard Stack

No external packages are installed in this phase. Everything is shell, `awk`, `python3` (stdlib only), `gcc` (already in the image), `cargo`, Docker, and the existing repo scripts.

### Core (all exist today)
| Tool | Version / location | Purpose | Note |
|------|-------------------|---------|------|
| `benchmarks/chunk-bench` | workspace member [VERIFIED: Cargo.toml `members`] | FastCDC + BLAKE3 chunking numbers | CLI: `chunk-bench <fastcdc:AVG_KIB\|fastcdc:MIN:AVG:MAX> <label=path>...` [VERIFIED: benchmarks/chunk-bench/src/main.rs:92] |
| `benchmarks/index-bench` | workspace member | index open, lookup, recover, create | README lists steps and flags |
| `scripts/docker-linux-test/run.sh` | modes `index-bench`, `index-bench-cold`, `test`, `coverage`, `crash kill\|stop`, `soak` | Docker entry | Needs a mode argument (usage line 9; `*)` branch exits 2) |
| `scripts/docker-linux-test/crash-host.sh` | env `CRASH_SEED`, `CRASH_ROUNDS`, `CRASH_OUT` | crash_load driver | Seed is random unless set (crash-host.sh header) |
| `scripts/safety/coverage.sh` | floor file `scripts/safety/coverage-floor.txt` = `95.00` | coverage with the floor | `run.sh coverage` alone exits 3 with no floor |
| Docker image `slicefs-fusetest` | `rust:1.100.0-bookworm`, 32 CPUs, 16 GB VM, kernel 7.2.12-orbstack | Linux runs | `python3`, `gcc`, `bzip2`, `curl`, `perl`, `awk`, `jq` present; **`/usr/bin/time`, `fio`, `strace` absent** [VERIFIED: `docker run --rm slicefs-fusetest sh -c 'ls /usr/bin/time; which ...'` output: "ls: cannot access '/usr/bin/time'", `which` found bzip2 curl perl python3 awk, and `gcc` `cc`] |
| `scripts/power-loss/plshim.c` | `gcc -O2 -shared -fPIC -o plshim.so plshim.c -ldl` [VERIFIED: scripts/power-loss/Dockerfile:16] | model for a sync-call counter | Counts `fsync`, `fdatasync`, `rename`, `renameat`, `renameat2`; `PL_LOG=<file>` gets "<n> <op> <path>" per call |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| `python3` `getrusage` wrapper for peak RAM | add `time` to the Dockerfile | The image is pinned and shared with CI (Dockerfile comment); do not touch it. The wrapper is portable (macOS and Linux). |
| LD_PRELOAD counter for syncs | `strace -c` | `strace` is not installed and needs `SYS_PTRACE`. The shim already has a precedent in the repo. |
| `cargo nextest` for test times | `cargo test` + parse `finished in` | nextest is not installed [VERIFIED: `cargo nextest --version` and `ls ~/.cargo/bin` show no nextest]; adding it changes the thing measured. Use plain `cargo test --workspace`. |

**Installation:** none. `cargo` is not on the default PATH of the agent shell; use `~/.cargo/bin/cargo` [VERIFIED: `command not found: cargo`, binaries listed in `~/.cargo/bin`].

## Package Legitimacy Audit

No external package is installed or added in this phase. Audit not applicable.

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Architecture Patterns

### System Architecture Diagram

```
                 pinned commit C0 (product code unchanged, record git rev, Cargo.lock hash, binary sha256, rustc)
                                   |
        +--------------------------+-------------------------------+
        |                                                          |
 serial background driver (scripts/baseline/run-all.sh, resumable, one job at a time)
        |   for each (bench, cache in {warm x10, cold x5}):
        |      1. host-state probe  -> load1 (host + container), docker ps, df, wal/sync mode, target dir entry count
        |      2. cold only: sibling privileged container writes 3 to /proc/sys/vm/drop_caches
        |      3. run job (pinned binary) under maxrss wrapper (+ optional sync shim)
        |      4. host-state probe again; one CSV row + raw log per run
        v
  runs/<bench>-<cache>.csv + runs/<bench>-<cache>-<n>.log  (committed)
        |
        v
  scripts/baseline/tolerance.py (committed BEFORE the first run, --self-test)
        |   A/A: split the 10 warm runs, compute spread N per metric
        |   limit = max(base tolerance, 2N); one-sided (loss only); counts before wall
        v
  BASELINE.md (tables + method + host state)      INVENTORY.md <- scripts/storage-inventory.sh (+ human review)
        \                                              /
         +-------------> PREREG.md (formulas by reference to tolerance.py) --> PREREG.freeze --> Phase 38 may create labs/
```

### Recommended Project Structure
```
.planning/phases/37-baseline-and-pre-registration/
├── 37-RESEARCH.md
├── BASELINE.md              # numbers + method + host state
├── INVENTORY.md             # call sites by file/role, MemIo switch -> tests
├── PREREG.md                # frozen rule; "## Amendments" at the end, append-only
├── PREREG.freeze            # freeze record (see below)
└── runs/                    # raw logs + one CSV per (bench, cache); committed (precedent: Phase 25 runs/)
scripts/
├── storage-inventory.sh     # grep, emits ALL hits with prod/test column
└── baseline/
    ├── run-all.sh           # serial, resumable driver (background, log)
    ├── maxrss.py            # getrusage wrapper, prints maxrss_bytes=
    ├── hoststate.sh         # load, docker ps, df, sync mode, target entries
    ├── dropcaches.sh        # sibling privileged container
    ├── syncshim.c           # counts fsync/fdatasync/rename/fallocate by path role (from plshim.c idea)
    └── tolerance.py         # the pre-registered analysis rule, with --self-test
scripts/docker-linux-test/boost.sh   # NEW: Linux port of boost-test.sh (+ run.sh mode `boost`)
```

### Pattern 1: Rule as code, committed before data (v2.3 Phase 25)
**What:** The decision rule is a script with constants and `--self-test`, committed first; a record file stores the commit hashes; the run step checks the script is unchanged since. [VERIFIED: 25-06-PLAN.md line 82 and 209: "This commit is the pre-registration: plan 25-07 checks that `decide.py` is unchanged after it."; 25-07-SUMMARY.md:42,46]
**When to use:** `tolerance.py` and the PREREG constants.
**Precedent structure to copy:** In 25-06 the rules were stated in the plan and in `decide.py` with named constants (`NODES_RATIO_MAX = 0.80`, ...), a row definition, a qualification rule, a tie rule ("within 0.02 of each other, take c"), a no-qualifier fallback, and the exit-2 refusal when a required row is missing. PREREG should have the same parts for the score.

### Pattern 2: v2.3 26-01 "rule before baseline"
Plan 26-01 "PMAP-07 rule pre-registered before any run (checks A pre-sync 1/5, B total lower than flat, C Boost not drop), commit bench for both trees, early flat baseline of v2.3.0" [CITED: .planning/milestones/v2.3-ROADMAP.md:273]. The order there is: rule commit, then baseline, then candidate. Phase 37 may run the baseline before the freeze (REQUIREMENTS BASE-03 allows it) but then the noise rule must be a *procedure* over the A/A floor, not a number taken from the baseline.

### Anti-Patterns to Avoid
- **A tolerance number copied from baseline data into PREREG.** The CONTEXT says the noise rule is a procedure using the A/A floor; PREREG holds the procedure and the base tolerances (2 %, 5 %, 2x), BASELINE.md holds the measured floor.
- **Excluding hits silently in the inventory script.** Emit every hit with a `prod`/`test` column (Pitfall 5).
- **Editing run.sh, crash.sh or crash-host.sh for the baseline.** `crash-host.sh` hashes `CODE_PATHS="crates vendor Cargo.toml Cargo.lock scripts/docker-linux-test/crash.sh scripts/docker-linux-test/crash-host.sh"` into `CRASH_CODE` and sets `CRASH_DIRTY` [VERIFIED: crash-host.sh `CODE_PATHS=` line]; a change makes the baseline tested code differ from the code run in Phase 44. New scripts go in new files.

## Bench commands and run times

Rows marked `[ASSUMED]` are estimates, not measurements; make a **pilot run of each job the first plan task** and write the real figure into BASELINE.md before the queue is sized.

| Job | Exact command (from repo root) | Prints | One run (est.) |
|-----|-------------------------------|--------|----------------|
| chunk-bench (host) | `~/.cargo/bin/cargo build --release -p chunk-bench` then `target/release/chunk-bench fastcdc:4:8:32 tar-1.85=<DIR>/boost_1_85_0.tar tree-1.85=<DIR>/x/boost_1_85_0/` | A markdown row per input: engine, input, files, logical MB, new units, new stored MB, new/logical, CPU s, MB/s (CPU), size distribution (min p50 mean p90 max); then "chunk references" and the series total | 10-30 s `[ASSUMED]`; FastCDC 8 KiB + BLAKE3 runs at 530-910 MB/s [CITED: docs/research/multithreaded-request-handling.md:89]; one Boost tar is about 778 MiB (6,222 MiB for 8 releases) [CITED: README.md:11] |
| chunk-bench (Docker) | same binary built in the container; the input needs a volume (see Pitfall 1) | same | same |
| index-bench warm (Docker) | `scripts/docker-linux-test/run.sh index-bench 1000000 10000000` | `# size N, load before/after`, step output, then 4 summary tables (store, open, lookups, recovery) | create 10M about 45 s [CITED: docs/design/chunk-store.md:902-908 "233k to 240k puts/s on Linux"]; the whole mode 3-8 min `[ASSUMED]` |
| index-bench cold (Docker) | `scripts/docker-linux-test/run.sh index-bench-cold 1000000 10000000` | per phase `key=value` blocks: open warm x3, lookup warm, open cold x3, lookup cold, cold small lookups (hit/miss/put x seeds 1-3) | 10-25 min `[ASSUMED]`; each step has a 30 min limit (run.sh:158-163 comment) |
| index-bench (host) | `target/release/index-bench run --dir "$D/1000000" --objects 1000000` (D outside the repo) | same tables | 2-6 min `[ASSUMED]` |
| Tests (Docker) | `scripts/docker-linux-test/run.sh test` (runs `cargo test -q --workspace`, then the vendored fuser lib tests) | per binary `test result: ok. N passed; ... finished in Xs` | sum of "finished in" was 290.49 s with 2,358 passed in a Docker gate log [VERIFIED: target/35-08-gate-docker.log, summed with grep/awk]; the build is extra |
| Tests (host) | `~/.cargo/bin/cargo test --workspace` in a fresh worktree | same | sum of "finished in" 477.22 s, 2,244 passed, on the loaded host [VERIFIED: target/35-08-gate-workspace.log]; run in the background (an earlier 590 s foreground limit killed a run [CITED: 33-04-SUMMARY.md:87]) |
| Coverage (Docker) | `scripts/safety/coverage.sh` (floor from file) | `COVERAGE tests workspace=<x> <crate>=<y> ... fuse_callbacks=<z>`, `COVERAGE floor=95.00 result=ok`, `COVERAGE merged ...` | CI job limit is 10 min [VERIFIED: .github/workflows/safety.yml:89-92 `coverage:` ... `timeout-minutes: 10`]; first run builds an instrumented tree, later runs reuse `/target/cov` |
| crash_load (Docker) | `CRASH_SEED=<16 hex> CRASH_ROUNDS=10 CRASH_OUT=<dir> scripts/docker-linux-test/run.sh crash kill` | `RESULT crash-kill: PASS rounds=10 time=430s` or `FAIL ...` | 430 s for 10 rounds [VERIFIED: 28 summary "Docker `CRASH_ROUNDS=10 run.sh crash kill`: `RESULT crash-kill: PASS rounds=10 time=430s`"]; 50 rounds is about 36 min by proportion `[ASSUMED]` |
| Boost mount run (Docker) | **no script exists**; new `scripts/docker-linux-test/boost.sh` and `run.sh boost` | `perf.csv` (version,step,mb,files,secs), dedup table, store file counts, `RESULT` line | unknown. macOS CI takes 30-40 min per tree copy and 80-110 min total [CITED: .github/workflows/macos-mounts.yml header, option description], so measure a Linux pilot first |

`run.sh` modes `index-bench` and `index-bench-cold` take sizes as arguments and default to `1000000 10000000` [VERIFIED: run.sh:21-22 usage lines]. The Docker `index-bench` stores stay on the volume `slicefs-index-bench` and are reused, so a "run" after the first measures an existing store: the **create** numbers (puts/s, create RSS) exist once per store. For a per-run create number, delete the store dir (or create into a new dir) each time. `index-bench run --reps R` defaults to 3 [VERIFIED: README "`--reps R` (default 3)"]; `--reps 10` gives ten open samples in one process group, which is a different thing from ten independent runs, so decide and write down which one "10 warm runs" means.

**Queue size (serial, one at a time; benches must not overlap or the noise rises and `drop_caches` is VM-wide):** chunk-bench 2 places x 15 x ~0.5 min is about 15 min; index-bench warm/cold about 3 h across both OSes; tests 15 x ~6 min in Docker plus 15 x ~8 min on the host is about 3.5 h; coverage 15 x ~8 min is 2 h; crash_load 15 x ~7.5 min (10 rounds) is about 2 h; Boost is the unknown. `[ASSUMED]` total of 10-14 h before Boost. Each foreground call stays under 600 s: start the driver with `run_in_background`, poll its log with short reads.

**Process control without `pkill`/`pgrep -f`:** the driver writes its own PID to a file and stops by `kill <pid>`; Docker jobs get `--name slicefs-baseline-<job>-<n>` (when the driver calls `docker run` itself) and are stopped with `docker kill <name>`. `run.sh` containers are unnamed, so find them with `docker ps -q --filter ancestor=slicefs-fusetest`. `crash-host.sh` refuses to start if any `slicefs-crash-*` container runs [VERIFIED: crash-host.sh "a crash or soak container runs already"].

### What "sync mode" means in the host-state record
- WAL strategy: the mount default is `per-op`; options are `per-op`, `flush-on-fsync`, `periodic`, `no-wal` [VERIFIED: crates/slicefs-cli/src/cli.rs:69-83, value_parser `["per-op", "flush-on-fsync", "periodic", "no-wal"]`, "per-op (default)"]. Record the strategy the Boost run passes (the shipped default unless the plan says otherwise).
- Pack durability: `FileIo::new` syncs; `FileIo::unsynced` is "Only for tests and benchmarks that measure something else than the disk syncs" [VERIFIED: crates/chunk-store/src/pack_io.rs:353-357]. Record which one each bench uses (index-bench and chunk-bench: check `benchmarks/index-bench/src/backend.rs` when planning; the plan must read it, it was not opened in this research).
- OS flush: macOS uses `F_FULLFSYNC`, Linux `fsync` [VERIFIED: pack_io.rs:593-605: "`fsync`, and on macOS `F_FULLFSYNC` (a plain fsync there does not flush the drive cache)"]. So macOS and Linux sync numbers are never compared with each other.
- Disk: Linux numbers are on a Docker volume in the OrbStack VM (btrfs in earlier runs [CITED: docs/design/chunk-store.md:729-731]); macOS on APFS internal PCIe SSD. Record `df`, the volume, the VM kernel (`uname -r`: 7.2.12-orbstack-00394-gbecdd6130068) and the VM memory (16 GB).

## Cold cache

- **Linux (Docker):** a cold run needs root to write `/proc/sys/vm/drop_caches`. Only `index-bench-cold` runs with `--privileged` today; the `RUN` array in run.sh uses `--device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined` and is **not** privileged [VERIFIED: run.sh:35 and run.sh:163]. The drop is VM-wide: "this drops the cache of the whole VM, so run nothing else in Docker meanwhile" [VERIFIED: run.sh:155-157]. So the simplest cold method for every job is a **separate short privileged container** run just before the job: `docker run --rm --privileged slicefs-fusetest sh -c 'sync; echo 3 > /proc/sys/vm/drop_caches'`. This works for the Boost, test, coverage and crash jobs without changing their containers. `[ASSUMED]` that a sibling container's drop reaches the pages used by the next container (the run.sh comment says VM-wide; test it once in the pilot by comparing `major_faults`/`read_bytes` of a cold index-bench open against a warm one).
- **Limit of the Linux cold:** "cold in the VM only": the VM disk is a file on the macOS host (192 GiB RAM), so reads that miss the VM cache can still come from the host cache; the earlier cold numbers (14-27 us per page read) are a lower bound of a cold disk [CITED: docs/design/chunk-store.md:1160-1169]. Write this in BASELINE.md next to every cold number.
- **A drop does not remove pages a process has mapped**, so `--only put` needs its own process [CITED: index-bench README "Cache state"].
- **macOS:** `index-bench` refuses `--drop-caches` on macOS and `sudo purge` needs a password (`sudo -n true`: "a password is required"). So the cold row is "first run on a new store dir", which is **not** cold for the pages the create just wrote; BASELINE.md must label these rows "fresh directory, not a cold cache". For chunk-bench (reads Boost files, no store) the closest is "first run after copying the input to a new directory". [CITED: CONTEXT decision]
- **What "cold" means for tests, coverage, crash_load:** these are not page-cache-sensitive in the way index runs are. Propose: warm = the second and later runs with the build volume populated; cold = the same run after the sibling drop. Record both; do not use a `cargo clean` rebuild as "cold" (it would measure the compiler, and is a different job). `[ASSUMED]` definition, owner can confirm in PREREG.

## Counts and peak RAM

| Metric (BASE-01 / D11 list) | Reported today by | Missing today | How to get it without product code |
|---|---|---|---|
| Stored bytes, new units, logical bytes | chunk-bench (deterministic) | — | n/a |
| Disk bytes per object, index bytes, merge bytes, runs | index-bench `create`/`settle` | — | n/a |
| Peak RAM | index-bench `max_rss_bytes`, `rss_*`; bigwrite.sh reads `VmHWM`; large-copy.sh (macOS) | chunk-bench; Boost daemon (Docker); tests; crash_load | `python3` wrapper `resource.getrusage(RUSAGE_CHILDREN).ru_maxrss` (kB on Linux, bytes on macOS) or a `VmHWM` sampler like `bigwrite.sh hwm()` [VERIFIED: scripts/docker-linux-test/bigwrite.sh `hwm(){ awk '/^VmHWM:/{print int($2/1024)}' /proc/$MP/status ...}`] |
| Major faults, bytes read from storage | index-bench `major_faults`, `read_bytes` (Linux) | others | `/proc/<pid>/io` (`read_bytes`, `write_bytes`, `syscw`) on Linux |
| Syncs | **nothing** in the product (no counter on `FileIo`; `MemIo` counts reads only) | everything | `LD_PRELOAD` shim: copy the idea of `plshim.c` (counts `fsync`, `fdatasync`, `rename`, `renameat`, `renameat2`, writes `"<n> <op> <path>"`). Add `fallocate`, `ftruncate`, `sync_file_range`; classify the path (pack, idx, run, wal, segment, head, FORMAT, ctl) in post-processing. Works only on the Linux dynamic binary; the macOS `F_FULLFSYNC` path goes through `fcntl` and would need a shim of `fcntl` too |
| Requests by kind (PUT/GET/LIST/CAS/DELETE) | n/a | all | **Not measurable at baseline.** There is no request concept in the unmodified code. The Phase 38 `Metered` decorator defines them for the candidates; for the baseline, "Candidate 0" (today's code through the same driver) is the comparison. State this in PREREG. |
| GC copy bytes | index-bench `gc` step prints `removed_bytes`, `packs_compacted` etc. (macOS only was run before) | Linux run; copy bytes as such | `index-bench gc` on a store made for it; "copy bytes" = compaction output, check what `GcStats` offers when planning |
| p99 | **none of the six jobs prints a latency percentile** (chunk-bench `dist` prints min/p50/mean/p90/max of chunk **sizes**) | all | see A/A section |

`scripts/docker-linux-test/s6-smallfsync.sh` and `pool-bench.sh` report fsync and request timings; they are not in BASE-01 and not required, but W3 (commit-heavy small writes with fsync) of the PREREG workloads will want a baseline from the same driver in Phase 38.

## A/A noise floor procedure

**Constraint recap (CONTEXT):** 10 warm runs, 5 cold runs per bench; limit = max(2 % median, 5 % p99) widened to 2 x the A/A spread if the floor is larger; counts first.

**Facts that shape it:**
- The A/A spread of wall time on this host has been 11-32 % under load 12-51 [CITED: docs/research/arena-spikes.md:21-23]; read-path noise 1.4-3.8 % [CITED: arena-spikes.md:38]. Run-to-run spreads in this repo are reported as min-to-max ranges (for example "13.59 to 15.54 s" [CITED: docs/research/chunk-profiles.md:187-189]).
- Host load now: macOS load average 25.56, 31.44, 28.62 with other agents' processes at 100-560 % CPU [VERIFIED: `top -l 1` and `ps` output this session]. The container's own `/proc/loadavg` read 0.61 at the same time, so the VM load does not show host contention: record **both**.
- Ten runs of a metric give a 10-run "p99" equal to the maximum, so p99 across runs is just the max.

**Proposed procedure (`[ASSUMED]`, owner to confirm in PREREG; commit it as `tolerance.py` before the first run):**
1. Take the 10 warm runs of the baseline binary in run order (interleave warm runs with nothing else; do not mix jobs).
2. Per metric: `med = median(all 10)`; halves `a = runs[0::2]`, `b = runs[1::2]` (same binary, alternating runs = an A/A split); `n_half = |median(a) - median(b)| / med`; `n_range = (max - min) / med`. **Spread N := n_range** (it matches the repo's way of reporting spread, is the more conservative, and does not depend on 5-vs-5 medians). Report `n_half` too.
3. Limits for a candidate: `limit_median = max(0.02, 2*N)`; for the tail `limit_tail = max(0.05, 2*N_tail)` where the tail statistic is defined per bench: use the per-run p99 where the job prints one (none today), otherwise the **max of the 10 runs** (the 10-run p99). The check is one-sided: only a **worse** value (higher time, more bytes, more syncs, lower throughput) can fail.
4. Counts are compared first. Deterministic counts (stored bytes, new units, objects, files, bytes of the store, GC removed bytes) have `N = 0` and must be equal or better. Syncs counts from the shim use the same `N` formula over the 10 runs (background timers can move them by a few).
5. Cold rows get their own N from the 5 cold runs (`n_range`); a candidate cold value is judged against the cold baseline, never against warm.
6. A run is **void** (repeat it, keep the void log) if the pre- or post-run host load exceeds a threshold written in PREREG (proposal: container load1 below 2 and macOS load1 below a number the owner sets after seeing a quiet hour; `[ASSUMED]`, see Open Question 1) or if `docker ps` shows a container other than the job's.
7. If wall-time N is above 15 % the PREREG consequence is stated up front: wall time is "informational", the gate uses counts and CPU time (CPU time of chunk-bench is measured by `cpu_secs()` and is less load-sensitive [CITED: chunk-bench README "CPU time is used, not wall-clock time"; docs/design/chunk-store.md:733-735 "A loaded host changes the CPU time less than the wall time"]).

```python
# Source: proposal for scripts/baseline/tolerance.py (stdlib only); not yet written
import statistics as st
def spread(runs):                     # runs: one metric, 10 values in run order
    med = st.median(runs)
    n_range = (max(runs) - min(runs)) / med
    n_half = abs(st.median(runs[0::2]) - st.median(runs[1::2])) / med
    return med, n_range, n_half
def limit(base, n):                   # base 0.02 (median) or 0.05 (tail)
    return max(base, 2 * n)
def lost(cand, base_med, lim, higher_is_worse=True):
    d = (cand - base_med) / base_med
    return (d if higher_is_worse else -d) > lim
```

## Inventory

### MemIo (BASE-02, part 2) — in `crates/chunk-store/src/mem.rs`

CONTEXT and the owner brief say `pack_io.rs`; the definition is in `mem.rs`. `crates/chunk-store/src/pack_io.rs` has `PackIo`, `FileIo`, `FilePack`, `RunMap` [VERIFIED: grep of `pub struct`/`pub trait` in pack_io.rs]. `mem.rs` line 1 says "In-memory [`PackIo`] for tests: no disk, faults on demand, and a crash that keeps only the durable state." [VERIFIED: crates/chunk-store/src/mem.rs:1-2]

All public methods of `impl MemIo` (read this session, mem.rs:217-426). Switches (change behavior), with the exact signature:

| Switch | Signature (mem.rs line) | Effect (doc line, verbatim start) | Uses (files; count of `.name(` call sites outside mem.rs) |
|---|---|---|---|
| `set_space_left` | `(&self, bytes: Option<u64>)` (224) | "Writes may add at most `bytes` more; then they fail with ENOSPC" | io_tests.rs, metadata/src/store.rs; 4 |
| `set_fail_reads` | `(&self, on: bool)` (229) | "Every read fails with EIO." | gc_fault_tests, profile_tests, io_tests, file_tests, index.rs, metadata node_crash_tests, store.rs, gc/mod.rs; 20 |
| `fail_reads_after` | `(&self, n: u32)` (235) | "The next `n` reads work, then every read fails with EIO until `clear_fail_reads_after`" | gc_fault_tests, index_tests, index_crash_tests, gc_full_tests, index.rs, race_tests.rs; 12 |
| `fail_read_once_after` | `(&self, skip: u32)` (241) | "After `skip` more good reads, the next read fails once with EIO" | lock_tail_tests.rs, locality_tests.rs, race_tests.rs, metadata gc/mod.rs; 8 |
| `take_fail_read_once_after` | `(&self) -> Option<u32>` (247) | "End `fail_read_once_after`" | metadata gc/mod.rs; 1 |
| `clear_fail_reads_after` | `(&self)` (252) | "End `fail_reads_after`." | gc_fault_tests, index_tests, index_crash_tests, gc_full_tests, index.rs, locality_tests.rs, race_tests.rs; 17 |
| `set_fail_syncs` | `(&self, on: bool)` (258) | "Every sync (pack sync, directory sync, durable write) fails with EIO and makes nothing durable." | retry_tests, punch_tests, io_tests, metadata node_crash_tests; 11 |
| `fail_next_syncs` | `(&self, n: u32)` (263) | "The next `n` syncs fail with EIO; later syncs work." | retry_tests, gc_fault_tests, index_crash_tests, index.rs, retry.rs; 11 |
| `fail_sync_after` | `(&self, skip: u32)` (270) | "After `skip` more good syncs ..., the next one fails once with EIO." | retry_tests, index_crash_tests, locality_tests.rs, metadata commit_crash_tests; 5 |
| `fail_next_write_durable` | `(&self, kind: Kind, n: u32)` (275) | "The next `n` durable writes of `kind` fail with EIO and write nothing." | retry_tests, gc_fault_tests, index_crash_tests, locality_tests.rs; 9 |
| `fail_write_durable_after` | `(&self, kind: Kind, skip: u32)` (281) | "After `skip` more good durable writes of `kind`, the next one fails once" | index_crash_tests, locality_tests.rs; 2 |
| `hold_syncs` | `(&self, on: bool)` (287) | "every pack sync ... waits until it is turned off: a slow disk" | slicefs-cli store_busy_tests, retry_tests, lock_tail_tests.rs, retry.rs; 32 |
| `hold_creates` | (292) | "`create` and `create_run` wait (a slow file create)." | lock_tail_tests.rs; 4 |
| `hold_durable` | (297) | "`write_durable` waits (a slow durable write)." | lock_tail_tests.rs; 2 |
| `hold_opens` | (302) | "`open_read` and `open_run` wait (a slow open)." | lock_tail_tests.rs; 2 |
| `hold_pack_reads` | (308) | "`read_at` of a pack waits" | metadata/src/store.rs; 4 |
| `hold_pack_writes` | (314) | "a write through a writer handle waits before it changes the bytes" | lock_tail_tests.rs; 6 |
| `set_fail_removes` | `(&self, on: bool)` (344) | "Every removal fails with EIO and keeps the file." | gc_fault_tests, index_tests, index_crash_tests, locality_tests.rs; 10 |
| `set_fail_punch` | (349) | "Every punch fails with EIO (and punches nothing)." | punch_tests; 2 |
| `set_no_punch` | (354) | "Punch is not supported (like a file system without holes)." | punch_tests; 1 |
| `crash` | `(&self)` (359) | "A power loss: keep only what is durable." | 15 files in chunk-store and metadata; about 69 sites (some `.crash(` hits may be other types: the script must confirm the receiver) |
| `flip` | `(&self, num: u64, kind: Kind, offset: usize)` (419) | "Change one byte of a file (to test damage detection)." | gc_fault_tests, index_tests, io_tests, index_crash_tests, run.rs, locality_tests.rs, metadata rehash/mod.rs; 18 |

Counts above come from a `grep -rn --include='*.rs' -E "\.<name>\("` run this session over `crates` and `benchmarks`; they are **approximate**: a call inside a helper function is counted at the helper, not at the tests that call the helper, and a same-named method of another type would also match. The final INVENTORY must resolve helpers by hand (the "human-checked review").

Not switches (read-only or control): `new`, `parked(h)`, `wait_parked(h, n, timeout)`, `reads(kind)`, `bytes_read(kind)`, `reset_read_counters`, `files_read(kind)`, `open_handles`, `peak_handles`, `reset_peak_handles`, `len(num, kind)`. The script must **not** treat `len` as a switch (`.len(` matches every Vec). The `Hold` enum has six values: `Syncs = 0`, `Creates = 1`, `Durable = 2`, `Opens = 3`, `PackReads = 4`, `PackWrites = 5` [VERIFIED: mem.rs:139-156].

**Implicit model rules** (not toggles, but tests depend on them, and INT-03 must keep them): from the module doc [VERIFIED: mem.rs:3-13]: a failed sync "marks the unsaved bytes clean, so a later sync does not save them unless they are written again (reads still show them until a crash)"; "A new file is durable in the directory only after `sync_dir` (or `write_durable`)"; "Removals are durable at once". Add these three to INVENTORY.md as "model rules" next to the switches.

Other `PackIo` implementors that tests use besides `FileIo`, `MemIo`: `RetryingIo` (retry.rs:516), `CountRunReads` (crates/chunk-store/tests/index_tests.rs:915, a counting wrapper, useful precedent for counting at the trait), `Guard` (tests/mapped_run_tests.rs:99) [VERIFIED: grep `impl PackIo for`].

**Missing coverage the inventory should state:** the write log (`wal/`), segments, head switch, mount lock, FORMAT and ctl have **no** fault-injection mock today [CITED: .planning/research/SUMMARY.md "The fault mock `MemIo` models `PackIo` only, so the log and head have no in-process fault injection today"]. INVENTORY lists them as "no switch".

### `std::fs` call sites outside `PackIo` (BASE-02, part 1)

**Approximate result: about 170 production lines in about 24 files** (`crates/**/src/**`, excluding `*_tests.rs`, `pack_io.rs`, and lines after an inline `#[cfg(test)] mod x {`). This is from two draft scripts that both have known flaws (the first dropped `wal/mod.rs` because it cut at the first `#[cfg(test)]`; the second may still count test lines in files where the test module is nested). Do not quote 173 as a verified number; the committed script produces the number and INVENTORY.md is regenerated from it.

Draft per-file production counts (second draft, descending): `slicefs-cli/src/ctl.rs` 32, `roots.rs` 21, `header.rs` 19, `online_gc.rs` 14, `chunk-store/src/extsort.rs` 14, `slicefs-cli/src/seed.rs` 13, `metadata/src/wal/mod.rs` 8, `metadata/src/segment/switch.rs` 7, `cas-local/src/disk_block_store.rs` 6, `slicefs-cli/src/mount.rs` 5, `metadata/src/rehash/map.rs` 5, `slicefs-cli/src/content.rs` 4, `metadata/src/segment/writer.rs` 4, `unmount.rs` 3, `gc.rs` 3, and 9 files with 1-2 each (`stats.rs`, `backend.rs`, `wal/buffered.rs`, `wal/per_op.rs`, `segment/reader.rs`, `segment/mod.rs`, `mount_lock.rs`, `fuset_watch.rs`, `chunk-store/src/lib.rs`).

Roles, from reading the matched lines (verify each in the review):

| Role | Files |
|---|---|
| Write log (WAL) | `metadata/src/wal/{mod,buffered,per_op,flush_on_fsync}.rs` (dir sync, file remove, listing) |
| Segments and the head switch | `metadata/src/segment/{switch,writer,reader,mod}.rs`; `slicefs-cli/src/mount.rs` (segments dir create + dir sync, max id scan); `slicefs-cli/src/seed.rs` |
| Mount lock | `metadata/src/mount_lock.rs` (`acquire_mount_lock`), `slicefs-cli/src/mount.rs:145`, `unmount.rs` |
| Header / FORMAT / store lock | `slicefs-cli/src/header.rs` (FORMAT read at `header.rs:453`; `Flock` struct at 759; store lock), `roots.rs` (`roots/` lock files, `std::fs::TryLockError`) |
| `ctl/` spool | `slicefs-cli/src/ctl.rs` (`CTL_DIR = "ctl"`, `ctl.rs:64`) |
| GC spool and temp | `slicefs-cli/src/online_gc.rs` (`gc.request`, `gc.running`, `gc.result`, `gc.active` at `online_gc.rs:61-64`), `slicefs-cli/src/gc.rs`, `content.rs` (`GC_TMP_DIR = "gc-tmp"` at 286, `IDX_TMP_DIR = "idx-tmp"` at 290, `REHASH_TMP_DIR = "rehash-tmp"` at 296) |
| External sort temp | `chunk-store/src/extsort.rs` |
| Rehash map | `metadata/src/rehash/map.rs` |
| Stats walks | `slicefs-cli/src/stats.rs` (size walk), `scrub.rs` |
| Not storage | `fuset_watch.rs`, `backend.rs` (library path lookup), `alloc_tune.rs`, `content.rs:126` (`File::open("/dev/urandom")`) |
| Dead crate (deleted in Phase 44) | `cas-local/src/disk_block_store.rs` |
| Inside `PackIo` already (excluded) | `pack_io.rs` (32 matches), including the punch probe: `fn can_punch(&self) -> bool` and `probe_punch` "Punch a hole in a small probe file in the pack directory." [VERIFIED: pack_io.rs:213, 340-341]. D8 lists "the punch probe" as local by contract; it is in `pack_io.rs`, so the exclusion hides it. The script must report it as a separate "excluded: pack_io.rs" line so D8's list is complete. |

**The race that D8 names, verified:** `crates/metadata/src/mount_lock.rs:44-48`: `if lock_path.exists() { return Err(MountLockError::DirtyMount); }` then `std::fs::write(&lock_path, b"")?;` — an exists-then-write window. [VERIFIED: mount_lock.rs:41-50 read this session]

### Draft of `scripts/storage-inventory.sh` (what to grep)

Requirements from this research: portable to macOS bash 3.2 and BSD awk (the first draft failed with BSD awk on `-v` regex escapes; pass patterns through `ENVIRON`, not `-v`), `cargo`-free, no `rg`.

```bash
#!/bin/bash
# Source: draft; verify on macOS (BSD awk) and in the Docker image.
cd "$(dirname "$0")/.." || exit 2
export P='std::fs|[^a-z_]fs::|File::(open|create|options)|OpenOptions|sync_all|sync_data|set_len|FileExt|read_at|write_at|fcntl|statvfs|statfs|tempfile|TryLockError|try_lock|flock|libc::(open|fsync|fdatasync|rename|unlink|mkdir|fallocate|ftruncate|pwrite|pread)|memmap2|Mmap'
# every .rs under crates/ and benchmarks/, vendor excluded; pack_io.rs reported separately
find crates benchmarks -name '*.rs' | sort | while read -r f; do
  case "$f" in */tests/*|*/examples/*|*/benches/*|*_tests.rs) cls=test ;; *) cls=prod ;; esac
  [ "$f" = crates/chunk-store/src/pack_io.rs ] && cls=excluded-packio
  awk -v f="$f" -v cls="$cls" '
    /^[[:space:]]*#\[cfg\(test\)\]/ { pend=1; next }
    pend && /^[[:space:]]*mod [A-Za-z_]+[[:space:]]*\{/ { intest=1 }
    pend && !/^[[:space:]]*#\[/ { pend=0 }
    /^[[:space:]]*\/\// { next }
    $0 ~ ENVIRON["P"] { c = (intest ? "test" : cls); printf "%s\t%s:%d\t%s\n", c, f, NR, $0 }
  ' "$f"
done
```

Notes for the final script:
- Emit **all** hits as `class<TAB>file:line<TAB>text` and a per-file summary with a `role` column from a table inside the script. A hit class is `prod`, `test`, or `excluded-packio`. Nothing is dropped silently (advisor point; see Pitfall 5).
- `#[cfg(test)] mod name;` (a declaration, as in `chunk-store/src/lib.rs:34-37`) is not an inline test module; only `mod name {` starts one. The draft handles this by requiring `{`.
- Added patterns versus the first draft: handle methods (`sync_all`, `sync_data`, `set_len`, `FileExt`), `fcntl`, `statvfs`/`statfs`, `tempfile`, `try_lock`. Checked: `libc::` calls in `slicefs-cli/src/filesystem.rs` and `handlers.rs` are errno constants, not storage I/O (144 and 68 hits); keep `libc::` narrowed to storage verbs as above.
- **Cross-check list (must be found, else the script exits non-zero):** `gc-tmp`, `idx-tmp`, `rehash-tmp`, `ctl`, `gc.request`/`gc.running`/`gc.result`/`gc.active`, `mount.lock`, `FORMAT`, `flock`/`TryLockError`, `extsort`, and the punch probe (`probe_punch` in `pack_io.rs`). This proves D8's list is covered.
- MemIo section: take names from `impl MemIo { ... pub fn <name>` in `mem.rs`, subtract an explicit observer allow-list (`new parked wait_parked reads bytes_read reset_read_counters files_read open_handles peak_handles reset_peak_handles len`), and for each remaining name grep `\.<name>\(`, mapping each hit to its enclosing `fn` with an awk backward scan and a column "`#[test]`?" (helper or test). The script **fails when a new `pub fn` appears that is in neither list**, so a switch added later cannot escape the inventory. A draft of this scan ran and produced the table above.
- Phase 44 (QUAL-04) runs the same script; give it a mode `--check-outside-local` that exits 1 if any `prod` hit lies outside an allow-list file set (local backend, local scratch). Do not build that mode now (no work before needed); only keep the output format stable.

## Pre-registration (BASE-03)

### Precedent summary (v2.3 Phase 25)
- The decision rules were **code** (`scripts/prolly-bench/decide.py`, constants and a self-test) committed first; `runs/layout/prereg.txt` recorded `decide_py_commit=<hash>`, `bench_commit=<hash>`, `started=<UTC>`; the full run then verified the script was unchanged since [VERIFIED: 25-07-SUMMARY.md:46, "`prereg.txt` was committed before any row (`decide_py_commit=75c15edd...`, `bench_commit=0042363...`)"; "decide.py (unchanged since commit `75c15ed`)" at line 42].
- Rule parts: rows and which count, per-arm qualification thresholds, a tie rule, a fallback when none qualifies, an extrapolation method, and refusal (exit 2) when a row or check is missing [VERIFIED: 25-06-PLAN.md:82-85].
- Lesson recorded afterwards: the 1B node-count rule decided by 2.4 % and 3.4 % with no tolerance; the owner was asked whether to allow a small tolerance next time [CITED: 25-07-SUMMARY.md:105]. For Phase 37 this argues for stating the tolerance and tie rules explicitly, including what happens when a gate is passed or failed by less than the noise.

### Proposed outline for PREREG.md
1. **Header**: title, date (YYYY-MM-DD), status "FROZEN at the commit that PREREG.freeze names", pointer to this research, baseline commit C0.
2. **Scope and order**: what is frozen, what is data (BASELINE.md), the order rule ("PREREG.md is committed before any file under `labs/storage-lab/`; `git merge-base --is-ancestor`").
3. **Owner decisions already taken** (D1, D2, D4, D7 weights, D12) quoted from REQUIREMENTS.md with line references, not re-decided.
4. **Decisions settled here** (verbatim from CONTEXT, one subsection each): D3 (rule: ref change costs more than one request on S3 => checkpoint becomes a content-addressed object; define "one request" as one request of kind PUT/CAS counted by `Metered` in W3), D5, D6, D8 (with the INVENTORY file list as the "local by contract" set), D9, D10 (note: SUMMARY.md D10 text names the `object_store` race test; CONTEXT, which wins, names `aws-sdk-s3`), D11.
5. **Criteria and scoring**: the five criteria and weights 35/20/20/15/10 (sum 100); for each, the **measure and the 0-100 formula**, which CONTEXT does not give and the planner must write: bench score from W1-W4 counts/CPU/wall vs Candidate 0; crash semantics from the durability table (`ARCHITECTURE.md` "Durability per design and backend") and W5; NVMe 2.0 fit = N1-N5 each 0-5, from `ARCHITECTURE.md` "Scored criterion" (call counts, contract lint, split list, refuse/fail/wrong-result matrix, byte counters); backend fit from the S3 and mem results; code impact from lines of code, files and `std::fs` sites touched (name the exact counter). `[ASSUMED]`: formulas are the planner's to write; they must be fixed here, not later.
6. **Hard gates (pass/fail, before scores)**: conformance on all 3 backends; memory bound (state the number: the repo's existing bound is "CAP_MIB=256" in `bigwrite.sh`, and LAB-04 names 1 GiB streamed write and 256 MiB read); GC safe (the pin-protocol test); N2; N4; local bench within tolerance; coverage at least 95.00 (`scripts/safety/coverage-floor.txt`, value `95.00`).
7. **Workloads W1-W5** (from `ARCHITECTURE.md` "Bench driver and scoring": W1 seed a tree, W2 random reads cold and warm, W3 commit-heavy small writes with fsync, W4 GC with 50 % dead objects full and online, W5 crash loop) and the product benches of BASELINE.md; for each: size, seeds, backends, injected S3 latency (research suggests 20 ms and 80 ms; owner decision), fixed `CRASH_SEED`.
8. **Run counts**: 10 warm, 5 cold per bench; interleaving; void rules; host-state gate.
9. **Noise rule** (procedure) and **tolerance rule**: as in the A/A section; state that `tolerance.py` at commit X is the rule and that PREREG holds the constants.
10. **Which baseline each gate uses**: product benches (Phase 44 gate, QUAL-02) versus Candidate 0 through the lab driver (Phase 40 gate). See Open Question 3.
11. **Tie-break**: higher bench score, then smaller code impact (CONTEXT). Add the case "scores within X": either state none, or state X; do not leave it open (the Phase 25 lesson).
12. **What counts as a decision input vs informational** (wall time under high A/A).
13. **Amendments** (empty at freeze): rule below.

### Amendment rule and freeze record
- Heading format: `## Amendment N - YYYY-MM-DD - <reason in one line>`, body states which section it supersedes and why; **no earlier text is edited** (success criterion 4).
- `PREREG.freeze` (3 lines, like `prereg.txt`): `frozen=<UTC date>`, `prereg_blob=<git hash-object of PREREG.md at freeze>`, `tolerance_py_commit=<hash>`. The file is committed **in the commit after** the PREREG commit, so it can name that commit's hash (`prereg_commit=<hash>`).
- Append-only check: the frozen version of the file must be a byte prefix of the current file: `git show <prereg_commit>:<path> | cmp -n <bytes> - <path>`, and every added block must begin with the amendment heading. A date comparison is not enough.
- Freeze point: before Phase 38 creates `labs/`. The criterion says "before the first prototype measurement"; the earliest evidence is the first commit under `labs/storage-lab/`, which does not exist yet (`git log -- labs/storage-lab` is empty today), so the order check is vacuous now and must be **re-run in Phase 38 plan 1 and in Phase 40**.

## Don't Hand-Roll

| Problem | Don't build | Use instead | Why |
|---|---|---|---|
| Counting sync calls on Linux | a ptrace tool or a kernel probe | an `LD_PRELOAD` shim modelled on `scripts/power-loss/plshim.c` | Already works on this binary with `gcc` in the image |
| Dropping caches | a custom daemon | `docker run --rm --privileged ... echo 3 > /proc/sys/vm/drop_caches` | `index-bench-cold` already does this inside its container |
| Peak RSS | parsing `top` | `resource.getrusage` (python3) or `VmHWM` | Portable and exact |
| Statistics | a stats library | `statistics.median` | Stdlib; 10 values per metric |
| Freeze evidence | a signing scheme | git history + `PREREG.freeze` + `git merge-base --is-ancestor` + byte-prefix `cmp` | The precedent and success criterion 3 say git history |
| Coverage numbers | a parser | grep the `COVERAGE ...` lines from `coverage.sh` | The format is defined (coverage.sh header) |
| Boost fetch | a downloader | `scripts/macos-mount-test/fetch-boost.sh <dir> 1_85_0` (curl, bunzip2, tar; all in the image) | Works on Linux unchanged [VERIFIED: fetch-boost.sh content] |

## Common Pitfalls

### Pitfall 1: "The Boost mount run in Docker" does not exist
**What goes wrong:** The plan assumes `run.sh <mode>` runs Boost. It does not. `boost-test.sh` uses `stat -f %z`, `stat -f '%Sp %z %N'`, `sysctl -n vm.loadavg`, BSD `ps -Ao pid,pcpu,rss,state,comm -r`, `mount | grep " $R/mnt "`, `column`, `.fseventsd`, and passes `--backend $BK` [VERIFIED: scripts/macos-mount-test/boost-test.sh content]. `--backend` is optional and macOS-only ("FUSE-T backend (macOS): fskit, the default and only backend", cli.rs:85-88), and `mt-linux.sh` mounts without it. The Boost data is not on this machine (`~/boost` is empty) and the Docker image has no Boost.
**How to avoid:** A pilot task creates `scripts/docker-linux-test/boost.sh` (port: `stat -c`, `/proc/loadavg`, `mountpoint -q`, no `--backend`, no `.fseventsd`), a `run.sh boost` mode that follows the `RUN` array (the 45 s container-age wait before the first mount applies, run.sh:41), a Boost fetch into a named Docker volume (for example `slicefs-boost-data`) via `fetch-boost.sh`, and one timed pilot. Then **fix the workload in PREREG from the pilot** (for example tar only, or tar plus tree, or a tree subset) so that 15 runs fit; the CI precedent for a shorter variant is the `skip_tree` input ("Copy only the tar files, not the trees") [VERIFIED: macos-mounts.yml workflow_dispatch inputs]. Note `boost-test.sh` step `gc-mounted` and `gc-freed` check the store after deleting data; keep the checks that make a run PASS/FAIL.
**Warning signs:** `stat: invalid option -- 'f'`; no mount found.

### Pitfall 2: Noisy host makes the rule vacuous
**What goes wrong:** with A/A spread of 11-32 % the limit is 22-64 %, so "within 2 %" never applies to wall time, and a design 30 % slower can pass. **How to avoid:** counts first, CPU time next, and a stated host-state gate; record `sysctl -n vm.loadavg`, container `/proc/loadavg`, `docker ps`, `ps -Ao pcpu,comm -r | head` per run; ask the owner for a quiet window (Open Question 1). Do not hide the floor: BASELINE.md reports it per metric.

### Pitfall 3: Two different "10 warm runs"
`index-bench run --reps 10` is ten opens in one run, not ten runs; the create metrics exist once per store. Define "a run" per bench in PREREG, and say which metrics have 10 independent samples and which have fewer.

### Pitfall 4: Comparing a pinned build against a later build
The Docker build is incremental into `/target` (volume `slicefs-target`); a later build could differ. Record `git rev-parse HEAD`, `Cargo.lock` sha256, `rustc -V` (image `rust:1.100.0-bookworm`), and the **sha256 of each bench binary**; copy the binary out of the target dir before the batch (index-bench README advises this when other builds share the target) and run that copy. Use `--locked`.

### Pitfall 5: Silent exclusion in the inventory
The first draft cut at the first `#[cfg(test)]`; that dropped real production hits in `metadata/src/wal/mod.rs` (cfg(test) at line 163, production `std::fs` at 275, 348, 409, 411 [VERIFIED: grep]). Emit every hit and classify; review the `test` column too.

### Pitfall 6: Cold cache is not cold
VM-only drop; mapped pages survive; macOS has no cold. Label every row. Do not average cold rows with warm rows.

### Pitfall 7: A run in the shared main tree
The main tree has 173k entries in `target/debug/deps`; test binaries start slowly. Use a fresh worktree with its own `target/` for host test timing and record `ls target/debug/deps | wc -l`. Never edit the main tree while runs go (other agents exist).

### Pitfall 8: Disturbing the crash baseline
`crash-host.sh` hashes `crates vendor Cargo.toml Cargo.lock` and the two driver scripts into `CRASH_CODE`; a dirty tree sets `CRASH_DIRTY=yes`. Run the crash baseline from a clean commit, set `CRASH_SEED` (random otherwise) and `CRASH_ROUNDS` (default 50) explicitly, and write both in BASELINE.md. "A run of 10 or more rounds with no live=yes round fails" [VERIFIED: crash.sh header lines 212-213]; so 10 rounds is the minimum that can pass. crash_load reports PASS/FAIL, rounds and total seconds; there is no latency to compare. Its baseline "number" is `PASS rounds=<N> time=<s>` plus the count of `live=yes` rounds.

### Pitfall 9: Concurrent Docker work
The cold drop is VM-wide. Record `docker ps` before and after each run and void runs with foreign containers. The earlier cold runs asked for "nothing else in Docker meanwhile".

## Code Examples

### Cold drop and a single timed run (Linux job)
```bash
# Source: pattern from run.sh:155-163 (privileged container, drop_caches) and crash-host.sh naming
docker run --rm --privileged slicefs-fusetest sh -c 'sync; echo 3 > /proc/sys/vm/drop_caches'
scripts/docker-linux-test/run.sh index-bench 1000000    # pilot, mode is mandatory
```

### Peak RAM wrapper (portable)
```python
# Source: proposal scripts/baseline/maxrss.py (stdlib)
import resource, subprocess, sys, time
t = time.monotonic(); rc = subprocess.call(sys.argv[1:]); w = time.monotonic() - t
r = resource.getrusage(resource.RUSAGE_CHILDREN)
unit = 1 if sys.platform == "darwin" else 1024      # ru_maxrss: bytes on macOS, kB on Linux
print(f"maxrss_bytes={r.ru_maxrss*unit} wall_s={w:.3f} user_s={r.ru_utime:.3f} sys_s={r.ru_stime:.3f} rc={rc}")
sys.exit(rc)
```

### Test wall time and coverage extraction
```bash
# Source: cargo test output; coverage.sh header lines 8-11
~/.cargo/bin/cargo test --workspace --no-run                     # build first, not timed
( time ~/.cargo/bin/cargo test --workspace ) > run.log 2>&1       # background
grep -o 'finished in [0-9.]*s' run.log | awk '{s+=$3} END{print "sum_finished_s", s}'
grep 'test result' run.log | awk '{p+=$4; f+=$6} END{print "passed",p,"failed",f}'
grep '^COVERAGE tests workspace=' cov.log                        # tests-only workspace number
```

### Order and append-only checks
```bash
P=.planning/phases/37-baseline-and-pre-registration/PREREG.md
FIRST=$(git log --diff-filter=A --format=%H -- "$P" | tail -1)
LAB=$(git log --reverse --format=%H -- labs/storage-lab | head -1)
[ -z "$LAB" ] || git merge-base --is-ancestor "$FIRST" "$LAB"      # vacuous until labs/ exists
git show "$FREEZE_COMMIT:$P" | cmp -n "$(git cat-file -s "$FREEZE_COMMIT:$P")" - "$P"   # frozen text is a prefix
```

## State of the Art

| Old approach | Current approach | Impact |
|---|---|---|
| Sampling a few runs and eyeballing | A/A floor and counts-first comparisons | arena spikes showed 11-32 % noise on wall time, so wall time cannot be the gate on this host |
| Rule written after seeing the data | Rule as a committed script before the run | v2.3 Phase 25 / 26-01 |
| `purge`-based cold on macOS | not available (no sudo) | the macOS cold row is a label, not a measurement |

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | Run-time estimates for chunk-bench, index-bench (3-8 min warm, 10-25 min cold), coverage (6-10 min), crash 50 rounds (36 min), total queue of 10-14 h | Bench commands | Plan sized too small/large; mitigated by a pilot as task 1 |
| A2 | A sibling privileged container's `drop_caches` reaches pages used by the next container (VM-wide) | Cold cache | Cold rows would be warm; test once with `major_faults` |
| A3 | Spread N := (max - min)/median over the 10 warm runs; tail statistic = max of 10 runs; one-sided; counts N from the same formula | A/A procedure | Owner may mean something else by "A/A spread" and "p99"; amend before freeze, not after |
| A4 | Definition of cold for tests, coverage and crash_load (after the sibling drop; not a rebuild) | Cold cache | Meaning of "cold" row differs from the owner's |
| A5 | Host-state gate thresholds (load limits) | A/A procedure step 6 | Too strict: nothing ever runs; too loose: noise |
| A6 | Boost tar is about 778 MiB each (from README totals) and the Docker image has `bzip2` and `curl` (found) | Boost | Disk/time estimate off |
| A7 | `LD_PRELOAD` shim sees Rust `File::sync_all` and `std::fs::rename` (dynamic libc calls) in the release binaries | Counts | Missed syncs; check the pilot count against the known sync points (index-bench create) |
| A8 | chunk-bench input spec for the product default profile is `fastcdc:4:8:32`; the README examples use `fastcdc:16` | Commands | Baseline of the wrong profile; "4/8/32 KiB is the default profile of a store" is in scripts/chunk-profiles/README.md |
| A9 | `index-bench` and `chunk-bench` sync mode (`FileIo::new` vs `unsynced`) | Sync mode | Not read in this research (`benchmarks/index-bench/src/backend.rs` unread); the plan must read it |
| A10 | The baseline can be one product commit C0 and no product code changes during the phase | Whole phase | Phase constraint, and QUAL-02 needs it; check with `git diff C0..HEAD -- crates vendor Cargo.toml Cargo.lock` |

## Open Questions

1. **Can the owner quiet the host for the baseline windows?**
   - Known: load 25-32 on 32 threads from other agents and a Python training job during this research; arena spikes also ran at load 12-51.
   - Unclear: what "idle host" means in numbers, and whether the owner will pause other work.
   - Recommendation: PREREG defines idle as numbers (container load1 and host load1 before and after each run, no foreign container) and states the consequence for wall time; ask the owner for a window or accept CPU-time-and-counts decisions.
2. **What are "p99" and "A/A spread" for jobs that print neither?**
   - Known: no listed job prints a p99; ten runs give a max, not a p99.
   - Recommendation: adopt the A3 definitions, put them in `tolerance.py` and PREREG, ask the owner to confirm before the freeze.
3. **Which baseline does each gate use?** BASE-01 baselines the *product* benches; the Phase 40 hard gate "local bench within tolerance" judges *lab prototypes* through the Phase 38 bench driver (W1-W4), and QUAL-02 in Phase 44 judges the *product* again. Recommendation: PREREG states (a) Phase 44 compares product benches to this baseline with this method; (b) Phase 40 compares each prototype to "Candidate 0" (today's code through the same driver, measured in Phase 38 with this method), and the Candidate 0 numbers are data, not a rule change. Without this the gate is undefined.
4. **How long is a Linux Boost run, and what workload fits 15 runs?** Unknown until the pilot; PREREG's Boost workload must come from the pilot.
5. **Does the owner want fio (`benchmarks/run_benchmarks.sh`) in the baseline?** It is not in BASE-01, is not in the image, runs against an existing mount directory (`run_benchmarks.sh <mount-dir> [results-dir]`) and the doc says "Benchmarks are not run in CI" [VERIFIED: run_benchmarks.sh content; BENCHMARKS.md]. Recommendation: out of scope; mention in BASELINE.md as not measured.
6. **Does `index-bench` count as "warm 10" per size (1M and 10M) or one combined?** State in PREREG; recommend per size.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Docker (OrbStack) | all Linux jobs | yes | Server linux 29.8.2; VM 32 CPUs, 16.8 GB | none |
| Image `slicefs-fusetest` | Linux jobs | yes, built locally (2.53 GB) | rust 1.100.0-bookworm, kernel 7.2.12-orbstack | rebuilt by `run.sh` (`docker build -q`) |
| `cargo`, `rustc` | host builds | yes, but **not on PATH of the agent shell** | in `~/.cargo/bin` | call by full path |
| `cargo-llvm-cov` | coverage | in the image (pinned 0.9.2 via Dockerfile) and in `~/.cargo/bin` | 0.9.2 in image | none |
| `python3`, `gcc`, `bzip2`, `curl`, `awk`, `jq` in the image | wrapper, shim, Boost fetch | yes | — | — |
| `/usr/bin/time`, `fio`, `strace`, `cargo nextest` | alternatives | **no** (image) / **no** (nextest) | — | python wrapper, shim, plain `cargo test` |
| `sudo purge` on macOS | macOS cold | **no** (password required) | — | label "fresh directory" |
| Boost data | chunk-bench, Boost run | **no** (`~/boost` empty; none in the image) | — | fetch into a Docker volume with `fetch-boost.sh` (needs network) |
| Quiet host | all timings | **no** at research time (load ~28) | — | record load; counts and CPU time decide |
| Free disk | stores, Boost, targets | 480 GiB host free; Docker root 456 GB free | — | — |

**Missing dependencies with no fallback:** none blocks; the quiet host is a quality risk, not a blocker.
**Missing dependencies with fallback:** Boost data (fetch), `/usr/bin/time` (wrapper), macOS cold (label).

## Validation Architecture

Phase deliverables are documents and scripts, so validation is shell checks, run by one script `scripts/baseline/check-phase37.sh` (Wave 0, written first). No cargo test is needed except that the product tests stay green.

### Test Framework
| Property | Value |
|----------|-------|
| Framework | bash checks + `python3 scripts/baseline/tolerance.py --self-test` |
| Config file | none; Wave 0 creates `scripts/baseline/check-phase37.sh` |
| Quick run command | `scripts/baseline/check-phase37.sh --quick` (documents exist, headings, weights, script self-test; under 10 s) |
| Full suite command | `scripts/baseline/check-phase37.sh` (adds git order, regenerate-and-diff inventory, run-count check, no product diff) |

### Phase Requirements -> Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| BASE-01 | BASELINE.md exists; each of the 6 jobs has a section with warm and cold tables; raw CSV has 10 warm and 5 cold rows per (job, place) (macOS cold rows labelled "fresh dir"); each row has commit, binary sha, load before/after, `docker ps` note; an A/A table with N per metric | script | `check-phase37.sh baseline` (awk row counts per CSV; grep headings) | Wave 0 |
| BASE-01 | tolerance rule committed and self-testing | unit | `python3 scripts/baseline/tolerance.py --self-test` | Wave 0 |
| BASE-02 | inventory regenerates identically | script | `scripts/storage-inventory.sh \| diff - .planning/phases/37-.../inventory.generated` (INVENTORY.md embeds or sits beside the generated listing) | Wave 0 |
| BASE-02 | every `pub fn` of `impl MemIo` is a switch row or an observer; every switch row has >= 1 test fn or the text "no test"; the cross-check list (D8 names) is found | script | `check-phase37.sh inventory` | Wave 0 |
| BASE-02 | a reader can find tests of one switch | spot | pick `hold_syncs`; `grep -n hold_syncs INVENTORY.md` shows test fn names that exist (`grep -rn "fn <name>" crates`) | Wave 0 |
| BASE-03 | PREREG.md has the sections: criteria, weights (sum 100: 35+20+20+15+10), hard gates, workloads, run counts, noise rule, tolerance rule, tie-break, D3, D5, D6, D8, D9, D10, D11, Amendments | script | `check-phase37.sh prereg` (grep headings, `awk` weights) | Wave 0 |
| BASE-03 | committed and dated before any prototype measurement | git | `git merge-base --is-ancestor <first PREREG commit> <first labs/storage-lab commit>`; vacuous (pass with a note) until `labs/` exists; **re-run in Phase 38 plan 1 and Phase 40** | Wave 0 |
| BASE-03 | after freeze, only appended amendments | git | frozen blob is a byte prefix of the current file; each added block starts `## Amendment N - YYYY-MM-DD - ` with a reason | Wave 0 |
| Phase | no product code change | git | `git diff --stat C0..HEAD -- crates vendor Cargo.toml Cargo.lock` is empty | Wave 0 |
| Phase | commit trailer rule | git | `git log C0..HEAD --format=%B \| grep -c 'Co-Authored-By: Claude Opus 5.5'` equals the commit count | Wave 0 |

### Sampling Rate
- **Per task commit:** `check-phase37.sh --quick`
- **Per wave merge:** full `check-phase37.sh` (without the long runs)
- **Phase gate:** full check green, `cargo test --workspace` and coverage unchanged from C0 (no product change), before `/gsd-verify-work`

### Wave 0 Gaps
- [ ] `scripts/baseline/check-phase37.sh` - all checks above
- [ ] `scripts/baseline/tolerance.py` with `--self-test` (committed before the first baseline run)
- [ ] `scripts/storage-inventory.sh` (the same script Phase 44 runs)
- [ ] `scripts/docker-linux-test/boost.sh` and `run.sh boost` mode (BASE-01 depends on it)
- [ ] pilot run of each job to turn the estimates (A1) into measured times
- [ ] Framework install: none

## Security Domain

`security_enforcement` is not set to false in `.planning/config.json`, so this section is included. The phase has no network service, auth, or user data; the relevant risks are tooling hygiene.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | — |
| V3 Session Management | no | — |
| V4 Access Control | no | — |
| V5 Input Validation | yes (scripts) | quote every path and variable; no `eval`; patterns through `ENVIRON`; `set -euo pipefail` |
| V6 Cryptography | no (sha256 of binaries is for identity only) | `sha256sum`/`shasum -a 256`, not hand-rolled |

### Known Threat Patterns for this stack

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Privileged container (`--privileged`) used only for `drop_caches` | Elevation of privilege | Mount the repo `:ro` (as run.sh does); run only the one-line drop in the privileged container; no host bind mounts of home |
| Downloading Boost archives | Tampering | `fetch-boost.sh` fetches over HTTPS from archives.boost.io; record the sha256 of each tar in BASELINE.md so later runs use identical input (no pinned upstream checksum is in the repo; `[ASSUMED]` acceptable for a benchmark input) |
| Killing processes by pattern | Denial of service on other work | never `pkill -f`/`pgrep -f`/`killall`; PID file and `docker kill <name>` only |
| Mounting on the host | Host damage | never; all mounts in Docker |
| Secrets in committed logs | Information disclosure | logs contain paths and numbers only; strip `$HOME` paths if the document is public (the index-bench README promises "It never prints the `D` path") |

## Sources

### Primary (HIGH confidence)
- Repo files read this session: `.planning/phases/37-baseline-and-pre-registration/37-CONTEXT.md`; `.planning/{REQUIREMENTS,STATE,ROADMAP,config.json}`; `.planning/research/{SUMMARY,ARCHITECTURE}.md`; `crates/chunk-store/src/{mem.rs,pack_io.rs}`; `crates/metadata/src/mount_lock.rs`; `benchmarks/{chunk-bench,index-bench}` (README, main.rs of chunk-bench); `scripts/docker-linux-test/{run.sh,crash-host.sh,crash.sh,coverage.sh,mt-linux.sh,bigwrite.sh,Dockerfile}`; `scripts/macos-mount-test/{boost-test.sh,fetch-boost.sh,README.md}`; `scripts/power-loss/{plshim.c,README.md,Dockerfile}`; `scripts/safety/{coverage.sh,coverage-floor.txt}`; `.github/workflows/{ci,macos-mounts,crash,safety}.yml`; `crates/slicefs-cli/src/cli.rs`
- Precedent: `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/{25-06-PLAN,25-07-SUMMARY}.md` and `runs/layout/prereg.txt`; `.planning/milestones/v2.3-ROADMAP.md`
- Measured history: `target/35-08-gate-workspace.log`, `target/35-08-gate-docker.log`, `target/cov-develop-run.log`; Phase 28 summaries (crash timing)
- Live probes this session: `docker run --rm slicefs-fusetest ...` (tools, kernel, VM memory, load), `sudo -n true`, `top -l 1`, `ls`/`grep` counts

### Secondary (MEDIUM confidence)
- `docs/design/chunk-store.md` (index baseline and cold-cache method), `docs/research/arena-spikes.md` (A/A noise), `docs/research/chunk-profiles.md` (spread reporting), `docs/research/multithreaded-request-handling.md` (chunker speed)

### Tertiary (LOW confidence)
- All run-time estimates not backed by a log (tagged A1)

## Metadata

**Confidence breakdown:**
- Standard stack and commands: HIGH, from the scripts themselves.
- Inventory facts (mem.rs switches, D8 locations, mount lock race): HIGH; counts are approximate by construction and say so.
- A/A, p99 and tolerance formulas: LOW to MEDIUM, proposals for the owner.
- Run times: LOW to MEDIUM; pilot first.
- Architecture (driver, freeze record, checks): MEDIUM, follows the Phase 25 precedent.

**Research date:** 2026-12-02
**Valid until:** 2026-12-16 (the host state and other agents' load change quickly; the repo facts hold until Phase 38 starts)

<!-- end -->
