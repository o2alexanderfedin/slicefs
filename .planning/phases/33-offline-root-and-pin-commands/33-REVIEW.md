---
phase: 33-offline-root-and-pin-commands
reviewed: 2026-12-01T02:28:48Z
depth: standard
files_reviewed: 19
files_reviewed_list:
  - crates/metadata/src/dirent.rs
  - crates/metadata/src/registry.rs
  - crates/metadata/src/store.rs
  - crates/metadata/src/store_io.rs
  - crates/metadata/tests/commit_tests.rs
  - crates/metadata/tests/ref_scale_bench.rs
  - crates/metadata/tests/segment_registry_tests.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/expiry.rs
  - crates/slicefs-cli/src/gc.rs
  - crates/slicefs-cli/src/header.rs
  - crates/slicefs-cli/src/lib.rs
  - crates/slicefs-cli/src/main.rs
  - crates/slicefs-cli/src/mount.rs
  - crates/slicefs-cli/src/pins.rs
  - crates/slicefs-cli/src/roots.rs
  - crates/slicefs-cli/tests/pin_expiry_tests.rs
  - crates/slicefs-cli/tests/root_commands_tests.rs
  - crates/slicefs-traits/src/key.rs
findings:
  critical: 0
  warning: 3
  info: 11
  total: 14
  necessity: 1
status: issues_found
fix_report: 33-REVIEW-FIX.md
fixed_at: 2026-12-01T03:21:08Z
fix_status:
  fixed: [WR-01, WR-03, IN-05, IN-06, IN-07, IN-08, IN-11a, IN-11b]
  fixed_doc_only: [IN-01 doc text]
  deferred: [WR-02]
  not_fixed: [IN-01 code, IN-02, IN-03, IN-04, IN-09, IN-10, IN-11c, IN-11d]
---

# Phase 33: Code Review Report

**Reviewed:** 2026-12-01T02:28:48Z
**Depth:** standard (with cross-file checks of the call chains below)
**Files Reviewed:** 19 (`git diff 1b21082..HEAD -- crates scripts`; `scripts/` has no change)
**Status:** issues_found

## Summary

Scope: the offline driver `with_offline_store` / `open_offline` / `Offline::finish` (`roots.rs`), every `root` and `pin` command, the expiry pass (`expiry.rs`) and its three callers (the driver, `gc_report`, `mount::start`), the mount root lock and `check_default` (`mount.rs`), and the registry changes (selectors, TTL, default property, high-water time, checkpoint v2). Cross-file checks: `put_ref` / `del_ref` / `commit` high-water merge (`store.rs`), `verify_closure` (`metadata/src/gc/mod.rs`), `StoreState::gc_roots` against `DictMetadataStore::gc_roots`, `WriteLog::is_empty` (ops only), `header::lock_offline`, `content::require_store`, and `docs/user/roots.md`.

What was checked and holds:

- **Commit rule.** Every commit path is guarded by `log_is_empty` from a scan taken *after* the exclusive store lock (`roots.rs:417-431`). `Offline::finish` (`roots.rs:356-359`), the owner-NIL commit and the `--gc` commit in `run_delete` (`roots.rs:714`, `724`) are only reachable when `decide` saw an empty log (`roots.rs:693-701`). The second `decide` sees the same `log_is_empty`. The gc pass opens and commits only when `state.log.is_empty()` (`gc.rs:211-225`). `WriteLog::is_empty` counts op records only (`SegmentEntry::Op` at `segment/mod.rs:215`, `is_empty` at `:260`), so ref records left by an earlier offline command do not change the result. No path deletes un-replayed segments.
- **Delete order.** The order is owner-NIL commit, then the default clear (`put_ref`), then `del_ref`, then `lock.remove()`. Every crash state scans and has a repair. `del_ref` itself refuses the owner and the default (`store.rs:1646-1651`), so a wrong order fails loudly, not silently.
- **Locks.** In this phase, every holder of a root lock (a writable mount holds it exclusive, a read-only mount holds it shared) also holds the store lock. Every mutating command takes the exclusive store lock first. So the window between `decide` (`is_held`) and `act` (`try_acquire`) cannot be raced by a mount. The early-return drop order in `mount::start` is correct: `fs` drops, then `root_lock`, then `mount_lock`, then `store_lock`. A refused mount leaves no `mount.lock`.
- **Expiry.** The driver, `gc` and the mount each read the clock once per pass. The pass skips when the clock is behind. It never removes the owner, the default or a held ref (and `del_ref` refuses the first two anyway). `decide` runs again after removals. At mount start the pass runs after the replay commit and before the online GC and the commit timer start, so it cannot race a GC capture.
- **GC with refs.** `root delete --gc` uses `DictMetadataStore::gc_roots` (every registry entry plus the head, `store.rs:1724-1749`), the same root set as `StoreState::gc_roots`. A clone targets its own commit, and a parent is weak, so a clone survives the delete of its source (also tested). In offline `put_ref`, protocol C runs `verify_closure`, which streams.
- **Memory.** `root log` keeps only the next key and writes each line as it reads it (`roots.rs:770-794`). `verify_closure` keeps no key list. The `Vec`s in `print_refs`, `resolve` and `run_pass` are bounded by `MAX_REFS`.

No Critical finding. The three Warnings are these:

1. A ref name can shadow the ID prefix that `root list` shows, so `root delete <shown prefix>` can delete a different ref.
2. After an owner delete, the mount keeps writing into a head that no ref names, and no command can show or name that head.
3. On a full disk with one ended ref, offline `gc` fails before it frees anything, because the expiry pass must write first.

WR-01 and WR-02 build on recorded decisions (name before prefix, D16; the detached head, research Q1 / CONTEXT OQ1). Each finding says which part was accepted and which part is new, so that a fixer does not undo a deliberate choice. Known point 6 (the 16-byte segment left by a refused `pin add`) is judged harmless: see IN-01.

## Warnings

### WR-01: A ref name shadows the ID prefix that `root list` shows: a delete can hit the wrong ref

**File:** `crates/metadata/src/registry.rs:498-522` (`short_prefix_lens`), `crates/metadata/src/registry.rs:826-840` (name before prefix in `resolve`), `crates/metadata/src/registry.rs:163-180` (`validate_name`), `crates/slicefs-cli/src/roots.rs:215-220` (`print_refs`)
**Issue:** `short_prefix_lens` computes the shown prefix over the IDs only. `resolve` tries an exact `name` (step 2) before an ID prefix (step 3). `validate_name` refuses only full-ID text (32 or 36 characters), so a name of 6 to 31 hex digits is accepted.

Failure scenario:
1. Ref A is named `0195f3a2` (a script names refs by a hash fragment, or a user copies an ID fragment as a name).
2. Ref B has the ID `0195f3a2-…`, and `root list` shows `0195f3a2` as its unique ID.
3. The user copies the shown ID and runs `slicefs root delete <store> 0195f3a2 --gc`. Step 2 matches A by name. A is deleted and the GC frees its data. B, the ref the user selected from the listing, stays.

The same applies to `pin rm`, `root set` and `root unset`.

**What was decided and what is new.** Name before prefix is a recorded decision: 33-RESEARCH Finding 5 ("a name-vs-prefix clash is therefore resolved by the name"), Pitfall 7, the doc comment at `registry.rs:809-810`, and the unit test `resolve_name_before_prefix` (`registry.rs:1684-1692`), which asserts it. The gap is the *display* side. `short_prefix_lens` ignores names, so the listing contract "a prefix that is shown always picks one ref" (`roots.rs:215-216`) does not hold. The research threat "Ambiguous selector deleting the wrong ref" (33-RESEARCH:502) is mitigated only by an "ambiguous" failure, and that failure never fires in this case.

**Fix:** Use one of these:
- (a) In `resolve`, when step 2 finds a name match and the selector is also an ID prefix (at least 6 hex digits) of some ref, return `Ambiguous` with both candidates.
- (b) In `print_refs`, lengthen a shown prefix until it equals no ref's name:

```rust
// in print_refs, after `let lens = registry.short_prefix_lens();`
let names: std::collections::HashSet<&str> = registry.iter().filter_map(|e| e.props.get("name").map(String::as_str)).collect();
let lens: Vec<usize> = registry.iter().zip(lens).map(|(e, mut l)| {
    let hex = e.id.hex();
    while l < 32 && names.contains(&hex[..l]) { l += 1; }
    l
}).collect();
```

(b) keeps the D16 order and closes the listing gap, so it is the fix to apply now. (a) is stronger, because a user may also type a prefix by hand, but it reverses a recorded decision and breaks `resolve_name_before_prefix`. That is an owner call.


**Fix status:** fixed in `0119f8f`. Option (b): `Registry::short_prefix_lens` makes a prefix longer until no ref name (any kind) is equal to it, so `root list`, `pin list` and `id_short` all get it. Name before prefix (D16) and `resolve_name_before_prefix` are unchanged. Tests: `shown_prefixes_are_never_a_name` (unit), `a_name_never_shadows_a_listed_prefix` (CLI, `root delete` of the shown text). Option (a) stays an owner call.

### WR-02: Owner delete leaves the live state in a head that no ref names, and no command can show or name it

**File:** `crates/slicefs-cli/src/roots.rs:373-375`, `crates/slicefs-cli/src/roots.rs:712-715`; `crates/slicefs-cli/src/mount.rs:566-583`, `crates/slicefs-cli/src/mount.rs:272-288`
**Issue:** `root delete <owner>` commits the head with owner NIL. Every later mount opens that head (`docs/user/roots.md:19-22`), takes no root lock (owner NIL), and commits with owner NIL, so no ref moves. `root set dev default` does not change what is mounted: `check_default` only requires *some* default, and the default plays no part in choosing the head.

Failure scenario:
1. The user runs `root set <store> dev default`, then `root delete <store> main` (no `--force` is needed: main is no longer the default and is not the last branch).
2. The user mounts and writes for days. All of this is in the detached head.
3. `root list` shows no ref for it. `root log` needs a ref. `pin add` needs a full hash, and no command prints the current head hash: `root delete` printed only the head *at delete time*, and `stats`, `gc` and `mount` print none.

So the user cannot pin or clone the live state. GC keeps the head today, so no data is lost yet. But once Phase 34 opens the default branch at mount (`mount --root`, #86), nothing holds this state, and the next GC frees it. The `root list` output also misleads: `dev` shows `default`, while the mount serves the old `main` tree.

**What was decided and what is new.** The detached head is accepted: 33-RESEARCH Q1 (`:418`, "the store mounts as a detached head until Phase 34"), CONTEXT [Research OQ1], and `roots.md:19-22`. Not covered by that decision: no command can show or name the detached head, and the `default` flag points at a branch that the mount does not serve.

**Fix:** Use one or more of these:
- (a) Refuse `root delete` of the owner unless `--force`, with a message that the mount keeps the head with no ref, and print the head commit hash so that it can be pinned.
- (b) Add the head to `root list` (a `HEAD` row, or a `head` object in the JSON with the commit and owner) so that `pin add <hash>` and `root clone` have a source.
- (c) Make `root clone` / `pin add --ref` accept a reserved selector `HEAD`.

Record the Phase 34 hand-off: before a mount switches away from a detached head, it must refuse or pin that head.


**Fix status:** not fixed: deferred to Phase 34 by the owner.

### WR-03: On a full disk, the expiry pass makes offline `gc` fail before it frees anything

**File:** `crates/slicefs-cli/src/gc.rs:204-225`; `crates/slicefs-cli/src/roots.rs:330-346` (`open_offline`), `crates/slicefs-cli/src/expiry.rs:98-104`
**Issue:** When one ended ref can be removed and the log is empty, `gc_report` must write before it marks anything:
- `open_offline` creates a new segment file and fsyncs `segments/` (`roots.rs:340-343`);
- `run_pass` makes `roots/` and a lock file and appends a synced `RefDel` (`expiry.rs:98-104`);
- `off.finish()` commits (map nodes and a root segment).

Each step uses `?` or returns the error (`gc.rs:214-219`), so an `ENOSPC` in any of them ends `slicefs gc` before step 3.

Failure scenario: the disk is full, and the store has one pin whose TTL has ended. The user runs `slicefs gc` to free space, and it fails with a write error. The other paths that remove the pin also write: `pin rm`, `root unset … expires`, and a mount start (which also runs `run_pass(...)?`, `mount.rs:635`). The GC itself was built to work on a full disk: it falls back to a partitioned mark and frees by hole punching (`gc.rs:17-22`). The pass, which only adds work, now blocks that path. Before this phase, `gc` on the same store freed space.
**Fix:** Make the pass optional in `gc_report`. On any error from `open_offline`, `run_pass` or `finish`, print `note: expiry skipped: <error>` and continue with roots from a new scan. This is safe in every state: a removal that was written is in the scan, and one that was not keeps its ref, so the roots can only be a superset.

```rust
if ended_ref_exists(&state, now) && state.log.is_empty() {
    let pass = (|| -> Result<(), Box<dyn std::error::Error>> {
        let off = crate::roots::open_offline(store_path, &store_lock, &state)?;
        match crate::expiry::run_pass(&off.meta, store_path, now) {
            Ok(_) => off.finish(),
            Err(e) => { let _ = off.abort(); Err(e) }
        }
    })();
    if let Err(e) = pass { eprintln!("note: expiry skipped: {e}; the GC runs with the refs the store has"); }
    state = scan_store(&segs_dir).map_err(|e| format!("GC refused: the registry did not load: {e}"))?;
}
```

Consider the same "note and go on" handling at mount start, so that a full disk does not also stop the mount that would replay a log.

## Info


**Fix status:** fixed in `dacedce`. `gc_report` runs open, pass and finish as one fallible step; on any error it prints `note: expiry skipped: <error>; the GC runs with the refs that the store has` and continues with a new scan. The pending-log skip and mount start are unchanged. Test: `offline_gc_goes_on_when_the_expiry_pass_fails` (fault: `roots` is a file).

### IN-01: Known point 6: a refusal in `act` leaves one empty write-log segment (judged harmless)

**File:** `crates/slicefs-cli/src/roots.rs:340-343`, `crates/slicefs-cli/src/roots.rs:363-365`, `crates/slicefs-cli/src/roots.rs:454-463`
**Issue:** `open_offline` creates the `NoWal` segment before `act`. When `act` refuses (`put_ref` NotACommit / TargetUnresolved / CheckpointTooLarge, `del_ref` error, or a failed expiry `try_acquire`), `abort()` closes without a commit. The 16-byte header-only segment stays.

Judgement:
- It does not affect correctness. The scan reads it as zero records, and `WriteLog::is_empty` stays true.
- It is removed by the next successful offline command (when the log is empty) or the next mount commit.
- Segments pile up only between commits. A script that loops `pin add <hash>` over many non-commit keys makes one file per refusal. On a store with a pending write log, *every* offline command, successful or not, adds a segment, and none goes until a mount commits.
- The cost is one inode and one extra open per scan, and three retries for readers. It does not grow without bound in normal use.

Also, `docs/user/roots.md:161` ("An error writes nothing") and the delete table header at `:228` are a little too strong. `roots.md:468-472` states the exception for `pin add` only.
**Fix (cheap):** Use one of these:
- In `Offline::abort`, after `shutdown_wal`, read the command's own segment back. Only when it holds zero records, unlink it and fsync `segments/`. An unchanged `registry_epoch()` is not proof that the segment is empty: a failed sync can still leave a record on disk (`store.rs:1659-1663`).
- Or move the commit-object check into `decide`, with a `read_commit` on a read-only chunk-store open, so that `NotACommit` refuses before the open.


**Fix status:** code not changed (kept as recorded). The doc claims were made true in `62c2abb`: a new section of `roots.md`, "What a refused command writes", and each "writes nothing" line points to it.

### IN-02: `root delete` / `pin rm` of a ref that expired in the same command exits 1

**File:** `crates/slicefs-cli/src/roots.rs:438-446`
**Issue:** The user asks to delete X. The pass removes X (the outcome the user wants). The second `decide` then fails with `no ref matches "X"`, and the command exits 1. A script that checks the exit status sees a failure for a delete that happened. This is documented (`roots.md:544-551`) but surprising.
**Fix:** For the delete commands only, treat "the ref named by the first `decide` was removed by the pass" as success. Print the `removed expired ref` note and exit 0.


**Fix status:** not fixed: not in the fix scope (a behavior change of the delete commands).

### IN-03: The pass runs only after the first `decide` succeeds, so a stale expired ref can block its own cleanup by name

**File:** `crates/slicefs-cli/src/roots.rs:431-434`
**Issue:** `decide` runs on the pre-pass registry. If name `x` is on a live branch and on an expired pin, then `root delete x` fails as `Ambiguous` before the pass runs. Retrying gives the same refusal until some *other* mutating command runs the pass. `roots.md:533-536` says the pass runs "at the start of each command that changes the store", which overstates it.
**Fix:** Before refusing, run the pass when the refusal is `SelectorError::Ambiguous` or `NotFound`, then `decide` again. Or reword the doc: "after the command's arguments are accepted".


**Fix status:** not fixed: not in the fix scope. The doc line "at the start of each command" is unchanged.

### IN-04: The high-water time has no repair, and a pass's raise is lost while a log is pending

**File:** `crates/metadata/src/store.rs:1416-1419`, `crates/slicefs-cli/src/expiry.rs:67-76`
**Issue:** Every mount commit raises the high water to the commit clock. One mount on a host with a wrong RTC (for example a VM that boots with a clock years ahead) makes every later pass skip and print the note, until real time reaches that value. TTL pins then never expire. No command resets the high water. Separately, `note_time` from a pass is durable only through a commit, and offline commands do not commit while a log is pending. So `roots.md:592-593` ("Each commit and each pass raises it") does not hold in that state.
**Fix:** Document both limits, and consider an explicit `root clock-reset --to-now` (or a `--force-expiry` flag) as the repair.


**Fix status:** not fixed: the high-water reset is out of scope.

### IN-05: Impossible-state guard: a "bad `expires` never ends" branch that decode and `put_ref` already rule out

**File:** `crates/metadata/src/registry.rs:346-352` (`expires_at`), `docs/user/roots.md:587-588`
**Category:** necessity
**Issue:** `RefEntry::validate` refuses a non-decimal `expires`. It runs in `RefEntry::decode` (`registry.rs:454`) and at the top of `put_ref` (`store.rs:1559`). Every entry that `run_pass` and `ended_ref_exists` see comes from one of these, so the "not decimal, so `None`, so never ends" branch cannot happen. What actually happens with such a record is that the *whole scan fails* (`bad registry record`), and the store does not load. The user doc promises the first behavior.
**Fix:** Keep the defensive `None` if wanted. Change `roots.md:587-588` to say that a bad `expires` value is refused when it is written, and that a store with such a record does not load.


**Fix status:** fixed in `0fb5be8` by a code change, not by the doc change alone. `RefEntry::decode` checks only the layout limits; `validate` (used by `put_ref` and the commands) still refuses a bad value on write. A stored bad value means no end time: the pass prints a note with the repair (`root unset <store> <id> expires`), `root list` shows the value in PROPS, and `root delete` of a default branch with such a value is refused before it writes. The unit assert that decode refuses `expires=abc` was changed on purpose to the new contract. Tests: `a_bad_stored_expires_loads_and_never_ends` (unit), `a_bad_stored_expires_value_never_stops_the_store` (CLI, raw `RefPut`).

### IN-06: `root --json log` leaves truncated JSON on stdout when the walk fails mid-chain

**File:** `crates/slicefs-cli/src/roots.rs:822-852`
**Issue:** The object head and the first rows are written as the walk goes. An error at commit N (for example "is in the store but does not read") returns before `],"pruned":…}`, so stdout holds invalid JSON. The exit code is 1, but a consumer that parses stdout first gets a parse error, not the reason. `roots.md:325-327` describes this only for text output.
**Fix:** Close the object on error, for example `],"pruned":null,"error":"…"}`, or document that stdout is undefined on exit 1 in JSON mode.


**Fix status:** fixed in `28fa98f`. After the first commit, an error closes the object with `"pruned":null,"error":"…"`; the command still exits 1. The output still streams (`write_log` is a writer seam). Test: `json_log_is_whole_after_an_error`.

### IN-07: `println!` panics on a closed pipe (`root list | head -1`)

**File:** `crates/slicefs-cli/src/roots.rs:241`, `crates/slicefs-cli/src/roots.rs:289`, `crates/slicefs-cli/src/roots.rs:500-504`, `crates/slicefs-cli/src/pins.rs:93-97`
**Issue:** Rust ignores SIGPIPE, and `main` does not restore it (no `SIGPIPE` in `crates/slicefs-cli/src/*.rs`). `println!` panics on `EPIPE` ("failed printing to stdout") and exits 101, which is outside the documented exit codes 0/1/2 (`roots.md:658-664`). `run_log` uses `writeln!(out, …)?` and exits 1 instead. So the commands do not agree.
**Fix:** Write through a locked `stdout` with `?` everywhere, and map `ErrorKind::BrokenPipe` to exit 0 in `main`.


**Fix status:** fixed in `0dc0a1a`. The root and pin commands write through `print_line`; `main` maps `BrokenPipe` to exit 0 with no message. The exit table of `roots.md` says so. Test: `a_closed_stdout_exits_0` (a pipe with its read end closed before the start).

### IN-08: `Started` field order contradicts its comment for an implicit drop

**File:** `crates/slicefs-cli/src/mount.rs:495-506`
**Issue:** The comment says `root_lock` is "Dropped after the file system, before `lock` and `store_lock`". `stop()` does that. But an implicit drop of `Started` (a panic between `start` and `stop`, or a future caller that forgets `stop`) drops the fields in declaration order: `lock`, then `store_lock`, then `root_lock`. In that short window an offline command gets the store lock and sees the ref as "mounted". The effect is a false refusal only.
**Fix:** Declare `root_lock` before `lock`, or add `impl Drop` that runs the `stop` order.


**Fix status:** fixed in `e20a2ab`. `root_lock` is declared before `lock` and `store_lock`. No test: the drop order is not observable without a hook.

### IN-09: `RootLock::remove` unlinks a lock file while it is held (latent flock-on-unlinked-inode race)

**File:** `crates/slicefs-cli/src/roots.rs:80-90`, `crates/slicefs-cli/src/roots.rs:122-124`
**Issue:** A process that opened `roots/<id>.lock` before the unlink and waits in `try_with_retry` gets the flock on the unlinked inode after the release. A third process can then create a new file at the same path and lock it too, so there are two "holders". Today the store lock serializes every taker except `root list`'s `is_held`, which is harmless. But Phase 35 (`ctl/` on a mounted store) relies on this lock without the store lock.
**Fix:** After a successful lock in `try_acquire` / `try_acquire_existing`, compare `fstat(fd).ino` with `stat(path).ino`, and retry the open when they differ (the usual lock-file pattern).


**Fix status:** not fixed: the Phase 35 lock-file race is out of scope.

### IN-10: The lock error is mapped by substring match

**File:** `crates/slicefs-cli/src/roots.rs:417-427`
**Issue:** `text.contains("is in use")` decides whether to replace the message. A store path that contains that phrase, or a later rewording in `header.rs:795`, changes the result without warning.
**Fix:** Have `lock_offline` return a distinct `io::ErrorKind` (for example `WouldBlock`, or a custom error type), and match on that.


**Fix status:** not fixed: the "store in use" text match is out of scope.

### IN-11: Test gaps: no CLI test of protocol C's "not whole" refusal, of the command pass on a pending log, or of the order inside `run_delete`

**File:** `crates/slicefs-cli/tests/pin_expiry_tests.rs:416-457`, `crates/slicefs-cli/tests/pin_expiry_tests.rs:724-782`, `crates/slicefs-cli/tests/root_commands_tests.rs:1129-1212`
**Issue:** All test bodies in both binary test files and in the new `registry.rs` / `commit_tests.rs` tests were read. No test was found that cannot fail: each one asserts on-disk state (segment listing, checkpoint bytes, the scan) and was checked by mutation in the SUMMARY files. The gaps are these:
- (a) `pin_add_refuses_bad_targets_and_writes_nothing` covers `NotACommit` only. No binary test removes an object of a commit's closure and checks the `is not whole in the store` refusal (`TargetUnresolved`), which is the core of protocol C offline.
- (b) `offline_gc_skips_the_pass_while_a_write_log_is_pending` covers `gc`. No test covers a *root/pin* command whose pass removes a ref on a store with a pending log. Such a test would check that the `RefDel` is kept beside the log, that nothing is committed, and that the removal survives the next mount's replay and commit.
- (c) The crash-state test builds states A, B and C with the library, not from `run_delete` (acknowledged in 33-06). A reorder of steps (b) and (c) inside `run_delete` is caught only because `del_ref` refuses the default, and no failpoint proves the real order.
- (d) The `try_acquire` guard in `act` cannot be tested (also acknowledged).

**Fix:**
- (a) Seed, move on, delete one chunk file of the old commit's `a.bin` pack entry (or punch it), then run `pin add <old hash>`. Assert exit 1, `not whole`, and an unchanged registry.
- (b) Reuse `leave_a_crash_log`, plant an ended pin, run `root create`, assert that the pin is gone from the scan, that `!state.log.is_empty()` still holds, and that the old segments exist. Then `reload_and_replay` and assert that the pin is still gone.
- (c) Add a `#[cfg(test)]` hook in `run_delete` that stops after each step, and drive it from a unit test.


**Fix status:** (a) and (b) added in `b00e084`: `pin_add_refuses_a_commit_that_is_not_whole`, `a_command_removes_an_ended_pin_beside_a_pending_log`. Each fails under one mutation (no closure walk; a commit with a pending log). (c) not done: it needs a `#[cfg(test)]` hook inside `run_delete`. (d) cannot be tested, as recorded.

---

_Reviewed: 2026-12-01T02:28:48Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
