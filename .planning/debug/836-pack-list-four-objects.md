---
status: diagnosed
trigger: "pack_list test a_commit_with_one_new_pack_writes_at_most_three_list_objects wrote 4 list objects (Linux CI PR #835, seen once); did Phase 68 cause it?"
created: 2026-12-24T00:00:00Z
updated: 2026-12-24T21:00:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: diagnosed
---

## Current Focus

hypothesis: CONFIRMED (two contributing causes, AND-gate). (1) code: ListBuilder::merge rewrites a page whose packs do not change when the only add of its key range [first, next.first) sorts after its last (cut) key - the reuse check at pack_list.rs:408 compares with a merged sequence that holds that add. (2) test: the "<= 3" bound ignores pages that end at max_entries, where one add moves the end. Both depend on the random new pack key (Store::ids writer id in the pack tail).
reasoning_checkpoint:
  hypothesis: "4 objects = (gap add after cut page P before forced page Q: P same packs new name + Q shifted + R + index) or (cut key inside forced page: 3 new pages + index)"
  confirming_evidence: ["17/20000 seeded merges, same indices on mac/linux x HEAD/fb684d9b", "real Writer path under load 2/1200, both gap-before-forced-84", "control without forced pages: 0 > 3", "deterministic constructed-key test reproduces 4 on both trees"]
  falsification_test: "with the merge change, gap-case indices must leave the >3 set and control 3s must fall to ~1/64; identity written == fresh pages + 1 must hold 300/300 at max 80"
  fix_rationale: "merge names again a closed page whose adds all sort after its last pack (doc pack_list.rs:37-39, :351); tests assert the exact sharing identity instead of a count that depends on the random key, plus exact deterministic cases"
  blind_spots: "CI run's layout and key were not recorded; 4th object there is inferred"
  candidate_causes: ["code: merge range rule rewrites unchanged page", "data/test: max_entries ends in SMALL cfg + random key", "environment: Phase 68 thread/timing (eliminated)"]
  and_gate: "yes for the gap class (needs the merge rewrite AND a forced next page); the cut-key-in-forced-page class needs only the forced page"
next_action: none - diagnosis returned; patch proposed at scratchpad/proposed-fix-836.patch (applied, not committed, in wt-flake)
known_pattern_candidate: "764-put-counts - count of pack-list objects of a commit depends on random pack keys (writer id in pack tail)"

## Symptoms

expected: second commit (one new pack on a 20,001-pack list) writes at most 3 list objects
actual: wrote 4 list objects (pack_list.rs:501), once in Linux CI of PR #835
errors: "the commit wrote 4 list objects"
reproduction: unknown rate; 5 local macOS runs passed
started: seen once, 2026-12-25 CI run 51716222737

## Eliminated

- hypothesis: Phase 68 (progress count / Unwound counted flag / upload thread timing) makes a commit write an extra list object
  evidence: pack_list.rs and tests/pack_list.rs unchanged by Phase 68; only the test thread's commit writes counted snap objects (write_delta off with no manifest); seeded merges identical on HEAD and fb684d9b on macOS and Linux (17/20,000, same indices); real commit == merge-only model in every run (1,200 under CPU load, 4 x 300 amplified); written 4 seen through the real test body on fb684d9b (1 of 200)
  timestamp: 2026-12-24
- hypothesis: 4 objects need two forced pages in a row
  evidence: base salt 7 has 0 forced pages followed by a forced/full page, yet 17/20,000 seeded merges wrote 4; one forced page is enough
  timestamp: 2026-12-24

## Evidence

- timestamp: 2026-12-24
  checked: pack.rs key_of, writer.rs write_pack (line ~3223), writer.rs:695 WriterId(store.random())
  found: pack key = BLAKE3 of the pack bytes; the bytes carry the origin (random writer id). The 20,000 synthetic names are fixed (unkeyed BLAKE3 of counter+salt 7).
  implication: per run, only the root pack key R1 and the new pack key N are random; the place of N in the list is random.
- timestamp: 2026-12-24
  checked: pack_list.rs push (line 242) and merge (lines 358-436)
  found: a page ends at a cut key OR at max_entries (256). merge reuses a base page only when the builder's open page is empty at the base page start. A forced (max_entries) boundary is not content-defined, so an insert shifts it.
  implication: an insert into a forced page leaves one entry open, so the next base page is rewritten too; if that page also ends by max_entries the shift goes on.
- timestamp: 2026-12-24
  checked: gh issue list --search pack_list
  found: #836 open (this failure). Prior debug session .planning/debug/764-put-counts.md had the same class: list-object counts depend on random pack keys.
  implication: known pattern candidate.

- timestamp: 2026-12-24
  checked: probe_merge_rate (ListBuilder::merge only, no Writer, no threads), fixed seeds, base = names(20000, 7) + seeded R1, macOS HEAD, first 3000 iterations
  found: base has 292 pages, forced (max_entries) pages 65, 84, 220, 232, 279. written=4 at iterations 2048, 2825, 3256, 3483, 3732, ... Two classes, every case at a forced page. (i) N non-cut in the gap after cut-ended page P whose next page is forced: P rewritten with the SAME entries under a new name (merge range of P is [P.first, Q.first)), Q shifted, R rewritten, + index. (ii) N is a cut key inside a forced page: split, tail + next page > 256 -> forced cut, third page, + index.
  implication: 4 objects without any thread, clock or upload code. Earlier H1 wording ("needs two forced pages in a row") was wrong: one forced page is enough.
- timestamp: 2026-12-24
  checked: probe_real_loop (the real test body through Writer::commit), macOS HEAD, PROBE_MAX=80 to make forced pages common
  found: written 4 and 5 in many runs; every one has the change inside or just before a FORCED page
  implication: the real commit path shows the same mechanism.
- timestamp: 2026-12-24
  checked: callers of snap_write; write_delta (writer.rs:1559) gated by delta_on (only with a store-index manifest, none here); Phase 68 diff of writer.rs/store.rs
  found: only pack_list merges by the test thread's commit write counted objects here; Phase 68 adds an AtomicU64 fetch_add and a Cell<bool> at upload end; pack_list.rs and tests/pack_list.rs unchanged since 2026-12-12 (Phase 49)
  implication: Phase 68 cannot change which list objects a commit writes.

- timestamp: 2026-12-24
  checked: macOS HEAD, probe_merge_rate 20,000 seeded iterations
  found: default SMALL {2: 18206, 3: 1777, 4: 17} -> 0.085 % > 3 at [2048, 2825, 3256, 3483, 3732, 4439, 4900, 5870, 5926, 6059, 6977, 8595, 10009, 13716, 16725, 17362, 18835]; CONTROL max_entries 65536 (no forced page) {2: 19409, 3: 591}, 0 > 3
  implication: no forced page -> no 4; the forced page is necessary. No second mechanism.
- timestamp: 2026-12-24
  checked: macOS HEAD probe_real_loop, PROBE_MAX=80, 300 runs through Writer::commit
  found: {2: 127, 3: 124, 4: 40, 5: 7, 6: 2}; real count != merge-only model in 0 of 300
  implication: the real commit writes exactly the merge's objects; nothing else (threads, deltas, uploads) adds a list object.
- timestamp: 2026-12-24
  checked: deterministic constructed-key test zz_fix.rs a_forced_page_end_moves_with_one_new_pack (max_entries 4), macOS HEAD and fb684d9b
  found: written 2 (plain key, cut page), 3 (cut key, cut page), 4 (plain key in gap before forced page; first page rewritten with same packs), 4 (cut key in forced page, overflow) - on both trees
  implication: deterministic reproduction of "one new pack writes 4 list objects", no randomness, pre-68 too.

- timestamp: 2026-12-24
  checked: same seeded probes on fb684d9b (macOS) and in Docker Linux on HEAD and fb684d9b; real test x50 in Docker on both trees; 8 x 150 real-body runs with default SMALL on macOS beside 16 CPU burners
  found: merge histogram identical on all four (tree x platform): {2: 18206, 3: 1777, 4: 17}, same 17 indices. Amplified real loop: Linux HEAD {2:122,3:132,4:38,5:6,6:2}, Linux pre {2:140,3:117,4:34,5:7,6:2}, mac pre {2:142,3:106,4:36,5:13,6:3}, mismatch 0 everywhere. Real test x50: 50/50 pass on Linux HEAD and pre (expected at ~0.1 %). Under load, default cfg: 2 of 1,200 real runs wrote 4 (runs 21, 42): both N in the gap after cut page 83 before FORCED page 84; page 83 rewritten with the same packs, 84 shifted, 85 rewritten, + index. real == model in 1,200/1,200.
  implication: reproduced with the exact test config through Writer::commit; same on both trees; Phase 68 not involved.

- timestamp: 2026-12-24
  checked: merge change in worktree (reuse a closed page whose adds all sort after its last pack), seeded probes macOS
  found: default SMALL {2: 18520, 3: 1475, 4: 5}, >3 at [2048, 3256, 3483, 4900, 10009] only (all 12 gap-case indices left; the cut-key-inside-forced-page cases stay); control {2: 19734, 3: 266} (was 591; the gap rewrites are gone); amplified real loop: identity broken 0/300 fixed vs 4/300 unfixed (fb684d9b), real==model 300/300 both
  implication: the identical rewrite is a merge defect against its own doc (pack_list.rs:37-39, :351) and the fix removes it with no other change in counts.
- timestamp: 2026-12-24
  checked: proposed tests/pack_list.rs (identity written == fresh pages + 1 at :501/:536/:670 sites; deterministic a_page_that_ends_at_max_entries_moves_its_end)
  found: fixed tree 12/12 pass; unfixed fb684d9b: deterministic test red (4 != 3); identity test 200 loops: unfixed 2 fail (written 3 and written 4), fixed 0 fail
  implication: the original "4" also came up through the real test body on fb684d9b (1 of 200).
- timestamp: 2026-12-24
  checked: line 536 layout (names salt 8): big[10000] in page 176 (18 packs, cut), forced pages 13,44,134,206,247,279 not adjacent; removal over 2000 seeded root packs: {2: 2000}. Line 670 model (5,002 random keys + 1): {2: 904, 3: 94, 4: 2} in 1000 (0.2 %)
  implication: 536 not exposed; 670 exposed at about the same rate as 501.

## Resolution

root_cause: "Two causes; both need the random key of the new pack (BLAKE3 of the pack bytes, whose tail holds the writer id from Store::ids). (1) code: ListBuilder::merge (pack_list.rs:376-424) gives a page the key range [first, next.first); an add that sorts after the page's closing cut key makes the page 'changed', and the reuse check at :408 compares with the merged sequence that holds the add, so the page is written again with the same packs under a new name. (2) test: pack_list.rs:501 (and :670) assert <= 3, which ignores pages that end at max_entries (256 in SMALL; about 1.8 % of pages, 5 of 292 here): one add moves such an end and the merge writes up to the next common page start. Gap before a forced page = (1)+(2) -> 4; a cut key inside a forced page = (2) alone -> 4. About 0.085 % of runs. Phase 68 not involved."
fix: "proposed (not committed), patch at scratchpad/proposed-fix-836.patch: merge names a closed page again when all adds of its range sort after its last pack; tests assert written == pages whose packs are not a page of the old list + 1 (index), and a deterministic constructed-key test pins exact counts 2/3/3/4"
verification: "fixed (HEAD and fb684d9b + patch): pack_list 12/12; storage-engine 524 passed on macOS HEAD; identity loop 200/200; seeded merges: only the 5 cut-key-in-forced-page cases stay; 5 mutants of the new arm killed by the deterministic test. unfixed: deterministic test red (4 != 3), identity loop 2/200 red"
files_changed: [crates/storage-engine/src/pack_list.rs, crates/storage-engine/tests/pack_list.rs]
