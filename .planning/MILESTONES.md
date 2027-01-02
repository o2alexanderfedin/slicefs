# Milestones

## v2.10 Writes do not fail under load (Completed: 2027-01-02)

**Delivered:** Under heavy load or a busy store, a write, a release, a write-log replay and a commit wait while the store makes progress, or succeed. A wait ends with an error only when the store makes no progress for `mount.stall_limit` (default 60 s), or at a stop. The work is in `develop`. It has no release and no tag yet.

**Phases completed:** 8 phases (67 to 73, and the inserted 73.1), 63 PLAN files and 65 SUMMARY files (73.1-09 and 73.1-10 have no PLAN file), 53 tasks.
**Requirements:** 23 of 23 met.
**Audit:** `.planning/milestones/v2.10-MILESTONE-AUDIT.md` (status tech_debt, phases 8/8, integration 7/7, flows 6/6; the tech debt is accepted at the close). Phase 71 has 2 overrides (M31 accepted by the orchestrator as a reversible test-record choice; the `no-wal` exit 1 accepted by the owner). Phase 73.1 has 1 override (accepted by the orchestrator as a reversible test-record choice).
**Git:** 935 commits (837 with no merges) from `de7225ee` (start of v2.10) to `75991ed8` (merge of PR #921). `crates/`: 153 files changed, about 41,800 lines added, 1,900 removed. About 238,000 lines of Rust in `crates/`. Timeline: 2026-12-22 to 2027-01-02.
**Issues closed:** #170, #422, #655, #734.

**Key accomplishments:**
- Evidence (Phase 67): each source of EIO or `Busy` on the write path counts itself, and `slicefs stats` shows the counts. One S7 run on current code (4 writers x 2 GiB) gave no EIO and no flusher error.
- One stall rule (Phases 68 and 69): `Patience` and one store-wide progress count. The step wait, the request deadline, the commit gate and the parked-queue space wait while the store makes progress. The fixed limits `STEP_WAIT_MAX`, `STORE_WAIT` and `REQUEST_MAX` are gone.
- Engine slot wait (Phase 70, #734): a put of a pack of many objects waits for upload slots while uploads finish. `Tuning::slot_stall` replaces `Tuning::slot_wait`, with no alias. A write, a flush and an fsync of a mount hand back at 10 s to the retry park.
- Busy store (Phase 71, #422): release, write-log replay and commit wait and try again, with no data loss. `MetaError::Busy` is one typed error. A busy give-up of `mount`, `root commit` and `gc` exits 75 (`EX_TEMPFAIL`).
- Step fallback (Phase 72, #655): after dropped tries, a write runs its step with the cell locked and finishes (`write.step_fallback`, `live.steps_dropped`, `live.step_fallbacks`).
- Docs and #170 (Phase 73): S7 and a slow disk give no EIO. `docs/user/limits.md` tells what a wait is and how to leave a stuck store.
- Stop rule (Phase 73.1, owner decision 2027-01-01): after the first stop signal, background slot waits end at once and leave their data dirty for the final commit. The final commit and the unmount upload waits end when no upload finishes for `mount.unmount_limit` (default 5 s).

**Known verification overrides:** 22 newly acknowledged (17 acknowledged, 5 table rows of D70-04-1 marked `done`), 46 carried forward from a prior close (see STATE.md Deferred Items).
**Closeout type:** override_closeout (the GSD tool reads Phases 67 to 73 as `stale`; all 8 reports pass).
**Open for the owner:** the Phase 73.1 design limits (a) to (f) in the audit. Open follow-up: #919 (no end-to-end test from a busy replay at mount start to exit 75).

---

## v2.9 Release v2.8 and two operator fixes (Shipped: 2026-12-23)

**Delivered:** Two operator fixes, then the v2.8 work as release `v2.8.0` from `main` through `release.yml`. After the release, an LRU page cache for snapshot files (in `develop`, ships in the next release).

**Phases completed:** 4 phases (63 to 66), 6 plans (the merge to `main`, the release run and the formula of Phase 65 have no plan files; the audit is their record).
**Requirements:** 12 of 12 met (REL-04 with a caveat: no reply confirms that the slicecache session got the message).
**Audit:** `.planning/milestones/v2.9-MILESTONE-AUDIT.md` (status tech_debt, integration 5/5, flows 2/2; the owner accepted the tech debt).
**Git:** 117 commits (93 without merges) from `de24bcc7` (start of v2.9) to `95d05900`; 95 files changed, 6,098 lines added, 531 removed (`crates/`: 32 files, 2,213 added, 229 removed). Timeline: 2026-12-22 to 2026-12-23.

**Key accomplishments:**
- `slicefs gc` exits with code 3 when its store-index step fails; the output still says what GC freed and names the failed step. The background collector of a mount does not change and tries again in the next round (#755).
- At the first stop signal, each unmount has a time limit (`mount.unmount_limit`, default 5 s, from the config; tests on virtual time). A late mount gets one line with its mount point, the other mounts end with a final commit, and a second signal still ends the process at once. The fix also covers the FUSE-T watcher on macOS (#759; #608 fixed).
- Release `v2.8.0` published on 2026-12-23 by `release.yml` on `main` (run 51217764567, all 43 jobs green, 13 assets, image `ghcr.io/o2alexanderfedin/slicefs:v2.8.0`), with the Homebrew formula and README after it. Five release runs failed before it; each cause got a fix: the cargo cache prune and a join test flake (#766), the gc-cut test on its own small S3 store (#767), a home-folder path in a test literal (#770), and the coverage job time (#774, and #777 with the owner's 15-minute limit).
- The snapshot page cache of `SnapFile` drops the least recently used page, not the oldest. In the 4-page case of plan 49-16 the dictionary page is read once in 10,000 lookups (FIFO: 2,464), and all reads go down from 11,816 to 10,493 (#784, #573). In `develop`; not in `v2.8.0`.
- Crash tests are faster off OrbStack: the 45 s container wait runs only on OrbStack (#780, part 1 of #779).

---

## v2.8 Branch open at scale, several mounts, user kit (Shipped: 2026-12-22)

**Phases completed:** 6 phases, 46 plans, 18 tasks

**Key accomplishments:**
- `slicefs report <store>` prints the build (version, git commit, target, profile, features), the OS, the kernel, the FUSE stack (FUSE-T and FSKit on macOS; fuser, the fusermount helper and /dev/fuse on Linux), the names of the set variables, the store format, the logical bytes and the mount count. A test on a store full of canary names, data, refs and paths finds none of them in the output.
- A bug report form that asks for the output of `slicefs report <store>`, the steps, the expected result and the actual result (all required), with a privacy warning and a required privacy checkbox; and a feature request form that asks for the problem and the proposal.
- `slicefs report <store>` now prints the whole store part (location, format, hash, chunk sizes, the flags of each class, the flags this build does not know, access and the refusal word), every `slicefs stats` number, and the mounts part with `mounts.scope: locked-only`. `--json` prints the same facts as one JSON object. A test fixes the key list; the failure paths print no private text.
- `docs/user/commands.md` holds the `--help` text of all 27 `slicefs` command paths under an af:plain intro, and the new `docs-check.py commands` mode, run in the macos CI job, fails with a diff and a regenerate line when the page and the program differ.
- `docs/user/quick-start.md` walks from `store create` through a mount, two copied files, `ls`, the unmount and `slicefs stats` (File dedup ratio 2.00x). `scripts/docs-quick-start.py` runs every command of the page on Linux FUSE in Docker and compares the output, also at the end of `run.sh all` (CI) and `run.sh smoke`.
- `docs/user/troubleshooting.md` covers a refused store format, a mount that does not start, a busy unmount and FUSE-T problems with 30 source-proved message quotes (the fact table is in `docs/user/troubleshooting.facts` and CI checks it), and `docs/user/reporting-bugs.md` tells how to run `slicefs report`, keep the mount messages, turn on `SLICEFS_FUSE_TRACE`, and what not to paste.
- `docs-check.py index` keeps the guide index complete (every docs/user page listed, every listed page present, README.md links the index) and runs in the macos CI docs step; the index lists all 13 pages, and README.md, the bug report form and commands.md link the new pages, including a "Report a bug" section.
- `index-bench layouts` measures the current layout, option 2 (mapped) and mapped-checked on the same run files with ids made one at a time; a 100M-id host run finished in 402 s with 2.2 MB heap after the build.
- `index-bench layouts --shards 1,4,16,64,256` builds S shards with one map of in_ram / S entries each and the product merge rule, and gives per S the runs per shard, the runs a lookup checks, all bytes written, and the exact bytes of one full merge of shard 0.
- `run.sh index-bench run <free|CAP> OUT NAME -- layouts ...` builds the release bench in Docker and runs one case in its own container, free or under a cgroup v2 memory limit with no swap; an OOM kill is a recorded outcome (exit 137, oom_killed=true) and the helper leaves no container or volume.
- `index-bench layouts --store mem|dir|s3` puts the run files of each shard count as snapshot objects and gives the exact GETs, bytes and requests of cold lookup batches and of one merge, with a modelled time (local ms + requests x added latency, serial). The counts of `dir` and of a versitygw container are the same.
- `layouts.sh all OUT` runs every case of the phase through Docker (free, capped by cgroup, shards), then the emulator confirmation at 10M, and writes tables.md. All 12 Linux cases (10M and 100M, 2 rounds) and both emulator runs ended with exit 0; no timeout, no OOM kill, no smaller size.
- One new section of `docs/design/chunk-store.md` gives the measured numbers of IDX-01, IDX-02 and IDX-03 at 10M and 100M ids, the current layout as `index.rs` has it, and the method. It does not recommend an option. The owner decides on #110, and Phase 57 reads the numbers.

---

## v2.7 Stable format, seed CLI and faster reads (Shipped: 2026-12-17)

**Delivered:** Store format 11 is frozen and CI proves on each PR that the build reads it. `seed` always makes a named tag and is safe to repeat. Each FUSE READ is served from one batched plan with pooled buffers, a check in place, an iovec reply and a decoded-chunk slot. No test waits a fixed real time.

**Phases:** 5 (52 to 56), 39 of 39 plans done (55-07 has a SUMMARY and no PLAN file).
**Requirements:** 13 of 14 met. The audit at `997afe7b` gave 12 of 14 (status gaps_found). The owner decisions of 2026-12-17 closed the gaps: READ-01 is accepted as partly met (see Known Gaps), and the VT-03 leftovers were fixed before the release (PRs #693, #695).
**Audit:** `.planning/milestones/v2.7-MILESTONE-AUDIT.md` (status gaps_found, with the owner decisions of 2026-12-17; integration 9/9, flows 4/4).
**Git range:** `a1bdd279` (v2.6 close) to the close commit; 426 commits (55 merges). `crates/`: 165 files changed (+15,289 / -2,585 lines). About 171,000 lines of Rust in `crates/`.
**Timeline:** 3 days (2026-12-15 to 2026-12-17).
**Release:** `v2.7.0` (published 2026-12-17, tag on `main` commit `223f7a66`, `release.yml` run 50133039469). The Homebrew formula of `v2.7.0` is in PR #701. This close makes no git tag (owner rule: only `release.yml` makes release tags).

**Key accomplishments:**
- Format stability (Phase 52, #156): a fixture store made once by the `v2.6.0` release binary is checked in. CI reads it in process and on a read-only Linux FUSE mount on each PR. A broken read path fails the check. `docs/design/store-format.md` has a "Stability" section, and the README states the promise.
- Seed CLI (Phase 53, #623, #622): `seed` always makes a tag, and `--name` is required. A repeat with the same name and tree exits 0 and changes nothing in the store. `seed` into a path with no store is refused. The `v2.6.1` transition warnings are gone.
- Reads R1 (Phases 54 and 55, #648): one batched plan for each FUSE READ (at most 2 preads per pack), a `Buffers` pool injected through `App`, the hash check in place, decompression into the reply buffer and an iovec reply. A decoded-chunk slot decodes a big chunk once across READs. The cold-read rows are measured again in `docs/research/io-performance.md` 8.2b.
- Virtual time (Phase 56 and PR #693, #632, #451, #466): the `storage-s3` tests run on paused tokio time. The #390 tests run on the manual clock or wait for events. The CI gate `scripts/time-inventory.sh --gate` fails on each fixed wait in a test, and it also reads timed waits such as `recv_timeout` (chunk-store is out of its scope).
- Before the release: `rehash SRC DST` finishes after a crash at each of 115 power-loss points (PR #692, #686). The stress harness is not slower than before the manual clock (PR #695, median pair ratio 0.976). The unsafe review of the Phase 55 allocator is done, and a failed `munmap` aborts (PR #694).

**Closeout type:** override_closeout.
**Known verification overrides:** 7 newly acknowledged, 33 carried forward from prior closes (see STATE.md Deferred Items). No v2.7 phase has a VERIFICATION.md; the evidence is the SUMMARY and REVIEW files and the audit.

### Known Gaps

- READ-01 (Phase 54): partly met, accepted by the owner on 2026-12-17. One batched plan for each READ is in place, but a cold read takes 73.8 (random) and 72.9 (text) syscalls per MiB against the target 24-32, and 4.14 copies per MiB for text against 3-4. The rest of the gap is in #657.
- The milestone goal of about 1 ms per MiB of daemon CPU for a cold read is not met: 2.3-3.8 ms/MiB on Linux, 1.4-3.1 ms/MiB on macOS. READ-05 asked only for the measurement.

### Tech debt carried forward

- No v2.7 phase has a VERIFICATION.md or a VALIDATION.md.
- The 8.2b rows are of the code before 55-07. The write-speed effect of the macOS `MapBig` rule is not measured.
- The bound "request plus one chunk" holds only for sequential READs (54-REVIEW WR-02, IN-01).
- `crates/chunk-store/tests/read_slot.rs` asserts on a real-time limit of 5 s; the gate does not see chunk-store.
- Open flakes: #683, #659, #665.
- Release and CI follow-ups: #697, #698, #699, #700.

**What's next:** see "Next Milestone Goals" in PROJECT.md.

---

## v2.6 Correctness, test quality and release publishing (Shipped: 2026-12-15)

**Delivered:** The engine has no known data-loss race, most tests run on a virtual clock, the GC policy is a service of `App`, a remote store keeps small files in packs, and SliceFS has a published release with binaries and packages.

**Phases:** 8 (44 to 51), 93 of 93 plans done.
**Requirements:** 29 of 31 met (CORR-03, VT-06, ARCH-02, OBJ-01 and OBJ-05 by owner override of 2026-12-15). VT-02 and VT-03 are deferred to the next milestone (see Known Gaps).
**Audit:** `.planning/milestones/v2.6-MILESTONE-AUDIT.md` (status gaps_found only for VT-02 and VT-03; integration 18/19, flows 5/5).
**Git range:** `2308f7bd` (v2.5 close) to the close commit; 900 commits (308 merges). `crates/`: 258 files changed (+42,848 / -6,115 lines). About 159,000 lines of Rust in `crates/`.
**Timeline:** 7 days (2026-12-09 to 2026-12-15).
**Release:** `v2.6.0` (2026-12-15, `release.yml` run 49427295233) and patch `v2.6.1` (2026-12-15, run 49493598917). Both are tagged by `release.yml` on `main`. The Homebrew tap check on `main` (run 49512303829) passed on 4 platforms. This close makes no git tag (owner rule: only `release.yml` makes release tags).

**Key accomplishments:**
- Engine correctness (Phase 44): a fork or an adopt never loses a pack to the collector (#325). A read-only mount of an `ro_compat` store writes a hold lease (#356). The worker pool has bounds, and a busy-store retry does not hold a worker (#174). #313 is closed with evidence.
- Virtual time (Phases 45, 46): each wait and time read in `slicefs` and `storage-engine` goes through the injected `Clock`, with a manual test clock. An in-process crash suite runs two `App` hosts on one store with seeded rounds, and runs in `ci.yml` on each PR (#388). The timing tests of #332 are stable.
- GC policy and index (Phase 47): a `Collector` service of `App` with a default and a `NoCollector` (#389). The chunk index RAM does not grow with the object count (#227). A sharding note gives a decision for each item of #230.
- Remote object-store layout (Phases 48, 49): small files go into packs of about 8 MiB; each seed, tag and explicit snapshot has one metadata object with a location table; `seed` adds a new root to a store that exists; a fixed-commit read-only mount reads its metadata with one GET; a `.tar` view gives the same bytes each time (#281). Store format 11.
- Release publishing (Phases 50, 51): `release.yml` builds a macOS universal binary and musl and glibc Linux binaries, with version, `cargo audit` and smoke gates, safety reports, an SBOM, provenance attestations and a draft-then-publish flow. Distribution: a Homebrew formula in this repository, `.deb` and `.rpm` packages and a Docker image (#178).
- Patch `v2.6.1`: `slicefs store create` (#622 step 1), the #621 seed fix and the 0.1.0-store message, and the seed and import transition warnings (#622, #623).

**Closeout type:** override_closeout.
**Known verification overrides:** 4 newly acknowledged, 29 carried forward from prior closes (see STATE.md Deferred Items). The acknowledgement only removes the items from the close audit. It is not an override of VT-02 or VT-03.

### Known Gaps

- VT-02 (Phase 45): `crates/storage-s3/tests/tls.rs` waits about 420 ms of real retry backoff (#632). Deferred to the next milestone. The owner did not accept an override.
- VT-03 (Phase 45): two in-process tests wait a fixed real time (#451: 300 ms, #466: 100 ms). The phase gate also allows a `real-latency` class and fixed lock-order waits. Deferred to the next milestone. The owner did not accept an override.

### Tech debt carried forward

- #170: no automated test for the slow-disk path of CORR-03.
- Open issues from the audit: #421, #422, #460, #463, #513, #516, #547, #555, #557, #566, #569, #573; bugs #607 and #608.
- `tar_view_tests` is not in the `ci.yml` step that runs with `--features s3`.
- All VALIDATION.md files are `draft`; Phase 49 has none. Most SUMMARY files have no `requirements-completed` key.
- Tag ruleset 29175082 is disabled by owner decision until the owner enables it.
- #191 (macOS signing and notarization) is deferred to 2027-11-18.

**What's next:** see "Next Milestone Goals" in PROJECT.md. #156 is the first item.

---

## v2.5 Storage backends (Archived: 2026-12-09)

**Delivered:** SliceFS keeps its data through one storage engine (design C, ADR 0001) with a local directory backend and an optional S3 backend, with one composition root.

**Phases:** 8 (37, 38, 39, 40, 41, 42, 42.1, 43). Phases 41, 42, 42.1 and 43 have 56 plans with a SUMMARY (plan 41-05 was superseded and reverted). Phases 37 and 38 have 13 of 15 plans done (37-09 was done outside its plan; 37-08 and 37-10 were not run). In total, 69 of 72 plans are done. Phase 39 ran outside GSD plans; the `39-*.md` files are its record. Phase 40 has no folder; ADR 0001 is its output.
**Requirements:** 33 of 40 met (30 complete; PROTO-03, PROTO-05 and DEC-03 in another form or with deviations that the owner accepted). Each of the other 7 has a dated owner decision (see Known Gaps).
**Audit:** `.planning/milestones/v2.5-MILESTONE-AUDIT.md` (status tech_debt; integration 13/13, flows 7/7).
**Git range:** `9fb077dd` (v2.4 close, PR #287) to the close commit; 839 commits (160 merges). `crates/`: 308 files changed (+54,894 / -49,732 lines). `labs/storage-lab/`: 240 new files (+59,391 lines). About 122,000 lines of Rust in `crates/`.
**Timeline:** 8 days (2026-12-02 to 2026-12-09).
**Release:** not tagged (the owner decides; tags only through `release.yml` on `main`).

**Key accomplishments:**
- The owner chose design C (ADR 0001, 2026-12-03) after three prototypes in `labs/storage-lab/`. Design C is a batch object engine over blobs, refs with compare-and-swap, and a log. The lab has a fault world, an NVMe 2.0 device mock, a conformance suite (28 properties now) and an S3 emulator lane on VersityGW and RustFS.
- New product crates: `storage` (the traits and the local backend `SharedDir`), `storage-engine` (packs, index, branch heads, writer leases and the collector), `storage-s3` and `storage-cli`.
- SliceFS runs on the engine (Phase 41). Store format 10. Pack data is in engine packs; the Idx, Run, Manifest and Trust files left the store. FORMAT is the create-once tag `sys/format`. The mount lock is the branch writer lease. The write log stays a local journal on each host. Each `MemIo` fault switch is kept or re-targeted (20 kept, 2 punch switches retired). Peak RSS is 327 MiB with 16 MiB chunks; a 10 GB store opens in 1.33 s; the crash runs pass 50 kill rounds and 50 stop rounds. A crashed machine remounts its own branch with no 15-minute wait (#313).
- Reference S3 backend (Phase 42): an optional crate on `aws-sdk-s3` behind the feature `s3`. The default daemon has no S3, tokio or TLS crate. Uploads stream in parts with bounded memory; create and compare-and-swap use conditional writes; GC uses the engine collector protocol. Two machines use one bucket: one writes, the other reads.
- Composition root (Phase 42.1, ADR 0002): one `Config` from flags, env and a TOML file; one `App`; one store-open factory (`StoreOpener::open_store`); no global select state. A public library crate `slicefs`; the CLI is a thin user of it.
- Cleanup (Phase 43): `cas-local`, `BlockStore` and `DedupIndex` are deleted. The inventory gate in CI finds no `std::fs` storage call outside the local backend. `storage-backends.md`, `store-format.md`, `write-log.md` and `chunk-store.md` match the code. Coverage is 95.34% (floor 95.00%).

**Closeout type:** override_closeout.
**Known verification overrides:** 5 newly acknowledged, 24 carried forward from a prior close (see STATE.md Deferred Items).
- Phases 37 to 40 have no VERIFICATION.md (owner decision). The v2.5 audit closes them with the evidence in `.planning/v2.5-reconcile-37-40.md` and the owner decisions of 2026-12-08. The GSD tool reads Phases 37 and 38 as `partial`, 39 as `empty` and 40 as `no_directory`. The archive step used `--force` because Phase 40 has no folder.
- The GSD tool reads Phases 41, 42.1 and 43 as `stale`: later commits changed files that their reports cover. For Phase 43 these files are `scripts/baseline/check-phase37.sh` (deleted by PR #402) and `crates/slicefs-traits/Cargo.toml`. The reports say `passed` and were not run again. The results do not change.

### Known Gaps

- BASE-01 (baseline of the unmodified code): dropped (owner, 2026-12-08). 8 of 11 cells stay as a record.
- BASE-03 (rule frozen before the first prototype measurement): done in part. `PREREG.md` was frozen on 2026-12-07 at `d2eef508`, after the quick speed runs of 2026-12-03. The rest is superseded by ADR 0001.
- PROTO-01 and PROTO-02 (prototypes A and B pass the suite on three backends): superseded in part by ADR 0001. A and B pass on the fault world and on a real directory, and 4 of 18 S3 properties.
- DEC-01 (scores of 3 designs on 3 backends with the frozen rule): superseded by ADR 0001. No score was computed.
- DEC-02 (check the NVMe 2.0 facts again): moved to the NVMe backend milestone (owner, 2026-12-08).
- QUAL-02 (no bench loss against the baseline): dropped (owner, 2026-12-08).

### Tech debt carried forward

- Issues #398 (stale lines outside the four QUAL-05 pages), #388 (in-process crash suite with a virtual clock), #389 (GC policy as an `App` service), #390 (virtual time in tests), #332 (timing tests fail on busy CI runners), #356 (a read-only mount of an `ro_compat` store writes no lease), #325 (fork or adopt can lose packs in a narrow collector race).
- Issue #313: the fix is in and proven (41-VERIFICATION, truth 13). The issue can be closed.
- PR #401 (open): a build cache and a nightly run for the coverage job of `safety.yml` (9 min 35 s of a 10-minute limit).
- S3-02 "on `main`": the first push run of `storage-s3.yml` on `main` comes with the next release merge. Add its run id to `42-VERIFICATION.md`.
- Phase 41 warnings: follow-view holds renew every `renew`, not `renew_every` (no issue yet); the scrub warning "immortal" and the doc comment of `saturated_refcount_count` are false; `41-REVIEW.md` IN-04 and IN-06.
- `PREREG.md` line 9 and line 268 are frozen text and need an amendment with a date from the owner. Line 9 says that no prototype speed was measured; line 268 names the deleted `scripts/baseline/run-all.sh`.
- Records: a truncated profile file of a killed test child can stop a coverage run (Phase 43); gaps in the SUMMARY frontmatter. The full list is in the audit.

**What's next:** not defined yet (`/gsd-new-milestone`). See "Next Milestone Goals" in PROJECT.md.

---

## v2.4 Commits and refs (Shipped: 2026-12-02)

**Phases completed:** 6 phases, 47 plans, 2 tasks

**Key accomplishments:**
- Every changing commit now writes an immutable content-addressed commit object (tree, weak parents, time, node, message) before a versioned RootUpdate v2 record that names it; scan_store reads the head back, and seed, load and rehash keep the parent chain; an unchanged tree keeps the head commit.
- A pure `registry.rs` (UUIDv7 ids, four ref kinds, total bounded codec) whose whole checkpoint rides in every RootUpdate; scan_store decodes it or refuses the store, mount attaches it, and rehash keeps refs on the head.
- RefPut (0x05) and RefDel (0x06) replay in file order after the last checkpoint, a reader that returns SegmentEntry::Bad instead of skipping a record it cannot decode, and the dormant segment compactor, GarbageCollector and background GC thread deleted.
- put_ref and del_ref are synced to disk before they return under all four `--wal` strategies, no-wal now keeps roots and ref records, and the owner ref moves to the new commit inside the same RootUpdate checkpoint as the head, so head and registry read back together at every commit fault point.
- Format 9 headers carry a random 16-byte node ID and the incompat `refs` flag, `seed` makes one default branch (`name=main`) at its first commit, every commit object carries the node of FORMAT, older stores are refused, and `seed` into an existing store is refused (M20).
- `slicefs snapshot ...`, `mount --snapshot` and `mount --auto-snapshot` are deleted with no alias; the CLI, mount, file system and stats code no longer make, mount or report a snapshot.
- CI, the Docker test modes, the by-hand scripts and the user and design docs no longer use or describe any snapshot command; the one remaining CI live-check step (`run.sh verify`) passes.
- One root function, `Registry::gc_roots`, now feeds the online GC, its partitioned fallback, offline gc (normal, full, partitioned), scrub and the GC step of rehash: every ref's commit is a file root, its tree a meta root, and parents are never read.
- Rehash now rewrites the tree and the commit of the head and of every ref target, remaps the refs and the head to the new commits, and runs its full GC with the roots of the new state; scrub is shown to verify tag-only trees and to read a gone parent as pruned.
- The metadata snapshot code, the snapshot record type 0x03 and the store snapshot maps are deleted; the segment loaders now return the Registry; tag tests replace the snapshot GC tests, and a 1000-commit chain shows that GC keeps only the commits that a ref names.
- `slicefs root commit <store> [<ref>] [-m MSG]` on an unmounted store: it replays a crash log onto its owner through `recover_pending_log`, commits it with the message (carried in `PreparedCommit`, with a `CommitOutcome` for the caller), and prints the 66-digit hash. With nothing to do, it opens nothing.
- `slicefs root commit <store> [<ref>] --snapshot [--name N]` on an unmounted store makes a tag at the commit that it prints, through the one offline driver (`run_locked`, so the expiry pass runs first). The expiry pass now returns its notes in `PassReport.notes` and prints nothing; each caller prints them on stderr with the same texts.
- A mount of a writable store now runs one request thread (`slicefs-ctl`) that serves a file spool in `<store>/ctl/`. Its exclusive flock on `ctl/server.lock` is the sign of a live server. `root list` and `pin list` ask the mount through it. Each changing root and pin command decides by the store lock, then the server lock. On a mounted store it stops with an interim text that names the command.
- On a mounted store, `root commit` goes to the mount. The mount commits its own ref with the commit of the commit timer and the unmount (`commit_timer::commit_now`), and replies only after the sync, also under `no-wal`. With no change it writes nothing. It takes the writes of open files. `--snapshot` makes its tag in the same request. The notes of the expiry pass come back in the reply.
- On a mounted store, `root set`, `root unset` and `root clone` go to the mount through one change driver. Each change is one synced record before the reply. `root set` and `root unset` apply their rules to the registry entry at the time of the write (`update_ref`), so a commit cannot make them fail with `OwnerRef`. A temp ref that `root set <temp> kind branch` made a branch while mounted now stays at the unmount, as `TempEnd::Promoted`.
- On a mounted store, `root create` goes to the mount and prints the same output as offline. Its commit of the empty tree uses a `StoreIo` of its own (F14). During a GC it works (Branch A): it reads the GC state before the first put and publishes the ref with `put_ref_fresh` only when the state did not change. If the state changed, it makes the commit again once.
- On a mounted store, `root delete`, `pin add` and `pin rm` now go to the mount and print the same output as offline. The mount refuses its own ref by its ID, also with `--force`. `root delete --gc` deletes in the mount, then asks the GC thread of the mount through `gc.request` and prints `GC: <outcome>`. The interim refusal is gone: every root and pin command runs on a mounted store.
- Every root and pin command returns with its exact outcome while a real GC of the mount is parked in the mark or in the sweep, and no object of a new ref is lost. A live `root commit` and `root create` work under the Linux kernel. The user guide names each wait that remains. The `ctl_spool_tests` flake had a real cause in production code: a lock that a close alone does not free while a child process holds a copy of the handle. Each lock holder now unlocks before the close.
- The ref actor runs every SC2 command, the oracle checks each acknowledged commit against the chain of main in a copy of the crashed store, a tag or pin of the actor mounts read-only after each crash, and the stop mode runs the actor. The first kill run found a product fault in `root log` (fixed in `c394c24`). With the fix, a 20-round kill run passed with 8 live kills that cover every command class, and a 5-round stop run passed.
- A new `docs/design/registry.md` describes commits, refs, the registry, GC roots, locks, temp refs and expiry, the `ctl/` spool, rehash and scrub over refs, the crash tests and the limits. `store-format.md` has the byte layout of the commit object, the registry entry, the checkpoint and the `RootUpdate` payload, plus `roots/<id>.lock` and `ctl/`. Each fact was checked against the code. The check found seven faults in the docs as they were and no code fault.

---

## v2.3 Prolly Metadata & Robustness (Archived: 2026-11-29)

**Phases completed:** 5 of 6 (Phase 27, store migration, deferred by the owner); 34 plans.

**Key accomplishments:**
- Store format 8: the five metadata maps are prolly trees; a one-change commit at 1M inodes does its pre-sync work in at most 1/5 of the flat time (#215).
- Crash tests of a live mount in Docker: 50 rounds of `kill -9` and 50 rounds of container stop pass on GitHub; a 2-hour soak passes with VmHWM 68-88 MiB (cap 512 MiB) (#157).
- `slicefs scrub` names the files and snapshots of each bad object, with `--json`, exit codes 0/1/2 and bounded memory (#159, #210).
- `docs/user/limits.md`: status, crash guarantees, limits, platforms and known issues, each fact checked (#158).
- Audit debt fixed (PRs #222-#224): `slicefs snapshot delete`, `.idx` reads in windows, no per-pack entry list in a writer or a full GC (#207), escaped `--json` errors, `--wal-strategy` check, copy steps for a v2.3.0 store.

**Audit:** `.planning/milestones/v2.3-MILESTONE-AUDIT.md` (status tech_debt).
**Known verification overrides:** 1 newly acknowledged (Phase 28: the CRSH-02 nightly run needs `crash.yml` on `main`), 22 carried forward from a prior close (see STATE.md Deferred Items).
**Release:** `v2.4.0`, not tagged yet (owner decides; tags only through `release.yml` on `main`).

---

## v2.2 Concurrency & Store Evolution (Shipped: 2026-11-26)

**Phases completed:** 9 phases (18, 19, 20, 21, 21.1, 21.2, 22, 23, 24), 69 plans, 79 tasks
**Requirements:** 37/37 satisfied
**Audit:** `.planning/milestones/v2.2-MILESTONE-AUDIT.md` (status tech_debt; the debt is accepted and carried forward). The audit was written before the #19 post and before the flag word `v2.3`, so it says 36/37 and 8/9 phases; Phase 24 and PROLLY-03 were completed after it.
**Release:** `v2.3.0` (the GSD milestone id stays v2.2; `v2.2.0` was already used by the v2.1 release). The store flags `chunk-profile` and `hash-sha256` carry the release word `v2.3`.
**Git range:** 111c960 (first Phase 18 commit) to the close commit; 558 commits; 181 files changed in `crates/` and `vendor/fuser` (+41,449 / -4,685 lines).
**Closeout type:** override_closeout. Known verification overrides: 22 newly acknowledged, 0 carried forward from a prior close (see STATE.md Deferred Items). The first audit listed 26 items; 4 of them were the rows of one table in the Phase 21.2 deferred list, so the real count is 22.
**Verification note:** all 9 phase reports say `passed`. The GSD tool reads Phases 18-23 as `stale`, because later phases changed source files that the earlier reports cover. The reports were not run again.

**What shipped (state at close):**
- Spikes S1-S7 and an in-process stress harness with a data model (#127).
- Fine-grained locks (#21): parking_lot shim with a debug rank checker, one `FileCell` per open inode, 256 namespace stripes, I/O steps with no lock held, log records appended under the locks of their apply. Six lock sites hold at most 1776 us (macOS) and 1967 us (Linux).
- Dirty budget with a background flusher; writers wait for budget before they take a lock; options `--dirty-budget`, `--dirty-limit`, `--dirty-idle`, `--dirty-expire`.
- Worker pool (#22): `--workers N`, drain before `destroy()`, abort on a worker panic. pjdfstest passes with 4 workers. Reads 2.69x at 4 workers; writes do not scale past 2 workers.
- Store header format 7 with compat, ro_compat and incompat flags (#154); an unknown ro_compat flag mounts read-only; `docs/design/store-format.md`.
- Safety gates in the release gate: clippy, Miri, TSan, loom, Kani, deadlock stress, coverage (floor 90.27 %). The two Phase 19 races are fixed.
- Per-store FastCDC profile set at `seed` (#67); the benchmark recommends 8/32/128 KiB for a later default; the default stays 4/8/32 KiB.
- SHA-256 as a second production hash, and `slicefs rehash --to <hash>`: offline, crash-safe, bounded memory, `--dry-run` (#62).
- Prolly-tree prototype (`crates/prolly`) and benchmark on Boost; decision "later", posted on #19.

**Known tech debt:** audit warnings G1 (no end-to-end test with a real mount and N workers around a rehash), G2 (the rehash refcount sorter has no free-space check), G3 (extsort, hash, rehash and the gc-tmp mark have no Miri, loom or TSan target of their own). Open follow-ups: #207 (whole `.idx` decode, Bloom filters), #210 (scrub keeps all content keys in RAM), #165 (refcount removal), #178 (release publishing).

---

## v2.1 Store Index & Measurements (Shipped: 2026-11-20)

**Phases completed:** 5 phases (13-17), 27 plans
**Requirements:** 19/19 satisfied
**Audit:** `.planning/milestones/v2.1-MILESTONE-AUDIT.md` (status passed; all 5 phase verifications passed on a7b29a2)
**Release:** `v2.2.0` (git-flow; `v2.1.0` was already used by the FUSE-T 1.2 release)

**What shipped (state at close):**
- Write log close-out (#20): each acceptance item maps to a passing test or a follow-up issue; crash tests for every window of the generation switch, in all three WAL modes (PerOp, FlushOnFsync, Periodic).
- Bounded-memory random writes (#98, #93): no whole-file buffer; per-file memory has a fixed limit and a shared dirty budget; a commit logs only the changed bytes. Docker bigwrite: VmHWM 106 MiB (1 GiB file), 165 MiB (4 GiB file), max write 124 / 709 ms. macOS FSKit 1 GiB copy: peak RSS 65 MiB.
- Pack-file measurements (#8): seed throughput and store size before and after packs, in `docs/design/chunk-store.md`.
- Chunk index benchmark (#66): `benchmarks/index-bench`, baseline at 1M/10M/100M objects.
- On-disk chunk index (#85): sorted runs with a MANIFEST, Bloom filters, mapped page lookups, background size-tiered merge, GC by durable tombstones. 2.2-3.3 B of RAM per object (was 106-196 B); a 100M store opens in 0.49 s (was 141 s).

**Known tech debt:** see the audit file (commit sync under the gate, timing `eprintln` lines, Phase 16 baseline warm-cache only). Open follow-ups: #22/#127 (multithreaded requests, rebase off the FUSE thread), #141 (idle merge).

---

## v2.0 Streaming Writes & Hardening (Shipped: 2026-11-17)

**Phases completed:** 6 phases (07.1, 8-12), 13 plans, 21 tasks
**Requirements:** 21/21 accounted (9 complete, 12 superseded by later design changes)
**Audit:** `.planning/milestones/v2.0-MILESTONE-AUDIT.md` (status tech_debt, no open gaps)
**Tag:** `milestone-v2.0` (not `v2.0`: release tags `v2.0.0`, `v2.0.1` and `v2.1.0` already exist)

**What shipped (state at close):**
- Streaming writes: sequential writes go straight into content-defined chunks (`content::Stream`); reads during a write are served from the stream. Out-of-order writes fall back to a Buffered mode per handle.
- Correctness: real statfs counts, O(1) snapshot lookup (FIX-02..04). Refcounts were replaced later by reachability GC with online GC at mount.
- Compression: the whole-file compression layer was removed (phase 9); zstd per chunk-store object came back later (PR #53, `--compression`).
- macOS: FUSE-T 1.2+ with FSKit as the only backend (SMB and NFS removed in PR #42). SIGTERM, SIGINT and SIGHUP do a soft unmount, so `destroy()` makes the final commit (PR #59).
- Write log (#20): each request is logged and replayed after a crash, with a clean cut at each commit; fixes in PRs #79, #81, #83 and #94 (shared write handles, replayed mtime, sync of re-logged bytes, utimens at close).

**Known tech debt:** issue #93 (full re-log of large Buffered files at each commit); write_alias not safe with several FUSE threads (not reachable: 1 thread); see the audit file.

---
