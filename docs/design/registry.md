# Commits, refs and the ref registry

> **Superseded (phase 41, plan 41-19).** The registry, its checkpoint in the
> head record, the `RefPut`/`RefDel` journal records and the default branch
> are gone. A SliceFS branch is an engine branch, a tag is an engine tag, a
> pin is the engine tag `pin/<uuid>`, a temporary branch is the engine branch
> `tmp/<uuid>`; the prefixes `pin/`, `tmp/` and `sys/` are reserved. The
> properties of a ref are written once into the note of its engine commit
> (`crates/metadata/src/names.rs`, `Props`), and the root of each engine commit
> is the commit object. `root set`, `root unset` and a change of the default
> are refused. The text below describes the old model and is kept until plan
> 41-20 rewrites it.

Status: store format 9, with the flag `incompat refs` in the header (see
"Flag list" in [store-format.md](store-format.md#flag-list)). The byte layouts
are in [store-format.md](store-format.md#commits-and-refs-store-format-9). The
commands and their messages are in [docs/user/roots.md](../user/roots.md);
this page does not repeat them.

The code: `crates/metadata/src/commit.rs` (commit objects),
`crates/metadata/src/registry.rs` (refs, the registry, the GC roots),
`crates/metadata/src/store.rs` (ref changes on a live store),
`crates/metadata/src/segment/` (the records and the replay) and
`crates/slicefs-cli/src/` (`roots.rs`, `pins.rs`, `expiry.rs`, `ctl.rs`,
`mount_target.rs`, `rehash.rs`, `scrub.rs`).

## Commits

A commit object is an immutable, content-addressed record of one state of
the tree (CMT-01). It holds:

- `tree`: the key of the root record of the tree. This link is strong: GC
  keeps the tree of each commit that a ref or the head names.
- `parents`: the commits that this one follows. These links are weak: GC
  never reads or marks a parent (CMT-03). A parent that a GC freed reads as
  "pruned", never as damage. The format holds up to 255 parents. The commit
  path of this release writes one parent, the head commit before it
  (`finish_inner` in `store.rs`). A commit with no head before it has no
  parent, for example the commit of `root create`. Rehash copies the
  parents and gives each live parent its new hash.
- `time`: Unix seconds, from the clock of the process that commits.
- `node`: the 16-byte node ID of the store, from the `node` line of the
  header. A new header gets 16 random bytes from `/dev/urandom`.
- `message`: optional UTF-8 text, at most 64 KiB (`MAX_MESSAGE`). An empty
  message is no message.

A commit writes a commit object only when the tree changed: when the new
root record has the key of the tree of the head commit, no object is
written and the head stays (CMT-02, `commit_head`). The `RootUpdate` record
is still written, so the write log is closed.

A commit object is stored as a value, as file content is: a manifest node
and the chunks that it names. A GC frees the dead objects one at a time,
not whole values, so it can free the chunk of a dead parent and keep its
manifest node ("GC" in [chunk-store.md](chunk-store.md#gc)).
`read_commit` gives `CommitError::Missing` when an object of the value is
not in the store, and `CommitError::Unreadable` when the objects are there
and do not read. `root log` (`walk_log` in `roots.rs`) reads a `Missing`
parent as `(pruned)`, also when only its chunk is gone. A parent whose
objects are there and do not read is an error. The start of the chain (the
target of a ref) must read whole. So must a parent that is live: the target
of a ref or the head commit (review WR-03). Every GC marks these whole, so
a live parent that is gone, in whole or in part, is damage and an error.
`run_log` gives `walk_log` the set of live commits (at most `MAX_REFS` + 1
keys). This set is the committed state at the start of the walk. On a
mounted store, a ref delete and a GC during the walk can free a commit that
was live then. So a kept key that is gone (in whole or in part) makes
`walk_log` read the committed registry again, one time (`recheck_in`). A
parent that no ref and not the head names in that state is `(pruned)`. A
start that the ref no longer names gives an error that says that the ref
changed while the log ran. Otherwise the old error stays. The re-read runs
only on this failure path, so the normal walk costs nothing more.

## Refs

A ref names a commit (D3). It has:

- An ID of 16 bytes: a UUIDv7 (`RefId::new_v7`). The first 48 bits are the
  Unix time in milliseconds, then the version and variant bits, then random
  bits from `/dev/urandom`. The text form is the hyphenated UUID in lower
  case.
- A kind (`RefKind`):

  | Kind | Byte | Mount |
  | --- | --- | --- |
  | branch | 0 | writable |
  | tag | 1 | read-only |
  | pin | 2 | read-only |
  | temp | 3 | writable, only through `mount --commit <hash> --temp`; `--root` refuses it |

  `Target::is_writable` in `mount_target.rs` gives the mode. On a store
  that this release can only read, every mount is read-only.
- A target (a commit key), a creation time (`created_at`, Unix seconds) and
  an optional parent: the commit that the ref was made from. The parent of
  a ref is not a GC root.
- Properties: up to 64, each key 1 to 64 bytes and each value up to 1,024
  bytes. `name` is the name. `default` marks the default branch: at most
  one ref has it, and only a branch. `expires` is the end time in decimal
  Unix seconds.

The commands that set a name check it (`validate_name`): it is not empty,
it does not start with `-`, it has no control character, it has at most
255 bytes (`MAX_NAME`), and it is not the text of a ref ID. A name is not
normalized. `put_ref` and the decoder check no name rule: for them `name`
is a property value, at most 1,024 bytes. Names can repeat: two refs can
have one name (D16).

A `<ref>` argument (a selector) is resolved in this order
(`Registry::resolve`):

1. A full ID: the hyphenated form or 32 hex digits, in either case.
2. An exact name. When two refs of the kinds that the command takes have
   the name, the command stops and lists them (at most 20 lines).
3. A prefix of the ID with at least 6 hex digits; hyphens are ignored. A
   prefix matches over all kinds. Fewer digits give the "is too short"
   error.

A name comes before a prefix, so a ref named `deadbeef` is found by its
name. `root list` shows the shortest prefix that selects each ref: at least
6 digits, one more than the longest prefix that it shares with another ID,
and longer when that prefix is equal to a name (`short_prefix_lens`).

## The registry

The registry is all refs of a store and a high-water time. The default
branch is the ref with the `default` property. A live store holds the
registry whole in RAM, as a `BTreeMap<RefId, RefEntry>`. This is the one accepted exception to the
rule that daemon memory is bounded; the caps below bound it.

- Each `RootUpdate` record holds the whole registry (the checkpoint, see
  [store-format.md](store-format.md#registry-checkpoint)). A commit writes
  the head commit, the tree root and the registry in one record, so the
  head and the refs always move together (D1).
- A commit moves the owner ref (the ref that owns the head) to the new
  commit in the same checkpoint. `put_ref` moves the owner ref only to the
  head commit (`OwnerRef`). `del_ref` refuses the owner ref (`OwnerRef`)
  and the default branch (`DefaultRef`), and the expiry pass skips them. `root delete` can remove both (the default branch only with
  `--force`), in steps (`act_delete` and `run_delete` in `roots.rs`):
  offline, for the owner ref it first commits the head with no owner
  (`RefId::NIL`); for the default branch it first writes the ref with no
  `default` property; then it removes the ref. A mount refuses the delete
  of its own ref. When no ref names a head with no owner, the next writable
  mount that moves away from it keeps it as a temp ref (see "Temporary
  refs and expiry").
- A ref change between commits is one record: `RefPut` (a new or changed
  ref) or `RefDel` (a removed ref). `put_ref`, `put_ref_fresh`,
  `update_ref` and `del_ref` write the record, sync it, and only then
  change the registry in RAM. This is true under every `--wal-strategy`,
  also `no-wal`: that mode drops request records and keeps root and ref
  records (`WalStrategy::log_durable`). Each change takes `commit_lock`,
  so it never falls between the cut of a commit and its root record.
- The next commit folds the changes into its checkpoint.
- The high-water time is the highest time that the registry has seen: each
  `created_at` that is put, each commit time, and the time of each expiry
  pass. It never goes down.

Replay (`scan_store` in `segment/mod.rs`): the last `RootUpdate` gives the
head and the whole registry. The `RefPut` and `RefDel` records after it
apply on top, in file order. They apply also after a broken link of the
write log, because each one was synced on its own. A checkpoint or a
`RefPut` that does not decode refuses the store: the scan gives an error
and the store does not mount. A GC on a partial registry would free the
objects of the refs that it does not see.

Caps (`registry.rs`):

- `MAX_REFS` = 16,384: `put_ref` and `put_ref_fresh` refuse a new ref
  when the registry holds that many (`TooManyRefs`).
- `MAX_CHECKPOINT_BYTES` = 32 MiB: a change is refused when the checkpoint
  would be larger (`CheckpointTooLarge`). This is half of the largest
  segment record (`MAX_PAYLOAD`, 64 MiB).
- The soft limit is 10,000 refs. It was measured on a 1,000,000-file state
  ([ref-scale.md](../research/ref-scale.md)): with 10,000 tags with short
  names, a commit took 95 to 104 ms (85 ms with 1 ref), `put_ref` about
  21 ms, and the GC mark 11.24 s (3.95 s with 1 ref). The run measured a
  checkpoint of 768,900 bytes. That run used the checkpoint version 1, whose
  fixed part had 6 bytes; version 2 has 13, so the same refs now give
  768,907 bytes.

## GC roots

Every GC and scrub take their roots from one function, `collect_roots` in
`registry.rs` (GC-01). For each ref of every kind it reads the target
commit and gives two roots: the commit object (a file root, because a
commit is a value) and the tree of the commit (a metadata root). The head
commit and its tree are added last. It never reads a parent, so it never
marks one. A target that is not in the store or does not decode stops the
GC with an error: a GC on a partial root set would delete live data.

Three entry points use it:

| Function | Used by | A target that does not read |
| --- | --- | --- |
| `gc_roots` | offline `gc` (`StoreState::gc_roots`), the GC of `rehash` | error, no GC |
| `gc_roots_lenient` | scrub | the ref goes to the report, and the other refs give their roots |
| `gc_roots_with_floor` | the online GC of a mount; `DictMetadataStore::gc_roots` (`root delete --gc`), with the registry as its own floor, which gives the roots of `gc_roots` | error, no GC |

The online GC takes its roots in this order (`filesystem.rs`): `gc_begin`,
then `commit_cut` (it takes `commit_lock`), then a copy of the registry, the
head and the registry epoch, inside the hold of the request gate. The
commit objects are read after the gate is free. The first copy of a run is
the floor. A later part of the same run uses the floor and the current
copy. So a ref that is deleted in a run keeps its objects until the
run ends, and a ref or a head commit that is made between parts is a root
too.

A new ref must not name objects that a GC that runs now can sweep. `put_ref`
(protocol C) does this:

1. A target that is the head commit or the target of a ref is published at
   once: its objects are roots already.
2. Any other target (a raw commit hash) is refused at once when a GC runs
   (`GcRunning`). Else `put_ref` reads the GC state, verifies the whole
   state of the commit with no lock held (`verify_closure`: every tree
   node, manifest and chunk), then takes `commit_lock`. It publishes the
   ref only when the GC state is the same as before the verify. A GC calls
   `gc_begin` before its `commit_cut`, and the cut waits for
   `commit_lock`, so the GC copy has the ref, or `put_ref` sees the new
   state.
3. After two verifies with a changed state, the error is `GcRunning` when a
   GC runs now and `GcChangedDuringVerify` when none runs. A target that is
   not whole is `TargetUnresolved`.

`root create` writes a new commit of an empty tree, so its target is new
and is not verified. `put_ref_fresh` publishes it when the GC state is the
same as the state that the command read before it wrote the commit. Each
object of the commit was put after that read, so a GC that runs keeps it.
When a GC began between the two reads, `root create` writes the commit
again once, with a new state.

## Locks

| Lock | Kind | Holder |
| --- | --- | --- |
| The store lock: a `flock` on the store directory | exclusive | a writable mount; a tag or a pin mount of a store that this release can write; `gc`, `seed`, `rehash`; a root or pin command that changes the store and runs offline |
| | shared | a mount of a store that this release can only read |
| `mount.lock` (a file, not a `flock`) | | a mount of a store that this release can write; a crash leaves it |
| `roots/<id>.lock` | see [store-format.md](store-format.md#ref-files-in-the-store) | the mount of the ref, and the commands that remove a ref |
| `ctl/server.lock` | exclusive | the request thread of a mount of a store that this release can write |

A mount takes them in this order: the store lock, `mount.lock`, the lock of
its ref, the server lock. "Mounted" in `root list` comes only from the lock
of the ref, never from a file that a crash left. The commands that only
read (`root list`, `root log`, `pin list`) take no lock.

The store lock lets one writer use a store at a time. Shared holders can
be more than one, so two mounts of a store that this release can only read
can run at the same time.

## Temporary refs and expiry

A temp ref (kind `temp`) is a branch with an end. Two paths make one:

- `mount --commit <hash> --temp` (`make_temp_ref`): a temp ref at the
  commit, with no end time. The mount holds the lock of the ref. `put_ref`
  checks the commit (protocol C) before the ref is written.
- A mount that moves away from a head that no ref names
  (`rescue_detached_head`): a temp ref at the old head commit, with the
  end time now + 24 h (`TEMP_TTL_SECS` = 86,400 s).

At a clean unmount, a temp mount writes one switch record whose owner is
the default branch and whose registry leaves the temp ref out
(`finish_temp`). When `root set <ref> kind branch` made the ref a branch,
the ref stays. When the mount did not end cleanly, the ref stays with no
end time. The next writable mount start gives it the end time now + 24 h
(`sweep_temp_refs`), after the replay of its write log. The rule: a ref of
kind `temp` that is not the owner, has no `expires` value, and whose lock
no process holds. The end time is not set when the ref is made, because a
mount that runs longer than 24 h and then crashes would find it over.

A pin can have an end time too: `pin add --ttl` stores the absolute time
now + TTL in `expires` (`parse_ttl`: a number and one unit of `s`, `m`,
`h`, `d` or `w`, more than zero, at most 3,650 days).

The expiry pass (`run_pass` in `expiry.rs`, PIN-02) removes the refs whose
end time is now or earlier:

- Each removal is an explicit `RefDel` record, synced. No reader hides a
  ref because of the clock.
- The pass never removes the owner ref, the default branch or a ref whose
  lock a process holds. It takes the lock of each ref before it removes it.
- A command reads the clock once (`Now::read`) and gives that one `now` to
  the pass and to its own records.
- When `now` is lower than the high-water time, the clock went back. The
  pass then removes nothing and gives a note, and it does not raise the
  high-water time. A mount start then does no sweep, and a rescue ref gets
  no end time: an end time from a clock that is behind can already be over
  when the clock is correct again.
- An `expires` value that is not decimal digits is never an end time; the
  pass gives a note.

The places that run the pass are in "Expiry" in
[docs/user/roots.md](../user/roots.md#expiry).

## Live operations

A mount holds the store lock, so a root or pin command cannot open the
store. It sends the request to the mount through files in `ctl/` (D17,
LIVE-01; `ctl.rs`). The file names and modes are in
[store-format.md](store-format.md#ref-files-in-the-store).

- How a command chooses (`ctl::mode`): when it gets the store lock, it runs
  offline. When the store lock is held and a server holds
  `ctl/server.lock`, it sends the request. When the store lock is held and
  no server runs, it stops with "is in use".
- One thread of the mount (`slicefs-ctl`) runs the requests, one at a time,
  the oldest first (the UUIDv7 names sort by time). Both sides look every
  200 ms (`POLL`). The request thread never runs a GC: `root delete --gc`
  asks the GC thread of the mount after the reply.
- Each change on the mount is one synced record before the reply, as
  offline. The mount commits on its own schedule. `root commit` of the
  mounted ref commits at once when the mount has changes that are not
  committed.
- A tag or a pin mount serves `root list` and `pin list`, and refuses each
  change.
- The client waits with no time limit. When the server lock goes free
  first, or when the files of the request are gone, it stops with one of
  these errors (`ctl::send`):
  - `the mount of <store> ended before it answered request <file>; the request may or may not have run; root list shows the refs now`
  - `the files of request <file> are gone with no answer: a new mount start removed them, or the mount could not write its reply; the request may or may not have run; root list shows the refs now`
- A mount start removes the request files that a crash left, before it
  takes the server lock, so a request of a mount that crashed never runs.
- On a file system with no `flock`, the server takes no lock, no client
  sees it, and each command runs offline beside the mount (see
  [docs/user/limits.md](../user/limits.md)).

The waits of each command are in "How long a request waits" in
[docs/user/roots.md](../user/roots.md#how-long-a-request-waits).

## Rehash and scrub

`slicefs rehash` (offline, `rehash.rs`; "Rehash (#62)" in
[chunk-store.md](chunk-store.md)):

- The live commits are the head commit and the target of each ref. Rehash
  writes a new commit object for each of them on its new tree, with the
  same time, node and message.
- The rewrite runs parents first, in the order of the links, not in the
  order of the registry (`parents_first`, an explicit stack, no
  recursion). A live parent gets its new hash. A parent that is not live
  keeps its old hash; the GC of the rehash frees it, so it reads as pruned.
- RAM: the run keeps the key, the tree and the live-parent indices of each
  live commit, not the commit itself; the rewrite reads each commit again
  when it writes it. The walk of `parents_first` keeps one stack frame
  (16 bytes) per commit on its path, not one per link. So the RAM is
  bounded by the registry cap (about 20 MB at most; "Memory and disk" in
  [chunk-store.md](chunk-store.md#memory-and-disk)).
- A commit gets a new object when its tree changed, when its key has
  another hash, or when one of its parents got a new hash.
- `Registry::remap_targets` moves the target and the parent of each ref
  with the same old-to-new map. Then one switch record makes the new head
  and the new registry current (`write_switch_segment`), and a full GC with
  the roots of the new state frees the old objects.

`slicefs scrub` (`scrub.rs`; [docs/user/scrub.md](../user/scrub.md)):

- The verify pass reads each object that the roots reach, one time: the
  roots of `gc_roots_lenient`, so the commit and the tree of every ref and
  of the head.
- It reads the root node of the head tree and of each distinct tree of the
  refs. A tree that the head or an earlier ref (in ID order) has is not
  read again.
- After damage, the path pass walks the head tree first, then each
  distinct ref tree. A use in the head tree has `root: "live"`; a use in a
  ref tree has `root: "ref"` and the JSON field `ref` (the full ref ID).
  The text line is `ref <short ID> (<name>)`. When the report holds the cap
  of file uses, the trees that are left are not walked.
- Scrub never reads a parent.

## Crash tests

In-process tests (no FUSE mount; `cargo test --workspace` runs them):

| Test | What a crash hits |
| --- | --- |
| `commit_crash_tests.rs` `a_cut_commit_reloads_to_a_consistent_tree` (`cut_then_crash` at each `CommitFault`) | each step of a commit |
| `branch_wal_tests.rs` `ref_put_and_ref_del_replay_above_the_covered_lsn` | a crash after the root segment of a commit and before the removal of the older segment: the later checkpoint and its ref records win |
| `branch_wal_tests.rs` `an_unsynced_mutation_is_lost_but_the_tree_is_consistent` | a torn last record |
| `registry_store_tests.rs` `a_commit_stopped_at_any_point_keeps_head_and_registry_together` | the head and the registry of a commit |
| `ctl_spool_tests.rs` `registry_changes_under_no_wal_survive_a_crash` | ref changes through the spool under `no-wal` |
| `mount_roots_tests.rs` `crash_matrix` | each step of a mount start |
| `temp_branch_tests.rs` `a_temp_mount_that_did_not_shut_down_keeps_its_ref` | the end of a temp mount |
| `rehash_tests.rs` `crash_after_each_step_then_rerun` and `a_chain_after_a_stop_at_each_step_then_rerun` | each step of a rehash, with a parent chain |

The real-process crash rounds (`scripts/docker-linux-test/crash.sh`, in
Docker) run a ref actor beside the file load in the `kill` and the `stop`
modes. The actor runs `root create`, `root clone`, `root delete`,
`root commit` (also with `--snapshot`), `pin add` and `pin rm` through the
`ctl/` spool of the live mount. After each crash a check
compares the refs with the journal of the actor, reads `root log` of every
ref, mounts one tag or pin of the actor read-only, and runs scrub. The
rules and the results are in "The ref actor", "The check rule" and
"Results" of [write-log.md](write-log.md#the-ref-actor).

## Limits and later work

| Item | Limit | Set by |
| --- | --- | --- |
| Refs in one registry | 16,384 | `MAX_REFS` |
| Registry checkpoint | 32 MiB | `MAX_CHECKPOINT_BYTES` |
| Refs, soft limit | 10,000, measured | [ref-scale.md](../research/ref-scale.md) |
| Name | 255 bytes, checked by the commands | `MAX_NAME`, `validate_name` |
| Properties of one ref | 64 | `MAX_PROPS` |
| Property key | 64 bytes | `MAX_PROP_KEY` |
| Property value | 1,024 bytes | `MAX_PROP_VALUE` |
| Commit message | 64 KiB | `MAX_MESSAGE` |
| Parents of one commit (format) | 255 | `Commit::encode` |
| TTL of `pin add --ttl` | 3,650 days | `MAX_TTL_SECS` |

Known costs:

- The registry is whole in RAM and in each commit; see the soft limit.
- `GcRoots::push_commit` is quadratic in the number of distinct commits:
  1,193 ms for 16,384 pairs (measured in
  [ref-scale.md](../research/ref-scale.md)). It runs once for each GC
  part.
- A ref from a raw commit hash verifies the whole state of the commit:
  7,142.1 ms on a 1,000,000-file state.

Later work (`.planning/REQUIREMENTS.md`):

- FUT-01: pins on one file manifest.
- FUT-02: pins on a directory subtree (a format change).
- FUT-03: retention policies (keep the last N commits or T days).
- FUT-04: the registry as a prolly map, for refs above the soft limit.
- FUT-05: sync of commits and refs between nodes.
- FUT-06: the control channel
  ([#87](https://github.com/o2alexanderfedin/slicefs/issues/87)) in place
  of the `ctl/` spool, and several mounts of one store
  ([#92](https://github.com/o2alexanderfedin/slicefs/issues/92)).
