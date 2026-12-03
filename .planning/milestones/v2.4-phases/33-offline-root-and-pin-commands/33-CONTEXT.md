# Phase 33: Offline root and pin commands - Context

**Gathered:** 2026-11-30
**Status:** Ready for research and planning

<domain>
## Phase Boundary

A user can create, list, rename, clone and delete roots, read their history and pin commits on a store that no mount holds, and expiry removes ended refs safely (#88, #89, #90). Requirements: ROOT-01, ROOT-02, ROOT-03, ROOT-04, ROOT-05, ROOT-07, REG-04, PIN-01, PIN-02, MNT-02.

Not in this phase: `mount --root`, tag mounts, write-log owner and temporary-branch creation/reaping at mount (Phase 34); `root commit` and any command on a mounted store through `ctl/` (Phase 35); rehash over refs and crash rounds with the new commands (Phase 36).

</domain>

<decisions>
## Implementation Decisions

### Carried from Phases 31-32 (not reopened)
- Refs are registry entries (UUIDv7 ID, kind branch/tag/pin/temp, target commit, creation time, optional parent, properties). Pins target commits only (D3).
- `put_ref` / `del_ref` are the only registry writers; they refuse the owner ref, the default ref (delete), non-commits, and raw-hash targets during a GC (`GcRunning`, `GcChangedDuringVerify`, `TargetUnresolved`). Each error names the ref.
- Caps: `MAX_REFS` 16,384, `MAX_CHECKPOINT_BYTES` 32 MiB; soft limit 10,000 refs (docs/user/limits.md).
- Per-root flock now (D11). No store backward compatibility; record layouts may change (still format 9 unless a layout must change).
- Expiry: explicit synced removal record, one `now` per pass, never while the clock is behind the highest time the registry has seen (D5). Temp-branch TTL default 24 h (D4; creation is Phase 34).
- Selectors: full ID, unique prefix of at least 6 hex digits, unique `name`; display the shortest unique prefix (D16).

### Decided autonomously (reversible)
- [Offline scope] Q: "How does a command know the store is not mounted?" → Selected: "mutating commands (`root create|set|unset|clone|delete`, `pin add|rm`) take the existing exclusive offline store lock that `gc`/`scrub` use; if a mount holds the store they fail with a clear message that live changes come with `ctl/` (Phase 35). Read-only commands (`root list`, `root log`, `pin list`) also run while a mount holds the store if research shows the committed segments can be read safely then (as `stats` does); else they refuse the same way" — research must confirm.
- [MNT-02] Q: "Per-root lock?" → Selected: "`roots/<id>.lock` flock; a mount takes the lock of the ref it mounts (today the default branch) for its whole life; `root delete` and the expiry pass try the lock first and refuse (delete) or skip (expiry) a held ref; `root list` shows `mounted` from a non-blocking try of the lock; `mount.lock` is never consulted for this" — D11. A stale lock file without a holder is not "mounted".
- [Empty commit] Q: "What does `root create` point at?" → Selected: "a commit of an empty tree (the empty root of the five maps), no parent; written once and reused (content-addressed)" — research OQ4 of Phase 31.
- [Default branch] Q: "How is the default chosen or changed?" → Selected: "a registry property of one branch; `root set <store> <ref> default` (no value) moves it to that branch (branches only); `root delete --force` of the default leaves the store with no default, and a later mount without a ref fails with a message that names `root set ... default`" — cheap to change.
- [Delete] Q: "Last branch?" → Selected: "refuse deleting the default branch or the last branch without `--force`; print the last commit hash; never free objects (the next GC does); `--gc` runs an offline GC after the delete" — ROOT-05.
- [Clone] Q: "Shape?" → Selected: "`root clone <store> <source> [--name N] [--kind branch|tag]` (default branch); new ref at the source's target commit, `parent` = that commit; O(1), no object copy; source may be any ref kind" — ROOT-04. A clone of a ref with a write log left by a crash takes its last committed state (replay is Phase 34).
- [Log] Q: "Which parent does `root log` follow?" → Selected: "the first parent only; one line per commit (short hash, time, node, message); stop at the first parent that is not in the store and print it as `(pruned)`; bounded memory (no visited set needed: a chain)" — ROOT-07, CMT-03.
- [List] Q: "Default kinds in `root list`?" → Selected: "all kinds; `--kind K` filters; `--json` gives full IDs, full commit hashes and a `schema` version field; human output shows the shortest unique ID prefix (at least 6 hex digits)" — ROOT-02.
- [Set/unset] Q: "Reserved keys?" → Selected: "`name` (validated by REG-04 rules) and `default` (see above) are special; other keys are free UTF-8 within the registry property limits; a property change writes a `RefPut` with the same target, so no commit hash changes" — ROOT-03.
- [Pins] Q: "`pin add` target?" → Selected: "a full commit hash only (object hashes never take prefixes), or `--ref <selector>` to pin a ref's current commit; `--ttl` sets an expiry; `pin list` shows pins only; `pin rm <selector>`" — PIN-01. A raw hash goes through protocol C (offline: no GC runs, so the closure check decides).
- [TTL format] Q: "How is a TTL written?" → Selected: "a number with a unit `s|m|h|d|w` (for example `30m`, `24h`, `7d`), hand-parsed, no new crate; stored as an absolute expiry time (Unix seconds) in the ref" — cheap to change.
- [Expiry pass] Q: "When does expiry run?" → Selected: "at the start of every mutating offline root/pin command, of offline `gc`, and at mount start (after replay); one `now` per pass; skip the pass (with a note on stderr) when `now` is lower than the registry high-water time; each removal is its own synced `RefDel`" — PIN-02 with an injected clock in tests.
- [High-water time] Q: "Where is the highest time stored?" → Selected: "a registry field updated by every registry change (max of record times), carried in the checkpoint" — layout change allowed (no compat).

- [Research OQ1] Q: "`root delete --force` of the default or the owner ref?" → Selected: "clear the default first, then delete; for the owner ref, write a commit with owner NIL, allowed only when the write log is empty; with a pending write log refuse with a message to mount once (replay) first" — keeps `check_head` valid.
- [Research OQ2] Q: "How is the default stored?" → Selected: "a reserved `default` property on one branch, so one synced `RefPut` pair moves it" — replaces the checkpoint-only default.
- [Research OQ3] Q: "High-water time?" → Selected: "option A: a field in the checkpoint, set by the final commit of each command; `CHECKPOINT_VERSION` 1 to 2; `RefPut`/`RefDel` unchanged" — fewer sites.
- [Research OQ4] Q: "Empty commit reuse?" → Selected: "one small commit per `root create` (the root inode and the commit carry the current time); this replaces the earlier 'written once and reused' line" — reuse is not possible as built.
- [Research OQ5] Q: "Expiry field?" → Selected: "a reserved `expires` property (Unix seconds); no new `RefEntry` field" — avoids touching 38 literals.
- [Research OQ6] Q: "Format number?" → Selected: "keep `FORMAT_NUMBER` 9; only `CHECKPOINT_VERSION` changes (no users, no compat)" — owner no-compat rule.
- [Research locking] Selected as researched: mutating commands take `header::lock_offline` and never call `load_store`; they call `commit()` only when the write log is empty, else keep their synced records; `--gc` uses `gc_on_open_store` and is refused when the write log is not empty; read-only commands take no lock and retry up to 3 times on a vanished segment; `root log` checks `contains(parent)` before `read_commit`, so an I/O error is not printed as `(pruned)`; the expiry function takes `now: u64` (no clock trait).

### Claude's Discretion
- Exact CLI help text, column layout, JSON field names (beyond `schema`).
- Where the selector and TTL parsers live (registry module vs CLI).

</decisions>

<code_context>
## Existing Code Insights

- `crates/metadata/src/registry.rs` (Registry, RefEntry, RefKind, UUIDv7), `store.rs` (`put_ref`, `del_ref`, `RefChangeError`).
- `crates/slicefs-cli/src/cli.rs` (clap derive), `main.rs`, `gc.rs` (offline store lock; `mount.lock` check at gc.rs:174), `locks.rs`, `mount.rs` (`check_head`, loaders), `stats.rs` (reads a store while mounted?), `seed.rs` (default branch).
- Tests: `crates/slicefs-cli/tests/registry_gc_tests.rs`, `tests/common/mod.rs` (`load_attached`), `crates/metadata/tests/ref_race_tests.rs`.

</code_context>

<specifics>
## Specific Ideas

- Research: `.planning/research/SUMMARY.md` D3, D4, D5, D11, D16; `PITFALLS.md` P4, P5, P16.
- Phase 32 review IN-04: measure the cost of the raw-hash verify (`pin add <hash>`) on the 1M-file store and record it in `docs/research/ref-scale.md`.

</specifics>

<deferred>
## Deferred Ideas

- Pins on file manifests or subtrees (FUT-01, FUT-02).
- Live (mounted) registry changes (Phase 35).

</deferred>
