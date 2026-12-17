---
phase: 55-decoded-chunk-slot-and-cold-read-measurement
reviewed: 2026-12-16T23:32:00Z
depth: deep
files_reviewed: 22
files_reviewed_list:
  - crates/storage-engine/src/slots.rs
  - crates/storage-engine/src/buffers.rs
  - crates/storage-engine/src/fetch.rs
  - crates/storage-engine/src/reader.rs
  - crates/storage-engine/src/lib.rs
  - crates/pools/src/lib.rs
  - crates/chunk-store/src/file.rs
  - crates/chunk-store/src/read_out.rs
  - crates/chunk-store/src/engine.rs
  - crates/chunk-store/tests/read_slot.rs
  - crates/chunk-store/tests/read_plan.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/content.rs
  - crates/slicefs/src/config.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/tests/read_slot_tests.rs
  - crates/slicefs-cli/tests/follow_tests.rs
  - crates/slicefs-cli/tests/multi_handle_posix.rs
  - docs/user/config.md
  - Cargo.toml
  - research_notes/SliceFS IO performance/cold-read.sh
  - research_notes/SliceFS IO performance/cold-read-macos.sh
findings:
  critical: 0
  warning: 3
  info: 9
  total: 12
  necessity: 0
status: issues_found
fix_status: all fixed in 55-07 (see "Fix status")
---

# Phase 55: Code Review Report

**Reviewed:** 2026-12-16T23:32:00Z
**Depth:** deep
**Files Reviewed:** 22
**Status:** issues_found

## Summary

Scope: the 55-01 to 55-05 commits from `git merge-base HEAD origin/develop` to `7437bf9c`, and the two cold-read scripts. The changes that came in only through the develop merge `a2371efc` are not in scope.

The core of the slot is correct. I found no path that serves wrong bytes or stale bytes:
- An entry is found only through its owner (`slots.rs:276-291`). The key is the content id of the chunk.
- A hit with another length is `Corrupt` (`file.rs:584-588`).
- A `SharedChunk` slices only its checked range (`slots.rs:65-77`).
- A buffer goes back to its pool only when the last `Arc` drops, so Poison reuse cannot show old bytes. The test `poison_shows_no_stale_bytes_through_the_slot` covers this.
- The global cap counts buffer capacity, under the same lock as the insert (`slots.rs:297-329`).

The defects are at the edges:
- A follower mount frees the slot at every release.
- The macOS script does not stop the processes of a step at its time limit (reproduced under `/bin/bash` 3.2).
- The cleanup of the macOS script can run `rm -rf` into a live mount.

Verdict for each focus item:

| Focus item | Verdict |
|---|---|
| Keying, eviction, close, global cap | Correct, no wrong or stale bytes. The cap is global per mount process: `opener.rs:62` gives every store the App's one `Buffers`. The only production `Store::new` without them is in `storage-cli`, a separate tool. The deviations are WR-01 (follower) and IN-01 (64-entry map clear). |
| Concurrency across FUSE workers | No data race: one table lock, drops after the unlock. Concurrent misses each fetch, and a late put replaces a newer chunk. This is the mechanism of known issue (c), see the section at the end. IN-02: frees run under the readers-map lock. |
| Per-file memory bound | The slot bytes are bounded by the 64 MiB cap and do not grow with the file size. The buffers of READs in flight are outside every cap, see known issue (b). |
| Error paths | No finding. A failed fetch leaves the slot unchanged. A hit with a wrong length is `Corrupt`. `put` happens only after the length check of the batch. |
| DI/IoC | Acceptable. `AppBuilder::buffers` injects `Buffers`, and `Buffers::with_slot_bytes` injects the cap. `Slots` is concrete, but its cap and the whole `Buffers` are the seam. IN-03 covers the throwaway owner of each open. |
| Tests | No real sleeps. The waits are channel handshakes or `ManualClock`. The cap, Poison and on/off tests assert `kept > 0 && hits > 0`, so they would fail if the slot kept nothing. IN-04 covers one wall-clock assertion, and notes that the in-flight test does not cover concurrent misses. |
| Scripts | No `pkill`, `pgrep -f` or `killall` (checked with grep). Loops are bounded. WR-02 and WR-03 for macOS, IN-05 and IN-06 for both scripts. |

The necessity rubric was read. No necessity finding.

**Known issues (a), (b) and (c)** are not counted. They are in the last section, with a design check of the in-progress fix. The fix is in the local worktree `slicefs-wt/54`, branch `feature/55-chunk-slot`, now at `64c9cac8`. Its commits are not on the local `origin/feature/55-chunk-slot` ref (`7437bf9c`); I did not fetch. I read the fix read-only and did not run it. One hole that I found from the code, in the big-buffer set of `b6ac55a6`, was also found by the fixer, who reverted that commit in `64c9cac8` during this review.


## Fix status (plan 55-07, branch `feature/55-chunk-slot`)

Each fix has a failing test first (RED commit), then the fix (GREEN commit), unless the row says otherwise.

| Finding | Status | RED / fix commits | Test (counter before -> after) |
|---|---|---|---|
| WR-01 follower frees the slot at every release | Fixed | 0fcb7ee1 / 6a4c0183 | `follow_tests::a_follower_frees_the_slot_at_the_last_close_only` (held after the first of two closes: 0 -> 1; 0 after the last) |
| WR-02 macOS script: the limit kills only the subshell | Fixed | 3561d1bc | Each step runs in its own process group (python3 setpgid, exec); the limit kills the group. Checked under /bin/bash 3.2: the child `sleep` of a step stops at the limit (rc 124). No unit test (a script). |
| WR-03 macOS script: `rm -rf` into a live mount | Fixed | 3561d1bc | The cleanup bounds `umount -f` and keeps the run dir while a mount under it is left. `bash -n` only. |
| IN-01 the 64-entry clear frees slots too | Fixed (doc) | aacdb3dc | The doc of the readers map and a note in 55-CONTEXT: the clear stays for the node caches and frees slots. No code change, no test. |
| IN-02 frees under the readers-map lock | Fixed | d7478282 / bf463efb | `read_slot_tests::no_buffer_is_freed_under_the_readers_lock` (buffers given back under the lock at a full clear: 64 -> 0) |
| IN-03 throwaway slot owner at each open | Fixed | ca59c44d / 852001c1 | `read_slot_tests::a_cold_open_makes_one_slot_owner` (owners for a first READ: 2 -> 1) |
| IN-04 5 s wall-clock assert, no two-miss case | Fixed | c1efee7e | `read_slot_tests::two_reads_in_flight_that_miss_one_chunk_decode_it_once` (A parked inside its fetch, B misses the same chunk: decodes 1, hits 1, waits 1); 60 s hang guard, event waits |
| IN-05 cold-read.sh: no limit per step, no trap | Fixed | 3561d1bc | `timeout T` on each step on a mount, FAIL=<step>_time, EXIT/INT/TERM trap. `bash -n` only (no Linux run of the benchmark: the owner stopped 16 MiB measurements). |
| IN-06 ro_cpu counts only the slicefs process | Fixed (doc) | 3561d1bc | The METHOD line says so. |
| IN-07 "goes when the file is closed" | Fixed (doc) | aacdb3dc | Help, `HostConfig::pools`, `docs/user/config.md` (af:plain): the 64 MiB cap, normally freed at the last handle. |
| IN-08 default profile fetches the head chunk again | Fixed | 83e4e022 / 83022a6a | `read_plan.rs`: the Phase 54 bounds are back (extent <= READ + 1 max chunk; interleaved: 1 chunk for a sequential reader), and a sequential read fetches each chunk once (387 decodes for 387 chunks). |
| IN-09 `FileReader::drop_slot` only for tests | Fixed | 852001c1 | Removed; the test clears the slot through `FileReader::slot`. `SliceFsFilesystem::drop_slot` is private. |
| Known (a) pools = off | Fixed | 62836719 / 10d46ebd | `pools_off_decodes_a_big_chunk_once_across_reads` (decodes 8 -> 1) |
| Known (b) macOS memory | Fixed | a8f3bcaa / 21dc20c5 (the big set b6ac55a6 was reverted in 64c9cac8) | `big_alloc_tests` (macOS): freed 9-16 MiB blocks back to the system 0 -> 100 of 100 MiB; process bound of the big buffers with 4 READs in flight, pools on and off. All four constraints of the review: exact sizes, works with pools off, bound with READs in flight, no size class. |
| Known (c) macOS hit rate | Fixed | 04ec0d6f / 17837e14, 11f078f0 / 11c1f6e4, 6890d640 / 97416a1e | `reads_out_of_order_fetch_each_chunk_once` (32 -> 14 decodes), `two_reads_that_miss_one_chunk_fetch_it_once` (2 -> 1), `waiters_use_the_chunk_of_the_fetch_also_when_the_slots_reject_it` (3 -> 1, the hole of the review), `six_files_read_in_turn_fetch_each_chunk_once` (229 -> 44 after the revert) |

"RED / fix": the commit with the failing test, then the commit of the fix.

## Narrative Findings (AI reviewer)

## Warnings

### WR-01: A follower mount frees the slot of an inode at every release, not at the last one

**File:** `crates/slicefs/src/filesystem.rs:4262-4270`
**Issue:** On a follower mount, `release_logged` calls `view.fs().drop_slot(ino)` for every released handle. `open_on_view` (`filesystem.rs:4454-4465`) does not count handles per inode: the `views` map is only `fh -> view`. So when two handles of one file are open on one view, the close of either handle clears the slot while the other handle reads. That handle then fetches and checks its chunk again (16 MiB per big chunk). The writable path frees the slot only at the last close (`uncount`, `filesystem.rs:2762-2783`). A read-only follower with many readers of the same files is the read pattern of a program that embeds SliceFS. The only test, `a_follower_release_frees_the_slot` (follow_tests.rs:481-501), opens one handle, so it cannot see this. With the 55-07 slot of 8 chunks per owner, each early clear throws away up to 8 checked chunks.
**Fix:** Keep the inode next to the view in the handle table, and clear only at the last handle of that `(view, ino)` pair:
```rust
// handles.views: HashMap<u64, (Arc<View>, u64 /*ino*/)>
let (bound, last) = {
    let mut t = self.handles.lock();
    let bound = t.views.remove(&fh);
    let last = bound.as_ref().is_some_and(|(v, i)| !t.views.values().any(|(w, j)| Arc::ptr_eq(v, w) && j == i));
    (bound, last)
};
if let (Some((view, _)), true) = (&bound, last) { view.fs().drop_slot(ino); }
```
Add a test with two handles: the close of the first handle must keep `held >= 1`.

### WR-02: cold-read-macos.sh: the time limit of `run` does not stop `dd` or `python3`

**File:** `research_notes/SliceFS IO performance/cold-read-macos.sh:75-83` (callers at lines 182 and 196)
**Issue:** `run` starts `"$@" & local p=$!` and, at the limit, sends `kill -9 $p`. For `run "$T" timed_dd ...`, `"$@"` is a shell function. Bash runs it in a background subshell, so `$p` is the PID of the subshell. `python3` and its child `dd` are grandchildren of the script, and `kill -9` of the subshell does not stop them.

I reproduced this under `/bin/bash` 3.2.57 with a scratchpad script: a backgrounded function that runs `python3`, then `kill -9 $!`. The result was "child survives the kill of the subshell".

So a step that reaches its limit (`ro_read_time`) leaves `dd` reading the FSKit mount. `stop_mount` then finds a busy mount and runs `kill -9` on the daemon, and the orphaned `dd` can stay blocked on the dead mount. The header (lines 34-36) says "every step has a bound; a process is stopped only through a pid that this script started", but this step has no real bound.
**Fix:** Do not run a shell function under `run`. Write the timer as a script file, so that `$!` is the `python3` process, and give `dd` its own limit inside it:
```bash
cat > "$W/timed_dd.py" <<'PY'
import resource, subprocess, sys, time
r0 = resource.getrusage(resource.RUSAGE_CHILDREN); a = time.time()
rc = subprocess.call(["dd", "if=" + sys.argv[1], "of=/dev/null", "bs=1m"],
                     stderr=subprocess.DEVNULL, timeout=float(sys.argv[3]))  # kills dd at the limit
...
PY
run "$T" python3 "$W/timed_dd.py" "$MNT/f" "$W/ts" "$((T - 5))"
```

### WR-03: cold-read-macos.sh: `cleanup` runs `rm -rf "$W"` while a mount can still be live

**File:** `research_notes/SliceFS IO performance/cold-read-macos.sh:133-141`
**Issue:** `cleanup` tries `unmount`, `kill -9` and `umount -f`, and then always runs `[ "$OWN" = 1 ] && rm -rf "$W"`. If `umount -f` fails (a busy mount, or the orphaned `dd` of WR-02), `rm -rf` goes into `$W/m$N-rw` or `$W/m$N-ro`:
- On a live writable mount, it deletes through SliceFS.
- On a dead FSKit mount, it can block with no time limit.

The trap is on EXIT, so a hang here also blocks the end of the script. The owner rule asks for bounded waits.
**Fix:** Delete only what is not mounted, and keep the directory if a mount stays:
```bash
cleanup() {
  ...
  if [ "$OWN" = 1 ]; then
    if mount | grep -qF -e " on $W/" -e " on ${W#/private}/"; then
      echo "a mount under the run dir is still live; the dir is kept" >&2
    else
      rm -rf "$W"
    fi
  fi
}
```

## Info

### IN-01: The 64-entry readers-map clear frees slots too (a recorded choice, but against the CONTEXT wording)

**File:** `crates/slicefs/src/filesystem.rs:3375-3376`
**Issue:** The CONTEXT decision says that the global byte cap replaces "the 64-entry clear". 55-03 kept `readers.clear()` on purpose, to bound the node caches, and the clear now also frees the slots of all entries. After a clear the map has one entry, so the clear fires once for each 64 new inodes, not at each new inode. Files that are closed lost their slots already at their last close, so a `cp -r` is not affected. What is affected: files that are still open at a clear each lose their chunks. In the worst case, a round-robin over more than 64 open files, every READ meets a new entry. In most big-chunk set-ups the 64 MiB cap holds fewer than 64 entries (at most about 56 entries of 1152 KiB or more), so the cap evicts first. The impact is therefore small.
**Fix:** Correct the CONTEXT or the doc (filesystem.rs:1348-1356) so that it says the clear stays for the node caches. Or evict one entry in place of `clear()`.

### IN-02: Slot owners and big buffers are freed while the readers-map lock is held

**File:** `crates/slicefs/src/filesystem.rs:3376`, `3378`, `2809`
**Issue:** In each of these places, the freed objects drop while the readers guard is still held:
- `readers.clear()` drops up to 64 entries.
- `readers.entry(ino).or_insert_with(|| Arc::new(entry))` drops `entry` when it loses the race against a concurrent first READ.
- `self.readers.lock().remove(&ino)` drops the removed value as a temporary of the statement.

Each drop of a last `Arc<SlotOwner>` takes the slots table lock and then frees the chunk buffer (the pool lock, or a free of up to 16 MiB). `slots.rs:192-196` states the rule "a removed chunk is dropped after the unlock", and the map does not follow it, so every `read_root_with` waits behind these frees. This is not a rank violation. The lost race also costs an extra fetch when several workers start on a new file at the same time.
**Fix:** Move the entries out under the lock and drop them after the guard. For example: `let old = std::mem::take(&mut *readers); drop(readers); drop(old);`. Bind the result of `remove` to a variable so that it outlives the guard.

### IN-03: `FileReader::open` makes a slot owner that `with_slot` replaces at once

**File:** `crates/chunk-store/src/file.rs:430`; `crates/slicefs/src/filesystem.rs:3404-3406`
**Issue:** Each `open_reader` makes a new `SlotOwner` inside `FileReader::open`, and then `with_slot` drops it. The drop runs `clear()`, which takes the global slots table lock. So each cold open of a reader takes the global lock once for nothing.
**Fix:** Add `FileReader::open_with_slot(store, key, slot)` and `content::Reader::open_with_slot`, and use them in `open_reader`.

### IN-04: `two_reads_in_flight` asserts a wall-clock limit and does not test concurrent misses

**File:** `crates/slicefs-cli/tests/read_slot_tests.rs:146`, `151` (hook at `140`)
**Issue:** The test asserts that B finished within `recv_timeout(5 s)` while A was parked. The real assertion is the order (B finished before `go`). The 5 s only guards against a hang, but under coverage instrumentation, B fetches and hashes a chunk of 1-16 MiB and can pass 5 s. `follow_tests` uses `LIMIT` = 60 s for the same purpose. The test also parks A before its slot lookup, so it shows reuse in sequence. It does not show that "2 READs in flight decode once" when both miss. That is the CONTEXT [Proof] item, and the code at `7437bf9c` does not do it (see (c)). The 55-07 RED test `11f078f0` covers that case.
**Fix:** Use one shared `LIMIT` (60 s) for both waits of B, and keep the hook timeout above it. Name the test after what it shows.

### IN-05: cold-read.sh: no limit for each step, and no trap

**File:** `research_notes/SliceFS IO performance/cold-read.sh:83`, `106-107`, `114`, `129` (header at `29-31`)
**Issue:** The header says "Every wait has a bound". But `dd` to and from the FUSE mount and `cmp` have no `timeout`, and the script has no `trap`. Only the outer `COLD_READ_TIMEOUT` of `run.sh` bounds them (3600 s by default). A hang in one row stops all later rows. The earlier rows are kept by `tee -a`, and the `--rm` container cleans up the mounts.
**Fix:** Wrap each step on the mount in `timeout "${T:-300}" ...` (GNU timeout is present in the container), and record `FAIL=<step>_time` on exit code 124.

### IN-06: cold-read-macos.sh: `ro_cpu` counts only the slicefs process

**File:** `research_notes/SliceFS IO performance/cold-read-macos.sh:191-197`
**Issue:** `DP` is the first child of `/usr/bin/time`, and the CPU is `ps -o cputime` of that process only. If FUSE-T does part of the FSKit work in another process (the file-system extension), `ro_cpu` and `ro_cx` show less CPU than the read used. The METHOD line does not say this. I did not prove it on this host.
**Fix:** Add to the METHOD line: "daemon CPU only; the CPU of the FUSE-T/FSKit extension is not counted".

### IN-07: The `pools` help and doc text say that the slot "goes when the file is closed"

**File:** `crates/slicefs-cli/src/cli.rs:132`; `crates/slicefs/src/config.rs:36`; `docs/user/config.md:91`
**Issue:** This is not always true:
- A READ with no open handle keeps its slot (55-03 SUMMARY, "Known limit").
- A READ in flight at the last close puts its chunk after `drop_slot`.
- The first-read path adds the entry after `uncount` found none.
- A follower clears the slot at every close (WR-01).

The real promise is the 64 MiB cap. The fix of (a) rewrites these lines, so it is the time to correct them.
**Fix:** "...at most 64 MiB for all files together; the slot of a file is normally freed when its last handle closes."

### IN-08: With the default profile, a sequential READ fetches and checks its head chunk again

**File:** `crates/chunk-store/src/file.rs:582-583`, `625-629`; `crates/chunk-store/tests/read_plan.rs:332-335`, `401`
**Issue:** The rule "the slot is only for a chunk larger than the READ" ([Slot] when) removed the Phase 54 copy of the edge chunk. With 4/8/32 KiB chunks and 128 KiB READs, the chunk that crosses a READ boundary is now fetched and hashed by both READs. The 55-02 SUMMARY measured this: +10 % extent bytes (noise) and +9 % decoded bytes (text) per MiB. Two Phase 54 bounds were loosened from `READ + 1 x max` to `READ + 2 x max` so that they pass. This is the default configuration. The 55-02 SUMMARY records it as "Confirm", but there is no record that the owner confirmed it.
**Fix:** Ask the owner. To get back the Phase 54 cost, also keep the tail chunk when the READ ends inside it (the old rule `r.end < lens[k]`), whatever its size. The capacity count then bounds it under the cap.

### IN-09: `FileReader::drop_slot` is public, but only tests call it

**File:** `crates/chunk-store/src/file.rs:447-452`
**Issue:** 55-03 did not add `content::Reader::drop_slot` because it "would be unused". `FileReader::drop_slot` has the same status: only `crates/chunk-store/tests/read_slot.rs:324` calls it.
**Fix:** Remove it, and have the test call `r.slot().clear()`. Or mark it `#[doc(hidden)]` as a test seam.

## Known issues (a)-(c): fix-design check (not counted above)

The fix under check is in the local worktree `slicefs-wt/54`, branch `feature/55-chunk-slot` at `64c9cac8` (commits `62836719..64c9cac8`, plus uncommitted work). I derived this from the code only: no build and no test run.

### (a) `pools = false` keeps the slot: design OK

`10d46ebd`: `Buffers::none()` now has `DEFAULT_SLOT_BYTES` slots over `NoBuffers`. Buffers with no slot are still injectable with `with_slot_bytes(pool, 0)` or `with_slots`, so the A/B oracle "with no slot, the bytes are the same" can stay. Remaining items:
- Correct the close text (IN-07) while these lines change.
- The `cfg=off` 16 MiB rows of `cold-read-linux-raw.txt` describe the old behaviour. Mark them "before 55-07" where 55-06 cites them.

### (b) macOS memory: one hole found and reverted, and constraints for the next design

- **The hole, now reverted.** In `b6ac55a6` the big set rounded each new big buffer up to a power of two and never let the size go down (`take_big`, pools `lib.rs:446-447` in that commit). The slots count buffer capacity (`slots.rs` `held_bytes`). So:
  - A small big chunk held a 16 MiB, 32 MiB or 64 MiB buffer, and the 64 MiB cap held only one to four chunks for all files.
  - A READ across two 16 MiB chunks asks for 32 MiB + 64 KiB, which rounds up to 64 MiB, the whole cap.
  - A `Gaps::Each` batch (`reader.rs:581`, `left = u64::MAX`) can ask for more than 64 MiB. After that, every big buffer is larger than the cap, the slot keeps nothing, and the set frees each buffer.

  The fixer found the same conflict (test `27e8c3ef`: 229 decodes for 44 chunks) and reverted the set in `64c9cac8`.
- **Constraints for the next design** (the revert message says "buffers of the size of their chunk, frees kept out of the macOS allocator"):
  1. The slot accounting counts capacity, so any reuse must keep the capacity close to the chunk size. Round up by at most a small step, not to a power of two or to the largest size.
  2. `pools = off` now keeps the slot (a), but it uses `NoBuffers`. Whatever stops the macOS growth must also work without the pool, or `pools = off` on macOS keeps growing.
  3. The buffers of READs in flight are outside every cap: up to `READ + 2 x max + read_gap` of extent, plus the decode room of kind 1 chunks, for each worker. State the process bound as cap + workers x that amount, and test it. The new `big_alloc_tests.rs` checks the free memory of the allocator in one thread, not with READs in flight.
  4. Tie any size class to `ChunkProfile::max()`, not to the largest take seen. `get_many` with `Gaps::Each` makes takes far above one chunk.

### (c) macOS hit rate: the mechanism is confirmed, and one hole remains

At `7437bf9c`, the mechanism is as follows:
- One entry per owner, and the last put wins (`slots.rs:297-319`, `file.rs:625-629`). A late out-of-order READ replaces the newer chunk.
- Concurrent misses each fetch (`file.rs:584-590`). Also, concurrent first READs of an inode each make their own owner (`filesystem.rs:3368-3379`).
- In the macOS raw rows, `kept` < `misses` (for example 144 and 150). So some READs missed two chunks, which fits this thrash.

`17837e14` (8 chunks per owner) and `11c1f6e4` (`FetchClaim` single-flight) address these causes. I read `SlotOwner::lookup`, `Lookup`, `Flight` and `impl Drop for FetchClaim`:
- The deadlock rule holds. A READ that holds a claim never waits (`may_wait = claims.is_empty()`).
- The claim drops after the puts, on an error return or on unwinding, and wakes all waiters.
- A waiter holds no lock that the fetcher needs, because `read_root_with` only uses `try_lock` on the reader.

**HOLE: waiters depend on the table, not on the fetch result.** After the claim drops, a waiter looks in the table again. The table may not have the chunk:
- the put was rejected (`held > cap`);
- another owner's put evicted the chunk before the waiter woke, which happens under cap pressure from several big-chunk files;
- the fetch failed.

In these cases the first waiter takes a new claim and fetches, and the others wait again. So k READs in flight on one chunk fetch **one after another**, where before 55-07 they fetched in parallel. The latency is then up to k x the fetch time, with no fewer decodes.

**Fix:** The claimer publishes its `SharedChunk` in the `Flight` (`done: Mutex<Option<Option<SharedChunk>>>`) before it notifies. A waiter takes the chunk from the flight and does not need the table. Only on a published `None` (a failed fetch) does one waiter take the claim again. Test: two owners under a cap that fits one chunk, three READs in flight on one chunk of owner A, while owner B puts. Expect one decode for A.

The 55-07 fix does not address WR-01 (follower release) or IN-01 (map clear).

---

_Reviewed: 2026-12-16T23:32:00Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
