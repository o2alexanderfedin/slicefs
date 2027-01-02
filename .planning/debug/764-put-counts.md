---
status: awaiting_human_verify
trigger: "#764: two tests see a count of backend puts that changes from run to run (branch_open_gets root_create_and_branch_open_are_flat_after_gc puts 5 vs 3; store_index_writer first_commit_after_a_lazy_open_is_bounded_by_the_node puts 9 > 8)"
created: 2026-12-22T00:00:00Z
updated: 2026-12-22T00:00:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: awaiting_human_verify
---

## Current Focus

hypothesis: CONFIRMED (see reasoning_checkpoint)
next_action: human verify (CI of a PR with f8ec35f8); then archive to resolved/ and add the knowledge-base entry

reasoning_checkpoint:
  hypothesis: "The counted call itself writes the pack-list objects of its commit (D-10): one page per run of keys up to a cut key, plus an index when there is more than one page. A cut is a pack key whose last 4 bytes are 0 under mask 4095, and a pack key is the hash of the pack, whose tail holds the random writer id. So the page count, and the puts, change from run to run. Test 1 (root create, 2-pack list of a new branch: its new pack and one old pack) got 2 pages + index = +2 puts at about 1/4096 per root create (about 1/2048 per test run); test 2 (first commit after the snapshot commit of the tag rewrites every page of a 6,001-pack list) has 1 + Poisson(1.47) pages, puts > 8 at about 1.5 %."
  confirming_evidence:
    - "trace: every counted put is on the test thread; the variable puts are snap_write role 2 (page) and role 1 (index)"
    - "200 runs of test 2: puts histogram matches 2 + P + (P>1) with P-1 ~ Poisson(packs/4096) at both sizes; never 4; 3/200 fail"
    - "test 1 with cut_one_in = 2: puts 3 or 5 at each size, the CI signature (5 vs 3) in 2 of 4 runs; extra puts role 2 + role 1"
    - "traced runs under load (16 parallel + 16 busy loops): 1,728 (test 2) + 252 + 96 (test 1) = 2,076 counted puts, 0 from another thread"
  falsification_test: "a counted put from a thread other than the test thread, or a run where puts != 2 + objects of the new commit's pack list"
  fix_rationale: "the extra puts are a legitimate part of the call (the commit must write its list); their number is a function of the random keys, so the test must compute it from the list (commit_objects) and assert the identity, not a fixed bound or equality across stores"
  blind_spots: "the root create CI failure was not reproduced at the default cut (rate about 1 in 1,000 runs); reproduced only with cut_one_in = 2"
  candidate_causes:
    - "code/test: assertion assumes a fixed page count of a content-defined list (confirmed)"
    - "environment: another thread's put in the global armed window (eliminated by trace under load)"
    - "data: random writer id in pack keys moves the cut points (part of the confirmed cause)"
  and_gate: "yes: random pack keys (data) AND a test assertion that treats the page count as fixed (code); either alone gives no flake"

## Symptoms

expected: puts of one counted call are a fixed number (test 1: equal at 100 and 5,000 packs; test 2: <= 8)
actual: test 1 macOS CI run 51122575128: root create puts 5 (100 files) vs 3 (5,000 files); test 2 Linux CI run 51249168638 attempt 1: puts 9 at others=5000 (3 at others=100)
errors: assertion left==right failed (puts 5 vs 3); assertion failed c.puts <= 8 (puts: 9)
reproduction: rare; repeated runs of the two tests
started: seen 2026-12-22 and 2026-12-23 in CI

## Eliminated

- hypothesis: H2, puts of another thread (background upload, flusher, lease renew, collector) fall into the armed window of the global CountingStore
  evidence: temporary trace with thread name: 0 of 1,728 counted puts in 200 loaded runs of test 2 came from another thread; all puts of test 1 root create on the test thread
  timestamp: 2026-12-22

## Evidence

- timestamp: 2026-12-22
  checked: crates/storage-engine/src/conformance/counting.rs
  found: CountingStore has one global AtomicBool `armed` and global counters; `count` arms, runs f, disarms. Any thread's put while armed is counted.
  implication: background work of other threads can be counted (H2 possible)

- timestamp: 2026-12-22
  checked: CI log job 158304040625 (run 51249168638 attempt 1)
  found: others=100: puts 3, snap_gets 12; others=5000: puts 9, snap_gets 41, value_swaps 2 in both
  implication: 6 extra puts at 5000; test comment says pack-list pages: 1 at 1,101 packs, 4 at 6,001

- timestamp: 2026-12-22
  checked: test 2 run 200 times locally (macOS, no load), puts histogram
  found: others=100: 3 x152, 5 x40, 6 x7, 7 x1; others=5000: 3 x50, 5 x58, 6 x50, 7 x32, 8 x7, 9 x2, 10 x1 (3 failures of 200). Never 4. Matches Poisson(1101/4096) and Poisson(6001/4096) of cut keys: puts = node pack + delta + P pages + (P>1 ? index : 0)
  implication: reproduced locally with no load; the spread is the page count of a pack list

- timestamp: 2026-12-22
  checked: temporary trace in CountingStore (thread, kind, snapshot role, backtrace) for both tests
  found: every counted put is on the test thread. Test 2: write_shared (node pack), N x snap_write role 2 (pack-list page), role 1 (list index, when N>1), role 3 (store-index delta, write_delta_from). Test 1 root create: write_shared (pack of the empty tree), role 2 page, role 3 delta.
  implication: no background thread (upload, flusher, lease, collector) puts in the window; H2 has no support

- timestamp: 2026-12-22
  checked: test 1 with Tuning.pack_list.cut_one_in = 2 (amplify the cut), 4 runs
  found: root create puts 3 or 5 at each size, the extra 2 are role 2 page + role 1 index; 2 of 4 runs fail with the CI signature (puts 5 vs 3 at line 255)
  implication: the CI failure of test 1 is a pack-list page cut in the 2-3 pack list of the new branch (probability ~1/4096 per key at the default cut)

- timestamp: 2026-12-22
  checked: pack.rs key_of, pack tail, writer.rs WriterId(store.random())
  found: a pack key is the hash of all pack bytes; the tail holds the origin (random writer id, number). PackListCfg::cut takes the last 4 bytes of the key (1 in 4096)
  implication: the cut points, so the number of page objects, change from run to run by design (D-10)

- timestamp: 2026-12-22
  checked: correction: the first "loaded" run of test 1 (32 runs) used a binary still built with cut_one_in = 2 (not rebuilt after the revert)
  found: in it 30 of 64 root creates had puts 5 (2 pages of 334 B + index), 16 of 32 runs failed with the CI signature, 0 of 252 counted puts from another thread
  implication: valid only as a second amplification run (and as a thread check), not as a default-cut rate

- timestamp: 2026-12-22
  checked: test 1 at the default cut under load (16 parallel + 16 busy loops, 16 runs), with the keys of the root-create list printed
  found: 32 of 32 root creates puts 3; the list always has 2 packs (the new pack of ~564 B and one old pack: 1,138 B at 100 files, 131,071 B at 5,000 files, the tree nodes of the seed); 0 of 96 counted puts from another thread
  implication: only the first of the 2 keys can cut: about 1/4096 per root create, about 1/2048 per test run

- timestamp: 2026-12-22
  checked: first default-cut load run of the fixed test 1 (filter `root_create`: 3 tests in each of 16 processes, plus 16 busy loops)
  found: 16 of 16 exit=124: the harness limit of 280 s (timeout in run_one.sh) killed them; no assertion failed (no panic in any log); both sizes had printed list_objects=1
  implication: an overload of the harness, not a test failure; the rerun with the flat test only passed 16 of 16

- timestamp: 2026-12-22
  checked: fixed test 2, 200 runs under load
  found: 200 of 200 pass; two runs had puts 9 and 11 at others=5000 (the old `puts <= 8` fails these) and passed
  implication: the fix holds on the cases that failed before, not only by chance of 200 green runs

## Resolution

root_cause: "the number of pack-list objects (D-10) that a commit writes depends on the random pack keys (writer id in the pack tail), and both tests assert a fixed count (test 1: equal puts at two stores; test 2: puts <= 8)"
fix: "both tests assert the exact identity puts == 1 pack + 1 store-index delta + the objects of the pack list of the new commit (pack_list::commit_objects, read after the count window); test 1 compares puts minus the list objects across sizes and the list packs across sizes; two deterministic variants with cut_one_in = 1 (multi-page lists on every run)"
verification:
  target_test: { result: pass, note: "test 2: 200/200 under load, incl. puts 9 and 11; test 1 at cut_one_in = 2 under load: 32/32, 15 of them fail the old equality; test 1 at the default cut under load: 16/16; the multi-page case of test 1 at the default cut (about 1 run in 2,000) was not reproduced" }
  mutation_check: { result: pass, note: "Stryker does not apply (Rust, no cargo-mutants installed); manual mutant at the fix site (2 + list -> 2 + 1) in first_commit_puts_are_the_node_the_delta_and_the_list fails deterministically", mutant_killed: true }
  no_op_deletion: { result: pass, deletion_justified_by_rca: true, note: "the bound puts <= 8 and the cross-size equality of puts are replaced by a stricter exact identity; nothing is removed from product code" }
  adjacent_tests: { result: pass, suites_run: [crates/slicefs/tests/branch_open_gets.rs (4), crates/storage-engine/tests/store_index_writer.rs (18), clippy -D warnings on storage-engine and slicefs tests] }
  revert_and_reconfirm: { result: pass, bug_returned_on_revert: true, fixed_on_reapply: true, note: "old assertions: test 2 3/200 and 2/200 fail; test 1 at cut_one_in = 2: 2/4 and 16/32 fail; old bound on the new cut_one_in = 1 variant: fails (puts 25 > 8); new code: 0 fail in all of these" }
  guardrail_verdict: accepted
commit: f8ec35f8 (fix), plus a wording commit
oracle_type: specified (exact put identity derived from the D-10 list format)
files_changed: [crates/slicefs/tests/branch_open_gets.rs, crates/storage-engine/tests/store_index_writer.rs]
