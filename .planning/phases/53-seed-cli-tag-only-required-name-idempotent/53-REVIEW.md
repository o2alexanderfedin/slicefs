---
phase: 53-seed-cli-tag-only-required-name-idempotent
reviewed: 2026-12-16T09:13:08Z
depth: standard
files_reviewed: 23
files_reviewed_list:
  - crates/slicefs/src/seed.rs
  - crates/slicefs/src/import.rs
  - crates/slicefs/src/rehash.rs
  - crates/slicefs/src/open.rs
  - crates/slicefs/src/store_create.rs
  - crates/slicefs/src/header.rs
  - crates/slicefs/src/test_flow.rs
  - crates/slicefs/src/backend/dir.rs
  - crates/slicefs/src/content.rs
  - crates/slicefs/Cargo.toml
  - crates/chunk-store/src/hash_only.rs
  - crates/chunk-store/src/engine.rs
  - crates/chunk-store/src/lib.rs
  - crates/metadata/src/names.rs
  - crates/storage-engine/src/store.rs
  - crates/storage/src/shared_dir.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/cmd/offline.rs
  - crates/slicefs-cli/src/cmd/store.rs
  - crates/slicefs-cli/Cargo.toml
  - crates/slicefs-cli/tests/flusher_tests.rs
  - crates/slicefs-cli/tests/seed_repeat_tests.rs
  - scripts/docker-linux-test/seed-flow.sh
findings:
  critical: 0
  warning: 6
  info: 6
  total: 12
  necessity: 1
status: issues_found
fix_status:
  fixed: 9
  skipped: 3
  fixed_at: 2026-12-16
---

# Phase 53: Code Review Report

**Reviewed:** 2026-12-16T09:13:08Z
**Depth:** standard
**Files Reviewed:** 23
**Status:** issues_found

## Summary

Scope: `git diff origin/develop...HEAD -- ':!.planning'` on `feature/53-seed-tag-only` (head `0980dd2d`, the merge of develop). The review read the source files in full or in their changed regions. It also read the docs diffs of `store-format.md`, `refs.md` and `limits.md`, and the script helper. Of `seed_repeat_tests.rs`, it read the helpers and the repeat tests. Of `rehash_tests.rs`, it read the live-writer, replay and refusal tests only to check coverage, so that file is not in the list above. It also read code outside the diff that the new code calls: `mount_target::recover_pending_log`, `mount.rs` (the start of a writable mount), `RefMap::list/info/end_dead`, `expiry::sweep` and `publish_snapshot_tag`.

Checks that were run on this head:
- `cargo check --workspace --all-targets`: clean.
- `cargo test -p chunk-store --lib hash_only`: 13 passed.
- `cargo test -p slicefs-cli --test seed_repeat_tests --test tar_import_tests`: 21 and 22 passed.
- `scripts/time-inventory.sh --gate`: exit 0, with `fixed-wait=0` and `unmarked=0`. The new `wait_for` poll carries its `real time: event poll` marker.
- No `seed` call in `scripts/`, `.github/`, `benchmarks/` or `docs/` misses `--name`. The `prolly-bench seed` hits belong to another binary.
- Owner text rules: the diff has no home paths, no e-mails, no legal or licensing text and no work-side project names. The `ghcr.io/...` image path was already on develop.
- Store format 11: the `store-format.md` diff changes only the text of the command flow. No header line, space or record layout changes. The lock files already existed beside the spaces, and a new store now makes them at once.

These areas were verified and have no finding:
- **Merge fix of `read_many_into`.** Its only caller is `FileReader::read_into` (`file.rs:559`). Nothing that `fill`, `build_tree`, `ViewSink::file_data` or the metadata maps reach calls `FileReader::read*` on a hash-only front. `ViewSink` reads only manifest nodes through `FileReader::open` and `for_each_entry`.
- **Publish race.** The engine `NameTaken` becomes `Io(AlreadyExists)` in `publish_snapshot_tag` (`engine.rs:600-603`), which is what `publish_root` expects.
- **Damaged-tag paths.** `look_tag` returns `Failed` for a note or a commit object that does not read, and `NameTaken` for a tombstone or a pin. `seed_repeat_tests` covers both.
- **`--dry-run` writes nothing new.**
  - No recovery runs (`rehash.rs:336-338`), and no `<dst>` is made.
  - It still writes the hold lease records of `hold_live` in the source, as on develop.
  - A store from an older release that has no lock files still gets them on the first locked read. The new docs claim this only for a store that `store create` makes, which is correct.
- **Replay.** `recover_src` uses the same `RecoverOpts` defaults as `root keep` and `root commit` (`roots.rs:363-371`, `roots.rs:635-643`). It maps a busy branch to `msg_in_use` through the exact `busy_text` of `open.rs:81`.

Main concerns:
1. A seed repeat can report success for a tag that was deleted during its hash-only pass.
2. Rehash writes the source before it checks `<dst>`.
3. A live writer on a branch with no commit gets past the "in use" refusal of rehash.
4. The new lease read treats a read error as "no lease".
5. The hash-only scratch is a fixed shared folder.
6. The flusher test change turns a failed wait into an abort of the whole test binary.

## Fix status

The fixes are on `feature/53-seed-tag-only` (not pushed), one commit for each finding.

| Finding | Status | Commit | Evidence |
|---|---|---|---|
| WR-01 | fixed | 11bc7d97 | `repeat` reads the name again after the pass; the tag of the name then decides. A deleted tag gives `the tag N was deleted while this command ran; nothing was made`. The compare is by tree, not by commit key, so a tag that is deleted and made again with the same tree is a success. New test `seed_repeat_tests::a_tag_deleted_during_a_repeat_is_an_error`: it failed first (the repeat returned Ok), then passed. Docs: one row in `docs/user/README.md`, `docs/design/refs.md` and `docs/releases/whats-new.md` (follow-up commit), and one sentence in `refs.md` (af:plain; docs-check `same-facts` ok, `pages` ok). |
| WR-02 | fixed | 510a7b8c | A real run classifies `<dst>` (and returns for a done copy) before `needs_recovery`/`recover_src`. The step 1 comment and the module text say this order. New test `rehash_tests::a_refused_or_done_dst_leaves_a_pending_log_of_the_source`: it failed first (the refused run made a recovery commit), then passed. Now more work runs between `classify_dst` and `create_copy` (the recovery, the holds, the reads). `create_copy` is create-once: a header that is made in that time gives `AlreadyExists` and nothing is overwritten. |
| WR-03 | fixed | 08799a6a | New `RefMap::branch_names` (every branch-space name, also one with no commit) and `RefMap::end_dead_branches` (by engine name). `needs_recovery`, `recover_src` and `branch_with_writer` go by name, not by `RefInfo`. New test `rehash_tests::refuse_while_a_live_writer_holds_a_branch_with_no_commit` (the branch of this host on a tag-only store, and another branch): it failed first ("the run is refused, but it ran"), then passed. A side effect: a holder `tmp/<node>` that is left with no commit and a lease is now seen by its name. A rehash of that copy from another machine is refused until the lease ends. |
| WR-04 | fixed | 546c43b9 | New `RefMap::branch_leased`: `NotFound` is no lease, and any other error is returned. `is_leased` now returns `Result`, so `branch_with_writer`, `needs_recovery`, `end_leases` with no journal home, `stats` and `root list` stop reading a failed read as "no lease" (the change was small). New test `names_tests::a_lease_record_that_does_not_read_is_an_error`. |
| WR-05 | fixed | 4ab3c742 | `repeat` makes one folder for each run with `tempfile` (prefix `slicefs-seed-repeat-`, mode 0700), in the scratch option, or else in the temp folder itself. The folder drops after the fronts, at the end and on an error. The `tempfile` default mode was 0755 here, and the new test found it. RAM and disk use do not change. New test `seed_repeat_tests::a_repeat_keeps_its_nodes_in_a_private_folder_of_its_own` (one folder with mode 0700 during the pass; the folder is empty after a success and after an error). Docs: `README.md` and `limits.md` (af:plain; docs-check ok). storage-inventory: a host-local rule for `repeat`. The walk spill folder `slicefs-seed` of every seed is not new in this phase, and `limits.md` already lists it, so it stays. A SIGKILL leaves the folder (no `Drop` runs), and the docs say so. |
| WR-06 | fixed | 5ee4068a | One deadline for each test, `Events::start()`, right after the 60 s watchdog. `EVENT_LIMIT` is 50 s. `wait_for`, `recv` and the hook parks (`Events::park`) end at the deadline with a failed assert or panic that names the event. A park never goes on by itself. Dropping `go` on a failure works as before. Two throwaway mutations ended as a normal `test result: FAILED` (exit 101), with no abort: (1) the gate held over the commit wait in `a_queued_commit_is_seen` failed at 50.13 s with "the commit returns after the gate is released: timed out ..."; (2) no `go` for the parked step in `shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends` failed at 50.01 s with "the commit ends: timed out ...", and the park panicked in the flusher thread with its own name. Not changed, because they do not cover the pre-gate sync of a commit: the 10 s "the flusher step is parked" wait of `shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends` (the commit thread is not started yet), and `all_writers_ok(.., 10 s)` in `all_writers_throttled_while_a_commit_waits_flusher_paused` and `..._flusher_in_a_step` (the commit has returned, and a flusher step makes no store sync). |
| IN-01 | fixed | 799f87e2 | Text only: a holder with no commit (the copy of a source with no ref) is removed only by a rerun. The module text, `Holder::of` and `delete_holder` say this. |
| IN-02 | skipped | - | A design change: it changes which refs a copy keeps (`KEPT` keeps expired temporary branches on purpose), or what `changed_refs` accepts. This is for the owner to decide. |
| IN-03 | skipped | - | A behaviour and design change: it would turn a failed read into "no note" (against the rule of WR-04, a failed read is an error), and the paging or tree-to-tag index is new design. |
| IN-04 | fixed | 62fd3eae | Each hash-only const has its own doc line. `hash_only_sync_and_close_do_nothing_and_publish_is_an_error` now checks that `read_many_into` is refused with "has no batched read". |
| IN-05 | fixed | 8c58206d | `msg_src_busy` is now `rehash cannot take the shared store lock of SRC: WHY`. WHY (the text of `lock_read_mount`) says what holds the lock and to run the command again. No test or doc had the old text. |
| IN-06 | skipped | - | A necessity finding that changes the interface between seed and import (the caller of `repeat` would pick `Keep`). It removes code, so it is a scope decision for the owner. |

Checks after the fixes, all run in this worktree:
- `seed_repeat_tests` 23, `rehash_tests` 60, `lease_tests` 18 (1 ignored), `flusher_tests` 28, `tar_import_tests` 22, `temp_branch_tests` 17 (1 ignored), `mount_roots_tests` 11, `cli_error_tests` 5, `count_free_tests` 1, `engine_layout_tests` 17, `pin_expiry_tests` 14, `metadata names_tests` 11, and the `chunk-store --lib hash_only` units 13: all pass.
- `scripts/time-inventory.sh --gate`: exit 0 (`fixed-wait=0`, `unmarked=0`).
- `bash scripts/storage-inventory.sh --gate`: exit 0 (the self-test also passes).
- `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22 kept=20 retired=2 pending=0`.
- `scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`.
- `cargo test -p slicefs --lib` 559 and `cargo test -p metadata --lib` 177: all pass.
- No text of `scripts/` or `.github/` names the changed texts or the folder `slicefs-seed`.
- All of these checks ran on macOS only. No Linux Docker run was made.
- Store format 11 does not change. There is no new record or layout. The per-file memory bounds do not change.

## Narrative Findings (AI reviewer)

## Warnings

### WR-01: A seed or import repeat reports "nothing was made" for a tag that was deleted during the hash-only pass

**File:** `crates/slicefs/src/seed.rs:303-305`, `crates/slicefs/src/seed.rs:363-393`
**Issue:** `new_root` reads the name once with `look_tag` (line 303). It then runs the full hash-only build in `repeat`, which reads the whole source and can take hours on a big tree. After the tree compare (line 386), it prints `same_tree_note` and the line of `info.id` (lines 390-391) and returns `Ok`. Nothing reads the name again, and the pass takes no hold on the tag. The writer path has its own race step in `publish_root`. The repeat path has none.
**Failure scenario:** A delivery job runs `slicefs seed STORE SRC --name rel-5` again (a repeat). While the hash-only pass runs, an operator runs `slicefs root delete STORE rel-5`. The seed exits 0 and prints `ID rel-5` and "tag rel-5 exists with the same tree; nothing was made", but no live tag `rel-5` exists. The next step of the job (`root clone STORE rel-5 ...`) fails. The job's contract, "exit 0 means the tag NAME is there with this tree", is broken.
**Fix:** After the compare, read the name again and require the same tag. After a delete, the tombstone holds the name, so `look_tag` gives `Taken`. Map that case to a "deleted" text, not to "taken by another tree".
```rust
// in repeat(), after check_view(...):
match crate::open::ref_map(app, store)?.look_tag(engine_name)? {
    TagLook::Tag(now, _) if now.commit_key() == info.commit_key() => {}
    TagLook::Tag(..) => return Err(taken_text(engine_name).into()),
    TagLook::Free | TagLook::Taken => {
        return Err(format!("the tag {} was deleted while the seed ran; nothing was made", crate::roots::printable(engine_name)).into())
    }
}
```
The best fix is a hold on the tag for the duration of the pass (`Reader::open_tag(.., true)` plus `RenewThread::start_hold`).

### WR-02: Rehash recovers (writes) the source before it checks `<dst>`, so a refused run has already changed `<src>`

**File:** `crates/slicefs/src/rehash.rs:293`, `crates/slicefs/src/rehash.rs:335-345`, `crates/slicefs/src/rehash.rs:386-396`
**Issue:** `recover_src` runs at lines 335-339. It ends dead leases (`RefMap::end_dead`), replays write logs and commits on the source. All the `<dst>` checks come after it: `classify_dst` at line 386 (not a copy, or other options) and the `Dst::Done` early return at lines 388-396. The comment at line 293, "Step 1: the checks. Nothing in this part writes either store", is no longer true. A refused run returns before the report, so the line "The source store got the recovery commit of N branch(es) first" is never printed. The `Dst::Done` return also gives no hint of the recovery commit. The two rehash tests with a pending log (`rehash_tests.rs:475`, `:682`) are a successful run and a dry-run. No test combines a pending log with a refusal.
**Failure scenario:** An operator runs `slicefs rehash --to sha256 src /data/backup`, where `/data/backup` is an unrelated directory (a typo). The source has a write log from a crashed temporary mount. The run fails with "exists and is not a copy of src". By then, the temporary branch of the source already has a new recovery commit, and a dead lease is ended. Nothing reports these changes, so a refusal hides a state change of the source.
**Fix:** `classify_dst` needs only `node`, `target`, `target_profile` and `tree_salt`, which are all known by line 321. For a real run, call it (and the `Dst::Done` return) before `needs_recovery`/`recover_src`. Then a refusal about `<dst>` writes nothing, and the line 293 comment is true again up to the recovery.

### WR-03: A live writer on a branch with no commit gets past the "in use" refusal of rehash

**File:** `crates/slicefs/src/rehash.rs:637-647`, `crates/slicefs/src/rehash.rs:662`, `crates/slicefs/src/rehash.rs:341-345`, `crates/slicefs/src/rehash.rs:701-704`
**Issue:** A writable mount does not take the store lock. It holds only the lease of its branch, and only the read-only path takes `lock_read_mount` (`mount.rs:1073`). A mount on a branch that is not in the store makes the branch with a lease and no commit (`mount.rs:1006-1011`, `:1056-1058`). It writes until its first timed commit. For such a branch:
- `RefMap::info` returns `None` (`names.rs:835-838`, `NotFound` with no head). So `RefMap::list` leaves the branch out.
- `needs_recovery` adds only the host branch, with `info: None`. Its journal is "in use", so `requests` is 0.
- `recover_src` sends only entries with `info.is_some()` to `end_dead` (line 662), so no refusal comes from there.
- `branch_with_writer` (line 597-601) lists refs, so it does not see the branch either.
- `read_branch` gives `head: None`, so the run takes the "no host branch" path. It copies the tags and reports "done".

A branch of another host with no commit is not looked at at all. The dry-run says for the host branch "a real run refuses if its writer (a mount) is live" (line 703), but the real run does not refuse.
**Failure scenario:** A store has only tags (`store create` plus `seed --name`, the new normal flow). A user mounts it writable and copies files in, so the host branch is new and has no commit yet. In a second shell, the user runs `slicefs rehash --to sha256 S S2`. The run completes and says the copy is done. The files that the mount holds are not in `S2`, and the user moves to `S2`. If the mount commits during the copy, `changed_refs` stops the run, but only after the whole copy. The promised refusal ("A branch of SRC that a live mount holds is in use, and the command is refused", the `cli.rs` Rehash help) never comes.
**Fix:** Check the lease by engine name, not by `RefInfo`. For each `Recover` with `leased` (also with `info: None`), call `refs.store().branch_writer(&r.branch)`, or the `end_dead` rule on the name. Refuse when the writer is live. In `branch_with_writer`, list the branch-space names (`each_name`) and not `refs.list`, so that a leased branch with no commit counts too.

### WR-04: The new lease read in `needs_recovery` treats a read error as "no lease"

**File:** `crates/slicefs/src/rehash.rs:645` (new); `crates/metadata/src/names.rs:894-896` and `crates/slicefs/src/rehash.rs:597-601` (already on develop)
**Issue:** The new line 645 computes `leased` as `refs.store().branch_leased(&branch).unwrap_or(false)`. `Store::branch_leased` returns `Err(NotFound)` for a branch with no record, which correctly means "no lease". It returns any other `Err` for a real read failure: an S3 5xx or timeout, EIO, or a damaged branch record. The new code turns each of these into "no lease", so the dead-lease end and the live-writer refusal of `recover_src` are skipped. The second guard (`branch_with_writer` through `RefMap::is_leased`) has the same `unwrap_or(false)`, but it was already on develop. This phase makes the refusal a promise of the CLI help.
**Failure scenario:** An S3 store has a branch that a mount on machine B holds. On machine A, `rehash` gets a transient error on the branch record in both reads. The run goes on and copies while B writes. A commit of B during the copy stops the run at `changed_refs` (line 963), but only after the whole copy. Writes of B that are not committed until after the run are missing from a copy that the user believes is complete.
**Fix:**
```rust
let leased = match refs.store().branch_leased(&branch) {
    Ok(l) => l,
    Err(storage_engine::Error::NotFound) => false,
    Err(e) => return Err(format!("the lease of the branch {shown} cannot be read: {e}").into()),
};
```
Apply the same `match` in `branch_with_writer` in place of `is_leased`.

### WR-05: Each seed repeat makes the fixed shared folder `$TMPDIR/slicefs-seed` and puts a full metadata copy of the tree in it

**File:** `crates/slicefs/src/seed.rs:379-380`, `crates/chunk-store/src/hash_only.rs:93-104`, `crates/chunk-store/src/hash_only.rs:124-137`, `crates/chunk-store/src/hash_only.rs:160-164`
**Issue:** The folder name `slicefs-seed` was already on develop, but the walk made it only lazily, when it spilled (`spill_map.rs:169`). This phase adds two things. Every repeat now makes the folder eagerly with `create_dir_all`. The hash-only node front (`Keep::All`) then writes one file per metadata node into it, with default modes (0755 folders, 0644 files). `store_view` (seed.rs:508-510) avoids a fixed shared folder on purpose ("no fixed shared folder is made for it"), but the new code does not. Before this phase, a small seed never made the folder. Now every repeat makes it.
**Failure scenario:**
- **Multi-user host.** User A's first repeat makes `/tmp/slicefs-seed` with mode 0755. User B's repeat of a valid seed then fails with `Permission denied` at `Kept::new`, so a repeat that must exit 0 exits 1.
- **Pre-planted folder.** If another local user makes `/tmp/slicefs-seed` first, `create_dir_all` uses it. That user can then read the node files of the seeded tree: every file name, mode, uid and size.
- **Kill or Ctrl-C.** SIGINT and SIGKILL run no `Drop`, so the full metadata copy stays in `slicefs-hash-only-<pid>-<n>`. Nothing removes it. On a host where `/tmp` is tmpfs, it uses RAM until the next reboot.

`docs/user/limits.md` says that the folder is removed at the end. It does not say where the folder is, and it does not cover the kill case.
**Fix:** Do not use a fixed shared name. Make a private folder that is new for each run, with `tempfile::Builder::new().prefix("slicefs-hash-only-").tempdir_in(base)` (mode 0700). Use `opts.scratch` when it is given, else `std::env::temp_dir()` itself, as `store_view` does. In `limits.md`, say where the folder is and that a killed run leaves it.

### WR-06: Flusher tests: a failed wait now aborts the whole test binary, and the bounds that remain are not consistent

**File:** `crates/slicefs-cli/tests/flusher_tests.rs:95-105`, `:746-749`, `:792`, `:796`, `:809`, `:825-827`, `:866`, `:879`, `:922`, `:945`, `:961-963`, `:993`, `:1113`, `:1148`, `:1159-1165`
**Issue:** The change replaces bounded waits that gave a named assert failure (`recv_timeout(10 s)`, `wait_until(10 s)`) with a bare `recv()` and with `wait_for`. The test watchdog is the only bound left. It calls `std::process::abort()` (line 69), which kills every other test in the same binary, and it prints only "FLUSHER watchdog: no finish after 60 s".
- `wait_for` has a 60 s limit (`EVENT_LIMIT`), the same as the watchdog of every caller. The watchdog starts earlier, so it always fires first, and the assert at line 100 can never run. The comments at lines 741-744 and 1155-1158 say "no time limit", but the actual limit is an abort at 60 s.
- The bounds that remain are not consistent:
  - In `shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends`, line 796 keeps `parked_rx.recv_timeout(10 s)` for "the flusher step is parked".
  - In `all_writers_throttled_while_a_commit_waits_flusher_in_a_step`, the same event (line 1148) is unbounded because "its splice is real I/O time".
  - `all_writers_ok(&rx, 4, 10 s)` at lines 1113 and 1165 still waits 10 s for writers that resume only after a flusher step does the same real I/O.
- The parked hooks (`go.recv()`, lines 792, 866, 922, 993) used to end by themselves after 30 s. Now they wait until their sender drops.
**Failure scenario:** On a loaded CI runner, a commit sync takes 30 s in `a_queued_commit_is_seen`. The test does not fail with a message. The binary aborts after 60 s and loses the results of every other flusher test, so the PR shows a crashed test binary and not a named failure. In another run, the slow sync (26 s was seen) falls inside the `all_writers_ok(.., 10 s)` window and gives the same flake at a new line. Commit `d34ad3b5` says that the cause of the 26 s is "not measured". The owner rules say to cure causes, not timeouts, and that a flake seen once gets a fix or an issue the same day.
**Fix:** Give `wait_for` and each `recv()` a limit clearly below the watchdog, for example 45 s with a 60 s watchdog, so that a slow run fails with a named assert and the binary does not abort. Use that same limit at lines 796, 1113 and 1165. Record the measured cause of the slow sync in #665, or open an issue for it.

## Info

### IN-01: The text about the holder of a copy is not exact for an empty source

**File:** `crates/slicefs/src/rehash.rs:84-87`, `:1005-1015`
**Issue:** The module text says a holder left by a crash "is expired, so the next expiry pass of the copy removes it". For a source with no ref, there is no switch commit. The holder `tmp/<node>` then has a lease record and no commit, so it has no note. `RefMap::info` returns `None` for it (`names.rs:835-838`), and `expiry::sweep` never lists it.
**Failure scenario:** `rehash` of a new, empty store crashes after `sys/rehash-done` and before `delete_holder`. Nobody runs the same rehash command again. The empty branch record `tmp/<node>` stays in the copy forever, because no expiry pass sees it. This contradicts the module text.
**Fix:** Say in the text that only a rerun removes a holder with no commit. Alternatively, let `delete_holder` also run on the first writable open of a done copy.

### IN-02: A copy of an expired temporary branch makes a full run fail when a writable mount starts beside it

**File:** `crates/slicefs/src/rehash.rs:583-587`, `:963-972`; `crates/slicefs/src/mount.rs:1138-1150`
**Issue:** `KEPT` now includes temporary branches, also expired ones. The start of each writable mount runs `expiry::sweep`, which deletes expired temporary branches. A writable mount takes no store lock, so it can start while a rehash runs. The hold keeps the data, but `changed_refs` sees the deleted ref only after the whole copy.
**Failure scenario:** A store has a temporary branch that expired yesterday. During a 2-hour rehash, a user mounts another branch of the store writable, which `branch_with_writer` checked only at the start. The mount start removes the expired branch. The rehash fails at the end with "the refs of src changed while the copy ran", and the copy must be removed and made again.
**Fix:** When the refs are listed, skip temporary branches whose `expires <= now`. The expiry pass of the copy would remove them anyway. Alternatively, let `changed_refs` accept a gone ref that had expired at the start of the run.

### IN-03: The note lookup of a new tag lists every tag and can fail the seed after its data is written

**File:** `crates/slicefs/src/seed.rs:316`, `crates/metadata/src/names.rs:1093-1110`
**Issue:** `oldest_tag_of_tree` now runs for every seed with a new name. The old `same_tree_root` ran only for unnamed seeds. The new lookup loads the full tag listing into a `Vec` (with notes) and opens a reader of each tag until one matches. A new tree matches none, so it reads every tag. An error of `list` fails the seed through `?` after the packs are written, although the result is only an informative note.
**Failure scenario:** On an S3 store with many release tags, a new seed writes all its data. Then the tag listing gets a transient error inside `oldest_tag_of_tree`. The seed fails with exit 1 and makes no tag, and its packs wait for the collector. The job seeds the whole tree again, and the only gain would have been a note.
**Fix:** Treat a lookup error as "no note", and log it. Later, page the listing, or keep a tree-to-tag index.

### IN-04: The doc comment of `HASH_ONLY` is on the wrong const after the merge, and the new arm has no test

**File:** `crates/chunk-store/src/engine.rs:57-59`, `:712`
**Issue:** "The text of a call that needs the writer, on a hash-only front." is now on `HASH_ONLY_BATCH`, and `HASH_ONLY` has no doc. No test calls `read_many_into` on a hash-only front.
**Failure scenario:** A later change makes a hash-only path call `FileReader::read`, for example a seed `--tar-view` repeat that builds the view. Nothing tests the refusal arm, so the change shows only as a runtime error in the field: "a hash-only chunk store has no batched read".
**Fix:** Give each const its own doc line. Add `assert!(h.read_many_into(&[node], 1 << 20).is_err())` to `hash_only_sync_and_close_do_nothing_and_publish_is_an_error`.

### IN-05: The text of `msg_src_busy` still names causes that this phase removed

**File:** `crates/slicefs/src/rehash.rs:190-192`
**Issue:** The doc now says the message is only for a failed store lock. That lock fails only when a command with the exclusive lock runs (`header.rs:1102-1105`). The text still says "has changes that are not committed or a mount writes it: commit and unmount first".
**Failure scenario:** `slicefs gc S` runs while the user starts `slicefs rehash --to sha256 S S2`. The user is told to commit and unmount, but nothing is mounted or uncommitted. The real cause is a running gc, and the right action is to wait for it.
**Fix:** Use a text such as `"{src} is in use by a command that holds the store lock (for example gc): run rehash again when it ends ({why})."`.

### IN-06: Phantom requirement: a seed repeat with `--tar-view` keeps manifest nodes that nothing reads

**File:** `crates/slicefs/src/seed.rs:375-378`, `crates/slicefs/src/seed.rs:507`
**Category:** necessity
**Issue:** `repeat` picks `Keep::Nodes` for the content front when `opts.tar_view` is set, so that a view can read manifest nodes. For a seed, `fill` builds no view on a hash-only front (`opts.tar_view && !cs.is_hash_only()`, line 507). No other code in `fill`, `seed_tree` or `Apply` reads a manifest back. Import needs `Keep::Nodes` (`ViewSink::file_data`), and the shared `repeat` serves both commands.
**Failure scenario:** A repeat of `seed --tar-view` over a tree of a million files writes a million manifest files to host scratch that nothing reads. They add to the scratch problems of WR-05.
**Fix:** Let the caller of `repeat` give the `Keep`. A seed gives `Keep::Nothing`, and an import gives `Keep::Nodes` when it has `--tar-view`.

---

_Reviewed: 2026-12-16T09:13:08Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
