# Phase 35: Root commit and live operations - Context

**Gathered:** 2026-12-01
**Status:** Ready for research and planning

<domain>
## Phase Boundary

A user can commit a ref's current state now, on an unmounted or a mounted store, and run every root and pin command against a live mount (#91). Requirements: ROOT-06, LIVE-01, LIVE-02.

Not in this phase: two mounts of one store at the same time (#92); a socket or RPC transport (#87 replaces the spool later); rehash over refs, crash rounds with refs and the final design docs (Phase 36).

</domain>

<decisions>
## Implementation Decisions

### Carried from Phases 31-34 (not reopened)
- Commit objects (`commit.rs`) have an optional message (`MAX_MESSAGE`); a commit and the registry move together in one `RootUpdate`. Small registry changes are `RefPut` / `RefDel` through `append_registry_segment`, which syncs and never rotates the log.
- Offline commands use `with_offline_store` and commit only when the write log is empty; `recover_pending_log` replays a crash log onto its owner and commits it.
- A writable mount holds the exclusive store lock and `roots/<owner>.lock`; a tag, pin or ro_compat mount is read-only (EROFS) and runs no commit timer.
- The expiry pass runs at the start of each changing command with one `now` and the high-water guard.
- Selector rules, `--json` with a schema version, the PROPS filter and the messages of Phase 33 stay.
- Phase 34 review IN-01 (skipped): the root lock of the mounted ref is taken after the start writes the switch record and a temp or rescue ref. The planner checks whether a `ctl/` request can reach that window and fixes the order if it can.

### Decided autonomously (reversible)
- [root commit target] Q: "Which ref does `root commit` commit when `<ref>` is left out?" → Selected: "online: the mounted ref; offline: the default branch" — ROOT-06.
- [root commit kinds] Q: "Which kinds can be committed?" → Selected: "branch and temp; a tag or a pin is refused with a clear message (a tag is a fixed commit)".
- [Offline commit] Q: "What does an offline `root commit` do?" → Selected: "take the store lock, run `recover_pending_log` (replay a crash log onto its owner and commit), then commit the selected ref; the printed hash holds the replayed writes when the log belonged to that ref; an unmounted ref has no other uncommitted state, so with no log it prints the existing target hash and writes nothing" — SC2.
- [Online commit] Q: "What does `root commit` on a mounted store do?" → Selected: "a `ctl/` request; the mount commits its owner ref with the same commit function as the commit timer and unmount, and replies after the objects and the record are synced; a ref other than the mounted one has no uncommitted state, so the reply is its existing target hash with no write" — SC1, SC3.
- [No change] Q: "Commit with no change?" → Selected: "when the tree root equals the head commit's tree, print the existing head hash and write nothing, also with `-m`" — SC1.
- [Message] Q: "`-m MSG`?" → Selected: "stored in the commit object's message field; longer than `MAX_MESSAGE` is refused before any write; an empty message is the same as none".
- [--snapshot] Q: "`--snapshot [--name N]`?" → Selected: "after the commit returns, make a tag at the returned hash (also when there was no change), with the selector and name rules of `root create`; `--name` without `--snapshot` is refused by the command line; the output shows the commit hash and the tag ID".
- [Durability] Q: "When does `root commit` return?" → Selected: "only after the objects, the `RootUpdate` and the registry record are synced, so `kill -9` right after the return keeps the commit (test: in-process crash after return, then reopen)".
- [Spool layout] Q: "`ctl/` file names and states?" → Selected: "`ctl/` is mode 0700, made at mount start; the client writes `<uuidv7>.req.tmp` and renames it to `<uuidv7>.req`; the server renames it to `<uuidv7>.running`, runs it, writes `<uuidv7>.res.tmp` and renames it to `<uuidv7>.res`, then removes `.running`; the client reads `.res` and removes it; JSON with a schema version field; 200 ms poll on both sides (no inotify)" — LIVE-01, D17.
- [Stale files] Q: "Stale spool files?" → Selected: "mount start removes every file in `ctl/` before the server thread starts" — SC3.
- [Server thread] Q: "Which thread serves requests?" → Selected: "one new `ctl` thread, separate from the GC thread, the flusher and the commit timer; started only on a writable or read-only mount (both: list works on read-only); stopped at unmount before the final commit" — SC3. Research must confirm that a request does not wait for a whole GC (which locks a GC holds, and for how long) and name any wait that remains.
- [Online vs offline] Q: "How does a command choose?" → Selected: "it tries the offline store lock first; on success it runs offline; when the lock is busy and the mount heartbeat or `mount.lock` names a live mount, it sends a `ctl/` request; otherwise it gives the existing store-in-use message; the existence of `mount.lock` alone never decides" — LIVE-02, P10.
- [Which commands go online] Q: "Which commands use the spool?" → Selected: "all of them: `root create|list|set|unset|clone|delete|commit` and `pin add|list|rm`, so list output shows the mount's own registry state" — SC3.
- [Client wait] Q: "How long does the client wait?" → Selected: "no fixed timeout; each poll checks that the store lock is still held; when the mount is gone, the client stops with a message that names the request file; Ctrl-C leaves the request, and the next mount start removes it".
- [Read-only mount] Q: "Registry change on a read-only mount?" → Selected: "refused by the server with a clear message that names the read-only mount; `root list` and `pin list` work" — LIVE-02.
- [no-wal] Q: "`--wal-strategy no-wal` mount?" → Selected: "registry changes still sync their record before the reply (they use `append_registry_segment`, not the write log); `root commit` syncs as on any mount" — SC4.
- [Delete online] Q: "`root delete` of the mounted ref?" → Selected: "refused as a held ref, as offline; `--force` does not override a mount's own ref".
- [Clone of the mounted ref] Q: "Clone source state?" → Selected: "the last committed state of the source; run `root commit` first for the current state; no `--commit` flag on `clone`" — D18.
- [Tests] Q: "How are live operations proved?" → Selected: "in-process tests that start a mount (as in Phase 34) and call the client functions; one test runs a request while a GC holds its locks; the Docker smoke mode `roots-smoke` gains a live `root commit` and `root create` against a real mount".

- [Research F1] Q: "Online `root create` during a GC (`put_ref` refuses a target that no ref names with `GcRunning`)?" → Selected: "build the fresh-target check for a commit made after the GC began, proved by tests that pause a GC; if the planner or the tests cannot prove it safe, fall back to a clear refusal that is documented" — keeps "requests return while a GC runs".
- [Research F2] Q: "Where does the request thread stop?" → Selected: "inside `shutdown()` (FUSE `destroy`), joined before the final commit, the same way as the flusher".
- [Research F6/F8] Q: "How does a client know a live server exists?" → Selected: "the server holds a flock on `ctl/server.lock` for its whole life; the client checks that lock (replaces the heartbeat in [Online vs offline] and [Client wait]); `root list` and `pin list` check the server lock first and never take the store lock".
- [Research F7] Q: "ro_compat mount?" → Selected: "no `ctl/` and no server (the mount writes nothing); a client that finds the store lock busy and no server lock gives a clear message for changes, and `list` reads the segments directly; [Read-only mount] applies to tag and pin mounts".
- [Research F4] Q: "File systems with no flock?" → Selected: "document the current behavior only".
- [Research F5] Q: "Offline `-m` when the leftover log belongs to another ref?" → Selected: "the recovery commit of the other ref gets no message; a note says so; the selected ref is then committed with the message only when it has a change".
- [Research F13] Q: "Online promote of the mounted temp ref?" → Selected: "allowed; `remove_temp` checks the ref kind at unmount, in the same plan as online `root set`".
- [Research F3] "No change writes nothing" holds as an observable rule: offline with nothing to do the command does not open the store for writing; online the reply is the existing hash and no root record is written when the tree did not change (an open file's unflushed data counts as a change — research names the check).
- [Research] `append_registry_segment` does not exist; read it as `put_ref` / `del_ref`.

### Claude's Discretion
- Exact messages, JSON field names, module names (`ctl.rs` client and server), the poll interval constant name.

</decisions>

<code_context>
## Existing Code Insights

- `crates/slicefs-cli/src/online_gc.rs`: the `gc.request` file protocol and the GC thread (pattern for a request thread; `gc.request` stays for GC only).
- `crates/slicefs-cli/src/commit_timer.rs`: the timer commit; `mount.rs` `Started::stop` and `finish_temp` (final commit).
- `crates/slicefs-cli/src/roots.rs`, `pins.rs`, `expiry.rs`, `mount_target.rs`: offline driver `with_offline_store`, selectors, `RootLock`, `recover_pending_log`.
- `crates/metadata/src/commit.rs` (message field), `crates/metadata/src/store.rs` (`commit`, `finish_inner`, `append_registry_segment`, `put_ref`, `del_ref`).
- Tests: `root_commands_tests.rs`, `pin_expiry_tests.rs`, `mount_roots_tests.rs`, `temp_branch_tests.rs`, `write_log_replay_tests.rs`.

</code_context>

<specifics>
## Specific Ideas

- Research: `.planning/research/SUMMARY.md` D17, D18 and "Phase 5", "Phase 6"; `PITFALLS.md` P9, P10.
- Each plan updates `docs/user/roots.md` (and every other doc it makes false) for its own user-visible change, in the same PR, with the exact texts from the code.

</specifics>

<deferred>
## Deferred Ideas

- `root clone --commit` (commit the source first).
- A socket transport (#87).
- Two mounts of one store (#92).

</deferred>
