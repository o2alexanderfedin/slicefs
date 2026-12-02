# Requirements: SliceFS (DedupFS)

**Defined:** 2026-11-29
**Core Value:** High-ratio data deduplication that works transparently as a real, daily-driver POSIX filesystem
**Milestone:** v2.4 Commits and refs (#86, #88-#91)

## v1 Requirements (this milestone)

### Commits

- [x] **CMT-01**: Each commit (timer, unmount, `root commit`, replay recovery) writes an immutable, content-addressed commit object in the chunk store: a canonical, versioned binary record of the metadata tree hash, the parent commit hash(es), the time in Unix seconds, the store node ID and an optional message.
- [x] **CMT-02**: A commit whose metadata tree hash is the same as its parent's writes nothing and returns the current commit hash ("changed" is decided by the tree hash, not the commit hash).
- [x] **CMT-03**: Parent links are weak: GC marks a commit object but never follows its parents, and every reader (mount, scrub, rehash, `root log`) treats a missing parent as "pruned", not as damage.

### Ref registry

- [x] **REG-01**: The store has a ref registry outside the metadata tree. Each ref has a UUIDv7 ID, a kind (branch, tag, pin, temporary branch), a target commit hash, a creation time, an optional parent (the source commit of a clone), and optional properties (`name` and others).
- [x] **REG-02**: The full registry travels as one CRC-framed checkpoint inside each `RootUpdate` record, so the head and the registry move together after a crash; changes between commits are `RefPut` / `RefDel` records, and a registry change returns only after its record is synced (whatever the `--wal` strategy).
- [x] **REG-03**: The store format is 9: `seed` makes a store with a random per-store node ID in `FORMAT` and one default branch; a store of an older format is refused (no migration).
- [x] **REG-04**: A user can name a ref by its full ID, a unique ID prefix (at least 6 hex digits), or a unique `name`; a name or prefix that matches more than one ref fails with "ambiguous" and lists the candidates. Names that are empty, start with `-`, have control characters, are longer than 255 bytes, or parse as a UUID are refused.
- [x] **REG-05**: Snapshots are removed: tags replace them, and the `snapshot` commands, `SnapshotRecord` and `--auto-snapshot` are gone.
- [x] **REG-06**: A registry with 10,000 refs is measured (commit time and checkpoint size), and the soft limit is documented in `docs/user/limits.md`.

### Root commands (#88-#91)

- [x] **ROOT-01**: `slicefs root create <store> [--name N]` makes a new branch at an empty commit and prints its ID (#88).
- [x] **ROOT-02**: `slicefs root list <store> [--kind K] [--json]` shows each ref: shortest unique ID prefix, kind, name, target commit, parent, creation time, expiry, and whether it is mounted; `--json` gives full IDs and a schema version.
- [x] **ROOT-03**: `slicefs root set|unset <store> <ref> <key> [<value>]` changes a ref's properties (rename is `set ... name`); a property change does not change any commit hash.
- [x] **ROOT-04**: `slicefs root clone <store> <source> [--name N] [--kind branch|tag]` makes a new ref at the source's commit in O(1) (no object copy); the clone and the source change independently, and deleting the source does not free data that the clone still reaches (#89).
- [x] **ROOT-05**: `slicefs root delete <store> <ref> [--force] [--gc]` removes a ref and prints its last commit hash; it refuses a mounted ref, and refuses the default or last branch without `--force`; the objects are freed by the next GC (#90).
- [x] **ROOT-06**: `slicefs root commit <store> [<ref>] [-m MSG] [--snapshot [--name N]]` commits the current state now and prints the new commit hash; it returns only after the objects and the record are synced; `--snapshot` also makes a tag at that commit; on an unmounted ref it replays a write log left by a crash and then commits (#91).
- [x] **ROOT-07**: `slicefs root log <store> <ref>` lists the commit chain of a ref back to the first pruned parent.

### Pins and temporary branches

- [x] **PIN-01**: `slicefs pin add <store> <commit-hash> [--name N] [--ttl T]`, `pin list` and `pin rm` manage immutable pins on commits; a pin keeps its commit (tree and file content) alive until it is removed or expires.
- [x] **PIN-02**: An expiry (pin TTL or temporary branch TTL) is applied as an explicit, synced removal record with one `now` per pass, and never while the clock is behind the highest time the registry has seen; a mounted ref never expires.
- [x] **TMP-01**: `slicefs mount <mountpoint> --store S --commit <hash> --temp` mounts a commit through a new temporary branch, which is deleted at unmount (its final commit hash is printed).
- [x] **TMP-02**: A temporary branch has a default TTL of 24 h; a temporary branch left by a crashed mount is replayed onto itself at the next mount and committed, then gets a TTL of 24 h from that mount, and is reaped when the TTL ends.
- [x] **TMP-03**: `slicefs root set <store> <temp> kind branch` (promote) turns a temporary branch into a persistent branch and clears its TTL.

### Mount

- [x] **MNT-01**: `slicefs mount --root <ref>` mounts that branch writable (a tag mounts read-only); without `--root` the default branch is mounted.
- [x] **MNT-02**: Each mounted ref holds a per-root flock (`roots/<id>.lock`); "mounted" is decided by the flock, never by the existence of `mount.lock`; delete, expiry and temporary-branch cleanup take the lock before they act.
- [x] **MNT-03**: The write log records the ref that owns it: after a crash on ref B, `mount --root A` first replays B's log onto B and commits it, so no write is lost or applied to the wrong ref.

### GC

- [x] **GC-01**: Every GC (online, offline `gc`, `gc --full`, rehash, scrub) gets its roots from one function over the registry: every live ref of every kind and the mounted state; GC refuses to run if the registry did not load whole.
- [x] **GC-02**: A GC captures the registry once, under the same gate hold as its start, and uses that list for the whole run (all partitions); a ref made from a raw hash during a GC never loses objects (publish-then-verify or an equivalent protocol, chosen by a spike).
- [x] **GC-03**: The mark cost with many refs is measured (1, 100 and 10,000 refs sharing a 1M-inode state); the result is either a fix (for example a visited set) or a documented limit.

### Live operations

- [x] **LIVE-01**: On a mounted store, the root and pin commands go to the mount through a `ctl/` request spool (one file per request, atomic rename, UUIDv7 names, a result file, stale requests removed at mount start), served by a thread that is not the GC thread.
- [x] **LIVE-02**: A command decides online versus offline by the store flock (it tries the offline lock first); a read-only mount refuses registry changes with a clear message.

### Rehash, scrub, crash tests, docs

- [x] **OPS-01**: `slicefs rehash` rewrites every ref target and every live commit (parents first; a pruned parent keeps its old hash and is tolerated), and `scrub` checks every ref and does not count a pruned parent as damage.
- [x] **OPS-02**: The crash tests (kill -9 rounds) include root create, clone, delete, commit, pin add/rm and a kill during a live request; after each crash every ref reads back and scrub finds no missing object.
- [x] **OPS-03**: `docs/design/registry.md` (new), `store-format.md`, `write-log.md` and `docs/user/limits.md` describe commits, refs, the registry, GC roots and the limits.

## Future Requirements (deferred)

- **FUT-01**: Pins on a single file manifest (needs a path-to-hash lookup).
- **FUT-02**: Pins on a directory subtree (needs a tree object per directory: a format change).
- **FUT-03**: Retention policies (keep the last N commits or T days) as pins that a policy creates and removes.
- **FUT-04**: Registry as a prolly map, if refs are made in bulk (above the soft limit).
- **FUT-05**: Sync of commits and refs between nodes, remote-tracking refs (DIST-01..03).
- **FUT-06**: The control channel (#87) in place of the `ctl/` spool, and several mounts of one store (#92).

## Out of Scope

| Feature | Reason |
|---------|--------|
| Reflog | Weak parents and explicit refs are the retention model; a reflog would keep garbage alive without a ref. |
| Merge, rebase | Not needed for writable clones; large design work. |
| Moving tags | A tag is immutable by definition; move = delete + create. |
| Per-ref space accounting | Costs a walk per ref; does not scale to 1B files. |
| Short object hashes as input | Only ref IDs take prefixes; object hashes are always full. |
| `snapshot` alias or migration of old stores | No backward compatibility until the owner asks for it. |
| Globally unique names | Names are local properties; two nodes can name one ref differently. |

## Decisions made at definition (reversible; recorded for the plan)

- Registry: one checkpoint in `RootUpdate` (owner, D1). Format 9, no compat work (owner, D9). Pins on commits only (owner, D3). Flock per root now (owner, D11).
- Commit time in Unix seconds; every commit writes a commit object unless the tree did not change (D7, D8).
- Node ID: random, per store, in `FORMAT` (D6).
- Temporary branches: 24 h default TTL from last use; replay then reap (D4). Expiry: explicit record, one `now`, clock high-water guard (D5).
- CLI: `mount --commit <hash> --temp` (D10); ID prefix input at least 6 hex digits, display the shortest unique prefix (D16); `--auto-snapshot` removed (D15).
- `ctl/` spool: `.req` / `.running` / `.res`, 200 ms poll; registry records are synced directly, also under `--wal no-wal` (D17).
- Rehash keeps an unmappable parent hash as "pruned" (D14). Clone of a mounted source takes its last committed state; `--commit` commits it first (D18). UUIDv7 is hand-written (no new crate).

## Traceability

| Requirement | Phase | Status |
|-------------|-------|--------|
| CMT-01 | Phase 31 | Complete |
| CMT-02 | Phase 31 | Complete |
| CMT-03 | Phase 31 | Complete |
| REG-01 | Phase 31 | Complete |
| REG-02 | Phase 31 | Complete |
| REG-03 | Phase 31 | Complete |
| REG-04 | Phase 33 | Complete |
| REG-05 | Phase 31 | Complete |
| REG-06 | Phase 32 | Complete |
| ROOT-01 | Phase 33 | Complete |
| ROOT-02 | Phase 33 | Complete |
| ROOT-03 | Phase 33 | Complete |
| ROOT-04 | Phase 33 | Complete |
| ROOT-05 | Phase 33 | Complete |
| ROOT-06 | Phase 35 | Complete |
| ROOT-07 | Phase 33 | Complete |
| PIN-01 | Phase 33 | Complete |
| PIN-02 | Phase 33 | Complete |
| TMP-01 | Phase 34 | Complete |
| TMP-02 | Phase 34 | Complete |
| TMP-03 | Phase 34 | Complete |
| MNT-01 | Phase 34 | Complete |
| MNT-02 | Phase 33 | Complete |
| MNT-03 | Phase 34 | Complete |
| GC-01 | Phase 31 | Complete |
| GC-02 | Phase 32 | Complete |
| GC-03 | Phase 32 | Complete |
| LIVE-01 | Phase 35 | Complete |
| LIVE-02 | Phase 35 | Complete |
| OPS-01 | Phase 36 | Complete |
| OPS-02 | Phase 36 | Complete |
| OPS-03 | Phase 36 | Complete |

**Coverage:**
- v1 requirements: 32 total
- Mapped to phases: 32 (Phase 31: 8, Phase 32: 3, Phase 33: 10, Phase 34: 5, Phase 35: 3, Phase 36: 3)
- Unmapped: 0

---
*Requirements defined: 2026-11-29*
*Last updated: 2026-11-29 after roadmap creation (Phases 31-36)*
