---
status: awaiting_human_verify
trigger: "Storage S3 run 51138330057 (main aeee021e): two-machine gc-cut step fails on rustfs and versitygw; gc --grace 0 of the other --local-dir and scrub still run after 60 s / 120 s and are killed (137)"
created: 2026-12-22T19:30:00Z
updated: 2026-12-22T21:45:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: awaiting_human_verify
---

## Current Focus

reasoning_checkpoint:
  hypothesis: "The gc-cut step of two-machine.sh (f103dae2, PR #750) runs gc-cut.sh on the run store, which in CI holds the Boost tree; one `slicefs gc` there does O(store) sequential S3 requests (mark of every node, copy of every object of condemned small packs, second mark) and takes >20 min, far above GC_BOUND=60 s, which was measured only on a 200-file debug-build store (TREE=small). Each later gc call and the scrub fail alone for the same reason (their own O(store) work); a gc of the same --local-dir takes over the gc state of the killed one at once."
  confirming_evidence:
    - "local TREE=boost rustfs run with bound 1200 s: gc-other-c round 1 'freed 33 packs ... copied 19040327 bytes' after ~12 min, round 2 still running at 1203 s; CPU, rchar, syscr rising the whole time"
    - "folder-store gc-cut passes in CI on d4bcfd75 (gc-other-c 2 s): the 2.8.0 code ends the lease and lets the no-proof gc finish"
    - "61-12-SUMMARY: 'The Boost tree form ... was not run here: its gc-cut times are not measured'; Storage S3 runs only on push to main, so the first CI run of the step was the v2.8.0 push"
  falsification_test: "With gc-cut on a small separate s3:// store, TREE=boost two-machine.sh on rustfs and versitygw must PASS gc-cut with every gc call under 60 s; a failure there would refute"
  fix_rationale: "The step's bounds are valid for a small store; giving gc-cut its own small store removes the tree-size dependence from gc and scrub without raising any bound or adding a retry"
  blind_spots: "Split of the 20 min between mark and copy not measured (no ptrace); versitygw gc times on the new store not yet measured; scrub time on the Boost store only seen in CI (>120 s on rustfs)"
  candidate_causes:
    - "code: change after 61-12 (#755 #759 #762 version bump) makes the no-proof gc wait expire -> eliminated"
    - "data/environment: store size (Boost tree, release build, S3 latency per request) vs bounds measured on a small store -> confirmed"
    - "config (test): GC_STORE=$STORE in guest_gc_cut points the bounded step at the big store -> the place of the fix"
  and_gate: "yes: the failure needs both the big store (data) and fixed bounds measured on a small store (test config); either one alone does not fail. No cascade needed: gc-other-1 (same --local-dir as the killed gc-other-c) took over at once and worked (samples of pid 27582); only a gc of another --local-dir (gc-free-*) waits expire for a killed owner, per acquire()/owner_dead() in collect.rs, not measured"
bug_class: Bohrbug (both servers, same steps)
hypothesis: H1 (scale/data): the first engine round on the Boost-tree S3 store (gc-other-c) does real work that grows with the tree (step 4 mark reads every node of the m1 head with one sequential S3 range GET each, plus the first index build) and needs more than GC_BOUND=60 s; the kill then leaves the gc state to a dead owner and every later gc waits/repeats. H2 (code): after gc-own-c ends the gc-c lease, gc-other-c sleeps on a lease/gc-state wait (expire 15 min) because of a change after 61-12 (#755/#759/#762).
test: TREE=boost two-machine.sh rustfs from the worktree with GC_BOUND=1200, scrub bound 1200 (uncommitted edit), monitor samples /proc of gc/scrub (utime, rchar, syscr) every 3 s and copies /tmp/gc-cut/*.log
expecting: rising CPU/rchar/syscr in gc-other-c -> H1; flat counters with 2 s wakeups -> H2
next_action: read /private/tmp/claude-501/s/779093798806/scratchpad/mon/samples.txt and logs/ when gc-cut runs (driver pid 77959)

## Symptoms

expected: gc-cut.sh RESULT PASS in two-machine.sh (TREE=boost) on rustfs and versitygw
actual: gc-other-c (background gc, --local-dir /local-gc) still runs 60 s after gc-own-c ended the gc-c lease; killed. Then gc-other-1..3 and gc-free-1..5 each killed at 60 s after printing only "expiry: no ended ref"; scrub killed at 120 s on rustfs (ok on versitygw)
errors: "gc-other-c-exit (still running 60 s later): FAIL", "gc-other-process: FAIL", "scrub-after-gc-cut: FAIL" (rustfs), "gc-frees-dropped-pack: FAIL"
reproduction: TREE=boost scripts/docker-linux-test/two-machine.sh rustfs|versitygw
started: first CI run of gc-cut (Phase 61, PR #750); 61-12 measured only TREE=small

## Eliminated

- hypothesis: H2, after gc-own-c ends the gc-c lease the no-proof gc sleeps on a lease or gc-state wait (expire 15 min) because of a change after 61-12 (#755 #759 #762, version 2.8.0)
  evidence: folder gc-cut passes in CI on d4bcfd75 (gc-other-c 2 s); in the Boost repro gc-other-c has rising CPU, rchar, syscr for 10+ min (work, not sleep)
  timestamp: 2026-12-22T19:40:00Z

## Evidence

- timestamp: 2026-12-22T19:30:00Z
  checked: gh run view 51138330057 --log-failed; artifacts (only the result line)
  found: gc-own-c prints "gc: another collector runs; this round is skipped" and ends the gc-c lease (writer null). gc-other-c still running at 60 s; it printed only "expiry: no ended ref". All later gc calls print only the expiry line and are killed at 60 s.
  implication: first failure is gc-other-c not ending. (Corrected later: gc-other-1..3 did not wait for the killed gc-other-c, see the 21:50 entry.)

- timestamp: 2026-12-22T19:30:00Z
  checked: gh run list --workflow storage-s3.yml; 61-12-SUMMARY.md
  found: last success 50144983863 on 276afb35 (2026-12-17), before Phase 61. gc-cut never ran in CI before this run. 61-12 ran two-machine only with TREE=small (gc-other-c 5 s; gc-other-1..3 25-31 s); "The Boost tree form ... was not run here: its gc-cut times are not measured."
  implication: never passed with TREE=boost; candidate cause is tree-size dependent work in the gc round or in the test

- timestamp: 2026-12-22T19:45:00Z
  checked: CI run 51133152961 (develop d4bcfd75 = version 2.8.0), Linux job, folder-store gc-cut.sh in run.sh all
  found: RESULT gc-cut: PASS; gc-own-c 2 s, gc-other-c 2 s, gc-other-1..3 4 s each, scrub ok, wall 19 s
  implication: the gc path of the 2.8.0 code (with #755 #759 #762) ends the gc-c lease and lets the no-proof gc finish at once on a small store; argues against H2

- timestamp: 2026-12-22T19:45:00Z
  checked: two-machine.sh main(); crates/storage-engine/src/collect.rs mark()/follow()/Nodes::get/read_stored; storage-s3 shared.rs read
  found: TREE=boost builds --release, TREE=small debug; the gc round walks every live branch head (m1 = 77655-file Boost tree; branch commits have no snapshot object, only tags do: writer.rs publish_with_snapshot) and reads each node with store.packs.read -> one S3 range GET, one at a time (follow() loops todo serially); a round that condemns walks twice (step 4 and step 8)
  implication: a gc round on the Boost S3 store costs O(nodes of the tree) sequential GETs; supports H1

- timestamp: 2026-12-22T19:45:00Z
  checked: CI run 51138329898 (main aeee021e) Linux job
  found: unrelated failure: unit test mount::join_tests::an_older_mount_in_the_old_place_is_refused panicked (mount.rs:4762) "a mount of this store with no run folder ... runs on this machine"; passed on develop d4bcfd75
  implication: separate flake on main CI, not this session; report it

- timestamp: 2026-12-22T19:40:00Z
  checked: local TREE=boost two-machine.sh rustfs (worktree d4bcfd75, release build, GC_BOUND=1200 and scrub 1200 in an uncommitted edit), /proc samples of gc-other-c every 3 s
  found: m1-copy ok (77655 files, 380 s), s3-one-store-process ok; gc-own-c again "another collector runs; this round is skipped" (2 s path); store 231995092 bytes, 51 packs. gc-other-c ran past 60 s and was still running at 10 min: utime 106 s, rchar 563 MB (2.4x the store), wchar 214 MB, syscr 162k, syscw 394k, all rising steadily; main thread in futex_wait between requests (sync wait on tokio S3 calls), 3 tokio threads in epoll. gdb attach refused (no CAP_SYS_PTRACE).
  implication: gc-other-c works, it does not sleep: H1 confirmed, H2 eliminated

- timestamp: 2026-12-22T19:50:00Z
  checked: collect.rs pick() and copy()
  found: a first round on a fresh store condemns the small packs (merge when >= small_packs of them) and copy() reads every live object of each condemned pack with read_stored (one S3 range GET each, sequential), then writes new packs; step 8 walks the roots a second time
  implication: the first round on the Boost store does O(store) sequential S3 requests (mark + copy + second mark): minutes on the emulator; a 60 s bound measured on a 200-file debug store cannot hold

- timestamp: 2026-12-22T20:00:00Z
  checked: the same local run, end of gc-other-c (bound 1200 s); /tmp/gc-cut.log copied to scratchpad mon/gc-cut-run1.log
  found: round 1 of the first gc on the Boost store: "gc: freed 33 packs, 20179554 bytes; copied 19040327 bytes" after about 12 min; round 2 still running at 1200 s ("gc-other-c-exit (still running 1200 s later)", "gc time gc-other-c: 1203 s"); rchar 1.3 GB, syscr 294k by 19 min. Later steps (a-small .. holds) ok. Run stopped by hand after that.
  implication: one `slicefs gc` on the Boost-size s3:// store takes more than 20 min on a local emulator; no bound of the order of 60 s can hold there. The cause is the store that the gc-cut step uses, not a code change.

- timestamp: 2026-12-22T21:10:00Z
  checked: TREE=boost two-machine.sh rustfs with commit 674db2ac (gc-cut on s3://slicefs-two/gc-<run>), bounds unchanged (GC_BOUND 60, scrub 120)
  found: RESULT gc-cut: PASS, gc-cut wall 109 s; gc-own-c 3 s, gc-other-c 3 s, gc-other-1..3 27/31/30 s (step 7 waits for the live mounts to see the round), gc-free-1 1 s, scrub ok, freed 16900384 bytes; then m2-read, kill-remount, follow, packs ok; last line "TWO ok server=rustfs tree=boost ... packs_before=3 packs_after=58 m1_peak_rss_mib=130 m2_peak_rss_mib=55"; driver wall about 27 min (60 min job limit)
  implication: fix holds on rustfs; the longest gc call (31 s) is the same as 61-12 measured on the small store

- timestamp: 2026-12-22T21:40:00Z
  checked: TREE=boost two-machine.sh versitygw with commit 674db2ac
  found: RESULT gc-cut: PASS, wall 106 s; gc-own-c 2 s, gc-other-c 2 s, gc-other-1..3 29/28/31 s, gc-free-1 1 s (freed 16903926 bytes), scrub ok; last line "TWO ok server=versitygw tree=boost ... packs_before=3 packs_after=49 m1_peak_rss_mib=140 m2_peak_rss_mib=53"
  implication: fix holds on both servers with the bounds unchanged

- timestamp: 2026-12-22T21:50:00Z
  checked: run 1 samples of gc-other-1 (pid 27582, --local-dir /local-gc, started after the kill of gc-other-c); collect.rs acquire()/owner_dead() (lines 447-508)
  found: gc-other-1 had utime 11 s, rchar 93 MB at 1:08 and utime 34 s, rchar 201 MB at 3:11: it took over the gc state of the killed gc-other-c at once (same lease home: its lock file proves the owner dead) and worked. Only a gc with another lease home waits expire for a killed owner (code, not measured here).
  implication: no cascade; each gc call and the scrub in the CI run failed alone, because of the store size

## Resolution

root_cause: "test: scripts/docker-linux-test/two-machine.sh guest_gc_cut (f103dae2, PR #750) passed GC_STORE=$STORE, the run store that holds the Boost tree in CI (TREE=boost), while GC_BOUND=60 s and the scrub bound 120 s were measured only on TREE=small (61-12). On the Boost store one `slicefs gc` takes >20 min on rustfs (O(store) sequential S3 requests), so each gc call of the step needs far more than 60 s, and the scrub (its own walk of the store) needs more than 120 s on rustfs; data: store size; not a code regression"
fix: "guest_gc_cut makes a second store s3://<bucket>/gc-<run> with only the tag base (seed.txt = seed-file) via seed_flow and passes it as GC_STORE; bounds unchanged"
verification: "TREE=boost two-machine.sh with 674db2ac (script identical to 7456f31e) and unchanged bounds: rustfs and versitygw both end with TWO ok server=<s> tree=boost; gc-cut PASS (wall 109 s / 106 s, longest gc call 31 s on both, scrub ok, freed pack seen). Before the fix the same rustfs run (bound lifted to 1200 s) had one gc call over 1200 s"
files_changed: [scripts/docker-linux-test/two-machine.sh]
oracle_type: specified (gc-cut.sh RESULT line and per-call bound)
