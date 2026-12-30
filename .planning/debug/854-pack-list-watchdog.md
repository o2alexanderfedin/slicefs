# #854 — pack-list scale tracer: scratch cost and stall watchdog

## Evidence (December 27, 2026)

- [#854](https://github.com/o2alexanderfedin/slicefs/issues/854): debug macOS, host load average >100, command exit 101 after 349 s. Earlier targets used about 41 s, so the pack_list binary likely aborted at its 300 s watchdog. No original failure output was retained: watchdog attribution is **inferred**, not proven. The identical command subsequently passed (pack_list 11/11 in 83 s); standalone passed 11/11 in 107 s.
- [#842](https://github.com/o2alexanderfedin/slicefs/issues/842#issuecomment-8132224927): a separate 300 s abort under load 50–180; three large tests were still running. Subsequently 17/17 passed standalone in 184 s at load 185–260; PR #850 macOS CI reported 48 s for that binary. Not controlled comparisons, and 11 versus 17 tests are different workloads.
- Inspected develop: `fe9f9a66fa60d79e37cde1366fc8435c9949e777` (17 tests). A successful rerun does not exclude a race or deadlock. Preserve abort diagnostics and sample blocked runs.

## Why reducing page objects is the first change

The test `a_commit_names_more_than_453000_packs` names 500,000 sorted, hashed synthetic pack names, publishes a tag, reads the record back, explicitly traverses every page with ListReader, and verifies all pack names and lengths again through commit_packs. It uses ManualClock and MemShared, but ListBuilder::flush calls store_object, which calls snapshot::write_sorted. Each object creates two real temporary directories, a spool file and three part-index scratch files even though the final object is in memory. Hashing and sorting may contribute; phase attribution must be measured. The second verification traverses the same underlying reader, but independently tests the commit API. Keep it.

The historical issue [#515](https://github.com/o2alexanderfedin/slicefs/issues/515) established the 16 MiB inline-record boundary: a pack name cost 37 bytes for typical pack lengths, or 18,500,000 B for this test. Even the conservative key-plus-one-length-byte lower bound is 17,000,000 B, above 16,777,216 B. The tag still must stay below 1024 B. Do not shrink the input or increase the page ceiling.

For independent uniformly hashed keys with cut probability p = 1/cut_one_in, a maximum page length of 256 has mean (1 - (1-p)^256)/p. Estimates:

| Property | SMALL | LARGE_TRACER |
|---|---:|---:|
| cut_one_in | 64 | 1024 |
| max_entries | 256 | 256 |
| names | 500,000 | 500,000 |
| expected entries per page | 62.86 | 226.61 |
| projected page count | 7,954 | 2,206 |
| minimum possible page count | 1,954 | 1,954 |
| builder peak assertion | <=512 | <=512 |
| reader peak assertion | <=256 | <=256 |
| exact readback passes | 2 | 2 |

Estimated 72% fewer objects with fixed per-page costs (~5,747 fewer pages, ~11,494 directory creates, ~22,988 scratch file creates). Rounding of projected counts is approximate. This is not a measurement of wall time or actual syscall counts. If fraction f of isolated baseline time scales with object count, estimated runtime ratio is 1 - 0.723f. Costs not proportional to page count remain.

Changing only cut frequency keeps the >1,000 pages assertion, 32-entry index buffer spill, both end-to-end comparison paths and every existing memory assertion. Every other test keeps SMALL. Additional checks require nonempty bounded pages and the conservative inline size bound. Production code, format-11 encoding, defaults and durability are untouched.

Alternatives: removing the second read saves part of traversal work but loses large commit-level coverage; decreasing names or increasing max_entries weakens the property; ordered synthetic keys or a cheaper hashing input can be evaluated after profiling; a RAM scratch filesystem is a useful diagnostic but not a portable fix. A production serializer fast path requires separate format/integrity/memory/durability validation. No skip, retry, release-only test or larger numerical timeout.

## Watchdog precedents

- [#332](https://github.com/o2alexanderfedin/slicefs/issues/332), [#390](https://github.com/o2alexanderfedin/slicefs/issues/390): time assertions replaced by conditions, events and virtual clocks; watchdogs are hang guards only.
- [#450](https://github.com/o2alexanderfedin/slicefs/issues/450), [#582](https://github.com/o2alexanderfedin/slicefs/issues/582), [#585](https://github.com/o2alexanderfedin/slicefs/pull/585): stall watchdog replaced total-time watchdog; unrelated background commits do not count as progress.
- [#712](https://github.com/o2alexanderfedin/slicefs/issues/712), [#724](https://github.com/o2alexanderfedin/slicefs/issues/724), [#732](https://github.com/o2alexanderfedin/slicefs/pull/732): remove unnecessary scratch-store syncs and wait for actual events; reported collector-test runtime 4–8 s -> 0.1–0.7 s.
- [#761](https://github.com/o2alexanderfedin/slicefs/issues/761), [#763](https://github.com/o2alexanderfedin/slicefs/pull/763): less instrumented work while preserving the tested property.
- [#853](https://github.com/o2alexanderfedin/slicefs/issues/853): separate reads of progress and clock caused false stalls / hangs. Capture discarded the abort message. Update/observe the phase, counter and last-progress timestamp under one lock; fatal diagnostics use direct stderr, not eprintln.

The patch starts with comparable instrumentation at the original absolute limit, then changes the large tracer's cut frequency, then changes the three slow tests from #842 to 300 s **without completed work**. Smaller tests retain the original watchdog. A finite phase has an exact expected count; only a strictly advancing, bounded counter extends the stall limit. A builder's iterator reports the previous completed push when the writer asks for its next item, not a push that has yet to complete. Index finishing/publication, sorting and teardown are opaque operations; no progress within one of these for 300 s is a failure with a precise phase. Each verified page, seeded merge or completed seed advances the corresponding counter. Phase transitions and duplicate reports do not renew the timer. Tear-down remains guarded until the owner's drop. No locks across storage I/O/logging. There is no unrelated heartbeat. Positive progress may permit total runtime >300 s, as in #585; the numerical limit is unchanged. OS starvation is indistinguishable from an actual hang if no work completes for that interval. The test's normal pass conditions remain logical, not time-based.

State-machine tests cover the deadline edge, progress beyond the old total limit, duplicate counters, incomplete phases, regression/overflow of the count and teardown. A short-limit subprocess test proves real SIGABRT and marker visibility using libtest output capture; the short limit belongs only to this test of the watchdog. The parent retains its 300 s guard.

## Validation plan / reproducible harness

Use four independent variants, prebuilt in debug with identical Rust toolchain, lockfile and compilation features, and the same isolated scratch filesystem:

| Variant | Instrumentation | Cut frequency | Guard |
|---|---|---:|---|
| Original develop | none | 64 | total |
| A | yes | 64 | total |
| B | yes | 1024 | total |
| C | yes | 64 | stall |
| D | yes | 1024 | stall |

The branch has separate commits for A (instrumentation), B (cut frequency), D (stall logic and tests). For C, create a detached worktree at D and revert the cut-frequency commit locally, without committing on develop; only that test-local configuration should change. Compare original vs A for instrumentation overhead, A vs B for the optimization, A vs C for watchdog semantics, and B vs D for stall detection when optimized. C/D include new small watchdog unit tests, so compare the isolated tracer across variants and report test counts for whole binaries.

Example prebuild for each worktree:

```sh
ulimit -c 0  # the subprocess regression deliberately aborts
cargo test -p storage-engine --test pack_list --no-run --message-format=json \
  > /tmp/pack-list-build.jsonl
# Pick the compiler artifact with target.name == "pack_list" and executable != null.
python3 - /tmp/pack-list-build.jsonl <<'PY'
import json, sys
for line in open(sys.argv[1]):
    entry = json.loads(line)
    if entry.get("reason") == "compiler-artifact" and entry.get("target", {}).get("name") == "pack_list" and entry.get("executable"):
        print(entry["executable"])
PY
```

Run inside dedicated worktrees or distinct target directories; retain built binaries and source SHAs. The harness `scripts/bench-pack-list-watchdog.py` operates on prebuilt binaries in ABBA blocks, preserves all logs and exit statuses, reports elapsed/user/system CPU time, per-child peak RSS, host load and configuration. It drives CPU and bounded scratch-file churn workers in a dedicated temporary subtree and can run several identical binaries in parallel. It never retries a failure; a failure yields a nonzero final exit. A block gives two runs per variant times --parallel. The harness smoke tests are not a measurement of Rust code.

```sh
# Set A and B to absolute paths of the two prebuilt binaries.
python3 scripts/bench-pack-list-watchdog.py "$A" "$B" --rounds 15 --output logs/idle
# Start with one burner per logical CPU (example 32-core host), then increase
# to three or four per CPU only on a dedicated machine with enough capacity.
python3 scripts/bench-pack-list-watchdog.py "$A" "$B" --rounds 15 --cpu-burners 32 --output logs/cpu
python3 scripts/bench-pack-list-watchdog.py "$A" "$B" --rounds 15 --cpu-burners 96 --io-burners 4 --output logs/heavy
python3 scripts/bench-pack-list-watchdog.py "$A" "$B" --rounds 15 --io-burners 4 --parallel 2 --test all --output logs/full
# D versus B for loaded hang detection, 200 runs per variant.
python3 scripts/bench-pack-list-watchdog.py "$B" "$D" --rounds 100 --cpu-burners 96 --io-burners 4 --output logs/stall
```

The sample burner counts are for a 32-logical-CPU host; scale to available CPUs/memory. Capture host utilization, disk activity and toolchain; also run the same matrix on macOS and Linux and coverage-instrumented binaries. Keep logs for failures, stack samples (macOS sample or Linux gdb/pstack) and scratch filesystem syscall traces (e.g. fs_usage or strace) from a separate diagnostic run to avoid profiling overhead distorting measured runtimes. Compare median, p95, max and failed/censored runs (never exclude watchdog failures from the report); phase logs contain build/publish/read times, request counters, exact stored page/object counts and bytes, plus observed max gaps. Do not treat expected page-count reduction as measured time saving.

Finally reproduce the original workload on each revision, in the same load environment, compiler artifacts cached:

```sh
cargo test -p storage-engine --test mem_shared --test model --test pack_keys --test pack_list --test put_bench -- --nocapture
```

Acceptance: exactly 500,000 names verified twice; identical order, lengths and completeness, record <1024 B, >1,000 pages, unchanged memory maxima, index role and snapshot absence. Confirm actual page count reduction, report before/after time under contention and retain diagnostics on deliberate hangs. At least 30 controlled runs per load condition and 200 candidate runs under mixed contention without unexplained failures are recommended. Zero failures in 200 independent runs does not prove absence of flakes (rough 95% upper bound 1.5%). Do not declare #854 fixed or merge on the basis of estimates alone.

## Validation status at submission

- The repository's time-inventory checker self-tests passed; the gate also passed against a scoped tree containing the changed pack_list.rs (not a full repo checkout).
- Python benchmark harness compiled and passed smoke tests with dummy executables, including paired ABBA order, parallel runs, load worker and scratch cleanup, failure log retention and nonzero status. No performance data from those runs is attributed to SliceFS.
- This execution host has no Rust toolchain or checkout and GitHub clone could not be completed. Actual debug compilation, Rust regression tests, full repository CI, and loaded-host measurements are unverified at submission. Normal PR CI and the prebuilt binary harness are the next steps.


## Measured validation (December 28, 2026)

The original candidate `bf806910aeeb9eacd430f887e6b6ff35b9462e53` passed the [GitHub-hosted CI run 52207642961](https://github.com/o2alexanderfedin/slicefs/actions/runs/52207642961): Linux tests/coverage gates, FUSE smoke and pjdfstest; macOS workspace tests and S3-feature tests; release-script self-tests. Native macOS desktop execution subsequently passed the isolated 500,000-name test in **5.24 s**. Two native desktop workflows were interrupted outside the test; the second log explicitly reported runner shutdown/SIGTERM (exit 143), not a pack-list watchdog abort. The first native run nevertheless passed the tracer with 2,212 pages and 9.820 s for the page-build phase.

A controlled desktop Linux-container validation (private runner, run 52286707017, artifact 18046037535) was executed on December 28 using x86-64 Linux under OrbStack with 8 visible logical CPUs, a 4-CPU cgroup quota, 6 GiB memory limit, overlay filesystem, Rust/Cargo 1.100.0, GCC 13.3.0, and Python 3.12.3. The exact same pinned source revisions O/A/B/D from the plan were built with `cargo test --locked -p storage-engine --test pack_list --no-run` in the same source/target paths, copying each executable before the next build. Build time is excluded from the following measurements. O is original develop `fe9f9a66`; A is `7c3bf997`; B is `62ca5fa5`; D is `bf806910`. Each comparison used one ABBA block, two CPU load workers, one bounded scratch-metadata worker, and one or two concurrent same-variant test processes. All 20 individual measurements exited 0; the complete D binary separately passed **22/22 in 18.43 s**, including the actual stalled-child SIGABRT regression. Unloaded D tracer: 1.32 s (page build 0.970 s).

| Comparison | Concurrent tests | n per variant | Raw elapsed seconds (first variant) | Raw elapsed seconds (second variant) | Median first / second | Speedup |
|---|---:|---:|---|---|---|---:|
| O vs D | 1 | 2 | 5.830, 6.458 | 2.009, 2.059 | 6.144 / 2.034 | 3.02x |
| A vs B (page count only) | 1 | 2 | 6.328, 6.153 | 2.124, 1.985 | 6.241 / 2.055 | 3.04x |
| B vs D (stall watchdog only) | 1 | 2 | 2.039, 2.200 | 1.986, 2.303 | 2.119 / 2.144 | 0.99x |
| O vs D | 2 | 4 | 12.823, 13.033, 13.095, 13.173 | 4.090, 4.097, 4.048, 4.121 | 13.064 / 4.093 | 3.19x |

The page-count-only comparison isolates the primary improvement; its median page-build phase fell from 5.832 s to 1.782 s. The watchdog-only comparison is too small to infer a meaningful overhead difference. Baseline vs candidate median per-process CPU time (user + system) was 5.024 vs 1.727 s in the single-process comparison, and 6.685 vs 2.198 s with two concurrent tests.

| Deterministic tracer metric | O/A | B/D |
|---|---:|---:|
| Pack names, each complete verification pass | 500,000 | 500,000 |
| List pages | 7,872 | 2,212 |
| List pages + index objects (instrumented) | 7,873 | 2,213 |
| Stored bytes (instrumented) | 23,491,783 | 21,340,853 |
| Tag record | 152 B | 152 B |
| Builder peak | 287 entries | 287 entries |
| Reader peak | 256 entries | 256 entries |
| Max measured process RSS, O/D single test | 50.80 MiB | 48.40 MiB |
| Max measured process RSS, O/D concurrent tests | 50.92 MiB | 48.42 MiB |

Actual reduction: 5,660 pages, **71.90%**, vs the earlier ~72% estimate. The full ordering/length/completeness checks, 16 MiB historical lower bound, tag cap, and entry bounds are unchanged. Actual object and phase metrics support the scratch-work explanation; syscall counts remain estimates pending tracing. This is a small paired experiment, not a p95/flake-rate certification or a reproduction of the original native macOS host load >100. The larger mixed-load matrix, original multi-target command and native heavily loaded validation remain outstanding.

The prebuilt Linux runner image avoided toolchain installation. Its first build took 109 s and subsequent revisions built in 7.41, 6.99, and 6.93 s using Cargo's unchanged local artifacts. SliceCache reported 78 cold misses, zero hits, zero errors, and 41 MiB cached; no warm-cache speedup is claimed.
