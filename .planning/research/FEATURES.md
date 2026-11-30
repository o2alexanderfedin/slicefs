# Feature Research

**Domain:** Git-like commits and refs (branches, tags, pins, temporary branches) on a deduplicating, content-addressed FUSE file system
**Milestone:** v2.4 "Commits and refs" (#86, #88-#91; control channel #87 and multi-mount #92 are out)
**Researched:** 2026-11-29
**Confidence:** MEDIUM-HIGH. Git, ZFS, btrfs, IPFS and restic behavior is stable and well known (HIGH, from official docs and long-standing behavior; not re-fetched this session except Kopia). Kopia pins, IPFS pin names and Dolt GC details are MEDIUM. The fit with SliceFS internals (prolly maps, scrub, rehash) is read from PROJECT.md and a file listing only, so it is MEDIUM and flagged for phase research where it matters.

## How comparable systems behave (reference)

One row per system. The "Lesson" column is what SliceFS should copy or avoid.

| System | Mutable pointer | Immutable object | Retention / GC | Lesson for SliceFS |
|--------|-----------------|------------------|----------------|--------------------|
| **git** | branch = file in `refs/heads`, moves on commit with a compare-and-swap (`update-ref <ref> <new> <old>`); tag in `refs/tags` is never moved by convention (`-f` to force) | commit = hash over tree + parent hashes + author/time + message | `git gc` marks from all refs, reflogs, index, HEAD; unreachable objects are kept for `gc.pruneExpire` (2 weeks) so concurrent writers and mistakes survive; reflog entries expire at 90 days (reachable) / 30 days (unreachable). `branch -d` refuses unmerged work, `-D` forces; "Deleted branch X (was abc123)" is printed so the user can recover. Detached HEAD: commits are lost to GC once you leave, with a loud warning. A branch cannot be checked out in two worktrees at once. `commit` with no change: "nothing to commit" | Print the old hash on delete and on leaving a temp mount. A per-branch single-writer lock is normal. Git has no TTL and no per-ref property map. Parents are strong in git; SliceFS chooses weak (like a shallow clone). |
| **git ambiguity** | `rev-parse` tries exact refname, `refs/<n>`, `refs/tags/<n>`, `refs/heads/<n>`, remotes; a name that is also a hex prefix produces "refname is ambiguous" and picks one | abbreviated hashes need at least 4 chars; an ambiguous prefix errors and lists candidates | n/a | Never pick silently on destructive commands. List candidates in the error. |
| **IPFS (Kubo)** | MFS root and IPNS are mutable pointers; pins are the GC roots | pin types: direct, recursive, indirect; `pin add/rm/ls`, `pin add --name`, `pin update` (atomic swap old pin to new CID) | `repo gc` frees every unpinned block; pinning a recursive root keeps its whole DAG. No TTL in Kubo; remote pinning services track status (queued, pinning, pinned, failed). Known hazard: a block added but not yet pinned is collectable, so `add` pins by default and GC takes a lock | Pins of any object type are normal. A pin that targets an object must verify the object exists completely. Adding a root while GC runs needs a lock or a mark-time snapshot rule. |
| **ZFS** | dataset = writable; `zfs clone snap fs` = writable clone, O(1) | snapshot = immutable, named `fs@snap` (separate namespace, so no name/dataset ambiguity) | A clone depends on its origin snapshot: you cannot destroy the snapshot while clones exist (`promote` flips the dependency). `zfs hold <tag> snap` blocks destroy until `release` (a pin). `destroy -nv` prints the reclaimable space; `destroy -d` defers. `rollback` destroys newer snapshots. User properties (`zfs set user:key=val`) hang off any object. Retention policies (sanoid) are external tools | Weak parents mean SliceFS clones are free of the ZFS dependency trap. Copy: properties as free key/value, hold = pin. Space-would-be-freed is useful but costly. |
| **btrfs** | a snapshot is just another writable subvolume (read-only is a flag); subvolumes have numeric IDs and paths | extent refcounts, not named objects | `subvolume delete` returns at once and cleans up in the background (`subvolume sync` waits); cannot delete a mounted/busy subvolume; qgroups for per-subvolume space are slow | Delete returns before space is free: say so, offer `--gc`. Snapshot = clone: SliceFS tag vs branch is the same implementation with an immutable flag. |
| **restic** | none (snapshots only); `latest` selector | snapshot has an 8-char short ID, tags, host, paths and an optional `parent` field that is used only to speed up change detection | `forget` removes snapshot records only; `prune` frees data in a separate, exclusive-lock step (`forget --prune` joins them); `--keep-last/-daily/-weekly/--keep-tag` policies; `--dry-run`; repo locks with stale-lock detection | restic's `parent` is exactly SliceFS's weak parent: it never keeps anything alive. Two-step delete then GC is accepted behavior. Dry run is expected for destructive maintenance. |
| **kopia** | none | snapshot manifests with retention labels (latest, hourly, daily, ...) | Retention policy deletes snapshots without a retaining label. `kopia snapshot pin` (add/remove named pins) exempts a snapshot from retention (community-sourced, no official page found). Full maintenance deletes unreferenced blobs only after a safety age | Pin = "retention override". Blob GC with a minimum age protects concurrent writers. |
| **Perkeep** | permanode (random identity, signed) whose attributes (`camliContent`, `title`, `tag`) are set by an append-only log of set/add/del-attribute claims; latest claim wins | content blobs | Append-only; blobs are not collected unless you delete them | Good model for the registry: ID is random and stable, properties are an event log (`set`/`unset` records), history of renames is free. Matches #86 registry records. |
| **Dolt** | branch = pointer to a commit plus a separate working set; `dolt branch -c` is O(1) on prolly trees; `dolt branch -d` refuses unmerged, `-D` forces; `USE db/<tag-or-commit>` opens read-only | commit over a prolly-tree root, parents strong | `dolt gc` keeps commits reachable from branches, tags and working sets; it needs no concurrent writers (older versions drop open sessions). Live branch ops through SQL procedures on a running server (`CALL DOLT_BRANCH`) | Prolly-tree clone and commit are O(1)-ish, the same bet as SliceFS. A live-ops channel on a running server is expected (request file now, #87 later). |
| **Nix store** | GC roots are symlinks under `gcroots/`, plus per-process "temp roots" | store paths | GC reads all roots, plus temp roots of running builds; dangling root links are reaped | Temp roots of running processes map to "the state of the mounted root is always a root" and to temp branches. |

## Feature Landscape

### Table Stakes (users expect these)

Missing any of these makes the commits-and-refs feature feel broken or unsafe.

| Feature | Why expected | Complexity | Notes |
|---------|--------------|------------|-------|
| Commit object: immutable, content-addressed (tree hash, parent hashes, time, node ID, optional message) | The word "commit"; global ID of a state (git, Dolt) | MEDIUM | New object type in the chunk store. Commit with identical tree and no new change must not make a new object: "nothing changed" returns the current hash and writes nothing (#91). Decide whether time is inside the hash (it makes timer commits distinct; fine). |
| Weak parent links: GC never follows them; tools tolerate a missing parent | Matches restic `parent` and git shallow clones; bounded growth | MEDIUM | Every reader (`root list`, `log`, scrub, rehash, future sync) must treat a missing parent as "pruned", never as corruption. This is the main correctness risk of the model. |
| Ref registry at store level, outside the tree: records create / head moved / delete / property set / property unset, synced before the command returns | Atomic, crash-safe ref changes (#88 AC: "no root or a full one"); git uses lockfile + rename | MEDIUM | Append-only records in the existing segments, next to `RootUpdate` and `SnapshotRecord`. Head move is a compare-and-swap on the expected old head so the commit timer and `root commit` cannot lose an update. New store format (no backward compat needed). |
| Ref kinds as flags on one record type: branch, tag, pin, temporary branch | One mark loop, one list command | LOW-MEDIUM | Tag and pin are both immutable GC roots with an optional name. Keep both kinds for UX (tag = commit only, no TTL; pin = any object, TTL), one implementation. |
| UUIDv7 ref IDs, printed on create (stdout carries only the ID) | `ID=$(slicefs root create ...)` scripting; unnamed temp branches must be addressable | LOW | Match existing `--json` and exit-code habits of the CLI. |
| Selector resolution: full UUID, unique ID prefix, unique name; "ambiguous" error that lists candidates | #88 AC; git/restic/Kopia all accept short IDs | LOW-MEDIUM | See "Names and ambiguity" below for the strict order. UUIDv7 prefixes are time-ordered: the first 8 hex chars are identical for refs created within about 65 s. Expect users to need 12+ chars; `list` must show the shortest unique prefix, not a fixed 8. |
| `root list` showing ID, kind, name, state hash, parent, created, mounted, expiry; `--json`; `--kind` filter | #88 AC; `git branch -vv`, `zfs list` | LOW | Pins and tags appear in the same list (filter by kind); `pin list` is the same query with `--kind pin`. |
| `root create`: new empty branch; optional `--name` | #88 | LOW | First state = hash of an empty metadata tree. Allowed while mounted (through the request file); never changes the mounted root. |
| `root set / unset` free-form properties; rename = `set name` | #86 (ZFS user properties, Perkeep attributes) | LOW | Properties are not part of any state hash, so rename costs nothing and never changes a commit. Warn (do not fail) when a name is already used, since duplicates are allowed by design. |
| `root clone` O(1) from a branch, a tag or a commit hash; clone records its parent state | #89; git `branch new <start>`, ZFS clone, Dolt branch -c | LOW-MEDIUM | Just a new registry record with the same head hash. Name is not copied. The command must print which state hash it cloned. From a mounted source it clones the last committed state; say that in the output, and offer `--commit` to commit first (needs live ops). |
| Clone independence: delete of the source never blocked, clone keeps all data after GC | #89 AC; the ZFS clone-dependency problem is the thing users hate | LOW | Falls out of "every ref is a root, parents are weak". Needs an explicit test. |
| `root delete`: refuse if mounted; refuse the last/default root unless `--force`; print the final state hash; space freed by GC, `--gc` optional | #90; git "Deleted branch X (was abc123)"; btrfs/restic two-step | LOW-MEDIUM | The printed hash is the undo path: `pin add <hash>` before the next GC. Warn that online GC at mount can free it at once. Delete of a tag or temp branch uses the same command. Delete is a single synced registry record. |
| `root commit`: explicit commit, returns only after objects and the head move are durable; new parent = observed head | #91; git commit; same path as the commit timer | MEDIUM | Reuse `commit_cut` under the exclusive commit gate. No change returns the current hash, exit 0. Optional `-m` message. Offline case: replay a leftover write log, then commit. |
| `root commit --snapshot [--name]`: commit and tag in one step | #91; replaces unmount-then-`snapshot create` | LOW | A tag created from the commit just made. Without it, tags cannot be made from a mounted store at all. |
| Tag = immutable named commit ref; mounted read-only; cannot be moved | Replaces snapshots; git/ZFS/restic all treat tags/snapshots as immutable | LOW | Reuses the existing read-only snapshot mount path (`mount --snapshot` today). `set`/`unset` of properties on a tag is allowed (properties are not state). |
| `mount --root <selector>`; no `--root` = default root; write lock per root | #86; git worktree: one writable checkout per branch | MEDIUM | One mount per store remains (#92 is out), so the per-root lock mostly serves "is it mounted?" for delete/commit/list. Store the mounted root ID in the existing `mount.lock` payload. Lock must vanish on crash (flock-style or stale-pid check), as the crash tests already require. |
| Default root: a store-level pointer, set at seed, used by plain `mount` | `git HEAD` / `init.defaultBranch` | LOW | Needs a stated rule when the default is deleted (refuse, or require `--force` and a new default). Not in the issue text: add to the design. |
| Pin: `pin add <hash> [--name] [--ttl]`, `pin list`, `pin rm` | IPFS `pin`, ZFS hold, Kopia pin | MEDIUM | `pin add` must verify the object exists and is complete before recording (else a pin on already-collected data is a lie). Pin list shows object type, name, expiry. |
| Pin TTL evaluated lazily at GC mark time (no daemon timer); `pin list` shows "expired" until swept | Neither git nor IPFS has TTL; this is the milestone's own feature. Docker prune `until`, k8s TTL controllers are the closest analogue | LOW-MEDIUM | An expired ref is simply skipped as a root and removed at the next GC or mount. Wall-clock based, so document clock-skew behavior. Human TTL syntax (`7d`, `12h`). |
| Temporary branch: TTL or removed at unmount; `mount <hash> --temp` | git worktree `--detach`, `docker run --rm`, ZFS clone then destroy | MEDIUM | Print the final state hash at unmount, since the data is no longer protected. |
| Orphan reaping of temp branches left by `kill -9`, power loss | "Deleted at unmount" cannot run after a crash; the crash tests kill the daemon | MEDIUM | At next open of the store (mount, `root list`, GC): a temp branch whose lock is not held, or whose TTL passed, is removed. Without this, every crashed scratch mount leaks data forever. |
| GC marks from every live ref (all kinds, expiry honored) and from the state of the mounted root | #86; git/IPFS/Nix | MEDIUM | The existing mark already handles the live root and snapshots (store.rs). Refs sharing a state must be marked once (visited set), so cost follows the union, not the number of refs. Interacts with the exact-mark vector from #207. |
| Registry changes versus a running GC are race-safe | Git's 2-week prune grace, IPFS gc lock, Nix temp roots all exist to cover this | MEDIUM-HIGH | A ref created or a pin added after the mark started must not point at objects the sweep then frees. Pick one rule (GC snapshots the registry and blocks root-adding changes for the sweep, or GC re-reads the registry before sweep). Flag for PITFALLS. |
| Live operations on a mounted store through a request file (like `gc.request`) | Dolt SQL procedures, #87 later | MEDIUM | Single writer for the registry: the daemon. The CLI writes a request, waits for a reply (result file or ack with timeout), prints the result and the right exit code. A generic request enum is cheaper than per-command files. Read-only commands (`list`) read the registry directly. |
| Scrub, stats and every command that names objects speak refs, not snapshots | v2.3 scrub names "files and snapshots" | LOW-MEDIUM | Scrub output must name refs (kind + ID/name) and tolerate pruned parents. |
| Tests that match each issue's acceptance criteria (crash during create/delete/commit, clone then write, delete source then GC, ambiguous names, concurrent commit) | The project is crash-tested | MEDIUM | Reuse the crash harness for registry records. |

### Differentiators (competitive advantage)

Not expected, but each one fits the core value (a daily-driver POSIX file system) or the decentralized goal.

| Feature | Value proposition | Complexity | Notes |
|---------|-------------------|------------|-------|
| Writable O(1) clone of a whole file system by ID, sharing every chunk, with weak parents (no clone/origin dependency) | ZFS and btrfs need a pool or tie clones to origin snapshots; restic/kopia are read-only. Dolt is closest but is a database | LOW (given prolly + CAS) | The headline feature. Make the O(1) claim measurable: a bench of clone time at 1M inodes. |
| Per-ref TTL (pins and temp branches) | git, IPFS, ZFS have no native TTL; scratch work cleans itself | LOW-MEDIUM | See table stakes; marked differentiator because the comparable systems lack it. |
| Temp mount of any commit hash, writable, discarded on unmount (`mount <hash> --temp`) | Detached-HEAD without the footgun: work is either kept or deliberately dropped | MEDIUM | Pair with `keep` below. |
| Promote a temp branch to a branch (`root set`-style, or `root keep --name`) | Git's detached-HEAD hint ("create a new branch to retain commits"); ZFS `promote` | LOW | Registry kind change temp to branch only; clears TTL. Cheap, removes the worst temp-mount footgun. Never allow branch to tag conversion. |
| Pin of a file manifest hash (keep one file of an old state) | IPFS-style content pinning; fine-grained retention | MEDIUM | File manifests are content-cut trees and are addressable. A path-to-hash lookup (for example `slicefs hash <root>:<path>`) is needed or the pin is unusable. A way to read a pinned file out (export or mounting it) is a follow-up; without it the pin is write-only. |
| Strict selector resolution: an ID prefix that also matches a name is an error on any command | Git only warns and picks; deleting the wrong ref is silent data loss here | LOW | Resolution order below. |
| Shortest-unique-prefix display in `root list` | UUIDv7 prefixes collide in time (see table stakes); Jujutsu does this for change IDs | LOW | List computes the shortest unique prefix over the current registry (min 4 chars). |
| Registry as an event log with `set`/`unset` of properties (Perkeep claims) | History of renames, easy later sync (latest claim wins per key) | LOW | Already the proposed record format; the differentiator is to define merge rule now (latest timestamp per ref+key) so #86's decentralized goal is not blocked. Do not build sync. |
| Idempotent commit and delete (same hash back, deleting twice is a clear no-op or clear error) | Scriptable, safe to retry after a crash | LOW | Comes with CAS head moves. |
| `root log` / `show`: walk parents that still exist, mark pruned ones | Makes commits visible; git `log` | LOW-MEDIUM | `show` (head commit info) is nearly table stakes; `log` is the differentiator. Both must print "(parent pruned)" and stop. |
| Delete/prune dry run (`--dry-run`) | restic `forget --dry-run`, ZFS `destroy -n` | LOW | List what would be removed (refs), not bytes. Bytes belong to GC dry run. |

### Anti-Features (commonly requested, often problematic)

| Feature | Why requested | Why problematic | Alternative |
|---------|---------------|-----------------|-------------|
| Reflog / hidden history of every head move | Git users rely on it to undo | Contradicts weak parents ("history stays only while pinned") and the timer commits at every interval would flood it; needs its own expiry rules (git: 90/30 days) | Print the state hash on delete, unmount of a temp root and `commit`; the user pins it. Revisit with a retention-policy milestone. |
| Strong parent links / "keep the last N commits" in v2.4 | Feels safer; restic/kopia have `--keep-*` | Unbounded growth, GC cost, and policy design (what counts as a snapshot when the timer commits every few seconds) | Policies later, as pins a policy tool creates and removes (already stated in #86). |
| Merge, rebase, cherry-pick, conflict resolution of file trees | "Git-like" | Huge semantic surface (file-level three-way merge on a POSIX tree) with no demand in the issues | Diff-by-hash on prolly trees later is cheap; merge stays out. |
| Moving or force-updating a tag | Git allows `tag -f` | Breaks the immutability that replaces snapshots; sync would diverge | Create a new tag; delete the old one. |
| Clone/origin dependency tracking and `promote` (ZFS) | Space accounting per origin | Not needed with weak parents; adds a blocked-delete failure mode | None: deletes never block on clones. |
| Per-ref unique-space accounting ("how much would delete free") in `root list` | ZFS `used`, btrfs qgroups | Needs a full mark over everything else; very costly at the 1B-file target; qgroups are btrfs's known slow spot | A GC dry run, on demand. |
| Abbreviated object-hash arguments (`pin add ab12`, `mount ab12 --temp`) | git allows short hashes | Needs a prefix scan over a 1B-object index; ambiguity gets worse with scale | Require the full hash for objects. Short forms are for ref IDs only. Display may abbreviate, input may not. |
| Auto-delete of the oldest ref when space is low | "Self-cleaning" | Silent data loss | Explicit TTL and explicit delete. |
| Names that must be globally unique | Simple CLI | Conflicts with the local-names-only decentralized rule (#86) and with sync | Allow duplicates, warn on create/rename, error on ambiguous lookup. |
| Many mounts of one store, control channel, remote refs, sync | Natural next steps | Out of scope (#92, #87, DIST-01..03) | Request file now; registry designed so remote-tracking refs can come later (global IDs, local names). |
| Directory-subtree pins as a v2.4 promise | Issue text mentions "a directory subtree" | The five metadata maps are prolly trees keyed by inode (per PROJECT.md), not a hierarchical Merkle tree of directories; a directory has no single object hash. A subtree pin would be a (state, inode) walk that must also keep the covering map nodes | Pins of commits and file manifests in v2.4; decide on subtree pins only after a spike on what GC must mark (LOW-MEDIUM confidence on this finding: verify against the metadata crate). |
| Keeping the `snapshot` CLI group as a parallel path | Familiar commands | Two ways to make a tag; double docs and tests; there are no deployed stores | Remove it; `root commit --snapshot` and `root list --kind tag`. If a transition aid is wanted, a one-line deprecation alias, nothing more. |

## Detailed expected behavior (per operation)

These are the user-visible behaviors the roadmap should turn into acceptance criteria.

### Names and ambiguity

Resolution for any selector, strict and deterministic:

1. A full hyphenated UUID is an ID. Done.
2. Otherwise collect matches by exact name and by ID prefix (prefix must be at least 4 hex chars, hyphens ignored).
3. Exactly one ref matched in total: use it. Zero: "not found". More than one ref: "ambiguous", list each candidate as `<shortest-unique-prefix> <kind> <name> <state>`, change nothing, exit non-zero. This includes the case where a name equals another ref's ID prefix. Git picks one and warns; destructive commands here must not.
4. Name rules: reject empty names, control characters, a leading `-`, and names that parse as a full UUID. Duplicates are allowed (issue #88); warn at create and at `set name`.
5. Object hashes (64 hex BLAKE3-256 or the SHA-256 form) are separate arguments (`pin add`, `mount <hash>`), never mixed with ref selectors, so no shared namespace exists.

### Create

Empty branch, prints only the ID on stdout. Works unmounted (direct) and mounted (request file). Does not touch any mounted root. A crash leaves nothing or a complete ref.

### Clone

New branch at the head of the source (branch, tag, or commit hash). O(1). Output states the state hash used, so a surprise about uncommitted writes in a mounted source is visible. `--commit` first commits the source (needs live ops). Clone of a tag gives a writable branch; the tag is untouched. No name copied. Parent recorded for `list`.

### Delete

Refuses mounted and last/default root (unless `--force`). Prints "Deleted <kind> <id> <name> (was <state>)". Frees nothing at once; the next GC (or `--gc`) does. Because online GC runs at mount, a deleted ref's data can vanish at the next mount: say it in the output and in docs. Tag and temp delete use the same command; pins use `pin rm` (accept either on a pin, with a hint).

### Commit

Durable before returning. No change: prints the current hash, writes nothing. Parent = the head observed under the commit gate. Timer commits and explicit commits share one code path; only explicit ones carry a message. With the weak-parent rule, old timer commits are free to disappear at GC, which is the intended behavior and must be documented (otherwise users expect a history that is not kept).

### Pin and TTL

`pin add` verifies the target exists. Immutable. `--ttl` sets an expiry timestamp; expiry is checked at GC and at list time. Expired pins show as expired until swept. No timer thread. Extending a TTL: `root set <pin> ...` or re-add; decide one (open question). Pins and tags can name the same commit; that is fine.

### Temporary branch and `mount <hash> --temp`

Creates an unnamed temp branch at the hash, mounts it writable, removes it at unmount. On unmount print the final state hash and how to keep it. A crashed temp mount is reaped at the next open when its lock is dead (or its TTL has passed). Promote with a kind change to branch. A TTL on a temp branch removes it even if the mount is gone.

### Lock

One writer per root. Delete/commit/promote of a mounted root go through the daemon. The lock must disappear if the daemon dies, and the stale case must be handled the same way as the existing `mount.lock`.

### GC interaction summary

| Event | Effect on GC |
|-------|--------------|
| Ref created, cloned, pinned | New root from the next mark. Must be race-safe against a mark in progress (see table stakes). |
| Ref deleted or expired | No longer a root; objects freed at the next GC if no other ref reaches them. |
| Commit made | Head moves to the new commit; the old commit is unreferenced (parents are weak) unless something else points to it. |
| Parent link | Never followed by the mark. |
| Mounted root | Its live state (open files, write log) is a root as today. |
| Temp branch | A root while it exists. When it goes (unmount, crash reap, TTL) its data is collectable. |
| Many refs on one state | One visit per node; cost follows the union of reachable objects. |
| Pin on a file manifest | Marks manifest tree and chunks only (no metadata maps). |

## Feature Dependencies

```
Commit object (new object type, weak parents)
    └──requires──> store format bump + header flag (#154 policy)
    └──requires──> tolerant readers (missing parent = pruned)

Ref registry (records in segments, CAS head move, sync before return)
    ├──requires──> commit object (heads point to commits)
    ├──requires──> UUIDv7 IDs
    └──enables──> every ref command below

Selector resolution (ID, prefix, name, strict ambiguity)
    └──requires──> registry
    └──required by──> mount --root, clone, delete, commit, pin rm, set/unset

root create / list / set / unset
    └──requires──> registry

root clone ──requires──> registry + selector + commit-hash lookup
root delete ──requires──> registry + selector + mount lock (is it mounted?) + default-root rule
root commit ──requires──> registry CAS + commit_cut (existing) + commit object
root commit --snapshot ──requires──> root commit + tag kind
mount --root ──requires──> registry + selector + per-root lock + existing read-only mount path (tags)
Default root ──requires──> registry (store-level pointer) + seed change

Pin add/list/rm ──requires──> registry + object-exists check (+ path-to-hash lookup for file pins)
Pin TTL ──requires──> pin + expiry check inside GC mark and list
Temp branch ──requires──> registry + mount lock liveness
mount <hash> --temp ──requires──> temp branch + mount --root path
Orphan reaping ──requires──> temp branch + lock liveness check at open
Promote temp to branch ──enhances──> temp branch

GC from every ref ──requires──> registry + existing exact mark (#207)
GC race rule ──requires──> GC from every ref + registry snapshot or lock
Live ops via request file ──requires──> registry + existing gc.request mechanism
    ──enables──> create/clone/delete/commit/pin while mounted
Scrub/stats speak refs ──requires──> registry
Rehash handles refs, pins and commits ──requires──> registry + commit object (see PITFALLS note)

Snapshot CLI removal ──requires──> tag + root commit --snapshot + scrub update
Reflog ──conflicts──> weak parents
Per-ref space accounting ──conflicts──> 1B-file scale
```

### Dependency Notes

- **Existing code touched** (from a file listing, MEDIUM confidence on detail): `crates/metadata/src/store.rs` and `snapshot.rs` (RootUpdate, SnapshotRecord, GC marks), `crates/metadata/src/segment/*` (new record types, sync), `crates/slicefs-cli/src/snapshot.rs` (superseded by tags), `mount.rs` and `unmount.rs` (`mount.lock`, `--root`, `--temp`, unmount cleanup), `online_gc.rs` (`gc.request` pattern and online GC at mount), `seed.rs` (create the default root and ref), `rehash.rs` (see below), the scrub code (names snapshots today), `stats`, the prolly crate (empty-tree hash for `create`), and `docs/user/limits.md` plus `upgrade.md` (format bump).
- **Rehash is a hidden dependency:** `slicefs rehash` rewrites every object ID. Refs, pins and commit objects contain hashes. A commit's hash changes when its tree hash changes, which changes any commit that names it as parent; but a weak parent that was already pruned cannot be remapped. Decide: rehash rewrites only reachable commits, and dangling parent hashes are cleared or left stale and marked pruned. Needs a phase-level decision.
- **GC at mount** already runs online; a delete followed by a mount can free the deleted ref's data. The delete message must say so.
- **Commit timer** produces a commit per tick if anything changed; with weak parents they are garbage at once. Check that GC and the registry are not flooded by one head-move record per tick (segment growth; compaction exists in `segment/compaction.rs`).
- **Tag read-only mount** reuses today's `mount --snapshot` path. Writable use of a tag goes through clone or `--temp`.
- **The request file** has one writer rule: the daemon. All registry-mutating commands on a mounted store must go through it; the offline CLI path must refuse while `mount.lock` is held.

## MVP Definition

### Launch With (v2.4 core)

Order follows dependencies, which suggests the phase split below.

- [ ] Commit object, weak parents, store format bump, tolerant readers
- [ ] Ref registry with UUIDv7 IDs, CAS head move, properties, default root created at seed
- [ ] Selector resolution with strict ambiguity
- [ ] GC marks from all refs; GC race rule; scrub and stats use refs
- [ ] `root create`, `list`, `set`, `unset`, `clone`, `delete`, `commit` (+ `--snapshot` = tag); snapshot CLI removed
- [ ] `mount --root`, per-root lock in `mount.lock`
- [ ] `pin add|list|rm` for commits and file manifests, TTL
- [ ] Temp branch, `mount <hash> --temp`, orphan reaping, promote
- [ ] Request file for the mutating commands while mounted

### Add After Validation (v2.4.x or next milestone)

- [ ] `root log` and richer `show`
- [ ] Pins of directory subtrees (after a spike on the metadata layout)
- [ ] A way to read a pinned file object (export or mount)
- [ ] `--dry-run` on delete/pin rm, `pin update` (atomic swap, IPFS-style)
- [ ] Retention policies as external pin creators (keep last N, last T days)

### Future Consideration (v3+)

- [ ] Sync and remote-tracking refs by node ID (DIST-01..03)
- [ ] Diff of two states on prolly trees; merge only if a real need appears
- [ ] Several mounts of one store (#92), control channel (#87)
- [ ] Reflog, if a policy milestone wants it

## Feature Prioritization Matrix

| Feature | User value | Implementation cost | Priority |
|---------|------------|---------------------|----------|
| Commit object + weak parents | HIGH | MEDIUM | P1 |
| Ref registry, CAS head move, default root | HIGH | MEDIUM | P1 |
| GC from every ref + race rule | HIGH | MEDIUM-HIGH | P1 |
| Selector resolution with strict ambiguity | HIGH | LOW-MEDIUM | P1 |
| `root create/list/set/unset` | HIGH | LOW | P1 |
| `root clone` O(1) | HIGH | LOW-MEDIUM | P1 |
| `root delete` | HIGH | LOW-MEDIUM | P1 |
| `root commit` and `--snapshot` (tags) | HIGH | MEDIUM | P1 |
| `mount --root` + per-root lock | HIGH | MEDIUM | P1 |
| Remove `snapshot` CLI, scrub speaks refs | MEDIUM | LOW-MEDIUM | P1 |
| Pin add/list/rm for commits + TTL | MEDIUM | MEDIUM | P2 |
| Temp branch, `mount --temp`, orphan reaping | MEDIUM | MEDIUM | P2 |
| Request file for live ops | HIGH | MEDIUM | P2 (P1 for `commit` and `--snapshot`, since #91 needs it) |
| Promote temp to branch | MEDIUM | LOW | P2 |
| Shortest-unique-prefix display | MEDIUM | LOW | P2 |
| Pin of file manifest + path-to-hash lookup | LOW-MEDIUM | MEDIUM | P3 |
| `root log` | LOW-MEDIUM | LOW-MEDIUM | P3 |
| Directory-subtree pins | LOW | HIGH | P3 (spike first) |
| Dry run on delete | LOW | LOW | P3 |
| Reflog, space accounting, merge | LOW | HIGH | Do not build |

**Priority key:** P1 = needed for the milestone's stated goal; P2 = in the milestone, can slip within it; P3 = defer.

## Competitor Feature Analysis

| Feature | git / Dolt | ZFS / btrfs | restic / kopia | IPFS | Our approach |
|---------|------------|-------------|----------------|------|--------------|
| Writable O(1) fork | branch (Dolt: O(1) on prolly) | clone / snapshot (btrfs writable) | none | MFS copy | `root clone`, no origin dependency |
| Immutable named point | tag | snapshot | snapshot | pin | tag; pin for any object |
| Retention override | reflog expiry, `gc` grace | hold | pin / `--keep-tag` | pin | pin with optional TTL |
| TTL | none | none (external tools) | policy-based expiry | none | per-ref TTL, checked lazily at GC |
| Names | unique per namespace | unique per dataset | tags, free labels | optional pin name | optional, duplicates allowed, strict ambiguity error |
| Delete | `-d` refuses unmerged; prints old hash | blocked by clones/holds | `forget` then `prune` | `pin rm` then `repo gc` | delete record, GC frees; prints old hash |
| Temp scratch | worktree --detach | clone then destroy | none | none | `mount <hash> --temp`, auto-removed, reaped after a crash |
| History retention | strong parents | snapshots only | optional parent, policies | none | weak parents; retention = pins |
| Live ops while in use | git is lock-file based | online | repo lock | daemon API | request file (control channel later) |

## Sources

Official documentation for behavior of git (`git-gc`, `git-reflog`, `git-update-ref`, `git-worktree`, gitrevisions), OpenZFS (`zfs-clone`, `zfs-hold`, `zfs-destroy`, `zfs-promote`), btrfs (`btrfs-subvolume`), IPFS/Kubo pinning docs, restic (`forget`, `prune`, snapshot format), Dolt (branches, `dolt gc`), Perkeep (permanodes and claims), Nix (GC roots, temp roots). These were read from established knowledge, not re-fetched in this session: HIGH for git, ZFS, btrfs, restic basics; MEDIUM for IPFS pin names, Dolt GC concurrency details, and Perkeep GC behavior.

- Kopia pins (community-sourced, no official page found, MEDIUM-LOW): https://kopia.discourse.group/t/retention-policy-to-keep-first-and-latest-snapshot-forever/3576 and https://kopia.discourse.group/t/kopia-snapshot-retention-policies-demystified/2941
- Project context: `/Users/alexanderfedin/projects/slicefs/.planning/PROJECT.md`; GitHub issues #86, #88, #89, #90, #91 in o2alexanderfedin/slicefs.
- UUIDv7 layout (48-bit millisecond timestamp first), RFC 9562: the basis for the prefix-collision note.

---
*Feature research for: git-like commits and refs on a content-addressed file system*
*Researched: 2026-11-29*
