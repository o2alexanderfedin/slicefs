# Phase 34: Mount, write-log owner and temporary branches - Context

**Gathered:** 2026-11-30
**Status:** Ready for research and planning

<domain>
## Phase Boundary

A user can mount any branch or tag, no write is lost or applied to the wrong ref after a crash, and a commit can be mounted writable through a temporary branch that cleans itself up (#86). Requirements: MNT-01, MNT-03, TMP-01, TMP-02, TMP-03.

Not in this phase: `root commit` and commands on a mounted store through `ctl/` (Phase 35); two mounts of one store at the same time (#92, out of milestone); rehash over refs and crash rounds with the new mount paths (Phase 36).

</domain>

<decisions>
## Implementation Decisions

### Carried from Phases 31-33 (not reopened)
- Each `RootUpdate` names the owner ref, the head commit, the tree root and the registry checkpoint. `check_head` checks that the owner's target is the head commit.
- A writable mount holds the store lock (exclusive) and the root lock `roots/<owner>.lock` for its whole life; a read-only mount takes the root lock shared only when the file exists (MNT-02).
- The expiry pass runs at mount start after replay, in offline `gc` and at the start of each changing command; it never removes the owner, the default or a held ref. Offline commands commit only when the write log is empty.
- Mount refuses a store that has refs and no default branch.
- No store backward compatibility; record layouts may change (format 9 stays unless a layout must change).
- Phase 33 review WR-02 (STATE.md): after `root delete --force` of the owner ref, the last `RootUpdate` has owner NIL and its head is named by no ref.

### Decided autonomously (reversible)
- [Mount target] Q: "What does `mount` open?" → Selected: "`--root <ref>` (selector rules of Phase 33) opens that ref's target commit and makes it the owner; without `--root`, the default branch; a branch mounts writable, a tag or pin mounts read-only (writes give EROFS); `mount` has no `--read-only` flag and gets none" — MNT-01.
- [One mount per store] Q: "Can two refs of one store be mounted at once?" → Selected: "no; the store lock stays exclusive for a writable mount, so a second writable mount of another ref is refused with the existing store-in-use message; #92 lifts this" — scope.
- [Log owner] Q: "Which ref owns a pending write log?" → Selected: "the owner of the last `RootUpdate` before the log tail (the log after a root belongs to that root's owner); research must confirm that every write-log record follows a `RootUpdate` of the mounted owner and that nothing rotates the log before replay; add an owner field to the cut record only if research finds a gap" — MNT-03, P8.
- [Replay onto the owner first] Q: "Crash on B, then `mount --root A`?" → Selected: "mount start replays B's tail onto B's tree and commits it (B's target moves), then expiry, then switches to A's tree before the first operation; A is unchanged; a read-only mount of A with a pending log of B refuses with a message to mount B (or A) writable once, because a read-only mount cannot commit" — MNT-03.
- [Detached head (WR-02)] Q: "Last `RootUpdate` has owner NIL?" → Selected: "at mount start, if the head commit is the target of no ref, make a temp branch at it with the default TTL and print a note with its ID and the promote command, before the mount switches to the requested ref; so no state is freed silently" — closes WR-02; reversible.
- [Temp mount CLI] Q: "Shape?" → Selected: "`slicefs mount <mountpoint> --store S --commit <hash> --temp` (D10); `<hash>` is a full commit hash only, checked by protocol C (closure verify; offline no GC runs); `--commit` without `--temp` is refused (no read-only commit mount in this phase); `--commit` and `--root` together are refused" — TMP-01.
- [Temp branch record] Q: "What is a temp branch?" → Selected: "a ref of kind `temp` at the commit, `parent` = that commit, no `expires` while mounted (the root lock protects it); at clean unmount the mount commits, deletes the temp ref (`RefDel`) and prints its final commit hash on stdout" — TMP-01.
- [Temp TTL] Q: "TTL clock?" → Selected: "default 24 h; a temp ref that a crashed mount left is replayed onto itself and committed at the next mount, then gets `expires = now + 24 h` (its head moved), with a note that names it and the promote command; the expiry pass reaps it when the TTL ends; nothing is reaped while its root lock is held" — TMP-02; replay-then-TTL keeps the crashed writes for 24 h instead of freeing them at once.
- [Promote] Q: "How is a temp branch promoted?" → Selected: "`slicefs root set <store> <temp> kind branch`; `kind` becomes a reserved key of `root set`: only `temp` to `branch` is allowed, and it clears `expires`; other kind changes are refused" — TMP-03.
- [Unmount output] Q: "Where is the final hash printed?" → Selected: "the `slicefs` mount process prints `temp branch <id> removed; final commit <hash>` on stdout at clean unmount; with `--json`, one JSON line" — TMP-01.
- [`--auto-snapshot`] Already removed (cli test refuses it, D15). Nothing to do.
- [Tests] Q: "How is MNT-03 proved?" → Selected: "in-process crash tests that leave a write log through the request handlers (as in Phase 33 plan 02), then `mount --root A`; Docker `kill -9` crash rounds with refs come in Phase 36" — test-time budget.

- [Research OQ1] Q: "Tag or pin mount with a pending log?" → Selected: "on a store this binary can write, a tag or pin mount takes the exclusive store lock, runs the same recovery (replay onto the log owner and commit), does not switch the owner, and mounts read-only; it never refuses; the refusal stays only for `ro_compat` stores" — replaces the read-only refusal line above.
- [Research OQ2] Q: "`mount --root <temp ref>`?" → Selected: "refused, with a hint to promote it first (`root set <store> <ref> kind branch`)".
- [Research OQ3] Q: "How is a temp ref removed at clean unmount?" → Selected: "one `RootUpdate` whose owner is the default branch and whose checkpoint leaves the temp ref out (not `del_ref`, which refuses the owner); the final hash is printed" — same visible result as CONTEXT.
- [Research EROFS] Q: "Read-only enforcement?" → Selected: "add an `EROFS` guard to every mutating handler when the mount is read-only, beside the kernel `RO` option; it is also the in-process test of SC1".
- [Research OQ5] SC4 "reaped at the next mount" follows the locked TTL rule above (replay, then 24 h).
- [Research switch] The switch to the target ref writes a `RootUpdate{owner=target}` with `write_switch_segment` while the log is empty, before `create_wal`; mount start order: lock, scan, `recover_pending_log`, resolve target, temp or WR-02 rescue ref, switch, loader. The WR-02 rescue never runs on a store with no refs.

### Claude's Discretion
- Exact messages, the JSON field names, where the temp logic lives (`mount.rs` vs a new module).

</decisions>

<code_context>
## Existing Code Insights

- `crates/slicefs-cli/src/mount.rs`: `start` (root lock, expiry pass after replay), `check_head`, `check_default`, the two loaders, `attach_refs(RefsInit { owner, head, .. })`.
- `crates/slicefs-cli/src/roots.rs`, `pins.rs`, `expiry.rs`: selectors, `RootLock`, protocol C pin path, `run_pass`.
- `crates/metadata/src/store.rs`: `put_ref`, `del_ref`, `owner`, `commit`, `finish_inner`; segment scan and `RootUpdate`.
- Tests: `crates/slicefs-cli/tests/root_commands_tests.rs`, `pin_expiry_tests.rs`, `write_log_replay_tests.rs`, `mount_lifecycle_tests.rs`.

</code_context>

<specifics>
## Specific Ideas

- Research: `.planning/research/SUMMARY.md` D4, D10, D15; `PITFALLS.md` P8, P16.
- Each plan updates `docs/user/roots.md` (and other docs it makes false) for its own user-visible change, in the same PR.

</specifics>

<deferred>
## Deferred Ideas

- Two mounts of one store at once (#92).
- A read-only mount of a raw commit without a temp branch.
- A `--ttl` flag on `mount --temp`.

</deferred>
