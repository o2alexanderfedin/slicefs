---
status: awaiting_human_verify
trigger: "crash.yml run 48462605597 (kill, 50 rounds) on PR #411 head e618a496: round 20 refs-check FAIL ref 01a25e01-9a21-707d-8a9a-64fc0c2a999c (c19-62) was not made by the actor; c19-62 was the snapshot in flight at the round-19 sight kill"
created: 2026-12-09T22:20:00-08:00
updated: 2026-12-09T22:40:00-08:00
audit_acknowledged:
  milestone: v2.6
  at: 2026-12-15
  status: awaiting_human_verify
---

## Current Focus

hypothesis: CONFIRMED. The killed daemon's bare tag writer (Writer::open_bare, Space::Lease) had swapped `committing = (c19-62, commit)` into its lease (make_tag step 1) but not run create_tag. The offline `slicefs gc` of round 19 (crash.sh:445, after refs-check at crash.sh:406) judged that lease dead by row 1 (free lease+<id>.lock flock) and ran finish_tag (collect.rs:611), which made the tag. The crash model (refs.rs:573-578) allows an in-flight name only in the round of the crash.
bug_class: Bohrbug (deterministic once the kill lands between the lease swap and create_tag)
tdd_checkpoint:
  test_file: crates/slicefs-cli/examples/crash_load/refs.rs (worktree /Users/alexanderfedin/projects/slicefs-crash-fix)
  test_name: refs::tests::a_tag_or_pin_in_flight_at_a_crash_may_come_in_a_later_round
  status: red
  failure_output: "snapshot c19-62 aa: [\"ref 0190aaaa-0000-7000-8000-000000000001 (c19-62) was not made by the actor\"]"
reasoning_checkpoint:
  hypothesis: "An in-flight tag/pin make whose lease holds `committing` is finished by a later dead-lease end (finish_tag); the refs model forgets the in-flight name after its round, so a later round rejects it"
  confirming_evidence:
    - "c19-62 ID time 03:31:33.025Z (UUIDv7) = round-19 kill time; round-19 refs-check passed without it (after 03:31:35.79 unmount)"
    - "c19-62 present in failed-r20/store-crashed/name (copy at round-20 kill, before round-20 remount)"
    - "mounts run no collector (gc_interval default 0, cli.rs:206; run log gc_interval=default; round 20 gcs=0); branch takeover/end_dead only finish Branch-space leases; only the round-19 offline gc (03:31:36.48-03:31:38.45) can end a Space::Lease lease"
    - "design docs/design/refs.md:171: if the writer dies, another writer finishes the tag (finish_tag)"
  falsification_test: "c19-62 absent from store-crashed (would mean made by round-20 remount) or ID time not at the round-19 kill (re-run)"
  fix_rationale: "carry an unlisted in-flight tag/pin make as a `maybe <kind> <name>` model line until it is listed; accept a listed actor ref matching a maybe by name and kind"
  blind_spots: "full crash run not re-run (CI not to be re-run); crash.sh untouched, relies on awk $3 being the name in maybe lines"
  candidate_causes:
    - "code (test model): refs.rs check forgets in-flight names after the round"
    - "code (product): finish_tag rolls forward a dead writer's tag later (designed)"
    - "environment: offline gc after refs-check in crash.sh (deliberate order, crash.sh:442-443)"
  and_gate: "yes: needs (kill between lease swap and create_tag) AND (a later dead-lease end, the offline gc after the check) AND (model forgetting the in-flight name); only the model part is a defect"

## Symptoms

expected: refs-check of round 20 passes; every actor ref in root list is in the model, has a D record, or is the command in flight this round
actual: tag c19-62 (snapshot in flight at the round-19 kill, not listed at the round-19 check) is listed at the round-20 check
errors: refs-check: FAIL ref 01a25e01-9a21-707d-8a9a-64fc0c2a999c (c19-62) was not made by the actor
reproduction: crash.yml kill mode, base seed of run 48462605597, rounds 19-20 (sight kill want=snapshot, then a time kill)
started: first seen on run 48462605597; path exists on origin/develop since 07d71827 (2026-12-03)

## Eliminated

- hypothesis: the round-20 mount replayed the stale ctl spool request of round 19
  evidence: ctl::prepare (crates/slicefs/src/ctl.rs:151-185) removes every file of ctl/ but the two lock files before the server starts; module doc line 37 "a stale request of a crashed mount never runs"; the round-19 remount already did this cleanup
  timestamp: 2026-12-09T22:35:00-08:00

## Evidence

- timestamp: 2026-12-09T22:30:00-08:00
  checked: crates/slicefs-cli/examples/crash_load/refs.rs check() lines 573-578, run_check lines 931
  found: an actor name in the listing is allowed only if in model_in, made with a D record, or `inflight_name` of THIS journal; model_out is the listing at check time
  implication: an in-flight snapshot that becomes visible after the round's check is rejected in every later round

- timestamp: 2026-12-09T22:33:00-08:00
  checked: crates/storage-engine/src/writer.rs make_tag 1302-1335, finish_tag 1707-1716; collect.rs look 569-629; writer.rs open_marked ~567, end_dead ~1674
  found: make_tag first swaps `lease.committing = (key, commit)`, then store.create_tag. finish_tag(lease) runs create_tag for a dead lease's committing slot, from the collector (collect.rs:611), a branch takeover (writer.rs:567) and end_dead (writer.rs:1674). A tag writer is Writer::open_bare (Space::Lease, writer.rs:326), so the branch takeover at remount does not finish it; only the collector does
  implication: a snapshot killed between the two steps is finished later by whoever ends the dead bare lease

- timestamp: 2026-12-09T22:36:00-08:00
  checked: docs/design/refs.md:171, docs/design/storage-many-writers.md:172
  found: "A writer first writes the tag in `committing` in its lease. If the writer dies, another writer finishes the tag (`finish_tag`)."
  implication: late appearance of an in-flight tag is designed behavior (roll-forward), not a product bug

- timestamp: 2026-12-09T22:38:00-08:00
  checked: git diff origin/develop...e618a496 over crates/storage-engine crates/metadata crates/slicefs/src/ctl.rs crates/slicefs-cli/examples scripts/docker-linux-test
  found: 0 lines; finish_tag introduced in 07d71827 (2026-12-03) on develop; PR #411 touches only fuse_callbacks/retry/handlers/mount/pool
  implication: not related to PR #411; pre-existing on develop

- timestamp: 2026-12-09T22:50:00-08:00
  checked: artifact crash-kill-1 (run log, failed-r20/mount.log, store, store-crashed)
  found: c19-62 ID ms 0x01a25e019a21 = 2026-12-10T03:31:33.025Z (round-19 kill). Round-19 check mount 03:31:35.33-35.79, refs-check after (pass, no c19-62), ro mount of r19-59 03:31:36.22-36.48, then scrub/stats/offline gc, round-20 load mount 03:31:38.45. c19-62 (4180 bytes, live tag) is in store-crashed/name (round-20 kill copy). Round 20 gcs=0. store-crashed/lease has only the round-20 branch writer marker. File mtimes reset by the zip (not usable)
  implication: the tag was made between the round-19 refs-check and the round-20 kill; the only dead-lease ender there is the round-19 offline gc

- timestamp: 2026-12-09T22:52:00-08:00
  checked: gc.rs gc_with / end_dead_leases, open.rs collector_store and ref_map_for, liveness.rs judge/LOCK_PREFIX doc
  found: ctl commit opens RefMap with lease_proof (open.rs:289) so the tag writer gets a lease+<id>.lock proof; offline gc's collector_store has lease_proof (open.rs:264), so `look` gets SameKernel (row 1) at once after the kill -> finish_tag. end_dead_leases in gc.rs is branch-only
  implication: mechanism confirmed; the late tag is the designed roll-forward

## Resolution

root_cause: "Crash model gap: refs.rs check() accepts an in-flight make only in its own round (refs.rs:573-578 on develop) and model_out is the listing at check time; the engine finishes a dead writer's half-made tag later (writer.rs:1302-1335 make_tag, writer.rs:1707 finish_tag, collect.rs:611), here in the round-19 offline gc after refs-check (crash.sh:406 then :445)"
fix: "refs-check carries an unlisted tag/pin of the in-flight command as `maybe <kind> <name>` in refs.model; a later listed ref with that name and kind is accepted and becomes a normal model ref (commit b7266913 on fix/crash-inflight-snapshot, not pushed)"
verification: "red: new test failed with 'ref ... (c19-62) was not made by the actor' (same text as CI); green: cargo test -p slicefs-cli --example crash_load 79 passed; clippy --no-deps on the example with -D warnings clean; full crash run not re-run (by instruction)"
oracle_type: specified
guardrail_verdict: "accepted for the unit level: red before fix (CI text); 2 mutants at the fix site (drop maybe match refs.rs:623, drop maybe_out push refs.rs:637) both turn the test red; 79/79 green after restore. Not run: a crash run on the fix branch (owner gate), clippy on pinned RUST_STABLE"
files_changed: [crates/slicefs-cli/examples/crash_load/refs.rs, docs/design/write-log.md]
