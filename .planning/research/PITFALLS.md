# Pitfalls Research

**Domain:** SliceFS v2.4 "Commits and refs": commits, refs (branch, tag, pin, temporary branch), clone, TTL, `root` and `pin` commands, per-root write lock and a request file for live operations (#86, #88-#91), added to an existing Rust FUSE dedup store with online GC (exact mark, touched set, commit gate), a write log and `mount.lock`.
**Researched:** 2026-11-29
**Confidence:** HIGH for items read from the current code (repo-relative file references). MEDIUM for prior art (git, containerd, IPFS: web results cross-checked, `classify-confidence --provider websearch --verified`) and for the UUIDv7 layout (RFC 9562, computed by hand). LOW where marked. Nothing here was run: no spike or test was executed for this research.

## Scope

This file covers only what is new in v2.4. It does not repeat the v2.2 and v2.3 material (locks, dirty budget, prolly maps, rehash safety).

There is no ROADMAP for v2.4 yet, so phases are named by topic:

- **Registry core**: record format, in-RAM index, name and ID resolution, per-root lock.
- **GC from the registry**: one root collector, the live-set protocol.
- **Commit objects**: commit format, head move, weak parents.
- **Root commands** (#88-#91): create, list, set, unset, clone, delete, commit.
- **Mount and write log**: `mount --root`, `mount <hash> --temp`, replay.
- **Request file**: live operations on a mounted store.
- **Pins and TTL**: `pin add|list|rm`, expiry, temporary branch cleanup.
- **Tags replace snapshots**: removal of `SnapshotRecord`, scrub, rehash, stats.
- **Crash tests and docs**: model, `limits.md`.

**One ordering rule:** GC from the registry must land together with the registry, before any command can make a second ref. A store that has a ref that GC does not see is a data-loss bug on the first GC.

---

## Critical Pitfalls

### Pitfall 1: A ref kind or a ref source that one of the root collectors does not see

**What goes wrong:**
GC frees the objects of a branch, pin or temporary branch that it did not know. Today the live roots come from several places:
- online: `SliceFsFilesystem::gc_start_with` (`crates/slicefs-cli/src/filesystem.rs:2457`) uses `meta.snapshot_roots()`;
- the background GC (`crates/metadata/src/gc/background.rs:99`) uses `snapshot_roots()` too;
- offline `slicefs gc` (`crates/slicefs-cli/src/gc.rs`, "Collect roots") builds its own list from `load_store_from_segments` (current root + snapshots);
- `rehash` has its own `RootSet { current, snapshots }` (`crates/metadata/src/rehash/mod.rs:78`);
- `scrub` walks the roots to name damaged files and snapshots.
A new ref kind that is added to two of five places passes every unit test of those two.

**Why it happens:**
`snapshot_roots()` is named for snapshots and the offline path never called it. A developer adds "all refs" to the path that the new test uses.

**How to avoid:**
- One function, `registry.gc_roots(now) -> Vec<RootTarget>`, in the metadata crate. Delete `snapshot_roots` and the `(root, snapshots)` tuple of `load_store_from_segments`, so the compiler finds every caller.
- Make GC refuse to run when the registry did not load whole (any decode error, a short read, a CRC error). Never "skip an unknown record" for registry records (see Pitfall 6).
- A test that creates one ref of each kind, runs GC through each path (online, request, offline, partitioned fallback `run_partitioned`), and then runs scrub: no object is missing.

**Warning signs:**
`snapshot_roots` still exists after the registry lands. A GC test that has only branches.

**Phase to address:** GC from the registry (lands with Registry core).
**Confidence:** HIGH (code read).

---

### Pitfall 2: Registry changes while a GC marks (roots read at the wrong time)

**What goes wrong:**
Three different races on one mark.
1. `gc_start_with` drops the commit gate and only then reads `snapshot_roots()` (`filesystem.rs:2447-2461`). With a snapshot list that only changes offline this is safe. With refs that change live, the registry read is no longer atomic with `gc_begin_full` (the start of the touched set).
2. A ref is created or moved to a state that exists but is not in the root set of this GC. The touched set records objects that are *put or read* (`docs/design/chunk-store.md`, "Online GC"). A `pin add` or a clone writes one registry record and reads no object, so it protects nothing, and even a read of the root node protects that node only, not its subtree.
3. A ref is deleted while the mark runs. This is safe only because the root list was copied at the start. If the mark re-reads the registry lazily (per partition in `run_partitioned`, or per group), the deleted ref vanishes in the middle and some partitions mark with a different root set than others.

**Why it happens:**
The existing design has no live source of roots except the mounted root, which GC itself cuts under the gate. Refs are the first roots that change independently of the gate.

**How to avoid:**
- Capture the registry (roots + an epoch counter) under the same exclusive gate hold as `gc_begin_full`, and pass that frozen list to the whole GC, partitions included. Do not re-read.
- Every registry mutation that adds or moves a root takes the gate shared (or a registry lock that is ordered with the gate in the lock rank table). Add the new locks to the debug rank checker.
- A ref that points to a state made by a live source (a clone of a branch, a tag of a branch head) needs no more protection than the above: the source was in the frozen list, or the state was put after `gc_begin` (touched).
- For a ref to an existing hash that no live ref holds, see Pitfall 3.
- Test: a harness thread that creates, moves, clones and deletes refs in a loop while GC runs with a tiny `gc_sort_chunk_ids` (many partitions), plus a model check of "every ref that existed at the end of the GC still has all its objects".

**Warning signs:**
`scrub` reports "missing" objects after a run that mixes `root clone` or `pin add` with `slicefs gc`. A registry read that is not under the gate.

**Phase to address:** GC from the registry; extend the stress harness (#127 style) in Crash tests.
**Confidence:** HIGH for the code facts; MEDIUM for the exact lock order (to be fixed by the plan).

---

### Pitfall 3: A ref to a raw hash revives a state that is already garbage (or half swept)

**What goes wrong:**
`pin add <hash>`, `mount <hash> --temp`, and `root clone` from a hash or from a tag that was just removed take an *existing but unreferenced* state. The state is garbage that no GC has swept yet, or that a running GC has swept in part. The new ref is created, and the next GC (or the running sweep) deletes part of it. The store then has a ref with missing nodes. Git has the same race and covers it with a 2-week prune grace period, and its maintainers say that shortening it makes the race more likely and that no step is atomic ([git-gc docs](https://git-scm.com/docs/git-gc/2.38.0), [lore: git gc race](https://lore.kernel.org/git/87sgvrax0o.fsf@evledraar.gmail.com/)). containerd puts the whole burden on a lease that the client holds before it uses any resource, and its tracing GC doc says the roots must not change until the result is used to delete ([containerd GC](https://containerd.io/docs/2.2/garbage-collection/)). IPFS keeps `ipfs add` pinned by default for the same reason ([IPFS pinning docs](https://docs.ipfs.tech/how-to/pin-files/)).

**Why it happens:**
"The object exists" is taken as "the object is live". With a content-addressed store, a hash always resolves until the sweep removes it.

**How to avoid:**
- **Publish, then verify.** Write the ref first (a root for any GC that starts later), then walk the whole target state with reads (reads are touched, so a GC that is running keeps what the walk reads). If the walk finds a missing object, delete the ref again and fail with a clear error. Never verify first and publish after: a GC can begin and end between the two.
- The walk is O(state) and is needed only for raw-hash targets. A target that is named by a live ref (clone of a branch or tag) needs no walk (Pitfall 2).
- Add a grace rule in addition to the protocol, not instead of it: the sweep keeps objects that were written in the last N minutes (the existing `boundary` already limits the sweep to packs sealed at `gc_begin`; check that a pack that holds a freshly deleted ref's state stays for at least one more GC). This is the cheap defence for a user who runs `root delete` and then `pin add <hash>` a minute later.
- Document that a raw hash of a deleted state may be gone (`docs/user/limits.md`).

**Warning signs:**
A plan step "check that the root object exists" and nothing more. A test of `pin add <hash>` that runs with no GC in parallel.

**Phase to address:** Pins and TTL (pin add), Mount and write log (`--temp`), Root commands (clone from hash).
**Confidence:** HIGH (the touched-set rule is read in the docs; prior art MEDIUM).

---

### Pitfall 4: TTL expiry decided at different times by different readers

**What goes wrong:**
Expiry is a predicate `expires_at < now` that each reader evaluates alone. GC reads `now` at its start and drops the ref from the roots; a `root clone` that runs a second later, or a `root list`, still sees the ref and clones its state. The clone then points to a state that this GC is about to free (it was not in the frozen roots, and nobody read it). Or a ref that is mounted expires, and the next commit moves a head that no longer exists: the unmount commit fails and the session's data is lost.

**Why it happens:**
TTL looks like a field, not like a state change.

**How to avoid:**
- Expiry is an explicit registry record ("ref expired/removed", synced), written *before* the root list is captured. After that record, every reader sees "not found". There is no lazy predicate in readers, except a list that marks "expires in the past, not yet removed".
- Evaluate `now` once per sweep of the registry, store it in the record, and use the same value for the whole GC.
- A mounted ref (its root lock is held, flock alive) is never expired. Its TTL is checked again after the unmount. Define it: TTL counts from the last unmount or the last head move, not from creation (a temporary branch that was mounted for a week must not vanish at once at unmount).
- A clone that is in progress holds the ref's registry entry (the lookup and the clone record are one registry-lock hold), so expiry cannot run between them.

**Warning signs:**
`is_expired(ref, SystemTime::now())` called in more than one place. A `commit` on a ref id that returns "not found".

**Phase to address:** Pins and TTL (design in Registry core).
**Confidence:** HIGH for the race; the fix is a design choice (MEDIUM).

---

### Pitfall 5: Wall clock jumps expire everything (or nothing)

**What goes wrong:**
TTL and UUIDv7 use wall time. A VM resume, a macOS sleep with a bad RTC, an NTP step or a wrong date on a CI runner moves `now` by days. All TTL pins and temporary branches expire in one step, and the next GC frees data that cannot be brought back. A clock set back does the opposite and never expires anything (a slow leak). `Instant` (monotonic) does not survive a restart, so it cannot be the only answer.

**Why it happens:**
TTL is stored as an absolute time (needed after a restart), and the check trusts the clock.

**How to avoid:**
- Store `expires_at` as an absolute `u64` (never a duration; replay would add it again), computed with a saturating add. Parse `--ttl` with a bound (reject 0, negative, and values past a fixed maximum, such as 10 years).
- Keep a **clock high-water mark** in the registry (the largest `now` seen at any registry write or commit). If `now < high_water`, do not expire anything, and print a warning. If `now - high_water` is larger than a bound (a store that was closed for 3 months is legitimate; so use a *two-step* rule instead): expiry first writes a tombstone "expired at T", and objects of tombstoned refs stay one more GC cycle after a minimum wall delay (for example 1 hour) before they stop being roots. A jump that is later corrected can then be undone (`root list --expired`, an `undelete`).
- Expiry runs from the GC thread of a mount or from an explicit command, not on every open.
- Test with an injected clock (the repo already has `RealClock` in `gc_pacing`): jump forward 10 years, jump back, then check what survives.

**Warning signs:**
`SystemTime::now()` in the registry code, with no `Clock` trait. No "expired, not yet removed" state.

**Phase to address:** Pins and TTL.
**Confidence:** MEDIUM (design reasoning; no incident in this repo).

---

### Pitfall 6: Registry records vanish at WAL rotation, at compaction, or by a silent skip

**What goes wrong:**
Registry records are planned to live "in the segments next to `RootUpdate` and `SnapshotRecord`" (#86). Today:
- Both commit paths build a **seed** of `RootUpdate` + one `Snapshot` per snapshot, then start a new segment and delete the older ones (`store.rs:592-602` `rotate_wal`, and `store.rs:1310-1314` in the commit path with `install_root`). Any registry record that is not in the seed is lost at the next commit.
- The seed grows with the refs, so every commit writes O(refs) records. With 100k temporary branches (a CI farm) each 30-second commit rewrites 100k records and syncs them.
- `SegmentReader` **skips unknown record types** (`segment/reader.rs:12`). A decoder bug or a binary without the new types does not fail: the refs are just not there, and GC frees their data.
- `compact_segment` (`segment/compaction.rs`) lists the known entry types in a `match`; a new variant without an arm is a compile error (good), but an arm that drops it by copy-paste is not.

**Why it happens:**
The snapshot list was small and rarely changed, so "re-write all of it at each rotation" was fine.

**How to avoid:**
- Decide early: **own registry log**, separate from the write-log segments (own file, own CRC and sequence, a checkpoint file replaced with temp + fsync + rename + directory sync, a log that follows it). Reason: the write log cuts and deletes at each commit; the registry does not follow that rhythm. If the owner keeps the registry in the segments, the seed must include every live registry record and the commit cost test must run with 100k refs.
- Registry records must be **hard errors** on decode problems. Give the store format an incompat flag for the registry, so any binary that does not know it refuses the store (the format policy in `store-format.md` already says every new setting comes with a flag; there is no backward compat to keep, but a binary of the old format must still refuse, not skip).
- Test: create refs of all kinds, commit 3 times (rotations), kill -9, remount, compare the registry with a model.

**Warning signs:**
`list_snapshots()` appears in a seed after the registry lands (two sources). A commit-time benchmark that is flat at 10 refs and grows at 10k.

**Phase to address:** Registry core.
**Confidence:** HIGH (code read).

---

### Pitfall 7: Crash order of registry changes, and of commit + head move

**What goes wrong:**
- **Dangling ref:** the record is synced before the objects it names. A crash leaves a ref to a missing commit; the store cannot mount that root. The existing commit path gets this right (`BeforePreRootSync`, `BeforeRoot` fault points, `store.rs:1295-1310`); a new path (`root create`, `clone`, `pin add`, `root commit` through the request file) is a separate path and repeats the mistake.
- **Skipped put:** `root create` knows the hash of the empty tree and skips the put ("it is a constant"). An earlier GC freed it. The new root points to nothing. `root create` must put (or read) the empty-tree root, the commit object and the empty-state nodes every time (a dedup hit counts as a touch, `chunk-store.md` "Online GC").
- **Half record:** a record that spans two writes (create + set name). The issue's acceptance says "either no new root or a full one": create and `--name` must be one record, not two.
- **Plain fsync on macOS** does not flush the drive cache; the write log uses `F_FULLFSYNC` by config. A new `File::sync_all` in registry code is weaker than the log it sits next to.
- **Head move without compare:** two commits (the timer and `root commit`) both read the head `H0`, make commits with parent `H0`, and the second overwrites the first. Not data loss (the tree is cumulative) but the parent chain forks and the "nothing changed" reply is wrong.

**How to avoid:**
Fixed order, in one function used by all paths: put objects, sync the pack and the file content (the `pre_root_sync` hook), append the registry record, sync with the log's primitive. Head moves are compare-and-swap on the old head under the commit lock. Add a `CommitFault`-style injection point for each new path and run the existing 50-round crash tests on them. Tests: kill between every step (the model of `examples/crash_load/model.rs` needs to know refs).

**Warning signs:**
A registry write that uses its own `fsync` call. A function that returns a ref ID before the sync.

**Phase to address:** Commit objects, Root commands.
**Confidence:** HIGH (existing order read in `store.rs`).

---

### Pitfall 8: The write log has no root identity

**What goes wrong:**
There is one global write log. Replay loads "the last `RootUpdate`" and re-runs the `Op` records after it (`docs/design/write-log.md`, `oplog::replay_log`, `mount.rs:552`). No record names a root, and `mount.lock` is an empty file. With several roots:
1. Crash while root B is mounted. Next command is `mount --root A`. The log of B is replayed onto A. If the inode numbers fit, it applies silently (the only check is a mismatch error, "the log and the root do not belong together"), and B's writes land in A. If not, the mount fails with an LSN error and the user cannot reach A.
2. `mount --root A` replays nothing (the log belongs to B), commits, and the commit **rotates the log and deletes the segments**, including B's un-replayed `Op` records. fsynced data of B is gone.
3. An offline `root commit` or `root create` on a store with a dirty log appends or rotates the same segments.
4. A temporary branch is removed at unmount, but a crash left its `Op` tail with no ref.

**How to avoid:**
- Every cut record (`RootUpdate`, now "head moved") names the ref ID, and the log records a **session header**: ref ID + the head commit the ops build on. Replay checks that header against the registry and refuses on a mismatch, with the ref name in the message.
- Rule at open: if the log has an op tail, replay it onto *its own* ref first, whatever `--root` says (or refuse and print the exact command to replay). Nothing may rotate the log before that.
- `mount.lock` can carry the ref ID and a session ID (it is already a file; writing content into it is free).
- The state of a temporary branch with an op tail is replayed and committed, then removed, or kept until its TTL (decide; do not drop it).
- `root commit` on an unmounted root (#91) is the replay path; test it for each combination of crashed ref and requested ref.

**Warning signs:**
A test of `mount --root` that always unmounts cleanly. Any code that reads `last_root` without a ref ID.

**Phase to address:** Mount and write log.
**Confidence:** HIGH (code and doc read).

---

### Pitfall 9: The request file cannot carry more than one GC request

**What goes wrong:**
`gc.request` is a one-slot, one-purpose channel (`crates/slicefs-cli/src/online_gc.rs`). Reuse it for `root create|clone|delete|commit` and these fail:
- **Not atomic:** `request_gc_mode` uses `fs::write`. The GC thread can rename and read the file between create and write, and see an empty text. For GC an empty text means "normal GC" (harmless). For `root delete <id>` a half-written line can name a prefix of the real ID.
- **One slot, one result:** two CLI calls overwrite each other's request, and each deletes the other's `gc.result` (`remove_file(&result)` at start).
- **Stale request runs later:** on timeout the client removes the request (`online_gc.rs:326-330`), but the mount may have renamed it a moment before: it runs, and the client reported failure. A request left by a dead client, or by a client that timed out while the daemon was busy, is executed after a restart of the daemon. The thread start removes `gc.running` and `gc.active` but **not** `gc.request`. A stale `root delete` is data loss; a retried `root create` makes two roots.
- **Picked up only between GC runs:** a GC of a big store takes minutes, so `root create` waits behind it. The client keeps waiting only while the heartbeat is fresh, so a long GC means a hang, not an error.
- **Commands change the registry while a GC runs on the same thread's schedule**: if a separate worker takes them, Pitfall 2 applies.
- **No identity of the sender:** the daemon cannot tell a live client from a leftover.

**How to avoid:**
- A request directory: `requests/<UUIDv7>.req`, written to a temp name and renamed in; the result `results/<same id>` written the same way. The daemon claims by rename and handles each ID once; the ID is stored with the result so a retry returns the stored result (idempotent). The client removes its own result.
- Requests carry a deadline and the client's PID or a start token; the daemon ignores a request that is older than its deadline, and deletes all requests at start.
- A separate worker thread for registry requests (a short queue), not the GC thread. It takes the gate and registry locks in the documented order. A long GC then does not block `root create`.
- Only commands that must run in the mount's memory go through the file (commit, clone with `--commit`, delete of a ref the mount holds a lock on, GC). Create, pin add and tag of a hash do not need the mount if the registry is a separate log with its own lock (Pitfall 6): fewer paths, fewer races.
- Keep one test file for the protocol (kill the client mid-write, kill the daemon mid-request, two clients, stale files at start).

**Warning signs:**
Request text parsed with `trim() == "full"`-style code for new commands. No request ID in the result file.

**Phase to address:** Request file.
**Confidence:** HIGH (code read).

---

### Pitfall 10: "Mounted?" is decided by the existence of `mount.lock`

**What goes wrong:**
`gc_report` and the snapshot commands decide online or offline with `mount.lock.exists()` (`gc.rs:166`, `snapshot.rs:51`). A crash leaves `mount.lock`. Every `root` command then waits 10 s for a daemon that is not there and fails ("is the daemon alive?"), until the user mounts and unmounts to clean up. The reverse: a read-only mount holds the shared flock and makes **no** `mount.lock` (`header.rs:668`), so a root command sees "unmounted", tries the offline path, and is refused by the flock with a message that says "gc, seed, rehash, snapshot..." and not "root".

**How to avoid:**
One helper `store_state(store) -> {Free, DirtyLeftover, WritableMount, ReadOnlyMount}` built from the flock (`header::store_lock_held`, shared vs exclusive) first and `mount.lock` second. Free + `mount.lock` present = a crash left it: offline commands may run, but they must not rotate a dirty log (Pitfall 8). `WritableMount` = use the request path. `ReadOnlyMount` = refuse with a message that names the root commands. Unit-test all four states for every `root` and `pin` command. The no-`flock` file systems (`StoreLock { _dir: None }`) need a documented behaviour: refuse registry writes, do not fall back to "free".

**Warning signs:**
`.exists()` on `mount.lock` in new code.

**Phase to address:** Registry core (helper), every command phase uses it.
**Confidence:** HIGH.

---

### Pitfall 11: Per-root write lock: a stale file, or a check without the lock

**What goes wrong:**
"One root cannot be mounted twice" built from a lock *file* (create-exclusive) is stale after a crash, and has a PID-reuse problem. A check built as `is_mounted(root)` followed by the action has a gap: `root delete X` checks "not mounted", then `mount --root X` starts, then the delete record is written, and the mount runs on a deleted ref. The same for `root clone --commit` and TTL expiry.

**How to avoid:**
- Lock = `flock` on a file named by the **UUID** (never the user name: path characters), held for the life of the mount, as the store lock is. A crash frees it.
- Every operation that must exclude a mount (`delete`, expiry, `set` of a head, the `--temp` cleanup) takes that same lock **exclusive and keeps it** until its registry record is synced. A mount takes it before it reads the head.
- Until #92 only one mount exists per store, but the lock has to be right now: it is what #92 will reuse. Do not let "the store lock already excludes it" replace the per-root lock in the code paths.

**Warning signs:**
A function `is_root_mounted()` that returns a bool.

**Phase to address:** Registry core (lock), Root commands (delete), Pins and TTL.
**Confidence:** HIGH for the TOCTOU; MEDIUM for the exact layout.

---

### Pitfall 12: GC is skipped because only `current_root()` is compared

**What goes wrong:**
The GC thread skips a due GC when the root is unchanged and a re-check has already run (`skip_due_gc`, `online_gc.rs`; `unchanged` is `current_root() == last_root && !has_uncommitted_changes()`). A `root delete`, `pin rm`, a TTL expiry or a tag removal changes **no** root of the mounted tree. The GC that should free that data is skipped, and `root delete --gc` reports "freed 0 B". Space leaks until the next write. The first GC after a registry change must also not count as a "re-check run": the registry change is a new change. Also the duty rule (`GC_DUTY`) and `--gc-interval 0` ("only on request") apply: `--gc` after a delete needs the request path and a forced run.

**How to avoid:**
Add a `registry epoch` (a counter that goes up on every record that removes or moves a root) to the "unchanged" test and to `last_root`. `root delete --gc` and `pin rm --gc` force a run that ignores skip and duty. Test: delete a big branch, run `slicefs gc` on the mounted store, assert the freed bytes.

**Warning signs:**
`gc.result` with "freed 0" right after a delete of a branch that had unique data.

**Phase to address:** GC from the registry; Root commands (`--gc`).
**Confidence:** HIGH.

---

### Pitfall 13: Weak parent links done wrong in either direction

**What goes wrong:**
- **Strong by accident:** the mark decodes a commit and follows every `ObjectKey` in it, or a generic "reachable from this object" walk follows the parent field. History is then kept forever. The explicit design ("old history stays only while a ref pins it") is silently void, and nothing fails: only the store never shrinks.
- **Weak, and everything else assumes it exists:** `root list` ("parent" column), `log`, diff and scrub read the parent commit and fail with "missing" when GC freed it. Scrub counts `chunk_store::Error::Missing` as damage (`scrub.rs:236`): a freed parent would show as a corrupt store, with exit code 1.
- **The commit object itself is not marked.** A ref that points to a commit must keep the *commit object*, as well as its tree. If the mark only walks the tree, the commit object is swept and the tag points to nothing.
- **Time in the hash:** the commit has a time and a node ID, so each timer tick makes a new commit hash even when the tree is the same. `current_root()` then changes each tick, the GC "unchanged" test never holds (Pitfall 12), and the "nothing changed returns the current state hash and writes nothing" rule of #91 breaks, because it compares the wrong hash.

**How to avoid:**
- The commit decoder returns two fields with two names: `tree` (strong) and `parents` (weak); the mark API takes only `tree`. A test: 1000 commits on a branch, GC, then the store size equals one state plus one commit object per ref. A second test of the opposite direction: a ref's commit object survives GC.
- Scrub, `root list` and any history walk treat a missing parent as "pruned" (print the hash and a marker). Scrub checks the parent only to say "pruned", never as an error.
- "Changed" is decided by the **tree hash**, not the commit hash. A commit is made only when the tree changed or the user asks.
- Commit hash in tests: pass a fixed clock and node ID.

**Warning signs:**
A `fn children(&self) -> Vec<ObjectKey>` on the commit type. A test that compares commit hashes after a replay.

**Phase to address:** Commit objects.
**Confidence:** HIGH for the code facts about scrub and the unchanged test; MEDIUM for the design details.

---

### Pitfall 14: Name, number and ID resolution is ambiguous in ways the issue text does not cover

**What goes wrong:**
- **One name, one value:** the current code has `snapshots_by_name: HashMap<String, u64>` (`store.rs:349`): one version per name. The issues allow two refs with one name ("lookup fails with ambiguous"). A copied map silently keeps the last one, so "ambiguous" never fires.
- **Number before name:** `find_snapshot` parses a numeric string as a version first (`store.rs:1436`). A tag called `2024` or `1` cannot be found by name. A name that is all hex (`cafe`, `deadbeef`, `1234`) is at once a name, an ID prefix and a hash prefix.
- **Cross-kind names:** a branch and a tag with one name; `mount --root X` takes branches only, `clone` takes any. Without a rule, "unique name" is checked per kind in one command and over all in another.
- **Race:** two `root create --name x` at once both pass the "does it exist" check. Names must be checked at lookup (as the issue says), but also reported at create: print a warning, never refuse silently.
- **Text:** empty names, `-` at the start (looks like an option), `/`, NUL, newline, spaces, case, Unicode forms (NFC vs NFD on macOS), names that look like a full UUID, and the reserved word for the default root. The record has a `u32` length (`SNAPSHOT_NAME_LEN`), so there is also a size limit to enforce on set.

**How to avoid:**
Write the **resolution rule once**, in one function that every command calls: exact full ID > exact name (all kinds that the command accepts; more than one = ambiguous error that lists the candidates with kind, ID and time) > unique ID prefix. A hash is never taken by name resolution: use `--hash`, or require 12+ hex characters. Reject at `set name`: empty, leading `-`, control characters, over 255 bytes, a string that parses as a UUID or a number. Normalize to NFC. Keep a `HashMap<String, SmallVec<id>>`. Keep the index bounded for 100k refs (sorted vector, not a map per name).
Remove the number-first rule in the new code (snapshots go away anyway).

**Warning signs:**
`HashMap<String, RefId>` in the registry. A test for ambiguity that has no numeric or hex name.

**Phase to address:** Registry core.
**Confidence:** HIGH (code read).

---

### Pitfall 15: UUIDv7 prefixes are mostly the same time bytes

**What goes wrong:**
The CLI takes "a unique ID prefix". A UUIDv7 (RFC 9562) starts with a 48-bit millisecond timestamp, then a version nibble, then random bits. The first 8 hex digits are the top 32 bits of that timestamp: they change only every 2^16 ms (about 65.5 seconds). Every ref made in the same minute shares an 8-character prefix. `root create` in a script, or a CI run of temporary branches, gives refs whose short prefixes are all ambiguous; the first digits of the *random* part come only after position 15 (with the dash and the version digit). A user who copies the first 8 characters, as with a git hash, hits "ambiguous" or, worse, the wrong ref after a rename.
Also: within one millisecond a plain generator gives no order, so "list sorted by ID is creation order" is false unless a monotonic generator is used (counter in `rand_a`).

**How to avoid:**
- Print and accept the **tail**, or print the shortest unique prefix *from the end* of the 32 hex digits; show the full ID in `--json`. Or print a short form made from the random part (say 8 characters from the 62 random bits).
- Use the monotonic `ContextV7`-style generator, one per process, and keep a persisted high-water mark of ID time to survive a clock step back (ties to Pitfall 5).
- A prefix match is only accepted when it is unique **and** at least 6 characters; the error lists the matches.
- Case-insensitive; accept the form with or without dashes.

**Warning signs:**
A test that creates 3 refs in a loop and then resolves by the first 8 characters.

**Phase to address:** Registry core.
**Confidence:** MEDIUM (RFC layout; arithmetic by hand; no source fetched for this run).

---

### Pitfall 16: Temporary refs that nobody removes

**What goes wrong:**
"Deleted at unmount" depends on a clean unmount. `kill -9`, a power loss, a forced FUSE-T or FSKit unmount that never calls `destroy()`, or a crash during `mount <hash> --temp` after the ref was created and before the mount started, leave the ref forever, and with it a GC root for the whole state it points to (including everything the session wrote). No TTL means no backstop. Also: the temp ref is created by `mount --temp` for every test run, so one leak per run. Also `--auto-snapshot` (mount option, `mount.rs:390`) would make an immutable tag on every clean unmount; it grows without end unless a retention rule exists.

**How to avoid:**
- A temporary branch **always has an owner and a TTL**: the owner is the root lock (flock). A default TTL is applied when the user gives none (for example 24 h, set in the registry, shown in `list`).
- Cleanup rule (one place): at any mount start and at each GC, a temporary ref whose lock is free (nobody holds it) and whose TTL passed, or has no TTL and has no owner session alive, is removed by an explicit record (Pitfall 4). Its op tail is replayed first or its data is dropped by a stated rule (Pitfall 8).
- `root list` shows "temporary, owner dead, will expire at T" and `slicefs root gc-temp` runs the cleanup by hand.
- A test: kill -9 a `--temp` mount 20 times; after the rule runs, the registry has 0 temp refs and a GC frees the data.
- Decide what `--auto-snapshot` becomes (remove it, or make it a pin with TTL).

**Warning signs:**
`root list` grows by one entry after every test run. Disk usage that does not return after unmount.

**Phase to address:** Pins and TTL, Mount and write log.
**Confidence:** HIGH for the failure modes (design reading); MEDIUM for the defaults.

---

### Pitfall 17: The mark costs one full walk per ref

**What goes wrong:**
The mark walks each root **in full** and may not skip "seen" nodes, because the live set is a Bloom filter and a false positive would lose live objects (`mark.rs` header: "A mark must never use the filter to skip a part of its walk"). The test `snapshot_roots_cost_one_walk_each` (`crates/metadata/tests/gc_prolly_tests.rs:339`) records this as an *accepted cost of snapshots*. With O(1) clone, temporary branches for CI, and pins with TTL, 1,000 refs that share 99% of a 1M-inode tree make a GC with 1,000 full walks. The GC duty rule (`GC_DUTY = 10`) then stretches the gap between GCs to 10x that, and a store with churn runs out of space.

**How to avoid:**
- Decide in the GC phase, with a measurement, one of: (a) an exact visited set on node IDs (the code has an external sorter), used only to skip *nodes whose full subtree was already walked*, so a mark with N refs costs the distinct nodes; (b) a prolly diff between roots (skip identical subtrees: the prolly crate can compare roots); (c) a documented limit of refs per store. Do not change the Bloom rule for the live filter.
- Add a benchmark with 1, 100 and 10,000 refs that share a 1M-inode state, as a gate. Report GC time per ref.
- Commit objects are small: a pin on a commit costs one read.

**Warning signs:**
GC time grows linearly with `root list | wc -l`.

**Phase to address:** GC from the registry (measure first), flagged for deeper research.
**Confidence:** HIGH for the code facts; MEDIUM for the best fix.

---

## Moderate Pitfalls

### Pitfall 18: A pin to "a directory subtree" has no object to point to

**What goes wrong:**
#86 says a pin can hold a commit, a directory subtree or a file manifest. In store format 8 the metadata is five global prolly trees keyed by inode (`docs/design/metadata-maps.md`: `dir_data` is one tree keyed by `(dir inode, name)`). A directory has **no hash** of its own; its entries are a key range in a shared tree, and its children are in other maps (`inode_data`, `manifest_data`, `xattr_data`). There is nothing for the pin to point to. A file manifest is a real object (a content-cut tree of chunk keys), a chunk is a leaf, a commit is a root record: three kinds.

**How to avoid:**
Make the target kind explicit in the ref record (`commit | manifest | chunk`) and check it at `pin add`. Mark by the declared kind, never by sniffing bytes. For "keep a directory", say in the plan that it needs a pin per file (done by the command from a commit and a path) or a new tree format, and cut it from v2.4 unless the owner wants the format work.

**Phase to address:** Registry core (decision), Pins and TTL.
**Confidence:** HIGH (docs read); the `pin` semantics need an owner decision.

---

### Pitfall 19: Type confusion between commit objects and file content

**What goes wrong:**
Commits are objects in the same content-addressed chunk store, hashed over their bytes. A user file can contain bytes that decode as a commit. If any code decides "what is this hash" by trying to decode it (a `pin add <hash>`, a mount of a raw hash, a future sync), a file chunk can be taken as a commit that names a tree of the user's choice. In a store that is meant to be global, that is also a way to make a victim's tree look pinned.

**How to avoid:**
Domain-separate the commit ID (hash over a prefix such as `slicefs-commit-v1\0` + bytes) or give the ref record a target kind (Pitfall 18) and decode only by the declared kind. Do not add a fallback "try everything".

**Phase to address:** Commit objects.
**Confidence:** MEDIUM (design reasoning).

---

### Pitfall 20: Two sources of truth for tags and snapshots

**What goes wrong:**
"Tag replaces snapshots", but `SnapshotRecord`, `snapshots_by_version`, `snapshot create|list|switch|delete`, `mount --snapshot`, scrub's snapshot names, the `rehash` `RootSet.snapshots` and `stats` all exist now. If both stay for a while, GC (Pitfall 1) must read both, `rehash` must convert both, and scrub names one and not the other. `snapshot switch` (a `RootUpdate` to a snapshot's root without a ref) bypasses the commit-and-head-move rule.

**How to avoid:**
Remove the snapshot record type and CLI in the same phase that adds tags (no backward compat is needed, and the store format changes anyway). Keep `snapshot` only as a thin alias if the owner wants it, and make it call the registry. Update `rehash` to rewrite **all** refs: the commit objects, the tag and pin targets by kind, and the parent hashes (a parent hash that rehash cannot map is a weak link to an object that is gone: write "pruned" and make sure nothing fails on it, see Pitfall 13). Update scrub to name branches, tags and pins (with names or IDs) for each damaged object.

**Phase to address:** Tags replace snapshots.
**Confidence:** HIGH (code read: `rehash/mod.rs:78`, `snapshot.rs`).

---

### Pitfall 21: `root clone` of a mounted source

**What goes wrong:**
- The clone takes the "last committed state", which on a busy mount is up to `--commit-interval` old. The user expects "now". Without `--commit` it is silently stale; with `--commit` it goes through the request file and its queue (Pitfall 9) and may time out *after* the commit happened.
- The clone reads the head from the registry while the mount moves it: read and record must be one registry-lock hold, and the head must be the one that was durable at that moment (not an in-RAM `last_root` that is not synced yet).
- Both roots carry the same `next_ino` and the same inode numbers: fine for two separate mounts, but a later diff or sync that compares by inode number sees false conflicts. Note it for #92 and the decentralized goal. Do not "fix" it in v2.4.
- The state a clone holds also holds the old `refcounts` tree. It is read only by `stats` and `scrub` today (#165 removes it later), but a clone's `stats` shows counts that include the source's history.

**How to avoid:**
Print, at clone, the exact state hash and the age of the head. `--commit` should return the hash that it cloned. Treat the issue's "O(1)" as: one registry record and **zero** object writes (but the commit object, if the clone makes a new commit with a new parent, is one small put; decide: the clone points to the *same* commit, with a new ref only).

**Phase to address:** Root commands.
**Confidence:** MEDIUM.

---

### Pitfall 22: Deleting the default root, the last root, or the mounted head

**What goes wrong:**
`mount` without `--root` uses "the default root". If it is deleted, a mount that creates a new empty root hides the loss ("my data is gone"); a mount that fails leaves the user with no obvious next step. "Refuse to delete the last root unless `--force`" counts which kinds? Tags and pins do not count as a writable root. `root delete` of a branch that a **tag or clone was made from** is safe (objects are shared), but `root list`'s "parent" column then names a state that only a weak link remembers.

**How to avoid:**
Store the default as a registry property (an ID, set by an explicit record), and make `mount` without `--root` fail with the list of branches if there is none or it is gone. "Last root" = the last writable branch (not temporary). Test the acceptance of #90: delete the source after the clone, GC, scrub.

**Phase to address:** Root commands.
**Confidence:** MEDIUM.

---

### Pitfall 23: Crash tests and the model do not know refs

**What goes wrong:**
The 50-round kill tests and the 2-hour soak use `crates/slicefs-cli/examples/crash_load/model.rs`, which models one tree. Refs, TTL and requests are in no scenario, so the new code passes all existing crash tests with no new coverage. The nightly job starts only when `crash.yml` is on `main`.

**How to avoid:**
Extend the model: each round also creates, clones, pins, deletes and commits with a random kill, and checks (1) every ref in the model that was acknowledged is present and mountable, (2) no ref that was not acknowledged half-exists, (3) scrub finds nothing missing after GC. Add a round type "kill during a request".

**Phase to address:** Crash tests and docs (the harness) but each phase adds its fault points.
**Confidence:** HIGH.

---

## Minor Pitfalls

### Pitfall 24: Registry size in RAM and at open
An in-RAM map of all refs (as `snapshots_by_version`) is fine at 100 snapshots and not at 1M temporary refs ("no whole map in RAM" is a standing owner rule). Keep an on-disk sorted checkpoint and a small in-RAM cache; open must not read all refs. **Phase:** Registry core.

### Pitfall 25: Property keys and values are unbounded
`root set <root> <key> <value>`: limit key and value size and the count per ref; keys other than `name` must not take a path form; `unset name` is allowed. **Phase:** Root commands.

### Pitfall 26: `--json` and exit codes
`root list`, `pin list` and scrub JSON output are consumed by scripts. Give them a stable schema and a version field on the first release, since IDs, names and kinds are the keys. **Phase:** Root commands.

### Pitfall 27: Node ID in commits
The commit holds a "node ID". Do not use the hostname or a MAC. Use a random ID made once per store (the registry), documented in `limits.md`. **Phase:** Commit objects.

### Pitfall 28: A read-only mount of a tag and online GC
A read-only mount holds the shared flock and runs no GC thread, so no live GC is running, and offline commands are refused. Keep it so: a read-only mount of a tag must stay a pure reader, and `root delete` of that tag must be refused (the lock check of Pitfall 11) rather than done through a request that no daemon will take. **Phase:** Mount and write log.

---

## Technical Debt Patterns

| Shortcut | Immediate Benefit | Long-term Cost | When Acceptable |
|----------|-------------------|----------------|-----------------|
| Keep the registry in the write-log segments, seeded at each rotation | No new file type | O(refs) per commit; one lost seed line loses refs (Pitfall 6) | Only if a 100k-ref commit benchmark passes and a rotation test exists |
| Reuse `gc.request` with a text command | No new protocol | Races and stale commands (Pitfall 9) | Never for commands that change the registry |
| Lazy TTL check in each reader | Less code | Different answers, clone of a state that GC drops (Pitfall 4) | Never |
| Verify-then-publish for raw-hash pins | Simple error messages | GC can run between the steps (Pitfall 3) | Never |
| Keep `snapshot` commands next to tags | No CLI break | Two sources, `rehash` and GC miss one (Pitfall 20) | Only as an alias that calls the registry |
| Name map as `HashMap<String, id>` | Copy of the snapshot code | Silent "last wins" (Pitfall 14) | Never |
| No default TTL on temporary branches | Fewer options | Forgotten refs hold data forever (Pitfall 16) | Never |
| Mark all refs by full walk | No new mark code | GC time linear in refs (Pitfall 17) | Up to a measured, documented limit |

## Integration Gotchas

| Integration | Common Mistake | Correct Approach |
|-------------|----------------|------------------|
| Online GC (`gc_start_with`) | Read registry after `drop(gate)` | Capture registry under the gate, with `gc_begin_full`; keep the list for the whole GC |
| Touched set | Assume a ref creation protects its target | A touch protects only objects put or read; publish, then verify by reading |
| Commit path (`commit_cut`, `install_root`) | Add a second head-move path that skips the pre-root sync | One function for "objects, sync, record, sync" |
| WAL rotation | Seed with root + snapshots only | Registry has its own log, or is in every seed |
| `skip_due_gc` | Compare only `current_root()` | Include the registry epoch |
| Write-log replay | Replay onto "the last root" | Session header with ref ID; replay first, whatever `--root` says |
| `mount.lock` | Test `.exists()` | Test the flock; `mount.lock` only says "a crash left a tail" |
| Scrub | `Missing` is always damage | Missing parent = pruned; name all ref kinds |
| Rehash | Convert current + snapshots | Convert every ref and every commit; weak parents become "pruned" |
| Debug lock rank checker | New locks without a rank | Add registry lock and root lock to the rank table before use |
| FUSE-T / FSKit unmount | Rely on `destroy()` for temp cleanup | Cleanup by lock liveness and TTL |

## Performance Traps

| Trap | Symptoms | Prevention | When It Breaks |
|------|----------|------------|----------------|
| Seed of every ref at each commit | Commit time grows with ref count | Registry log separate from the write log | About 10k refs (30 s timer, sync each) |
| One full mark walk per ref | GC time grows linearly with refs | Exact visited set for fully walked nodes, or root diff | About 100 refs that share a 1M-inode tree |
| Registry read at open | Slow mount with many temp refs | Checkpoint + bounded cache | 100k refs |
| `root list` reads every commit object | Slow list, many small reads | Keep time, parent and kind in the registry record | 10k refs |
| Prefix resolution by scan | Slow CLI | Sorted index | 100k refs |
| Raw-hash verify walk | `pin add` takes minutes on a big state | Report progress; allow `--no-verify` only with `--wait-gc` | 1M inodes |
| A GC request queued behind a long GC | `root create` times out | A worker thread for registry requests | A store whose GC takes more than 10 s |

## Security Mistakes

| Mistake | Risk | Prevention |
|---------|------|------------|
| A name used as a file name (lock file, request) | Path traversal, `../` | Files named by UUID only |
| Request directory writable by any local user | A local user deletes a root through the daemon | Mode 0700 owned by the store owner; check owner and mode when the daemon reads |
| Decoding an object by guess (Pitfall 19) | A file chunk taken as a commit | Declared target kind, domain-separated commit hash |
| Node ID from hostname | Leak of host identity into a store meant to be global | Random per-store ID |
| Commit message and properties not bounded | Memory use, huge records | Size limits at the command and at decode |

## UX Pitfalls

| Pitfall | User Impact | Better Approach |
|---------|-------------|-----------------|
| "Ambiguous" with no candidates | User does not know what to type | List ID tail, kind, name, time |
| `root delete` says "done" but no space comes back | User thinks it failed (space is freed by GC) | Print "freed by the next GC" and the `--gc` option; `--gc` really frees (Pitfall 12) |
| Temporary branch vanishes after TTL while the user is away | Lost work | Warn in `list`; TTL counts from the last unmount; tombstone step (Pitfall 5) |
| Request waits 10 s on a stale `mount.lock` | Looks like a hang | Flock-based state and a message that names the cause |
| Clone of a mounted root gives an old state | "My latest file is missing" | Print the cloned state's age; `--commit` |
| Pin of a deleted state fails late | User thinks the data was saved | Fail at once with the verify walk (Pitfall 3) |

## "Looks Done But Isn't" Checklist

- [ ] **Registry:** often missing the seed or the rotation path — verify: 3 commits, kill -9, remount, registry equals the model.
- [ ] **GC roots:** often missing one collector — verify: no `snapshot_roots` left; the same ref set drives online, request, offline, partitioned and rehash.
- [ ] **GC and refs live:** often missing the loop test — verify: refs created, cloned, moved and deleted while GC runs on a tiny sort chunk; scrub clean.
- [ ] **TTL:** often missing the injected clock — verify: jump +10 years and -1 day; tombstone step; a mounted ref does not expire.
- [ ] **Temporary branch:** often missing the crash case — verify: kill -9 a `--temp` mount; the ref is cleaned by rule.
- [ ] **Write log:** often missing the cross-root crash — verify: crash on B, mount A, no op of B is lost or applied to A.
- [ ] **Request file:** often missing stale and duplicate cases — verify: stale `root delete` file at daemon start is ignored; two clients; kill mid-write.
- [ ] **Names:** often missing numeric and hex names — verify: tag `2024`, name `cafe`, two refs with one name, three refs in one second resolved by prefix.
- [ ] **Weak parents:** often missing both directions — verify: 1000 commits then GC shrinks to one state; scrub has no error for a freed parent.
- [ ] **No-op commit:** often missing the tree compare — verify: an idle mount makes no new commit and no new GC.
- [ ] **Delete with `--gc`:** often reports 0 — verify: bytes freed equal the unique data of the root.
- [ ] **Clone:** often missing the delete-the-source case — verify: clone, delete source, GC, scrub, mount clone.
- [ ] **Tags replace snapshots:** often missing rehash and scrub — verify: rehash a store that has all ref kinds; scrub names refs.
- [ ] **Docs:** `docs/user/limits.md` has raw-hash caveat, TTL rules, clock rule, request-file behaviour.

## Recovery Strategies

| Pitfall | Recovery Cost | Recovery Steps |
|---------|---------------|----------------|
| Ref lost by seed or skip (6) | HIGH if GC already ran | Stop all mounts; find the last commit hashes in old segment files or from `scrub` output; recreate refs with `pin add <hash>` (works only if objects are still there); add a registry "fsck" that lists commit objects with no ref |
| Ref points to missing objects (2, 3) | HIGH | `scrub` names the ref; delete the ref; restore the state from another ref if one shares the objects |
| Log replayed on the wrong root (8) | HIGH | Stop; restore the segments from the copy taken before the mount; replay on the right root with an explicit `--replay-onto <ref>` |
| Stale request executed (9) | MEDIUM | Registry log has the actor and request ID; `root undelete` within the tombstone window |
| Mass TTL expiry (5) | LOW-MEDIUM with tombstones, HIGH without | `root list --expired`, `undelete` before the second GC cycle |
| Forgotten temp refs (16) | LOW | `slicefs root gc-temp`, then GC |
| Stale `mount.lock` (10) | LOW | Flock check says free; offline commands run; replay by mount |
| Ambiguous name (14) | LOW | Use the ID from the list output |

## Pitfall-to-Phase Mapping

| Pitfall | Prevention Phase | Verification |
|---------|------------------|--------------|
| 1 One root collector | GC from the registry | Grep: no `snapshot_roots`; all-kinds GC test through every path |
| 2 Live registry vs mark | GC from the registry | Loop harness with tiny sort chunk; scrub clean |
| 3 Raw hash revives garbage | Pins and TTL, Mount, Root commands | Publish-then-verify test with GC in parallel |
| 4 Expiry as a record | Pins and TTL | Clone during expiry; mounted ref never expires |
| 5 Clock jumps | Pins and TTL | Injected clock tests |
| 6 Registry lost at rotation | Registry core | Rotation, kill, remount model test; 100k-ref commit benchmark |
| 7 Crash order | Commit objects, Root commands | Fault point per path; 50-round crash run |
| 8 Log with no root identity | Mount and write log | Cross-root crash matrix |
| 9 Request file | Request file | Protocol tests (stale, duplicate, torn) |
| 10 Mounted? by `mount.lock` | Registry core | Four-state tests per command |
| 11 Per-root lock | Registry core, Root commands | Delete vs mount race test |
| 12 GC skipped | GC from the registry | Delete then GC frees bytes on a mounted store |
| 13 Weak parents | Commit objects | 1000-commit shrink test; scrub with a freed parent |
| 14 Names | Registry core | Resolution table test |
| 15 UUIDv7 prefix | Registry core | Three refs in one second |
| 16 Temp refs leak | Pins and TTL, Mount | kill -9 loop; registry has 0 temp refs |
| 17 Mark cost | GC from the registry (measure first) | Benchmark with 1, 100, 10k refs |
| 18 Pin of a directory | Registry core (decision) | Plan states the supported target kinds |
| 19 Type confusion | Commit objects | Test: a file that holds a commit encoding is not taken as a commit |
| 20 Two sources | Tags replace snapshots | `SnapshotRecord` removed; rehash and scrub tests |
| 21 Clone of mounted | Root commands | Clone with and without `--commit` |
| 22 Default and last root | Root commands | #90 acceptance tests |
| 23 Crash model | Crash tests and docs | Model covers all ref ops |

**Research flags for the roadmap:**
- **Needs a design decision or spike before planning:** registry placement (own log or in segments) (6); live-set protocol and lock order (2, 3); mark cost with many refs (17); pin target kinds (18); clock and tombstone rules (5).
- **Standard patterns, plan directly:** name and ID resolution (14, 15), per-root flock (11), state helper (10), commit hash rules (13, 19).

## Sources

**Code (HIGH, read in this run):**
- `crates/slicefs-cli/src/filesystem.rs` (`gc_start_with`, `gc_exact_paced`, roots read after `drop(gate)`)
- `crates/slicefs-cli/src/online_gc.rs` (request file, `skip_due_gc`, `PICKUP_TIMEOUT`, thread start cleanup)
- `crates/slicefs-cli/src/gc.rs` (offline root list, `mount.lock` test)
- `crates/slicefs-cli/src/snapshot.rs`, `header.rs` (store flock, `store_lock_held`), `mount.rs` (replay at mount, `auto_snapshot`)
- `crates/slicefs-cli/src/oplog.rs`, `docs/design/write-log.md` (replay model, one global log)
- `crates/metadata/src/store.rs` (`rotate_wal`, commit seed, `snapshots_by_name`, `find_snapshot`, `snapshot_roots`)
- `crates/metadata/src/segment/{reader,compaction}.rs`, `crates/metadata/src/wal/mod.rs`, `mount_lock.rs`, `snapshot.rs`
- `crates/metadata/src/rehash/mod.rs`, `crates/slicefs-cli/src/scrub.rs`
- `crates/chunk-store/src/mark.rs`, `docs/design/chunk-store.md` ("Online GC", touched set), `docs/design/metadata-maps.md`
- `crates/metadata/tests/gc_prolly_tests.rs:339` (`snapshot_roots_cost_one_walk_each`)
- GitHub issues #86, #88, #89, #90, #91

**Prior art (MEDIUM; web results cross-checked, none is a primary spec):**
- [git-gc documentation, prune expiry](https://git-scm.com/docs/git-gc/2.38.0)
- [git mailing list, gc vs concurrent ref update race](https://lore.kernel.org/git/87sgvrax0o.fsf@evledraar.gmail.com/)
- [containerd garbage collection, leases and roots](https://containerd.io/docs/2.2/garbage-collection/)
- [IPFS pinning docs](https://docs.ipfs.tech/how-to/pin-files/)
- RFC 9562 UUIDv7 layout (48-bit ms timestamp, then version and random bits): from memory, not fetched in this run (MEDIUM)

**Not found:** no authoritative write-up of an IPFS pin-versus-GC data-loss race (LOW); the search found only a stall and a deadlock report.

---
*Pitfalls research for: git-like commits and refs on a content-addressed dedup store with online GC (SliceFS v2.4)*
*Researched: 2026-11-29*
