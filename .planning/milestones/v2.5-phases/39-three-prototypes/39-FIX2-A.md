# Phase 39: last fix round of prototype A

**Result: 53 of 54 rows Pass, 0 Fail, 1 NotRun** (before: 47, 6, 1). The goal
"all Pass" is not met: a NotRun is not a Pass.

## Time and size

| What | Before | After |
|---|---|---|
| Source, no empty and no comment lines | 4271 | 4601 |
| Source, all lines | 5237 | 5653 |
| Tests, no empty and no comment lines | 961 | 1038 |

Base: `a3fb091`. Start: 2026-12-03 08:39 PST. End: 09:06 PST, 27 of the 120 minutes. The box was 120
minutes. Both source counts contain the unit tests.

## What changed

1. **Log (N1).** Each record has the number of its log. After a damaged place,
   the scan looks for the next good record. A record that is missing, and that
   no commit covers, gives Corrupt. Damage in the header or in covered records
   costs nothing.
2. **Open pack (N1, local files).** The head stores how many bytes of the open
   pack are safe on disk. Fewer good bytes give Corrupt, and nothing is deleted.
3. **Repair of an Idx file (N2).** It now has the dead entries too. The GC
   compares places, not counts.
4. **Idx files (N3).** An open writes again each Idx file that its manifest does
   not list.
5. **Note (N4).** A session whose sync fails changes a small file. Each other
   Writer looks at that file after each of its own syncs. If it changed, the
   Writer stops with Io. An open starts again by itself.
6. **Replay of a Reader (N6).** It ends with Ok only when the segments and the
   head did not change meanwhile.

## The 28 properties

Fault world, small scale, matrix runner, after the last code change.

| # | Property | DirtyWindow | AckDurable |
|---|---|---|---|
| 1 | `round_trip_dedup` | Pass | Pass |
| 2 | `root_after_objects` | Pass | Pass |
| 3 | `torn_writes` | Pass | Pass |
| 4 | `fsync_promise` | Pass | Pass |
| 5 | `head_cas_race` | Pass | Pass |
| 6 | `ambiguous_outcome` | Pass | Pass |
| 7 | `epoch_replay` | Pass | Pass |
| 8 | `gc_pin` | Pass | Pass |
| 9 | `gc_parked_writer` | Pass | Pass |
| 10 | `removed_object_reads` | Pass | Pass |
| 11 | `list_pages` | Pass | Pass |
| 12 | `fault_matrix` | Pass | Pass |
| 13 | `bounded_memory` | Pass | Pass |
| 14 | `batch_equivalence` | Pass | Pass |
| 15 | `sweep_tolerance` | **NotRun** | Pass |
| 16 | `offload_equivalence` | Pass | Pass |
| 17 | `offload_refusal` | Pass | Pass |
| 18 | `fencing` | Pass | Pass |
| 19 | `abandoned_uploads` | not in its rule | Pass |
| 20 | `old_writer` | Pass | Pass |
| 21 | `two_openers` | Pass | Pass |
| 22 | `two_hosts` | not in its rule | Pass |
| 23 | `killed_process` | Pass | Pass |
| 24 | `failed_sync` | Pass | Pass |
| 25 | `calls_at_once` | Pass | Pass |
| 26 | `damaged_store` | Pass | Pass |
| 27 | `stale_reads` | Pass | Pass |
| 28 | `conditional_faults` | Pass | Pass |

The NotRun says "no list of a GC can have ListSkips". Only blob lists can skip
names, and local files have none.

## Findings of the second review

| Finding | State | Test |
|---|---|---|
| N1 damage in an open pack or log | fixed, with the limits 1 to 3 below | `damaged_store` after, records; `a_damaged_open_pack_is_corrupt_and_stays`, `damage_in_the_log_hides_no_record` |
| N2 repair of an Idx file | fixed | `damaged_store` then a GC, new host |
| N3 lost Idx name | fixed | `failed_sync` a GC that is killed |
| N4 failed sync of an old session | fixed, but for limit 4 | `failed_sync` old session, beside an open, beside a sync |
| N5 other sync errors | **open**, owner decision 1 | none |
| N6 replay of a Reader | fixed | `stale_reads` replay |
| N7 damaged local index copy | **open**, owner decision 2 | weakness only |
| N8 two `gc_begin` at once | fixed: one set for each | none, only read |
| N9 RAM of a GC | fixed: merges of at most 16 files | none, only read |
| N10 a wrong list drops dead places | fixed: only places of packs that are gone are dropped | none, only read |
| N11 space is never freed | **open**: no data is lost, and the fix changes the order of pins and copies | none |
| N12 late request of `open` | **open**: the brief forbids Ambiguous here | none |
| N13 parent directory | fixed: each open syncs it | none |

None is refuted.

## Owner decision points: what A does

1. Sync errors other than Io: not seen as failed (N5).
2. Damaged data that can be made again: a damaged index copy gives Corrupt until
   a person removes the manifest (N7). A damaged Idx file is made again when the
   manifest does not list it.
3. `head()` can show a head that a crash then takes away (weakness, DirtyWindow).
4. An epoch can come again after a crash. Not changed.
5. `scan` beside a GC: no change, no test.
6. The window inside the old call: not safe, see limit 4.
7. An old session can stop the new one: yes, with Io (with Ambiguous in the last
   step of a commit). The caller opens again.

## Limits that stay

1. A cut log with no good record after the cut still looks like a crash. Synced
   records there are lost with no error.
2. Objects that had only a barrier and no commit are not protected by the stored
   length. Nor is an open pack when an open was killed while it copied the pack,
   and the copy source is damaged before the next open.
3. Damage in a committed open pack, or in needed log records, stops the open with
   Corrupt. The rest of the store is good, but nobody can reach it. On a real
   disk, a crash that saved a later unsynced record and not an earlier one does
   the same.
4. A new writer can sync in the short time after the sync of an old session
   failed and before its note is there. That new data can be lost.
5. After a lost manifest, an open on local files writes all Idx files again.
6. Each sync reads the note once more.
7. The open points of `39-FIX-A.md` stay, but not point 4.

## My own tests

- `properties`: `local::damaged_store` under AckDurable expects NotRun now. Its
  new case has a second host, and a store on one local disk has none. The default
  never uses this pair.
- I wrote tests for N4 and N8 and removed them: the first did not make a sync
  fail, and the second could not fail.
- N2, N3, N4 and N6 have no test of their own. The suite has their cases.

## Gates

| Gate | Result |
|---|---|
| `cargo +1.100.0 test -p lab-proto-a --no-fail-fast` | 147 passed, 0 failed, 4 ignored |
| `cargo +1.100.0 clippy -p lab-proto-a --all-targets -- -D warnings` | clean |
| rustfmt of toolchain 1.85 | clean |
| matrix, 54 rows of A, fault world | 53 Pass, 0 Fail, 1 NotRun |

A green test run does not mean 28 Pass: some tests expect NotRun or Fail for
pairs that the default never uses.

## Other notes

- `39-SUITE2.md` and a `grep` over the results showed me lines about the other
  prototypes. I did not use them. I read no code of another prototype.
- The formats of the log and of the head changed.

## Not run

Full scale, 1 GiB, Docker, mounts, a real S3 server, real syncs on a directory,
real power loss, Linux, any measurement, the ignored tests (4), the tests of
other crates.
