# Technology Stack

**Domain:** content-addressed commits and refs in an existing Rust FUSE dedup file system (SliceFS v2.4 "Commits and refs"; stack additions only)
**Researched:** 2026-11-29
**Confidence:** HIGH (the repo was read; crate versions come from the crates.io API on 2026-11-29; two MEDIUM items are marked)

## Verdict

**Add no new crate to any `Cargo.toml`** (the one optional exception, `getrandom`, is already in the lock file). Every capability of v2.4 can be built with `std`, the
crates that are already in the workspace, and code in the style that the repo already uses.
The only decision that needs a rule is what NOT to reuse (`bincode`, see below). `bincode`, `redb` and `tokio` are in `[workspace.dependencies]` but no workspace member uses them (checked in `crates/*` and `benchmarks/*`).

Why this is the right call here: each candidate crate saves 15-60 lines, but every one of them adds
a dependency to a store that has a stated goal of global, content-addressed, byte-exact formats
(commit hash = global ID). The repo has hand-written, versioned, CRC-framed binary formats for all
its on-disk records (`segment/mod.rs`, prolly nodes, manifests, `FORMAT` header). The new records
should follow the same style, so one reader knows all formats and no format depends on a crate's
version.

## Recommended Stack

### Core Technologies (no change)

| Technology | Version (already in the workspace) | Purpose in v2.4 | Why |
|------------|---------|---------|-----|
| Rust std (`SystemTime`, `File::try_lock`, `fs::rename`, `thread`) | edition 2021/2024, toolchain with `File::try_lock` (already used in `header.rs`) | Time, per-root locks, request files, poller thread | Already the precedent in `header.rs` (`StoreLock`) and `online_gc.rs` (request file, heartbeat) |
| `chunk-store` (`ChunkStore::put/get`, `ObjectId`) | in tree | Stores commit objects; a commit is an ordinary content-addressed object | The commit hash is the existing write-hash ID (BLAKE3-256 by default, or SHA-256 with tag 0x12), so no second hash function and no new code for "content-addressed" |
| `blake3` 1 | workspace | Not needed for commits (the chunk store hashes them); keep for tests only | Do not hash a commit twice |
| `crc32c` 0.6 | `chunk-store`, `metadata` | CRC of the new registry records | Same framing as `RootUpdate` and `SnapshotRecord` |
| `serde` 1 (derive) + `serde_json` 1 | `slicefs-cli` only | Request and result files of the live-operations protocol | Already a dependency of the CLI; JSON handles arbitrary names and messages (spaces, newlines, quotes) with no escape code of our own |
| `clap` 4 | workspace | New subcommands `root ...`, `pin ...`, flags `--root`, `--temp`, `--ttl` | Existing |
| `thiserror` 2, `tracing` 0.1, `parking_lot` 0.12 | workspace | Errors, logs, locks | Existing; use `chunk_store::sync` shim for any lock that is in the hot path (rank checker) |

### Supporting Libraries: none new. New capabilities, and how to build each one without a crate

| Capability | Build with | Where | Notes |
|------------|-----------|-------|-------|
| **UUIDv7 ref ID** | ~35 lines of `std`: 48-bit Unix ms from `SystemTime`, version nibble 7, variant bits 10, remaining 74 bits random from `/dev/urandom` | `metadata` crate (new `refs/id.rs`) or a tiny `ObjectKey`-style type `RefId([u8; 16])` in `slicefs-traits` | The repo already reads `/dev/urandom` for the boundary salt (`content.rs:122`, 32 bytes). Reuse that pattern (one read of 16 bytes; a short read is an error). Add a process-wide `Mutex<(u64 ms, u16 counter)>` so two IDs in one ms still sort (RFC 9562 method 1: the 12-bit `rand_a` field is a counter; on overflow, add 1 ms). Display and parse: 8-4-4-4-12 lowercase hex, parse accepts also no dashes. **Prefix trap:** the first 12 hex digits are the ms clock, so the first 8 digits repeat for about 65 s. Refs made in the same minute share an 8-digit prefix. Make `root list` print the shortest unique prefix (min 8) and accept any unique prefix; do not promise that 8 digits are enough. |
| **Node ID** (in each commit) | 16 random bytes made once at `seed`, stored as a new `FORMAT` header line (as `boundary-salt` is) | `header.rs` | Follow the rule in `docs/design/store-format.md`: a new setting line always comes with a flag line. Use one `incompat` flag for the whole feature (see Integration). A random value is enough; it need not be a UUID. **Owner decision needed:** the node ID in `FORMAT` is per store, so a copied or cloned store directory has the same node ID and its commits cannot be told from the original's. Per-machine (a file outside the store, in the user's config dir) is the alternative. State the choice in the roadmap; the commit field is the same either way. |
| **Time and TTL** | `SystemTime::now()` as `u64` Unix **seconds** (UTC); store the **absolute** `expires_at`, never the relative TTL | records and commit | Seconds match `SnapshotEntry.created_at` and the existing `format_unix_timestamp` (`snapshot.rs:301`) used by `snapshot list`. `Instant` is useless (not valid across processes and restarts). Capture ONE `now` at the start of each GC mark and judge every ref by it. A clock that goes back only keeps a ref longer: safe. A clock that jumps forward expires refs early: document it, and show `expires_at` in `root list` / `pin list`. |
| **TTL argument** (`--ttl 30m`) | ~15 lines `value_parser` in `content.rs`, next to `parse_dirty_bytes` and `parse_chunk_profile`: `<digits>(s\|m\|h\|d\|w)`, `checked_mul`, reject 0 | `slicefs-cli` | `humantime` 2.4.0 is one small crate, but the CLI already hand-parses every other unit (sizes, hash names, profiles). Not worth a dependency. |
| **Commit object encoding** | Hand-written canonical binary, versioned (see below) | new `commit.rs` in `metadata` (or `chunk-store` if GC marking needs it below the metadata layer) | `put(bytes)` returns the commit ID; `get(id)` returns the bytes; parse with bounds checks. |
| **Registry records** (ref created / head moved / deleted / property set) | New `RecordType` values in `segment/mod.rs`, same frame (type, len, seq, payload, crc32c) | `metadata/src/segment` | See "Registry encoding" below. |
| **Prefix and name lookup** (`ID`, unique ID prefix, unique name) | `BTreeMap<RefId, RefEntry>` with `range(prefix..)` plus a linear scan for names | `metadata` | The registry has tens to thousands of entries, not millions. No index crate. |
| **Write lock per root** | `std::fs::File::try_lock` (already used by `StoreLock`) on `<store>/roots/<uuid>.lock`, or the existing store-wide `flock` while #92 is not done | `header.rs` (or new `root_lock.rs`) | See "Locks" below. No `fs2`, `fd-lock`, `fs4`, `nix`, `rustix`. |
| **Request-file protocol** | `std::fs` + `serde_json` + one poller thread in the mount | `slicefs-cli/src/ctl.rs` (new) | See "Request protocol" below. No `notify`, no `tokio`. |

### Commit object encoding

A commit is hashed as the bytes that `ChunkStore::put` receives, so the encoding must be
**canonical**: exactly one byte string for each commit, no maps with free order, no
platform-dependent integers.

```
magic        4 bytes   "SLCM"
version      1 byte    1
tree         33 bytes  ObjectKey (tag + digest), the root of the metadata tree
parent_count 1 byte    0 for the first commit, 1 for a normal commit, 2+ for a merge later (max 255)
parents      33 * parent_count bytes, in the given order (first parent first)
time         8 bytes   u64 LE, Unix seconds
node         16 bytes  node ID
msg_len      4 bytes   u32 LE, at most a fixed cap (for example 64 KiB)
message      msg_len bytes, UTF-8, no normalization
```

- Reject trailing bytes, a wrong magic or version, `msg_len` above the cap, invalid UTF-8.
- A fixed layout with explicit lengths is what the repo does for `SnapshotRecord`
  (`SNAPSHOT_MIN`, offsets as constants). Keep the offsets as `const`s and add round-trip and
  fuzz-style `proptest` tests (`proptest` 1 is already a dev-dependency).
- Same tree + same parent + same second + same node + same message gives the same commit ID. This
  is correct: "nothing changed since the last commit" (#91) returns the existing hash.
- **Do not hash a commit with a separate function.** The commit ID is the store's write-hash ID, so
  `rehash` (offline) must learn the commit kind: it rewrites the tree key and the parent keys, and
  therefore the commit ID. That is a real integration cost; see Integration point 4.

### Registry encoding

Make the registry **last-record-wins per ref ID, full state per record**, like
`last_per_version` for snapshots (`segment/mod.rs`), not a log of events that needs a replay
engine:

| Record type (new) | Payload |
|---|---|
| `RefState` (0x05) | id(16), kind(1: branch/tag/pin/temp), target ObjectKey(33), created_at(8), expires_at(8, 0 = none), owner_mount flag(1), prop_count(2), then props: key_len(2) key, val_len(4) val |
| `RefDelete` (0x06) | id(16) |

- Why full-state records: `rotate_wal` (`store.rs:~592`) starts every new segment with a seed
  (`RootUpdate` + one record per snapshot) and deletes older segments. The seed must carry the
  whole registry. With "one `RefState` per live ref" the seed is a plain loop, a head move is one
  record, a property change is one record (rewrite the props of that ref), and a delete is one
  tombstone. `compaction.rs` and `switch.rs` (rehash) get the same one-loop change.
- The existing reader **skips unknown record types silently** (`reader.rs`, `None => continue`).
  So an old build would ignore refs and could run GC without them: this is why the `FORMAT`
  incompat flag is not optional (Integration point 1).
- Bound the sizes: name <= 255 bytes, value <= 4 KiB, props per ref <= 32 (a `RefState` is then at most about 130 KiB; `MAX_PAYLOAD` is 64 MiB, so it is no limit here, our caps are). Check the caps on the write path and on parse.
- The registry is held in RAM (a `BTreeMap`). That is right for refs by hand. If a later policy
  creates one pin per commit, a million pins will not fit the "no whole map in RAM" rule: then
  move the registry to a prolly map (the `prolly` crate is already there). Not in v2.4. Record it
  as a limit in `docs/user/limits.md`.
- `SnapshotRecord` and `snapshot create/list/switch/delete` become tags. Since there is no
  backward compatibility, remove the snapshot record path instead of keeping two.

### Locks

- Store-wide: `StoreLock` (`header.rs`, `File::try_lock` on the store directory) stays. A writable
  mount holds it exclusive; offline commands (`root create`, `root commit` on an unmounted store)
  take `lock_offline`. Until #92 exists, one mount per store means this lock already makes a root
  unique per writer.
- Per root: put the mounted ref ID in the content of `mount.lock` (today it is an empty file,
  `mount_lock.rs`). `root delete` and `root list` read it to say "root X is mounted". This costs
  no crate and no new lock file. When #92 comes, replace it by a `File::try_lock` on
  `roots/<uuid>.lock` per root.
- **Decision rule for the CLI.** Today `slicefs gc` decides by `mount.lock` (`gc.rs:165`: present,
  ask the mount; else `lock_offline`), and `snapshot create` refuses when it is present. Keep that
  shape, with one fix: **try `lock_offline` first.** Got it: run offline (a stale `mount.lock`
  after a crash is then the dirty-mount path, not a 10 s request timeout). Refused and `mount.lock`
  exists: send a request. Refused and no `mount.lock`: say "in use by a read-only mount or another
  command". A read-only mount holds the store lock shared, makes no `mount.lock` and runs no
  poller, so a request to it would only time out. `lock_offline` retries for 250 ms before it
  refuses (`header.rs`, `LOCK_RETRY`); this is the cost of the check.

### Request protocol for a mounted store

Generalize the `gc.request` pattern. Do not replace `gc.request` (it works, the tests exist, and
#87 will replace the whole thing).

```
<store>/ctl/<uuidv7>.req        written as <uuidv7>.tmp, then renamed (atomic)
<store>/ctl/<uuidv7>.running    the poller renames .req to .running (takes it)
<store>/ctl/<uuidv7>.result     written as .tmp, renamed; then .running is removed
```

- **Format: one JSON object per file**, `{"v":1,"op":"root_commit","root":"...","snapshot":true,"name":"..."}`
  with `#[derive(Deserialize)]` and `#[serde(tag = "op", deny_unknown_fields)]`. The result is
  `{"ok":true,...}` or `{"ok":false,"error":"..."}`. `serde` and `serde_json` are already
  dependencies of `slicefs-cli`; the `metadata` crate never sees JSON.
- The file name is a UUIDv7, so the poller sorts the directory and handles requests in the order of
  arrival. (The single-slot `gc.request` cannot hold two requests.)
- A **separate poller thread** (`std::thread`, 500 ms poll, woken by `StopSignal` like
  `online_gc.rs`). The GC thread takes a request only between GC runs and an automatic GC of a
  large store takes minutes (see the module doc of `online_gc.rs`): a `root commit` that waits for
  GC would fail the 10 s pickup timeout. Do not run requests on the GC thread.
- The client decides "mounted" by the store lock (above) and waits for `.result` by polling every
  50-100 ms. The mount refreshes a heartbeat file while it runs a request that takes time, as
  `with_heartbeat` does for GC. Reuse that function (move it to a shared module); it is already
  written and tested.
- Atomicity of the answer: the mount writes the registry record and syncs it **before** it writes
  `.result` (#88, #91 acceptance). **Do not copy `create_snapshot`**: it calls `log_wal_entry`,
  which goes through the `--wal` strategy (`flush-on-fsync` and `periodic` hold records in RAM,
  `no-wal` drops them, `NoWal::append` is a no-op) and only notes a failure (`note_wal_failure`).
  Registry writes need their own path: append, then `flush_and_sync()`, and return the error to the
  caller; with `--wal no-wal` write the segment record directly or refuse the command. Check how
  `commit()` makes its `RootUpdate` durable and use the same call.
- Clean up: the mount removes stale `*.running` and old `*.result` at start; the client removes its
  own `.result`.
- Security note: the directory is in the store, so access is the store directory's access. Do not
  put secrets in a request. Cap the request file at 64 KiB before parsing.

## Alternatives Considered

(`Why Not` is also the answer to "when to use the alternative": only when the stated condition changes.)

| Category | Recommended | Alternative | Why Not |
|----------|-------------|-------------|---------|
| UUIDv7 | std code, random bytes from the existing `/dev/urandom` helper | `uuid` 1.29.3 with `v7` + `rng` | Checked: `uuid`'s `rng` feature only adds the optional `getrandom` dependency, and `getrandom` is already in `Cargo.lock` (0.4.2 through `tempfile`, a normal dependency of `slicefs-cli`; 0.3.4 through `fastbloom`/`rand_core`). So the cost is not the dependency tree: it is one more crate (and its feature set) in front of a persisted ID format, to save about 35 lines. A hand-written ID has one fixed layout we test; the crate is acceptable if the owner prefers it, with `features = ["v7", "rng"]` (a `std`-only build has no `now_v7`). |
| Random bytes | generalize the `/dev/urandom` read of `content.rs:122` to `random_bytes::<N>()` | `getrandom` 0.4.x as a direct dependency | `getrandom` is already linked (see above), so adding `getrandom = "0.4"` costs no new crate in the lock and avoids the file open (no fd, works if `/dev` is odd). This is the one dependency that is cheap to justify. Pick it if the helper is used in a place where an fd error is likely (a mount near its fd limit); otherwise keep one code path for the salt and the IDs. Either is fine; do not add `rand`. |
| Commit encoding | hand-written canonical binary | `bincode` 2 (in workspace deps, **used by no crate**) | A content-addressed object needs a byte-exact, specified format that another node can re-hash. A serde-derive format ties the bytes to a Rust struct and a crate version. Delete the unused `bincode` line from the workspace, or leave it; never use it for objects. |
| Commit encoding | hand-written canonical binary | `serde_json` / CBOR / protobuf | JSON is not canonical (key order, number form, spaces). CBOR/protobuf need a crate and a canonical mode for no gain at 150 bytes. |
| Registry store | records in the existing segments | `redb` 3.1 (workspace deps, used by no crate), a new `refs/` file, SQLite | A second durable store means a second crash-safety story. The segments already have CRC framing, sync, rotation, rehash switch and tests. A new file also has to be crash-consistent with the `RootUpdate`. |
| Registry store | segments, in RAM `BTreeMap` | prolly map | Over-built for hundreds of refs; revisit only if pins can be created in bulk (see above). |
| Time | `SystemTime` seconds | `chrono`, `time`, `jiff` 1.0.3 | Only epoch seconds and `YYYY-MM-DD HH:MM:SS` display are needed; both exist (`format_unix_timestamp`). No time zones, no calendar math, no parsing of dates. |
| TTL parse | 15-line `value_parser` | `humantime` 2.4.0 | Saves ~15 lines; the CLI hand-parses all other units. |
| File lock | `File::try_lock` | `fs2`, `fd-lock`, `fs4`, `nix`, `rustix` | std has it since 1.89, `header.rs` already relies on it. |
| Request transport | request files | `notify` (inotify/FSEvents), Unix socket, `tokio` | #87 is the control channel and is out of scope. `notify` has different semantics on FUSE-T/macOS and Linux and gives no gain at a 500 ms poll. A socket is #87. `tokio` is in the workspace deps but no crate uses it: do not start using it for this. |
| Request format | JSON | line text like `gc.request` | Names and messages are free text. A text protocol needs escape rules we would write and test ourselves; `serde_json` is already in the CLI. |
| Ref ID in commit-like hash | UUIDv7 as the issue says | content hash | A hash cannot name a writable head (it changes at each commit). Decided in #86; not open. |

## Integration Points (what the other crates must change)

1. **`FORMAT` header (`header.rs`).** Add one `incompat` flag (for example `refs`) with the node ID
   line `node-id <32 hex>`. Add it to `KNOWN_FLAGS`. Reason: `reader.rs` skips unknown record types,
   so a build without refs support would mount the store, never see the refs, and GC could free
   what only a tag or pin keeps alive. The flag makes it refuse the store. Bump the format number (the owner said that
   format changes need not be readable by old releases; whether to use 9 is the owner's call).
2. **GC roots (`store.rs` ~598, `gc/mod.rs`, `online_gc.rs`).** The mark input becomes
   "state of the mounted root + the `target` of every non-expired ref". A target can be a commit, a
   tree node, or one file manifest (pin of any object). So the mark must read the object kind. If
   the commit object has no kind byte in the chunk store, GC cannot tell a commit from a metadata
   node; **decide in the architecture phase how a commit is recognized** (a registry field `target_kind` is simplest: the
   ref says "commit", "tree", or "manifest"). A commit target adds one hop: commit -> its `tree`
   (never its `parents`: parent links are weak).
3. **Segments (`segment/*`).** New record types, reader/writer, the seed in `rotate_wal`,
   `compaction.rs`, and `switch.rs` (rehash rewrites the registry targets too).
4. **`slicefs rehash` (`rehash/`).** Every ref target, every commit's `tree` and `parents`, and the
   commit IDs themselves change with the hash. The map old ID -> new ID that rehash already makes
   must cover commits; parents are rewritten in topological order (parents before children).
   Weak parents may point to a freed commit: rehash must keep a dangling parent as a record
   ("unknown") and not fail. Flag this as a research item for that phase.
5. **`scrub`.** Check commit objects (parse, tree exists) and report refs whose target is missing.
   A missing parent is NOT an error (weak links).
6. **Mount.** `mount --root`, `mount <hash> --temp` create/choose a ref; a temporary branch that is
   "deleted at unmount" is lost as a GC root only after a clean unmount. After a crash it stays
   (no TTL) and pins its data forever: mark it with the owner-mount flag and delete the
   temp branches of a dead mount when the next mount takes the store lock (dirty-mount path).
7. **Seed.** `seed` creates the default branch with a new UUIDv7 and the node ID; no old-store
   path.

### Development Tools

| Tool | Purpose | Notes |
|------|---------|-------|
| `proptest` 1 (already a dev-dependency) | Round-trip and malformed-input tests of the commit and registry encodings | Generate random commits and torn/cut records; the segment reader must stop at the first bad record |
| `tempfile` 3 (already) | Store directories for request-file and lock tests | Existing pattern in `mount.rs` tests |
| `loom` 0.7 (already, `cfg(loom)`) | Only if the registry gets its own lock in the commit gate path | Follow `chunk_store::sync` ranks; not needed for the request files |

## Installation

```bash
# Nothing to install. No Cargo.toml dependency changes.
# Optional clean-up (not needed for v2.4): `bincode`, `redb`, `tokio` are in
# [workspace.dependencies] but no crate uses them.
```

## What NOT to Use

| Do not add | Reason |
|------------|--------|
| `uuid`, `getrandom`, `rand` | ~35 lines of std; `/dev/urandom` precedent exists. |
| `chrono`, `time`, `jiff`, `humantime` | Epoch seconds and an existing formatter are enough. |
| `bincode`, `postcard`, `rkyv`, `borsh`, `ciborium` | Not canonical/specified for content-addressed objects; the repo hand-writes all formats. |
| `fs2`, `fd-lock`, `fs4`, `nix`, `rustix` | `File::try_lock` is in std and in use. |
| `notify`, `inotify`, `tokio`, `mio`, a socket library | The request file is polled; the socket belongs to #87. |
| `git2`, `gix` | Git object layout and SHA-1 are not wanted; the commit is a 150-byte SliceFS object under the store's own hash. |
| A second database (`redb`, SQLite, `fjall`) | A second crash-safety story; the segments already do the job. (`fjall` was already rejected in v2.1.) |

## Sources

- Repo (HIGH, read on 2026-11-29): `Cargo.toml` and `crates/*/Cargo.toml` (dependency list),
  `crates/metadata/src/segment/{mod,reader}.rs` (record framing, unknown types skipped),
  `crates/metadata/src/store.rs` (`rotate_wal`, snapshot seed), `crates/metadata/src/mount_lock.rs`,
  `crates/slicefs-cli/src/header.rs` (`StoreLock`, flags, `boundary-salt`),
  `crates/slicefs-cli/src/online_gc.rs` (request file, heartbeat, poll), `crates/slicefs-cli/src/content.rs`
  (`/dev/urandom`), `crates/slicefs-cli/src/util.rs`, `snapshot.rs` (time), `docs/design/store-format.md`.
- GitHub issues #86, #88, #89, #90, #91 (`gh issue view`, HIGH).
- crates.io API (HIGH for versions): `uuid` 1.29.3, `getrandom` 0.4.3, `humantime` 2.4.0, `jiff` 1.0.3,
  `bincode` 3.0.0 (latest stable; the workspace pins `2`, unused).
- RFC 9562 (UUID version 7 layout, counter method) (MEDIUM: from knowledge, not re-fetched).
- crates.io `uuid` 1.29.3 dependencies API: `getrandom` is an optional dependency (HIGH). `Cargo.lock`: `getrandom` 0.4.2 (via `tempfile`) and 0.3.4 (via `fastbloom`, `rand_core`, `jobserver`) are already present; no `uuid` (HIGH).
- `crates/metadata/src/wal/*.rs`, `store.rs` `create_snapshot`/`log_wal_entry`, `slicefs-cli/src/gc.rs`, `snapshot.rs` (HIGH: read for the durability and mounted-store notes).
