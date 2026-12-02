---
phase: 36-rehash-crash-tests-and-docs
verified: 2026-12-02T08:56:35Z
status: passed
score: 3/3 must-haves verified
covered_files:
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-01-PLAN.md"
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-01-SUMMARY.md"
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-02-PLAN.md"
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-02-SUMMARY.md"
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-03-PLAN.md"
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-03-SUMMARY.md"
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-04-PLAN.md"
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-04-SUMMARY.md"
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-05-PLAN.md"
  - ".planning/phases/36-rehash-crash-tests-and-docs/36-05-SUMMARY.md"
  - "README.md"
  - "crates/metadata/src/commit.rs"
  - "crates/metadata/src/registry.rs"
  - "crates/metadata/src/segment/mod.rs"
  - "crates/metadata/src/store.rs"
  - "crates/metadata/src/wal/mod.rs"
  - "crates/slicefs-cli/examples/crash_load/main.rs"
  - "crates/slicefs-cli/examples/crash_load/refs.rs"
  - "crates/slicefs-cli/src/ctl.rs"
  - "crates/slicefs-cli/src/filesystem.rs"
  - "crates/slicefs-cli/src/mount_target.rs"
  - "crates/slicefs-cli/src/rehash.rs"
  - "crates/slicefs-cli/src/roots.rs"
  - "crates/slicefs-cli/src/scrub.rs"
  - "crates/slicefs-cli/tests/registry_gc_tests.rs"
  - "crates/slicefs-cli/tests/rehash_tests.rs"
  - "crates/slicefs-cli/tests/scrub_report_tests.rs"
  - "docs/design/chunk-store.md"
  - "docs/design/limits.md"
  - "docs/design/registry.md"
  - "docs/design/store-format.md"
  - "docs/design/write-log.md"
  - "docs/user/limits.md"
  - "docs/user/roots.md"
  - "docs/user/scrub.md"
  - "scripts/docker-linux-test/crash.sh"
covered_digest: "v4:sha256:580e1732bbab86fe5b06dc27b63a91cc630d7c125d47f96bc1bee3694c2fadf6"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 36: Rehash, crash tests and docs - Verification Report

**Phase goal:** Rehash and scrub understand commits and refs, the crash tests prove that no ref or object is lost, and the docs describe the design and the limits (#86).
**Verified:** 2026-12-02T08:56:35Z, at `bb5ca82` (`origin/develop`), branch `verify/phase-36`
**Status:** passed
**Re-verification:** No, this is the first verification

The verifier ran all evidence itself at `bb5ca82` (`dirty=no`). It did not use the run results in the SUMMARYs as evidence:

- Docker `run.sh test`: `EXIT=0`, 111 `test result: ok`, 2436 passed, 0 failed.
- Docker `run.sh crash kill`, 10 rounds: PASS.
- Docker `run.sh crash stop`, 3 rounds: PASS.

The runs used their own volumes (`p36ver-target`, `p36ver-cargo`, `p36ver-crash-work`). All three volumes were removed after the runs. Nothing was mounted on the macOS host.

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | `slicefs rehash` on a store with refs of every kind rewrites every ref target and every live commit (parents first). A pruned parent keeps its old hash and is tolerated. Every ref reads back and mounts after the rehash. `scrub` checks every ref and does not count a pruned parent as damage. | ✓ VERIFIED | See "SC1 detail". Tests: `a_three_level_chain_is_rewritten_parents_first`, `a_chain_after_a_stop_at_each_step_then_rerun`, `a_moved_parent_gives_a_new_child_commit`, `a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it`, `rehash_keeps_every_ref`, `a_tag_only_chunk_names_the_tag_path`, `refs_on_one_tree_are_walked_once`, `a_pruned_parent_gives_no_scrub_finding`. All passed in the Docker workspace run. |
| 2 | The kill -9 rounds include `root create`, `clone`, `delete`, `commit`, `pin add`, `pin rm` and a kill during a live request. After each crash, every ref reads back and scrub finds no missing object. | ✓ VERIFIED | See "SC2 detail". The verifier's kill run had `live=yes` in 5 of 10 rounds. In every round of both runs, `refs-check: pass` and `scrub=clean`. |
| 3 | `docs/design/registry.md` (new), `store-format.md`, `write-log.md` and `docs/user/limits.md` describe commits, refs, the registry, GC roots and the limits, and each fact is checked against the code. | ✓ VERIFIED | See "SC3 detail". Each layout, constant, order and error text that was checked matches the code at `bb5ca82`. |

**Score:** 3/3 truths verified (0 present, behavior-unverified). The score counts the roadmap criteria. The must-have truths of the five plans are folded into the SC details below, and each of them was checked.

### SC1 detail (OPS-01)

The rehash code:

- `crates/slicefs-cli/src/rehash.rs:291` `fn parents_first` is a depth-first walk with an explicit stack. Each frame is a commit and its next parent. A commit is put in `order` only after all of its live parents are done.
- `rehash.rs:381` `for i in parents_first(&old.commits)`. Then `rehash.rs:386`:

  ```
  if tree != c.tree || key.tag() != target.tag() || parents != c.parents {
  ```

  Parents are mapped by `commit_map.get(p).copied().unwrap_or(*p)`. So a parent that is not live keeps its old hash, and the GC frees it.
- `rehash.rs:394`: `registry.remap_targets(|k| commit_map.get(k).copied());`
- `crates/metadata/src/registry.rs:647-656` `remap_targets` maps `target` and `parent` of each ref. A key that is not in the map stays.

Tests that passed in Docker:

- `crates/slicefs-cli/tests/rehash_tests.rs` `a_three_level_chain_is_rewritten_parents_first`:
  - The test asserts the registry order main < v2 < v1, so a loop in registry order would fail.
  - After `rehash --to sha256`, the links hold. Every ref reads the same files. Scrub is clean. A second run reports "no root changed".
  - Each of `v1`, `v2` and `p1` (read-only) and `main` (writable) opens through `slicefs_cli::mount::start(StartArgs { root: Some(..) })` and dumps the same files.
- `a_chain_after_a_stop_at_each_step_then_rerun`: after a stop at each of the 7 `Step`s, a rerun gives the links.
- `a_moved_parent_gives_a_new_child_commit`: the third clause of the condition.
- `a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it`: a parent that is not live stays pruned, and scrub is clean.
- `registry_gc_tests.rs` `rehash_keeps_every_ref`:
  - The fixture has one ref of each kind: branch, tag, pin and **temp**.
  - After the rehash, every live object has tag 0x12. Each ref keeps its kind and props and names a new commit.
  - `assert_intact_offline` reads the files of every ref in `expect`, which includes the temp ref (`registry_gc_tests.rs:150` `(temp, vec![seed_file, ("temp.bin", temp_bytes)])`). Scrub is clean, and `mount::load_store` accepts the store.

Ruling on "mounts" for the temp kind: `--root` refuses a temp ref by design (`mount_target.rs:95-97`: "ref {} is a temporary branch and is not mounted with --root; ..."; registry.md: "`--root` refuses it"). So "every ref mounts" applies to the kinds that can be mounted (branch, tag and pin), and the chain test opens each of them. The temp ref is covered by read-back and the store-level mount in `rehash_keeps_every_ref`.

The scrub code:

- `crates/slicefs-cli/src/scrub.rs:452` `state.gc_roots_lenient(...)` verifies the objects of every ref.
- `scrub.rs:476` adds the distinct tree of each ref as a root for the root-node check and the path pass.
- `scrub.rs:529`: the cap stop sets `truncated`.
- `collect_roots` (`registry.rs:716-733`) reads only `entry.target`, and never reads a parent.

Scrub tests that passed in Docker:

- `scrub_report_tests.rs:260` `a_pruned_parent_gives_no_scrub_finding`
- `:378` `a_tag_only_chunk_names_the_tag_path`
- `:407` `refs_on_one_tree_are_walked_once`
- unit test `scrub.rs:1452` `the_path_pass_stops_at_the_use_cap`

### SC2 detail (OPS-02)

The wiring:

- `crash.sh:277` starts the actor: `setsid $T refs --bin $B --store $W/store ...`.
- `refs.rs:610` `draw` covers these classes: create, clone (branch or tag), delete, commit, snapshot, pin add (`--ref main` or `<hash>`) and pin rm.
- `crash.sh:300` and `:304`: `freeze_actor` runs before `kill -9 $MP` (fix of review WR-02).
- `crash.sh:394` runs `refs-check ... --crashed $W/crashed-check --mount-log $W/mount.log`. The oracle:
  - `refs.rs:480` `check`: acknowledged refs present, removed refs absent, model refs kept, no phantom actor refs.
  - `refs.rs:429` `commit_rule`: needs positive proof through the chain or the `[commit-cut]` links (fix of review WR-01).
  - `run_check` runs `root log` for every listed ref (`refs.rs:910`) and `check_tag` for `t0`.
- `crash.sh:411` mounts one tag or pin read-only (`ro=`).
- `crash.sh:424-427` runs scrub and requires `Status *: clean`.
- `crash.sh:508`: a run of 10 or more kill rounds with no `live=yes` round fails.
- `filesystem.rs:2165` `commit_cut_line` writes `commit=<hash> parent=<hash>`. The unit test `the_commit_cut_line_names_the_commit_and_its_parent` covers it.
- The oracle unit tests (`[[example]] crash_load test = true`) ran in the Docker workspace run, including `refs.rs:1262` `a_rollback_behind_a_pruned_parent_fails`.

The verifier's own runs, both at `rev=bb5ca82d750b6464caf587a55e11e0a5d4afc91d dirty=no`, `format: slicefs-store 9`:

- Kill run, base seed `37d66bbf6811cea3`, `env kernel=7.2.12-orbstack-00394-gbecdd6130068 cpus=32 workers=8(default)`:
  - `RESULT crash-kill: PASS rounds=10 time=441s`
  - `live rounds=5 of 10 ops=clone-tag=1,commit=1,pin-ref=1,pin-rm=1,snapshot=1`
  - Every round line has `scrub=clean`, `ro=ok` and `result=PASS`, and each `refs-check: pass` line is present (d/s from 8/9 to 63/64).
  - Round 5 had an online GC (`gcs=1`). In that round, 10 acknowledged commits passed through the mount-log links past a pruned parent (`refs-check: pass d=63 s=64 inflight=delete refs=17 linked=10`).
  - The commands in flight at a crash included `clone-tag`, `commit`, `snapshot`, `pin-ref`, `delete`, `pin-rm` and `clone`.
- Stop run, base seed `eae11ca11d34f9ba`:
  - `RESULT crash-stop: PASS rounds=3 time=247s`
  - Rounds 1-3: `refs=31/31`, `50/51` (in flight: `create`) and `10/10`. Every round has `ro=ok scrub=clean stats=ok gc=ok result=PASS`.

`root create` was not killed while it ran in this run. The live-kill classes in the design are clone, commit, snapshot, pin add and pin rm (`CLASSES`, `refs.rs:48`). In the runs, a create or delete was only in flight at a time kill or a stop. SC2 asks for "a kill during a live request", and the run has five.

### SC3 detail (OPS-03): doc claims checked against the code

| Doc (exact text) | Code at `bb5ca82` | Match |
|---|---|---|
| store-format.md: "\| 0 \| 18 \| prefix: `slicefs-commit-v1` and a zero byte" ... "\| 81 + 33`n` \| `m` \| message, UTF-8" | `commit.rs:34` `COMMIT_PREFIX: &[u8; 18] = b"slicefs-commit-v1\0"`; `Commit::encode` writes prefix, version, tree, count, parents, time (u64 LE), node (16), msg len (u32 LE), msg | yes |
| store-format.md: "74,032 bytes (`MAX_COMMIT_BYTES`)" | `commit.rs:47` `FIXED + 255 * KEY_BYTES + MAX_MESSAGE` = 81 + 8,415 + 65,536 = 74,032 | yes |
| store-format.md:949 "\| 0 \| 16 \| ref ID (`RefId`, a UUIDv7) \|" through :955 "\| 59 + `p` \| 2 \| property count, `u16`, at most 64 (`MAX_PROPS`) \|"; :962 "An entry with no parent and no property has 61 bytes (`MIN_ENTRY`)." | `RefEntry::encode` `registry.rs:409-428`; `MIN_ENTRY = 16 + 1 + 1 + KEY_BYTES + 8 + 2` (`registry.rs:202`) | yes |
| store-format.md:982 "\| 0 \| 1 \| version, 2 (`CHECKPOINT_VERSION`) \|" through :985 "\| 13 \| \| for each ref, sorted by ID from low to high: entry length (`u32`), then the entry \|" | `encode_checkpoint`; `checkpoint_len` = `1 + 8 + 4 + ...`; `CHECKPOINT_VERSION = 2` (`registry.rs:204`) | yes |
| store-format.md:1009 "\| 1 \| 16 \| owner: the ID of the ref that owns the head; all zero bytes for no ref (`RefId::NIL`) \|" through :1013 "\| 87 \| `r` \| the registry checkpoint \|"; :1015 "The fixed part has 87 bytes (`ROOT_STATE_HEAD`)." | `RootState::encode` (`segment/mod.rs`); `ROOT_STATE_HEAD = 1 + 16 + KEY_BYTES + KEY_BYTES + 4` (`segment/mod.rs:507`) | yes |
| store-format.md: "`RefPut` (type 0x05) ... `RefDel` (type 0x06)"; frame "type (1 byte), payload length (`u32`), sequence number (`u64`), payload, CRC32C" | `RecordType` `RefPut = 0x05`, `RefDel = 0x06`; `frame_record` | yes |
| registry.md: "`MAX_REFS` = 16,384"; "`MAX_CHECKPOINT_BYTES` = 32 MiB" | `registry.rs:212` `16_384`; `:219` `32 << 20`; checks `store.rs:1747-1752` (`TooManyRefs`, `CheckpointTooLarge`) | yes |
| registry.md:384 "\| Name \| 255 bytes, checked by the commands \| `MAX_NAME`, `validate_name` \|"; :388 "\| Commit message \| 64 KiB \| `MAX_MESSAGE` \|"; :390 "\| TTL of `pin add --ttl` \| 3,650 days \| `MAX_TTL_SECS` \|"; and the rows for props (64), key (64 bytes), value (1,024 bytes), parents (255) | `MAX_NAME = 255`, `MAX_PROPS = 64`, `MAX_PROP_KEY = 64`, `MAX_PROP_VALUE = 1024`, `MAX_MESSAGE = 64 * 1024`, assert `<= u8::MAX` in `Commit::encode`, `MAX_TTL_SECS = 3650 * 86_400` | yes |
| registry.md: "Every GC and scrub take their roots from one function, `collect_roots` ... The head commit and its tree are added last. It never reads a parent" | `registry.rs:716-733`: loop `read_commit(io, &entry.target)` then `mounted` last | yes |
| registry.md: GC root table (`gc_roots` offline gc and rehash; `gc_roots_lenient` scrub; `gc_roots_with_floor` online) | `rehash.rs` `registry.gc_roots(...)`; `scrub.rs:452`; `gc_roots_with_floor` `registry.rs` | yes |
| registry.md: "`put_ref`, `put_ref_fresh`, `update_ref` and `del_ref` write the record, sync it, and only then change the registry in RAM ... (`WalStrategy::log_durable`)" | `wal/mod.rs:125-129` `log_durable` = append, write_out, flush_and_sync; trait `WalStrategy` (`wal/mod.rs:103`); `store.rs:1834-1851` `log_registry_change` | yes |
| registry.md: "A live parent gets its new hash. A parent that is not live keeps its old hash" | `rehash.rs:381-394` | yes |
| registry.md: the two `Gone` texts "the mount of <store> ended before it answered request <file>; ..." and "the files of request <file> are gone with no answer: ..." | `ctl.rs:725`, `ctl.rs:734` (same words) | yes |
| registry.md: "`TEMP_TTL_SECS` = 86,400 s"; "Both sides look every 200 ms (`POLL`)" | `mount_target.rs:52`; `ctl.rs:63` | yes |
| registry.md and roots.md: "A parent that a ref names is never `(pruned)`; if it is gone, that is an error" / "commit <66 hex digits> is not in the store, but a ref or the head names it; run slicefs scrub" | `roots.rs:1092` `let kept = first \|\| live(&key);` and the error text at `roots.rs:1097-1098`; `run_log` builds `live` from the registry targets and the head (`roots.rs:1129-1137`) | yes |
| write-log.md "The check rule" 4: "The rule passes only when it shows that H is the target of `main` at the crash or an ancestor of it ... (`[commit-cut] finish_ms=<ms> commit=<hash> parent=<hash>`; `parent=-` when the commit wrote no commit object)" | `refs.rs:429-466` `commit_rule`; `filesystem.rs:2165-2167` | yes |
| write-log.md "The ref actor": "just before `kill -9` of the daemon, the driver sends SIGSTOP to the process group of the actor (`freeze_actor` in `crash.sh`)" | `crash.sh:191-207`, `:300`, `:304` | yes |
| docs/user/limits.md: "The hard caps are 16,384 refs and a 32 MiB registry" and the link "[docs/design/registry.md](../design/registry.md)" | `MAX_REFS`, `MAX_CHECKPOINT_BYTES`; link at limits.md:174 | yes |
| write-log.md links registry.md: "[registry.md](registry.md)" (write-log.md:63); README.md:10 "The design: [docs/design/registry.md](docs/design/registry.md)" | files present | yes |

The docs cite their results. `docs/user/limits.md:90-99` and the write-log.md "Results" table cite runs that the `runs/36-04/` logs back:

- `crash-kill-pass-c394c24.log:182` `live rounds=8 of 20 ops=clone=1,clone-tag=1,commit=2,pin-hash=1,pin-rm=2,snapshot=1` agrees with "8 of 20" and with the class counts.

### Plan must-haves changed by the review fix (graded on the invariant)

| Plan truth | Now | Ruling |
|---|---|---|
| 36-03: "it ends with status 3 when the daemon is gone, and the driver stops what is left of it before the remount" | `freeze_actor` (SIGSTOP of the group) before each kill, then SIGKILL; the actor must end with 137 (`crash.sh:322-323`) | The invariant (no actor command beside the remount) is stronger now. VERIFIED. |
| 36-03: "Half of the kill-mode rounds ... kill on sight of `ctl/*.running`" (10 ms bash poll) | `crash_load watch` per class `want=`, every 200 µs | Stronger. VERIFIED (the verifier's run: 5 live kills). |
| 36-04: plain-commit rule passes at a pruned parent (`weak=`) | positive proof through the chain or the mount-log links (`linked=`) | Stronger (review WR-01). VERIFIED (`linked=10` in round 5). |

### Required Artifacts

| Artifact | Status | Details |
|---|---|---|
| `crates/slicefs-cli/src/rehash.rs` | ✓ VERIFIED | `parents first` in the doc; `parents_first` wired at :381 |
| `crates/slicefs-cli/tests/rehash_tests.rs` | ✓ VERIFIED | `fn a_three_level_chain_is_rewritten_parents_first` present, passes |
| `crates/slicefs-cli/src/scrub.rs` | ✓ VERIFIED | `#[serde(rename = "ref", skip_serializing_if = "Option::is_none")]` (:197) |
| `crates/slicefs-cli/tests/scrub_report_tests.rs` | ✓ VERIFIED | `fn a_tag_only_chunk_names_the_tag_path` (:378) |
| `crates/slicefs-cli/examples/crash_load/refs.rs` | ✓ VERIFIED | `fn check` (:480), `--snapshot`, `commit_rule` |
| `scripts/docker-linux-test/crash.sh` | ✓ VERIFIED | actor, freeze, refs-check, ro mount, run rule; exercised by the verifier's runs |
| `docs/design/registry.md` | ✓ VERIFIED | 10 `##` sections incl. `## GC roots`; names `MAX_REFS` |
| `docs/design/store-format.md` | ✓ VERIFIED | `### Commit object`, `### Registry entry`, `### Registry checkpoint`, `### RootUpdate record`, `### Ref files in the store` |
| `docs/design/write-log.md` | ✓ VERIFIED | `### The ref actor`, rules 1-9, `### Results` |

### Key Link Verification

| From | To | Via | Status |
|---|---|---|---|
| rehash.rs | registry.rs | `registry.remap_targets(...)` with the parents-first `commit_map` (rehash.rs:394) | WIRED |
| scrub.rs | registry.rs | `state.registry.iter().zip(state.registry.short_prefix_lens())` (scrub.rs:476) | WIRED |
| crash_load refs | ctl.rs | actor runs `slicefs root/pin ...`, which goes to the spool of the live mount; `GONE_TEXTS` equal the `ctl.rs:725/734` texts | WIRED (live kills seen) |
| crash.sh | refs.rs | `setsid $T refs` (:277), `$T refs-check` (:394) | WIRED |
| filesystem.rs commit log | refs.rs `parse_links` | `[commit-cut] ... commit= parent=` | WIRED (`linked=10`) |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|---|---|---|---|
| Workspace tests on Linux at bb5ca82 | `run.sh test` | `EXIT=0`, 111 `test result: ok`, 2436 passed, 0 failed | ✓ PASS |
| Kill rounds with the ref actor | `CRASH_ROUNDS=10 run.sh crash kill` | `RESULT crash-kill: PASS rounds=10 time=441s`; `live rounds=5 of 10` | ✓ PASS |
| Stop rounds with the ref actor | `CRASH_ROUNDS=3 run.sh crash stop` | `RESULT crash-stop: PASS rounds=3 time=247s` | ✓ PASS |

### Probe Execution

No probe scripts are declared by the phase (`scripts/*/tests/probe-*.sh`: none). Step 7c: not applicable.

### Requirements Coverage

| Requirement | Source Plan | Status | Evidence |
|---|---|---|---|
| OPS-01 | 36-01, 36-02 | ✓ SATISFIED | SC1 detail |
| OPS-02 | 36-03, 36-04 | ✓ SATISFIED | SC2 detail; the verifier's kill and stop runs |
| OPS-03 | 36-05 | ✓ SATISFIED | SC3 detail |

No orphaned requirements. REQUIREMENTS.md maps only OPS-01..03 to Phase 36. They are still `[ ]` / "Pending" in REQUIREMENTS.md. The orchestrator should mark them complete.

### Anti-Patterns Found

No `TBD`, `FIXME`, `XXX`, `TODO`, `HACK`, `todo!()` or `unimplemented!()` was found in the phase files.

Notes (Info, not gaps):

| File | Line | Note |
|---|---|---|
| `docs/user/limits.md` | 70 | "the test then waits (at most 20 s) for one of these commands": the watch looks only for the five classes of `CLASSES` (`refs.rs:48`), never for `root create` or `root delete`. The text is loose but not false. |
| `docs/user/limits.md` | 90-99 | The results table is from the 2026-12-01 build `c394c24`, before the WR-01/WR-02 checks. The text above the table describes the newer checks. write-log.md "Results" records the later runs; the user doc does not. |
| `docs/user/limits.md` | 98 | "In the `kill` run, each kind of command was stopped while it ran at least once" follows a list of seven commands. The committed log (`crash-kill-pass-c394c24.log:182`) has no `create` or `delete` live kill. The sentence then names five kinds, so it is loose, not false. |
| `docs/user/scrub.md` | 13 | "scrub reads a missing parent as pruned": scrub never reads a parent (`collect_roots` reads only targets). The outcome (no report) is correct. |

Closure (2026-12-02): all four notes are fixed in the same branch. `docs/user/limits.md` now names the five kinds of command that the kill on sight waits for and says it does not wait for `root create` or `root delete`; the results table marks the 2026-12-01 runs as before the review fixes and adds the verifier's runs at `bb5ca82` (kill 10 rounds, 441 s, 5 live; stop 3 rounds, 247 s). `docs/user/scrub.md` now says scrub does not read parent commits.

### Human Verification Required

None. REVIEW-FIX marks WR-01 and WR-03 "requires human verification". Both were checked here by machine: the oracle unit tests, the `walk_log` tests, and the verifier's crash runs at HEAD. The 50-round CI run of `crash.yml` (VALIDATION manual row) comes after merge to `main` and is outside this phase. No plan has a `<human-check>` block.

### Gaps Summary

None. All three success criteria hold at `bb5ca82`. The test suite and crash runs made by the verifier back them, and they do not depend on the SUMMARY narration.

---

_Verified: 2026-12-02T08:56:35Z_
_Verifier: Claude (gsd-verifier)_

### Re-attestation (2026-12-02, milestone audit)

Later phases and the v2.4 audit text fixes changed files that this report covers. The v2.4 milestone audit (`.planning/v2.4-MILESTONE-AUDIT.md`) and its cross-phase integration check examined the code at `4ca4b27` and later: 32 of 32 requirements met, 12 of 12 flows pass. The digest below is refreshed for that code.
