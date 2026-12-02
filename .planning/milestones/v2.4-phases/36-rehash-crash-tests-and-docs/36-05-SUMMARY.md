---
phase: 36-rehash-crash-tests-and-docs
plan: 05
subsystem: docs
tags: [docs, registry, commits, refs, store-format, OPS-03]
status: complete

requires:
  - phase: 36-rehash-crash-tests-and-docs
    provides: "36-01 rehash parent remap, 36-02 scrub over refs, 36-03 and 36-04 ref actor and crash results, c394c24 pruned-parent read"
provides:
  - "docs/design/registry.md: commits, refs, the registry, GC roots, locks, temp refs and expiry, the ctl/ spool, rehash and scrub over refs, crash tests, limits and later work"
  - "docs/design/store-format.md: byte layouts of the commit object, the registry entry, the registry checkpoint and the RootUpdate payload; roots/<id>.lock and ctl/"
  - "write-log.md, docs/user/limits.md, docs/design/limits.md, README.md: links to registry.md and the fixes that the code made necessary"
affects: [OPS-03, SC3]

tech-stack:
  added: []
  patterns:
    - "Each layout table made field by field from its encode function and tied to its round-trip test"

key-files:
  created:
    - docs/design/registry.md
  modified:
    - docs/design/store-format.md
    - docs/design/write-log.md
    - docs/user/limits.md
    - docs/design/limits.md
    - README.md

key-decisions:
  - "The layouts are a new section '## Commits and refs (store format 9)' before '## Format policy', not under '### Root record', which is inside the prolly 'Metadata maps' section"
  - "ref-scale.md measured the registry size (768,900 bytes, 80 with 1 ref) with checkpoint version 1; the docs now give the version 2 size (768,907) and keep the measured times; ref-scale.md (a dated record, not in the file list) is not changed"
  - "'A store has one live root' is now 'one head' plus the exact mount rule of the store lock: a store that this release can only read mounts with a shared lock, so more than one such mount can run"
  - "No product code changed: every difference found was a doc fault"

requirements-completed: [OPS-03]

metrics:
  duration: about 2 h 30 min
  completed: 2026-12-01

actuals:
  tokens: 18600
  tasks: 2
  commits: 3
plan_head_before: 27cfa18e616273b16156080e81eebb5d99717936
plan_head_after: 566bb8e6ab91ca2dcd506c92af5443d77e9f5a0c
---

# Phase 36 Plan 05: Registry design doc and store-format layouts Summary

**A new `docs/design/registry.md` describes commits, refs, the registry, GC roots, locks, temp refs and expiry, the `ctl/` spool, rehash and scrub over refs, the crash tests and the limits. `store-format.md` has the byte layout of the commit object, the registry entry, the checkpoint and the `RootUpdate` payload, plus `roots/<id>.lock` and `ctl/`. Each fact was checked against the code. The check found seven faults in the docs as they were and no code fault.**

## Branch and commits

Branch `feat/phase-36-plan-05`, from `origin/develop` at `27cfa18` (the launch message named it; the plan text names `docs/phase-36-registry`). Not pushed.

| Task | Commit | Content |
|------|--------|---------|
| 1 (tracer) | `0db99ee` | `store-format.md` "Commits and refs (store format 9)": the five layout subsections; `registry.md` title, status line and outline |
| 2 | `61c7e7f` | `registry.md` in full; `write-log.md`, both limits docs and `README.md` |
| review | `566bb8e` | three fixes of the new text after a review (owner and default delete rule, name check, payload list) and `--wal-strategy` in "Write-behind" |
| - | the commit after `566bb8e` | this SUMMARY |

## What was built

- `docs/design/registry.md` (10 `##` sections): Commits, Refs, The registry, GC roots, Locks, Temporary refs and expiry, Live operations, Rehash and scrub, Crash tests, Limits and later work. It links `store-format.md` for the bytes, `docs/user/roots.md` for the commands, `chunk-store.md` "GC" for the free-in-part rule, `scrub.md`, `ref-scale.md` and `write-log.md` "The ref actor". It does not repeat the user guide.
- `docs/design/store-format.md`, new section "Commits and refs (store format 9)" with `### Commit object`, `### Registry entry`, `### Registry checkpoint`, `### RootUpdate record` and `### Ref files in the store`. Every table has offsets. No format change: format 9 stays.
- `docs/design/write-log.md`: links in "Segment records (format 9)"; the fixes in the list below.
- `docs/user/limits.md` "Mounts and refs" and `docs/design/limits.md` "Roots and refs" and its Summary table: links and fixes.
- `README.md` line 10: a link to `docs/design/registry.md`.

## Doc faults found and fixed (the code was right in each case)

1. `docs/design/limits.md` said "A store has one live root. One mount at a time can use a store" and had the Summary row "Live roots per store: 1 (one mount per store at a time), mount lock". A store has one head (the last `RootUpdate`), many GC roots, and the mount rule comes from the store lock. `lock_read_mount` (`crates/slicefs-cli/src/header.rs:800`) takes a shared lock, so two mounts of a store that this release can only read can run at the same time. Fixed in both limits docs.
2. `docs/user/limits.md` and `docs/design/limits.md` gave the registry of 10,000 refs as 768,900 bytes (80 with 1 ref). That number was measured with checkpoint version 1 (fixed part 6 bytes, `feb5136^:crates/metadata/src/registry.rs:601-604`). Version 2 (`registry.rs:736-738`) has 13, so the same refs give 768,907 bytes (87 with 1 ref). The user doc now says "about 769 KB (about 77 bytes for each ref)"; the design doc names both numbers. `docs/research/ref-scale.md` keeps its measured value (a dated record; not in this plan's file list).
3. `write-log.md` "Segment records (format 9)" said "under every `--wal` mode". The flag is `--wal-strategy` (`crates/slicefs-cli/src/cli.rs:84`).
4. `write-log.md` said "a commit keeps the log at one segment". With a cut, `install_root` writes the root segment and deletes only the segments before it (`crates/metadata/src/wal/mod.rs:390-414`), so the segment that the cut started stays: the log has two segments after a commit.
5. `write-log.md` "Replay" said that a failed record "names the LSN". The error names the position of the record in the log: `write log record {i} ...` (`crates/slicefs-cli/src/oplog.rs:247`, `:250`).
6. `write-log.md` "Records" said "new segment version 2" and called the frame field "LSN". The code writes segment version 3 (`SEGMENT_VERSION`, `crates/metadata/src/segment/mod.rs:392`), and the frame field is a sequence number of the records of the segment, from 0 (`segment/mod.rs:3-8`, `frame_record` `:422`). This section is outside the three sections that the plan names; the fix is two words, so it is in this plan.
7. `write-log.md` "Write-behind (#170)" said "each `--wal` mode" (same fault as 3). Fixed in `566bb8e`. The rest of that section agrees with the new text: registry records sync through `flush_and_sync`, which the write-behind does not change.

Other notes, no change needed:

- CONTEXT [No product hook] names `commit_crash_tests.rs` `cut_then_crash` as a test. It is a helper (`crates/metadata/tests/commit_crash_tests.rs:671`); the tests that call it are `a_cut_commit_reloads_to_a_consistent_tree` (`:715`), `packs_that_seal_inside_a_commit` and `a_flush_before_the_cut_does_not_break_the_matrix`. `registry.md` names the test.
- The plan outline says "TTL 24 h from the last use" and "publish-then-verify". The code gives the end time now + 24 h at the rescue or at the sweep of the next writable mount start (`mount_target.rs:331`, `:429`), not from a last use. `put_ref` verifies with no lock and then publishes under `commit_lock` only when the GC state did not change (`crates/metadata/src/store.rs:1641-1674`). `registry.md` describes the code.
- `MAX_REFS` is checked only on a write (`put_checks`, `store.rs:1742`); `decode_checkpoint` does not check it. The docs say "a new ref is refused".

## Code faults found

None. No product code changed.
## Claim list

Each claim of the new and the checked text that states a number, a limit, a layout or an order of steps, with its source at the final HEAD. Paths are relative to the repo root. A short name such as `mount.rs:892` is the file of that name named earlier in the same table (`crates/slicefs-cli/src/` for `mount.rs`, `roots.rs`, `pins.rs`, `expiry.rs`, `ctl.rs`, `mount_target.rs`, `rehash.rs`, `scrub.rs`, `header.rs`, `gc.rs`, `filesystem.rs`, `oplog.rs`, `cli.rs`, `content.rs`; `crates/metadata/src/` for `commit.rs`, `registry.rs`, `store.rs`, `store_io.rs`, `segment/mod.rs`, `wal/mod.rs`, `gc/mod.rs`).

### store-format.md "Commits and refs (store format 9)"

| Claim | Source |
|---|---|
| Key = 33 bytes, tag then 32-byte digest | `KEY_BYTES` (slicefs-traits); `crates/metadata/src/segment/mod.rs:17` ("tag + digest") |
| Commit prefix `slicefs-commit-v1\0`, 18 bytes, offset 0 | `crates/metadata/src/commit.rs:34` (`COMMIT_PREFIX`), `encode` `commit.rs:104` |
| Version 1 at 18 | `commit.rs:37`, `commit.rs:105` |
| Tree 33 at 19; parent count 1 at 52; parents 33 each at 53 | `commit.rs:106-110` |
| Time 8 at 53+33n; node 16 at 61+33n; message length 4 at 77+33n; message at 81+33n | `commit.rs:111-114` |
| 81 bytes with no parent and no message | `FIXED` `commit.rs:43` (18+1+33+1+8+16+4) |
| Largest commit 74,032 bytes (255 parents, 65,536-byte message) | `MAX_COMMIT_BYTES` `commit.rs:47`; test `read_commit_refuses_an_object_over_the_commit_size` `commit.rs:270` asserts `bytes.len() == MAX_COMMIT_BYTES` |
| `MAX_MESSAGE` = 64 KiB | `commit.rs:40` |
| Empty message written as length 0 | `commit.rs:101`; test `an_empty_message_is_none` `commit.rs:227` |
| Decoder errors: prefix, version, message over cap, not UTF-8, bytes after the end, short input; no length read before a check | `Commit::decode` `commit.rs:123-154`; tests `every_truncation_is_an_error` `commit.rs:233`, `wrong_prefix_version_trailing_and_utf8_are_errors` `commit.rs:241`, `a_message_over_the_cap_is_an_error` `commit.rs:328` |
| Stored as a value (manifest node and chunks), key = manifest node key | `write_commit` `commit.rs:179` -> `put_node` -> `put_value` `crates/metadata/src/store_io.rs:68`, `:142`; test `read_commit_tells_a_missing_object_from_damage` `commit.rs:301` (a level-0 manifest node that names the chunk reads as the commit) |
| `read_commit` refuses a value over `MAX_COMMIT_BYTES` before the read | `commit.rs:189-198` |
| Entry: id 16 at 0, kind 1 at 16, flags 1 at 17, target 33 at 18, created_at 8 at 51, parent 33 at 59 (bit 0), prop count 2 at 59+p, props after | `RefEntry::encode` `crates/metadata/src/registry.rs:409-428` |
| Kind bytes 0 branch, 1 tag, 2 pin, 3 temp | `RefKind` `registry.rs:241-257` |
| Prop: key len 1 byte (1..64), key, value len u16 (0..1024), value | `registry.rs:421-426`, `decode` `registry.rs:450-466`; `MAX_PROP_KEY` `:198`, `MAX_PROP_VALUE` `:200` |
| At most 64 props | `MAX_PROPS` `registry.rs:196`, check `:445` |
| Each key larger than the key before it | `registry.rs:461` |
| `MIN_ENTRY` = 61 | `registry.rs:202` (16+1+1+33+8+2) |
| Decoder errors listed (kind, flag bit, count, lengths, UTF-8, order, bytes after the end, short) | `RefEntry::decode` `registry.rs:431-473`; tests `an_entry_decoder_refuses_bad_fields` `:1289`, `an_entry_decoder_refuses_every_truncation` `:1309`; round trips `an_entry_round_trips_for_each_kind` `:1253`, `an_entry_with_the_most_properties_round_trips` `:1265` |
| `default` value `1`, branch only; `expires` decimal seconds; a bad `expires` refused on write, accepted on decode, no end time | `validate_layout` `registry.rs:377-398`, `validate` `:365`, `expires_at` `:347`; test `a_bad_stored_expires_loads_and_never_ends` |
| Checkpoint: version 2 at 0, high water 8 at 1, count 4 at 9, entries at 13 with u32 length each, sorted by ID | `encode_checkpoint` `registry.rs:741-751`; `CHECKPOINT_VERSION` `:204` |
| Empty registry = 13 bytes; a tag with a 2-byte name and no parent adds 74 | `checkpoint_len` `registry.rs:736-738`, `encoded_len` `:401-404`; test `the_lengths_match_the_encodings` `:1213` |
| Decoder refuses version not 2, count over bytes (4 + 61 each), IDs out of order, two defaults, bad entry, bytes after the end | `decode_checkpoint` `registry.rs:755-788`; tests `a_checkpoint_round_trips` `:1328`, `a_checkpoint_decoder_refuses_every_truncation_and_an_empty_input` `:1362`, `a_checkpoint_decoder_refuses_bad_records` `:1379` |
| Decoder does not check the caps; a write does | `decode_checkpoint` (no `MAX_REFS` test); `put_checks` `crates/metadata/src/store.rs:1733-1750`, `update_ref` `store.rs:1789-1792` |
| `MAX_REFS` 16,384; `MAX_CHECKPOINT_BYTES` 32 MiB = 33,554,432 | `registry.rs:212`, `registry.rs:219` (`32 << 20`) |
| RootUpdate: version 2 at 0, owner 16 at 1, commit 33 at 17, tree 33 at 50, length 4 at 83, checkpoint at 87 | `RootState::encode` `crates/metadata/src/segment/mod.rs:534-543`; `ROOT_STATE_VERSION` `:503` |
| Fixed part 87 bytes | `ROOT_STATE_HEAD` `segment/mod.rs:507`; test `a_root_state_round_trips` `:658` asserts 87 |
| Owner all zero = no ref | `RefId::NIL` `registry.rs:65` |
| Decoder refuses version, short payload, length mismatch (also bytes after the end) | `RootState::decode` `segment/mod.rs:547-560`; test `a_bad_payload_gives_none` `:668` |
| Frame: type, length u32, seq u64, payload, CRC32C | `frame_record` `segment/mod.rs:422-431` |
| Payload at most 64 MiB, writer refuses larger | `MAX_PAYLOAD` `segment/mod.rs:400`, `check_payload` `:413` |
| Checkpoint cap is half of `MAX_PAYLOAD` | `registry.rs:213-219` doc |
| RefPut payload = entry; RefDel exactly 16 bytes | `segment/mod.rs:21-22`, `parse_ref_del` `:633`; reader `crates/metadata/src/segment/reader.rs:104-105` |
| A good-CRC record that does not decode is `Bad`; scan refuses | `scan_store` `segment/mod.rs:137`, `:210-214`; test `a_record_that_does_not_decode_is_a_hard_error` `crates/metadata/tests/segment_registry_tests.rs:153` |
| `roots/<id>.lock`, hyphenated ID | `RootLock::path` `crates/slicefs-cli/src/roots.rs:74` |
| Writable mount: exclusive, makes the file | `mount.rs:892`, `RootLock::try_acquire` `roots.rs:81` |
| Tag/pin mount and read-only store mount: shared, only a file that is there | `mount.rs:894`, `try_acquire_existing` `roots.rs:98` |
| `root delete`, `pin rm`, expiry pass: exclusive, makes the file, removes it after `RefDel` | `act_delete` `roots.rs:947`; `act_rm` `crates/slicefs-cli/src/pins.rs:142-148`; `expiry.rs:163-168` |
| `is_held`: take and drop at once; used by root list, sweep, decide of delete and pin rm | `roots.rs:114`; `roots.rs:268`; `mount_target.rs:435`; `roots.rs:926`; `pins.rs:134` |
| 250 ms retry | `LOCK_RETRY` `roots.rs:40` |
| `ctl/` mode 0700, owner check, cleanup except regular `server.lock` | `ctl::prepare` `crates/slicefs-cli/src/ctl.rs:168-218`, `check_owner` `:222` |
| Server lock exclusive for the thread life; client one shared take, no retry, never makes the file; no symlink | `prepare` `ctl.rs:196-217`, `start_server` `:241-267`, `probe` `:666-678`, `O_NOFOLLOW` `:202` |
| Request names and steps `.req.tmp`, `.req`, `.running`, `.res.tmp`, `.res` | `send` `ctl.rs:708-756`, `serve_once` `:528-566`, `write_reply` `:572-582` |
| Reply 0600, made new | `ctl.rs:580` |
| JSON schema 1; 1 MiB request cap; nothing synced | `SCHEMA` `ctl.rs:67`, `MAX_BODY` `:65`, module doc `ctl.rs:11-12` |
| Read-only store makes no `ctl/` | `mount.rs:905-908` |

### registry.md

| Claim | Source |
|---|---|
| Status: format 9, `incompat refs` | `docs/design/store-format.md` "Flag list"; `REFS_RELEASE`, `KNOWN_FLAGS` in `crates/slicefs-cli/src/header.rs` |
| Tree strong, parents weak; GC never reads or marks a parent | `collect_roots` `crates/metadata/src/registry.rs:716-733`; test `gc_roots_name_each_commit_and_tree_once_and_never_read_parents` `registry.rs:1116` |
| Up to 255 parents in the format | `Commit::encode` assert `crates/metadata/src/commit.rs:100` |
| The commit path writes one parent (the head before it), none with no head | `crates/metadata/src/store.rs:1459` (`head.map(..).into_iter()`), in `finish_inner` `store.rs:1389`; `act_create` attaches a store with `head: None` `crates/slicefs-cli/src/roots.rs:599` |
| Rehash copies parents, live parent by new hash | `crates/slicefs-cli/src/rehash.rs:348-350` |
| Time = Unix seconds of the process clock | `store.rs:1460` (`now_secs`) |
| Node = `node` line, 16 random bytes from `/dev/urandom` | `store.rs:1461` (`r.node_id`); `node_of` used by `ctl::start_server` `ctl.rs:242`; header doc in `store-format.md` "Header file" |
| Message at most 64 KiB, empty = none | `MAX_MESSAGE` `commit.rs:40`; `commit.rs:101`, `:144` |
| No commit object when the tree did not change; root record still written | `store.rs:1447-1455`; `commit_head` doc `store.rs:1916-1920` |
| A value is a manifest node and chunks; a GC can free one in part | `docs/design/chunk-store.md` "GC" (lines 1459-1469); `CommitError::Missing` doc `commit.rs:68-74` |
| `Missing` vs `Unreadable` | `CommitError::of_store` `commit.rs:87-92` |
| `root log` reads a `Missing` parent as pruned; start must read whole | `walk_log` `crates/slicefs-cli/src/roots.rs:1078-1106` (`:1095`); test `walk_log_tells_pruned_from_unreadable` `roots.rs:1640` |
| UUIDv7: 48 bits of ms, version and variant bits, random bits | `RefId::new_v7` `registry.rs:75-83`; random from `content::random_bytes` `crates/slicefs-cli/src/content.rs:124-130` (`/dev/urandom`) |
| Text form: hyphenated lower case | `impl Display for RefId` `registry.rs:183-193` |
| Kind table and mount mode; temp only by `--commit --temp`, `--root` refuses temp | `Target::is_writable` `crates/slicefs-cli/src/mount_target.rs:71`; refusal text `mount_target.rs:97` |
| On a store that this release can only read, every mount is read-only | `mount.rs:863-875` (`(meta, io, false)`) |
| The parent of a ref is not a GC root | `collect_roots` reads only `entry.target` `registry.rs:724` |
| Props: 64, key 1..64, value up to 1,024; `default` one ref, branch; `expires` decimal | `registry.rs:196-209`, `validate_layout` `:377-398`, `decode_checkpoint` "more than one default ref" `:776-781` |
| Name rules: not empty, no `-` at the start, no control char, at most 255 bytes, not an ID text; not normalized; checked by the commands only, not by `put_ref` or the decoder | `validate_name` `registry.rs:163-180`, `MAX_NAME` `:143`; callers only in the CLI: `roots.rs:559`, `:657`, `:811`, `:1211`, `pins.rs:66`; `RefEntry::validate` `registry.rs:365` checks no name |
| Names can repeat | `resolve` step 2 `registry.rs:875-890` (`Ambiguous`) |
| Selector order: full ID (hyphenated or 32 hex, either case), name, prefix of at least 6 hex digits (hyphens ignored), over all kinds; "is too short" | `RefId::parse` `registry.rs:98-128`; `resolve` `registry.rs:865-907`; `TooShort` text `registry.rs:799`; tests `resolve_name_before_prefix` `:1775`, `resolve_prefix_rules` `:1815` |
| At most 20 candidate lines | `MAX_CANDIDATE_LINES` `registry.rs:792` |
| Shown prefix: at least 6, one more than the shared prefix, longer when equal to a name | `short_prefix_lens` `registry.rs:522-539`, `MIN_PREFIX` `:543`, `id_prefix_lens` `:563` |
| Registry: `BTreeMap<RefId, RefEntry>` and high-water; default = the ref with `default` | `struct Registry` `registry.rs:482-486`; `default` is a cache `:477-480` |
| Each `RootUpdate` holds the whole registry; head and refs move together | `store.rs:1537` (`RootState { .., registry: registry.encode_checkpoint() }`) |
| A commit moves the owner ref in the same checkpoint | `store.rs:1480-1495` |
| Owner ref moved only to the head (`OwnerRef`); `del_ref` refuses owner and default; the expiry pass skips them; `root delete` removes both in steps (owner: commit with no owner first; default: ref without `default` first; default only with `--force`); a mount refuses its own ref | `put_checks` `store.rs:1736-1738`; `del_ref` `store.rs:1806-1822`; `expiry.rs:149-162`; `decide_delete` `roots.rs:898-938`; `run_delete` `roots.rs:1014-1016` (`detach_owner`, commit); `act_delete` `roots.rs:947-960` (`update_ref` without `default`); `docs/user/roots.md` "The owner branch and the default branch" |
| `RefPut` / `RefDel` written and synced before the RAM change, under every `--wal-strategy`, also `no-wal` | `log_registry_change` `store.rs:1829-1846`, `publish_put` `store.rs:1754-1760`; `log_durable` `crates/metadata/src/wal/mod.rs:125-129`; `WalConfig::NoWal` = `PerOpWal::without_ops` `wal/mod.rs:484`, doc `wal/mod.rs:19-25`; flag name `wal_strategy` `crates/slicefs-cli/src/cli.rs:84`; test `put_ref_is_on_disk_when_it_returns` `crates/metadata/tests/segment_registry_tests.rs:298`, `registry_changes_under_no_wal_survive_a_crash` `crates/slicefs-cli/tests/ctl_spool_tests.rs:663` |
| Each change takes `commit_lock` | `put_ref` `store.rs:1643`, `put_ref_fresh` `:1717`, `update_ref` `:1779`, `del_ref` `:1808`; test `a_ref_change_waits_for_a_running_commit` `segment_registry_tests.rs:412` |
| High water: `created_at` of each put, each commit time, each expiry pass; never down | `apply_put` `registry.rs:614-617`, `note_time` `:580`, `store.rs:1479`, `expiry.rs:141`; test `high_water_only_rises` `registry.rs:1561` |
| Replay: last `RootUpdate` replaces; later `RefPut`/`RefDel` apply in file order, also after a broken link; bad checkpoint or `RefPut` refuses | `scan_store` `crates/metadata/src/segment/mod.rs:137-234` (`:166-209`); tests `ref_records_replay_in_file_order` `segment_registry_tests.rs:98`, `a_later_checkpoint_replaces_the_registry` `:122`, `a_ref_put_after_a_broken_cut_still_applies` `:131`, `a_record_that_does_not_decode_is_a_hard_error` `:153` |
| Caps 16,384 (`TooManyRefs`) and 32 MiB (`CheckpointTooLarge`), half of 64 MiB | `registry.rs:212`, `:219`; `store.rs:1742-1748`; `MAX_PAYLOAD` `segment/mod.rs:400` |
| Soft limit numbers: 95-104 ms, 85 ms, `put_ref` about 21 ms, mark 11.24 s / 3.95 s, 768,900 bytes measured | `docs/research/ref-scale.md` "After the fix" table |
| Run used checkpoint v1 (fixed part 6 bytes); v2 has 13; now 768,907 | v1 `checkpoint_len` at `feb5136^:crates/metadata/src/registry.rs:601-604` (1+1+4); v2 `registry.rs:736-738` (1+8+4); bench tag `crates/metadata/tests/ref_scale_bench.rs:62-73` (no parent, name `t{i}`): v1 1 ref = 6 + 4 + 70 = 80, matches the measured 80 |
| One root function for all GC and scrub | `collect_roots` `registry.rs:716`; callers below |
| Commit object = file root, tree = meta root, head added last | `registry.rs:723-731`; `GcRoots::push_commit` `crates/metadata/src/gc/mod.rs:38` |
| A target that does not read stops the GC | `gc_roots` `registry.rs:665-673`; test `gc_roots_refuse_a_missing_or_undecodable_target` `registry.rs:1130` |
| `gc_roots`: offline gc, rehash | `crates/slicefs-cli/src/gc.rs:238` (`StoreState::gc_roots` `segment/mod.rs:114`); `rehash.rs:401` |
| `gc_roots_lenient`: scrub | `crates/slicefs-cli/src/scrub.rs:448`; `registry.rs:679` |
| `gc_roots_with_floor`: online GC; `DictMetadataStore::gc_roots` (`root delete --gc`) with the registry as its floor | `crates/slicefs-cli/src/filesystem.rs:2551`; `store.rs:1889-1891`, `:1908-1913`; `roots.rs:1022`; test `gc_roots_with_floor_equal_to_the_registry_is_gc_roots` `registry.rs:1184` |
| Online GC order: `gc_begin`, `commit_cut`, copy inside the gate hold, reads after; first copy = floor | `filesystem.rs:2500`, `:2524`, `:2534-2536`, `:2546`; `gc_capture` `store.rs:1900-1903` |
| Floor semantics (deleted ref kept until the run ends; new ref rooted) | `gc_roots_with_floor` doc `registry.rs:695-701`; tests `gc_roots_with_floor_adds_a_floor_only_and_a_current_only_ref` `registry.rs:1154`, `gc_roots_with_floor_keeps_both_ends_of_a_moved_ref` `:1171` |
| Protocol C steps 1-3 (named target at once; `GcRunning` when a GC runs; verify with no lock; publish under `commit_lock` when the state is the same; two verifies; `GcChangedDuringVerify`; `TargetUnresolved`) | `put_ref` `store.rs:1618-1675` (`:1646`, `:1650-1657`, `:1658-1661`, `:1662-1667`) |
| `gc_begin` before `commit_cut`, cut waits for `commit_lock` | comment `store.rs:1629-1637`; `filesystem.rs:2500`, `:2524` |
| `root create`: empty-tree commit, `put_ref_fresh`, one retry | `act_create` `roots.rs:584-609` (`:596`, `:603`, `:605`); `put_ref_fresh` `store.rs:1703-1728` |
| Locks table: store lock kinds and holders | `lock_write_mount` `header.rs:825`, `lock_read_mount` `header.rs:800`, `lock_offline` `header.rs:808`, `try_lock_offline` `header.rs:817`; tag/pin mount via `lock_for_write` `mount.rs:769`; `ctl::mode` `ctl.rs:625-645` |
| `mount.lock` for a store this release can write | `lock_for_write` `mount.rs:136-151`; read-only mode `mount_lock = None` `mount.rs:874` |
| Mount lock order: store lock, `mount.lock`, ref lock, server lock | `mount.rs:136`, `:141`, `:888-900`, `:905-908` |
| "Mounted" only from the ref lock | `roots.rs:11-13` |
| Read commands take no lock | `roots.rs:4-9` |
| Shared holders can be more than one (two read-only-store mounts); taken from the lock kind, no test runs two such mounts | `lock_read_mount` uses `try_lock_shared` `header.rs:780`, `:800-805`; `RootLock::try_acquire_existing(.., true)` `mount.rs:894` |
| Temp ref of `--commit --temp`: no end time, mount holds its lock, `put_ref` checks the commit | `make_temp_ref` `mount_target.rs:377-389`; root lock `mount.rs:892` |
| Rescue: temp ref at old head, end = now + 24 h, none when the clock is behind | `rescue_detached_head` `mount_target.rs:326-350` (`:331`); `TEMP_TTL_SECS` = 86,400 `mount_target.rs:52` |
| Clean unmount: switch to the default branch without the temp ref; promoted ref stays; crash keeps it | `finish_temp` `mount_target.rs:479`, doc `:455-478`; call `mount.rs:1071` |
| Sweep rule and 24 h | `sweep_temp_refs` `mount_target.rs:411-445`; `mount.rs:958-960` |
| Pin `--ttl`: absolute now + TTL; units s m h d w; more than zero; at most 3,650 days | `parse_ttl` `registry.rs:937-962`, `MAX_TTL_SECS` `:913`; `pins.rs:68-72`, doc `pins.rs:101-102`; test `parse_ttl_refuses_bad_text` `registry.rs:1890` |
| Expiry: explicit synced `RefDel`; never owner, default, held; takes the lock; one `now`; clock behind: no removal, note, no high-water raise; bad `expires` note | `run_pass` / `pass` `crates/slicefs-cli/src/expiry.rs:85`, `:120-174` (`:125-131`, `:132-139`, `:141`, `:149-162`, `:163`); `Now::read` `roots.rs:353-363` |
| No sweep on a clock that is behind | `mount.rs:958` |
| Live: choice by store lock and server lock; "is in use" | `ctl::mode` `ctl.rs:625-645` |
| One thread `slicefs-ctl`, one at a time, oldest first, 200 ms | `start_server` `ctl.rs:248`; `serve_once` `ctl.rs:528-566` (`:538`); `POLL` `ctl.rs:63` |
| The request thread never runs a GC; `--gc` asks the GC thread after the reply | `Op::Delete` doc `ctl.rs:102-105` |
| Each change on the mount: one synced record before the reply | `change` doc `ctl.rs:373-375` |
| `root commit` of the mounted ref commits at once when there are changes | `ctl::commit` `ctl.rs:481-485` (`commit_timer::commit_now` `:482`) |
| Tag/pin mount: list served, change refused | `change` `ctl.rs:383-385`, `read_only_refusal` `ctl.rs:408-417` |
| Client waits with no limit; the two `Gone` texts (copied) | `send` `ctl.rs:699-756`, texts `ctl.rs:725`, `ctl.rs:734` |
| A mount start removes old request files before the server lock | `prepare` `ctl.rs:179-195` |
| No `flock`: no server lock, commands run offline | `prepare` `ctl.rs:214`; `probe` `ctl.rs:675` |
| Rehash: live commits, same time/node/message | `rehash.rs` module doc `:7-17`, `rehash.rs:350` |
| Parents first, explicit stack | `parents_first` `rehash.rs:255`; tests `a_three_level_chain_is_rewritten_parents_first` `crates/slicefs-cli/tests/rehash_tests.rs:1180` |
| New object when tree, hash or a parent changed | `rewrite_and_switch` `rehash.rs:302`, condition near `:348-350`; test `a_moved_parent_gives_a_new_child_commit` `rehash_tests.rs:1260` |
| `remap_targets` maps target and parent | `registry.rs:647-656`, `rehash.rs:357`; test `remap_targets_maps_the_parent_too` `registry.rs:1612` |
| One switch record, then full GC | `write_switch_segment` `crates/metadata/src/segment/switch.rs:66`; `rehash.rs:401` |
| Scrub: verify pass over `gc_roots_lenient`; root node of each distinct tree; path pass head first then refs; `live` / `ref` labels; cap; never a parent | `scrub.rs` module doc `:11-45`; `scrub.rs:448`; tests `a_tag_only_chunk_names_the_tag_path` `crates/slicefs-cli/tests/scrub_report_tests.rs:339`, `refs_on_one_tree_are_walked_once` `:368`, `a_pruned_parent_gives_no_scrub_finding` `:260` |
| Crash test table names | `crates/metadata/tests/commit_crash_tests.rs:715` (`cut_then_crash` `:671`); `segment_registry_tests.rs:231`, `:199`, `:479`; `ctl_spool_tests.rs:663`; `crates/slicefs-cli/tests/mount_roots_tests.rs:311`; `crates/slicefs-cli/tests/temp_branch_tests.rs:639`; `rehash_tests.rs:733`, `:1222` |
| Actor commands: create, clone, delete, commit (also `--snapshot`), pin add, pin rm | `docs/design/write-log.md` "The ref actor"; `crates/slicefs-cli/examples/crash_load/refs.rs` (36-04) |
| Limits table | `MAX_REFS` `registry.rs:212`, `MAX_CHECKPOINT_BYTES` `:219`, `MAX_NAME` `:143`, `MAX_PROPS` `:196`, `MAX_PROP_KEY` `:198`, `MAX_PROP_VALUE` `:200`, `MAX_MESSAGE` `commit.rs:40`, 255 parents `commit.rs:100`, `MAX_TTL_SECS` `registry.rs:913` |
| `push_commit` quadratic, 1,193 ms at 16,384 | `gc/mod.rs:38-45` (`Vec::contains`); `ref-scale.md` "Known costs not fixed" |
| Raw-hash verify 7,142.1 ms | `ref-scale.md` "Raw-hash ref verify" |
| FUT-01..06 | `.planning/REQUIREMENTS.md:67-72` |

### write-log.md (checked sections)

| Claim | Source |
|---|---|
| Frame: segment version 3 now; seq per segment from 0 (was "version 2", "LSN") | `SEGMENT_VERSION` `segment/mod.rs:392`; frame doc `segment/mod.rs:3-8`; `frame_record` `:422` |
| Record table types 0x02, 0x04, 0x05, 0x06, 0x10, 0xFF | `RecordType` `segment/mod.rs:438-445` |
| 0x03 retired, a hard error | `segment/mod.rs:24-25`, `:433-435` |
| Seed written first in a new segment; segments with a lower ID deleted; with a cut the root segment ID is between, the cut segment stays; with no cut, `rotate` | `write_root_segment` `wal/mod.rs:390-414` (`:410`); `cut` doc `wal/mod.rs:144-150`; `install_root` `wal/per_op.rs:267-278`; `rotate` doc `wal/mod.rs:134-141`; `store.rs:1539-1554` |
| `RefPut`/`RefDel` synced under every `--wal-strategy`; replay applies them after the checkpoint; a later `RootUpdate` replaces | see registry.md rows above |
| The owner of the log; switch record; `write_switch_segment` removes older segments; `recover_pending_log` first; guards | `mount_target.rs` module doc `:1-30`; `switch_head` `mount_target.rs:262-288`; `refuse_foreign_log` `mount_target.rs:122`; `mount.rs:802`, `:819`, `:839` |
| Rescue rule and 24 h; clock behind gives no `expires` | `rescue_detached_head` `mount_target.rs:326-350` |
| `make_temp_ref` after the rescue, before the switch; then a scan | `mount.rs:827-837` |
| `finish_temp` order in `Started::stop` | `mount.rs:1050-1079` |
| Mount start steps 1-10 | `mount.rs:769-1009` (lock `:136`, scan `:773`, no-refs temp refusal `:778`, recovery `:802`, resolve `:817`, guard `:819`, rescue `:827`, temp ref `:835`, switch `:839`, WAL in `open_at_head` `:843`, read-only branch `:845-855`, root lock `:888-900`, `ctl::prepare` `:906`, expiry `:953`, sweep `:959`, threads `:966-991`, request thread last `:1008`) |
| Replay error names the record position, not the LSN | `oplog::replay_stream` `crates/slicefs-cli/src/oplog.rs:238`, text `write log record {i} ...` `oplog.rs:247`, `:250` |
| Tests of the start order, temp and sweep cases (25 names) | each `fn` found by grep in `crates/slicefs-cli/tests/mount_roots_tests.rs` and `temp_branch_tests.rs` |

### docs/user/limits.md "Mounts and refs" and docs/design/limits.md "Roots and refs"

| Claim | Source |
|---|---|
| One mount per store; exception: a store this release can only read mounts with a shared lock | `lock_write_mount` `header.rs:825`, `lock_read_mount` `header.rs:800`; `mount.rs:864` |
| Registry about 769 KB (about 77 bytes per ref) at 10,000 refs | 768,907 bytes by the v2 layout (see the soft-limit row); 768,907 / 10,000 = 76.9 |
| Commit 95-104 ms (85 ms with 1 ref); caps 16,384 and 32 MiB; mark 11.24 s / 3.95 s | `ref-scale.md`; `registry.rs:212`, `:219` |
| A store has one head (last `RootUpdate`, owner ref); a switch moves it | `RootState` `segment/mod.rs:514`; `switch_head` `mount_target.rs:262` |
| GC keeps the head and every ref commit with their trees | `collect_roots` `registry.rs:716-733` |
| Writable and tag/pin mounts hold the exclusive store lock | `lock_for_write` (`lock_write_mount`) `mount.rs:769`, `:136` |
| Registry stored whole in each `RootUpdate` | `store.rs:1537` |
| Measured 768,900 with v1; v2 7 bytes larger; 768,907 | see the soft-limit row |
| Visited set 262,144 entries | `SEEN_CAP_BYTES` 16 MiB `gc/mod.rs:191` / `SEEN_ENTRY_BYTES` 64 `gc/mod.rs:199` (doc text unchanged, not re-measured) |

### Round-trip tests of each layout table

| Table | Encode function | Round-trip and decode tests |
|---|---|---|
| Commit object | `Commit::encode` `crates/metadata/src/commit.rs:99` | `round_trip_with_0_1_and_2_parents_and_a_message` `commit.rs:217`, `an_empty_message_is_none` `:227`, `every_truncation_is_an_error` `:233`, `wrong_prefix_version_trailing_and_utf8_are_errors` `:241`, `read_commit_refuses_an_object_over_the_commit_size` `:270` (size = `MAX_COMMIT_BYTES`), `a_message_over_the_cap_is_an_error` `:328`, proptests `random_bytes_never_panic` |
| Registry entry | `RefEntry::encode` `crates/metadata/src/registry.rs:409` | `an_entry_round_trips_for_each_kind` `registry.rs:1253`, `an_entry_with_the_most_properties_round_trips` `:1265`, `an_entry_decoder_refuses_bad_fields` `:1289`, `an_entry_decoder_refuses_every_truncation` `:1309`, `the_lengths_match_the_encodings` `:1213` |
| Registry checkpoint | `Registry::encode_checkpoint` `registry.rs:741` | `a_checkpoint_round_trips` `registry.rs:1328`, `a_checkpoint_decoder_refuses_every_truncation_and_an_empty_input` `:1362`, `a_checkpoint_decoder_refuses_bad_records` `:1379`, `the_lengths_match_the_encodings` `:1213` |
| RootUpdate record | `RootState::encode` `crates/metadata/src/segment/mod.rs:534` | `a_root_state_round_trips` `segment/mod.rs:658` (asserts `ROOT_STATE_HEAD == 87`), `a_bad_payload_gives_none` `:668`; through the segment files: `crates/metadata/tests/segment_registry_tests.rs` `ref_records_replay_in_file_order` `:98`, `a_later_checkpoint_replaces_the_registry` `:122`, `a_record_that_does_not_decode_is_a_hard_error` `:153`, `a_torn_last_record_gives_the_previous_state` `:199` |

The offsets were taken from the encode functions field by field and added up by hand: commit 18 + 1 + 33 + 1 = 53 before the parents, `FIXED` = 81; entry 16 + 1 + 1 + 33 + 8 = 59 before the parent, `MIN_ENTRY` = 61; checkpoint 1 + 8 + 4 = 13; `RootState` 1 + 16 + 33 + 33 + 4 = 87. Each sum equals its constant in the code (`FIXED`, `MIN_ENTRY`, `checkpoint_len`, `ROOT_STATE_HEAD`), and the tests above assert those constants.

## Deviations from Plan

1. **Branch.** `feat/phase-36-plan-05` from `origin/develop`, as the launch message said (the plan text names `docs/phase-36-registry`). The executor's `agent-*` branch check was not applied, because the launcher named the branch (as in 36-01 to 36-04).
2. **[Rule 1 - Doc fault] One section outside the plan's list.** `write-log.md` "## Records" had "segment version 2" and "LSN" (fault 6 above). Fixed in Task 2.
3. **Placement.** The plan says "after '### Root record'". The new subsections are in their own `##` section before "## Format policy", because "### Root record" belongs to the prolly section "Metadata maps (store format 9)". The plan's greps (`^### Commit object`, `^### Registry checkpoint`, `^### RootUpdate record`) pass.
4. **Gate scope.** The plan says the gate is the greps when no code changed. The launch rule needs `cargo test --workspace` and `scripts/safety/clippy.sh` before each commit; both ran before each of the four commits. No Docker run: no code changed.
5. **Edits after a gate start.** After the Task 1 gate started, one sentence of `store-format.md` changed ("Three property keys are reserved" became "SliceFS uses three property keys ... Two keys are reserved"). No test reads the docs (`grep` of `crates` and `scripts` finds only `docs/design/unsafe-review.md` read by `scripts/safety/unsafe-count.sh`), so the gate result holds for the committed tree. The fixes of `566bb8e` were made while the third gate ran; it passed, and a fourth gate ran before the SUMMARY commit.
6. **`ROADMAP.md` and `STATE.md`** are not changed (launch rule). `requirements.mark-complete` was not run.

## Gate Results

| Before | `scripts/safety/clippy.sh` | `cargo test --workspace` |
|---|---|---|
| `0db99ee` (Task 1) | EXIT=0 (`CLIPPY ... result=ok`, `UNSAFE files=39 tokens=179 result=ok`) | EXIT=0, 110 `test result: ok`, 2314 passed, 0 failed |
| `61c7e7f` (Task 2) | EXIT=0 (same lines) | EXIT=0, 110 `test result: ok`, 2314 passed, 0 failed |
| `566bb8e` (review fixes; the edits were made while this run went on, docs only) | EXIT=0 (same lines) | EXIT=0, 110 `test result: ok`, 2314 passed, 0 failed |
| the SUMMARY commit | EXIT=0 (same lines) | EXIT=0, 110 `test result: ok`, 2314 passed, 0 failed |

Logs: `target/36-05-gate/` (`clippy-t1.log`, `test-t1.log`, `clippy-t2.log`, `test-t2.log`, `clippy-t3.log`, `test-t3.log`, `clippy-t4.log`, `test-t4.log`).

Other checks:

- Task 1 verify: `test -f docs/design/registry.md` and the three `^###` greps: ok. `grep -c '^### Commit object' docs/design/store-format.md` = 1.
- Task 2 verify: `^## GC roots`, `MAX_REFS` in `registry.md`, `registry.md` in `write-log.md` and in `docs/user/limits.md`, `docs/design/registry.md` in `README.md`: ok. `grep -c '^## ' docs/design/registry.md` = 10.
- Links: `test -f` of each relative link target of the new text (`store-format.md`, `../user/roots.md`, `chunk-store.md`, `../research/ref-scale.md`, `../user/scrub.md`, `write-log.md`, `../user/limits.md`, `../design/registry.md`, `docs/design/registry.md`): all present. The anchors `#flag-list`, `#commits-and-refs-store-format-9`, `#registry-checkpoint`, `#rootupdate-record`, `#ref-files-in-the-store`, `#gc`, `#expiry`, `#how-long-a-request-waits` and `#the-ref-actor` have their headings.
- "-ing" forms: `git diff -U0 27cfa18 -- docs README.md` plus `registry.md` give only `nothing` and code names (`GcRunning`, `CommitError::Missing`, `<id>.running`) and the path `.planning`.
- No host or home paths in the changed files or this SUMMARY.

## Known Stubs

None.

## Threat Flags

None. Docs only; no new network, auth or format surface.

## Self-Check: PASSED

- FOUND: docs/design/registry.md, docs/design/store-format.md, docs/design/write-log.md, docs/user/limits.md, docs/design/limits.md, README.md
- FOUND: 0db99ee, 61c7e7f, 566bb8e (ancestors of HEAD)
- `commits: 3` is `git rev-list --count 27cfa18..566bb8e`; the SUMMARY commit comes after it.
