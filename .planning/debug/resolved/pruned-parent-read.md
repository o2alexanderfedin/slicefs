---
status: resolved
trigger: "36-04 crash kill run round 2: `slicefs root log main` fails with 'commit 1e3932... is in the store but does not read' for an unnamed parent whose top object is present but a chunk it names is missing"
created: 2026-12-01T00:00:00Z
updated: 2026-12-02
---

## Current Focus

bug_class: Bohrbug
reasoning_checkpoint:
  hypothesis: "root log fails on an unnamed parent because walk_log treats `contains(top node)` as 'the whole commit value is there'; the GC punch policy frees the dead chunk of that value (its record overlaps a whole punched block) and keeps the dead manifest node (no whole free block), so read_commit gets chunk_store::Error::Missing for the chunk and walk_log reports damage"
  confirming_evidence:
    - "kept store pack 4: PACK_PUNCHED bit set (version 0x8002); one 4096-aligned zero block 0x2e22000..0x2e23000; the chunk record of 1e3932 starts 8 bytes before 0x2e23000; its manifest node at 0x2e2309d is whole and indexed; the chunk ID is in no index"
    - "HEAD binary on a copy: `root log main` prints r2-22..r1-23 then exits 1 with 'commit 1e3932... is in the store but does not read ... object not in the store: ObjectId(1e:8ab94dc4b6bf9ff8)'"
    - "MemIo regression test with the real write_commit + real gc_on_open_store (exact mark, punch) + real write_log: packs_punched=1, parent node stays, parent chunk gone, child reads whole, write_log fails with the same error"
  falsification_test: "if the punched layout could not split a value (e.g. the test GC compacted or kept both objects), or the chunk were missing while the GC kept it in the mark, the hypothesis would be wrong; the test asserts the split state explicitly"
  fix_rationale: "a parent is a weak link and the GC is object-level, so 'an object of the parent value is not in the store' is exactly the pruned state; making read_commit report that case apart from damage (Corrupt/Io/UnknownHash/bad bytes) and letting walk_log read it as Pruned for a parent only fixes the classification at its root, while the target stays strict"
  blind_spots: "a live `root log` racing an online GC may see a stale index view (Corrupt/Io on a parent) - a different fault, not widened into pruned; dedup re-put of a dead manifest whose chunk is gone is covered by the chunk being put again (a put of a value always puts its chunk)"
  candidate_causes:
    - "code (read side): walk_log uses contains(top) as wholeness - CONFIRMED"
    - "code (GC): GC frees part of a named commit - ELIMINATED: mark adds every object of every file root; the regression test shows the named child whole next to the punched range"
    - "code (write side): offline replay commit writes a partial object - ELIMINATED: r1-19 time 03:39:12Z is before the kill (made on the live mount); both objects were written adjacent and read in round 1"
    - "data/environment: disk damage - ELIMINATED: the hole is a 4096-aligned punch in a pack with PACK_PUNCHED set; scrub clean"
  and_gate: "yes, two conditions: (1) the GC punch policy may leave a dead value in part (by design) AND (2) walk_log equates the top node with the whole value. Only (2) is wrong; (1) is the GC contract (dead objects may stay)"
next_action: human verification of the report; then archive the session and add the knowledge-base entry (not done by this agent)

## Symptoms

expected: an unnamed parent commit that GC has freed reads as "(pruned)" in `root log` (CMT-03, D14)
actual: `root log main` fails: "commit 1e3932... is in the store but does not read: commit object ... is missing: object not in the store: ObjectId(1e:8ab94dc4b6bf9ff8)"
errors: see above; scrub of the crashed copy clean; repeats offline on a copy of the kept store
reproduction: CRASH_SEED=3604000000000001 CRASH_ROUNDS=20 scripts/docker-linux-test/run.sh crash kill (fails round 2); offline: slicefs root log <copy of store-crashed> main
started: found by 36-04; round 1's last `root commit` ran offline after the kill (write-log replay path)

## Eliminated

- hypothesis: the GC frees part of a named (ref target or head) commit
  evidence: Registry::collect_roots puts every ref target and the head commit into GcRoots.file_roots for all three marks (offline exact via gc_roots, online via gc_roots_with_floor -> OnlineGc / run_partitioned); mark_with and live_objects_partition run for_each_file_object on each file root (top node + every chunk); the regression test shows the named child whole right after the punched range; put_ref refuses a target whose read_commit fails (NotACommit) and verify_closure/check_value checks every object (new test a_raw_hash_ref_to_a_commit_freed_in_part_is_refused)
  timestamp: 2026-12-01T20:40Z

- hypothesis: the offline write-log replay of `root commit` wrote the commit object partly (write side)
  evidence: the freed commit 1e3932 is `r1-19`, time 03:39:12Z, before the kill (~03:39:14.5); it was made on the live mount, not by the replay (that made r1-23 at 03:39:16Z). Its chunk and node were written adjacent in pack 4 and round 1's refs-check read the chain whole
  timestamp: 2026-12-01T20:30Z

- hypothesis: disk damage / lost bytes
  evidence: the missing bytes are exactly one 4096-aligned zero block in a pack whose header has PACK_PUNCHED (0x8000) set; the chunk ID is gone from the index (a GC tombstone), scrub clean
  timestamp: 2026-12-01T20:30Z

## Evidence

- timestamp: 2026-12-01T20:05Z
  checked: crates/metadata/src/commit.rs, store_io.rs, chunk-store/src/file.rs
  found: a commit object is a FileWriter value: one data chunk (the commit bytes, ~119 B) and one level-0 SFM1 manifest node (50 B) whose ID is the commit key. read_commit opens the manifest (FileReader::open) then reads the chunk; every chunk_store error becomes CommitError::Missing.
  implication: "top object present, chunk missing" is two separate store objects with independent fates.

- timestamp: 2026-12-01T20:10Z
  checked: chunk-store/src/lib.rs gc_select / gc_prepare / punch_victims / punch_ranges
  found: GC sweeps per object per pack. A mostly-live pack is punched: only dead records that overlap a whole 4096-byte block of a gap between kept records are victims (tombstoned, then punched). "A dead record that holds no whole block of such a gap stays." Packs touched during GC are not changed at all.
  implication: the GC contract allows a dead value to be freed in part. Not a GC bug: dead objects may stay until a later GC.

- timestamp: 2026-12-01T20:12Z
  checked: metadata/src/gc/mod.rs mark_with, registry.rs collect_roots
  found: each ref target commit and the head commit go to GcRoots.file_roots; the mark runs for_each_file_object on each (manifest node + every chunk). Parents are never followed (CMT-03). gc_roots is strict: a ref commit that does not read refuses the GC.
  implication: a named commit is marked whole; only an unnamed (weak) parent can be freed, and then in part.

- timestamp: 2026-12-01T20:20Z
  checked: copy of store-crashed (python -I byte search, xxd) - pack 0000000000000004.pack
  found: manifest record of 1e3932... at 0x2e2309d (in idx too). The chunk record 1e8ab94d... starts at 0x2e22ff8 (8 bytes of its ID before 0x2e23000), body = "slicefs-commit-v1" commit, tree 1e7653d5..., 1 parent 1e51107a..., message "r1-19". Bytes 0x2e22000..0x2e23000 are exactly one 4096-aligned zero block (a punched hole). The next record after the manifest (0x2e230fd) is a live chunk. The chunk ID is in no .idx and no other pack; the manifest ID is in pack 4 and its .idx (pack 6 has it only inside the bytes of the child commit r1-23 as a parent link).
  implication: DIRECT proof of the mechanism: a GC punched [0x2e22000,0x2e23000); the dead chunk record overlaps it (victim, tombstoned); the dead manifest record lies in the next block, which holds the start of a kept record, so it stays and `contains` is true. The write side wrote both objects whole and adjacent (round 1 refs-check read them).

- timestamp: 2026-12-01T20:30Z
  checked: header of each pack in the kept store-crashed; time field of the freed commit
  found: pack 4 version field 0x8002 (PACK_PUNCHED set); packs 6-9 0x0002. Commit r1-19 (1e3932) time = 1796182752 = 2026-12-02T03:39:12Z
  implication: a GC punched pack 4; the freed commit was made on the live mount before the kill, so the offline replay is not part of the cause. Which GC punched it (round 1 offline gc or a later online GC) was not determined.

- timestamp: 2026-12-01T20:32Z
  checked: HEAD binary (e823e29) `slicefs root log <copy> main` and `--json`
  found: prints r2-22..r1-23, then exit 1 "commit 1e3932... is in the store but does not read: ... object not in the store: ObjectId(1e:8ab94dc4b6bf9ff8)"; JSON ends with "error"
  implication: the fault reproduces offline, deterministically, from the kept store

- timestamp: 2026-12-01T20:22Z
  checked: roots.rs walk_log; rehash.rs, scrub.rs, mount.rs, mount_target.rs readers of read_commit
  found: only walk_log (root log) reads unnamed parents. It asks `contains(top)` and calls any read error after that damage. Rehash/scrub/mount read only named commits.
  implication: the fault is in the read side only.

## Resolution

root_cause: `root log` (walk_log in crates/slicefs-cli/src/roots.rs) decides "pruned" from `contains(top manifest node)` only. A commit object is two store objects (manifest node + chunk), and the GC punch policy frees dead objects one by one (a dead record that holds no whole free block stays). So an unnamed parent can be freed in part - its chunk tombstoned, its manifest left - and walk_log reports that normal pruned state as damage ("is in the store but does not read").
fix: read_commit now tells the two kinds of failure apart - CommitError::Missing only for chunk_store::Error::Missing (an object of the value, top node or chunk, is not in the store), the new CommitError::Unreadable for Corrupt/Io/UnknownHash. walk_log reads Missing on a parent (not the start) as Pruned; the start (a ref target, kept whole by the GC) and every other error stay errors. scrub sends both variants to its verify pass. Docs: roots.md "(pruned)" section, the `root log` help, chunk-store.md GC section (a dead value can be freed in part).
verification:
  target_test: { result: pass, test: "crates/slicefs-cli/src/roots.rs roots::tests::a_parent_that_a_gc_freed_in_part_is_pruned", note: "RED at HEAD with the production error text; GREEN after" }
  mutation_check: { result: pass, reason_if_skipped: "no Stryker for Rust; manual mutants at the fix site", mutant_killed: "M1 Pruned arm disabled -> 2 roots tests fail; M2 `!first` guard dropped -> 2 roots tests fail" }
  no_op_deletion: { result: pass, deletion_justified_by_rca: n/a, note: "the fix adds an error variant and a match arm; nothing removed" }
  adjacent_tests: { result: pass, note: "host cargo test --workspace EXIT=0, 110 test result ok, 0 FAILED; ref_race_tests 18/18 after its new test" }
  revert_reconfirm: { result: pass, note: "test red before the fix, green after; M1 is the revert of the walk_log arm" }
  extra:
    - "commit::tests::read_commit_tells_a_missing_object_from_damage: absent chunk / absent top -> Missing; wrong chunk length / unknown hash tag -> Unreadable"
    - "fixed binary on the kept store copy: `root log main` ends `(pruned) 3932159f4e33`, exit 0; --json pruned=1e3932..., no error"
    - "crash_load refs-check of failed round 2 on copies of the kept stores: `refs-check: pass d=27 s=27 inflight=- refs=13 weak=0`"
guardrail_verdict: accepted
gates: "host cargo test --workspace EXIT=0 (110 ok, 0 FAILED) on the final src tree; cargo test -p metadata --test ref_race_tests 18/18 after its last edit; scripts/safety/clippy.sh CLIPPY result=ok, UNSAFE files=39 tokens=179 result=ok, EXIT=0"
commit: "c394c24 fix(roots): a parent that a GC freed in part reads as pruned"
crash_run: "CRASH_SEED=3604000000000001 CRASH_ROUNDS=20 run.sh crash kill at rev=c394c24 dirty=no (own volumes *-pprf, removed): RESULT crash-kill: PASS rounds=20 time=813s; live rounds=8 of 20 ops=clone=1,clone-tag=1,commit=2,pin-hash=1,pin-rm=2,snapshot=1; every refs-check pass; weak=12/9/6 in rounds 7/18/19; round 2 (the failed round of 36-04) PASS. Log target/pprf-crash-kill.log"
oracle_type: specified (CMT-03/D14: a gone parent reads as pruned; target strict)
files_changed: [crates/metadata/src/commit.rs, crates/metadata/tests/ref_race_tests.rs, crates/slicefs-cli/src/roots.rs, crates/slicefs-cli/src/scrub.rs, crates/slicefs-cli/src/cli.rs, docs/user/roots.md, docs/design/chunk-store.md]

## Resolution (2026-12-02)

Fixed in c394c24 (merged). Since then, every crash kill run passed with root log of every ref: the 36-04 run of 20 rounds, two 10-round runs of the review fixer, and the Phase 36 verifier run of 10 rounds at bb5ca82.
