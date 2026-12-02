# Phase 36: Rehash, crash tests and docs - Context

**Gathered:** 2026-12-01 (assumptions mode, auto: each grey area decided with the recommended option)
**Status:** Ready for planning

<domain>
## Phase Boundary

Rehash and scrub understand commits and refs, the `kill -9` crash rounds prove that no ref and no object is lost when the new commands run, and the docs describe the design and the limits (#86). Requirements: OPS-01, OPS-02, OPS-03.

Not in this phase: a registry as a prolly map (FUT-04), sync between nodes (FUT-05), the control channel (#87), several mounts of one store (#92), a refs line in `stats`, a migration of old stores.

</domain>

<decisions>
## Implementation Decisions

### Carried from Phases 31-35 (not reopened)
- Commit objects: `tree` is strong, `parents` are weak (GC marks a ref's commit object and its tree, never a parent). A parent that is gone reads as "pruned", never as damage (CMT-03, D14).
- GC roots come from one function (`Registry::gc_roots`, `gc_roots_lenient` for scrub, `gc_roots_with_floor` for a partitioned GC). No second collector.
- Rehash is offline only; Phase 31-09 made it rewrite the tree and the commit of the head and of every ref target, and remap the refs and the head. The parents are copied as they are.
- Scrub verifies the objects of every ref already (31-09 tests `a_tag_only_chunk_is_scrubbed`, `a_pruned_parent_gives_no_scrub_finding`). Its path pass and its labels cover only the head tree (`live`).
- Root and pin commands on a mounted store go through the `ctl/` spool (`.req` -> `.running` -> `.res`); the client returns a `Gone` error that names the request file when the mount ends first.
- Registry changes are synced before the call returns, under every `--wal` mode. A commit and the registry move together in one `RootUpdate`.
- Owner constraints: no whole file and no whole map in RAM (rehash and scrub stream); no store backward compatibility and no migration; online GC stays; FastCDC 4/8/32 KiB, BLAKE3 and the 1 TiB cap stay; crash tests mount only in Docker; each code change updates every doc and help text it makes false, in the same PR; coverage floor 95.00 %; docs in plain ASD-STE100 English with no "-ing" verb forms.

### Rehash (OPS-01)
- [Live commit] Q: "Which commits does rehash rewrite?" -> Selected: "the head commit and every ref-target commit (branch, tag, pin, temp)". Evidence: GC marks the commit object of each ref and of the head and never follows a parent (`Registry::collect_roots`, CMT-03), so after the full GC of a rehash no other commit object is left. A commit that is only a parent is not live.
- [Parents first] Q: "How are parents written?" -> Selected: "a parent that is itself a live commit gets its new hash; the rewrite runs in dependency order (each live parent before its child), not in registry order; a parent that is not live keeps its old hash and reads as pruned (D14)". The rewrite condition also fires when a parent was remapped (a child whose tree and tag are already right still needs a new object when its parent moved).
- [Memory] The live set is bounded by the registry (hard cap 16,384 refs; the registry is already whole in RAM, FUT-04). The order is computed with an explicit stack, no recursion.
- [Rerun] Q: "Rehash after a crash at each step?" -> Selected: "the existing `crash_after_each_step_then_rerun` and the second-run rule ('no root changed') must also hold for a parent chain".
- [Refs mount after rehash] Q: "How is 'every ref mounts after the rehash' proved?" -> Selected: "in-process: each ref opens with `mount::load_store` (the head) or the read-only open of its commit through the same path that `mount --root` uses, and reads its files; no FUSE mount on the host".

### Scrub (OPS-01)
- [Per-ref check] Q: "What does 'scrub checks every ref' add?" -> Selected: "the root-node check and the path pass run over the distinct tree of every ref, not only the head tree; a tree that the head or an earlier ref has is not walked again".
- [Labels] Q: "How does the report name a ref?" -> Selected: "additive only: the head tree keeps `root: \"live\"`; another ref's use has `root: \"ref\"` and a new JSON field `ref` (the full ref ID); the text line is `ref <shortest unique ID prefix>` with ` (<name>)` when the ref has a name. Names can repeat (D16), so the ID is the key". No JSON key is removed or renamed; `version` stays (always `null`).
- [Cost] Q: "Path pass with many refs?" -> Selected: "the path pass runs only after damage (as now); it walks each distinct tree; when the report cap of file uses is full, the remaining trees are not walked and `damaged_truncated` is true. The user doc says that a store with many refs and damage takes one walk per distinct tree".
- [Pruned parent] Q: "Scrub and parents?" -> Selected: "unchanged: scrub never reads a parent; the 31-09 test stays and a chain fixture after a rehash is added".

### Crash rounds (OPS-02)
- [Where] Q: "A new crash mode, or the existing rounds?" -> Selected: "the existing `kill` and `stop` modes of `crash.sh` gain a ref actor that runs beside the file load in each round; no new mode, so `crash.yml` and the nightly runs get it with no change of their jobs. The soak does not run the actor".
- [No product hook] Q: "A pause or fault hook in the daemon?" -> Selected: "no product change: the release binary has no test hook (the only one, `SLICEFS_TEST_PANIC_CREATE`, is debug-only). Internal fault points stay covered by the in-process tests that exist: `commit_crash_tests.rs` (`cut_then_crash` over `CommitFault`), `segment_registry_tests.rs::a_crash_window_gives_the_later_checkpoint_and_its_ref_records`, `ctl_spool_tests.rs::registry_changes_under_no_wal_survive_a_crash`, `mount_roots_tests.rs::crash_matrix`, `rehash_tests.rs::crash_after_each_step_then_rerun`".
- [Actor] Q: "How do the commands run?" -> Selected: "a new `crash_load refs` subcommand (Rust, beside `run` and `check`) runs the `slicefs` binary for `root create`, `root clone` (branch and tag), `root delete`, `root commit -m`, `pin add` (`--ref` and a hash that a ref names) and `pin rm`, against the live mount (the commands go through `ctl/` because the mount holds the store lock). Its journal is like the file journal: `S <k> <op> <args>` synced before each command, `D <k> <output>` after a reply with exit 0, `E <k> <status> <text>` on a failure, then the actor stops. The seed comes from the round seed. The actor checks that the daemon is alive before each command and ends with status 3 when it is gone".
- [Bound] The actor keeps at most 16 refs of its own; at the bound it draws only `root delete` or `pin rm`. Its names carry the round and the step (`r<R>-<k>`), so a name says where it came from.
- [Kill during a live request] Q: "How is a kill during a live request made without a hook?" -> Selected: "in the kill mode, half of the rounds (chosen by the round seed) kill on sight: after the kill time the driver polls `ctl/*.running` of the store every 10 ms (limit 20 s) and sends `kill -9` when one is there. The round line gets `live=yes|no`, read from the copy of the crashed store (`crashed/ctl/*.running`). A kill-mode run of 10 or more rounds with no `live=yes` round fails. The tracer plan measures how often a request is caught; when the rate is below one in four on-sight rounds, the driver itself sends one `root commit` at the kill time of an on-sight round (the file load gives it dirty data to store, so it runs longer than a registry change) and kills on sight of its `.running`".
- [Oracle] Q: "What must hold after each crash?" -> Selected: "(1) a ref with a `D` for create, clone or pin add is in `root list`, with the printed ID; (2) a ref with a `D` for delete or pin rm is not; (3) a ref of the one command in flight (an `S` with no `D` or `E`) can be either; (4) a `root commit` with a `D` printed a hash that is the target of the ref or is in its `root log` chain, read from a scratch copy of the crashed store before the remount (the remount and the unmount make newer commits, so a later check could not see a lost commit); a chain that ends at a pruned link passes only when the target is newer than the target recorded at the `S` (a kill right after the return keeps the commit, 35-VERIFICATION); (5) an `E` is correct only with the `Gone` texts of `ctl::send` ('ended before it answered request', 'are gone with no answer'); any other `E` fails the round; (6) every ref in `root list` reads back: `root log <ref>` exits 0; (7) one tag or pin of the actor (chosen by the round seed), when one exists, mounts read-only and its root lists; (8) `slicefs scrub` exits 0 with `Status : clean` (it verifies the objects of every ref); (9) the setup tag `t0` (IN-06) is there with its first target in every round".
- [Offline CLI kill] Q: "Is a `kill -9` of an offline command in scope?" -> Selected: "no: SC2 is about the daemon and commands through the mount. An offline command that the actor starts in the short time after the daemon died runs offline, and the driver kills it when it stops the actor; the oracle allows that ([Oracle] 3). The internal fault points of offline commands are covered in-process ([No product hook])".
- [Results] Q: "Which crash numbers go in the docs?" -> Selected: "the numbers of the runs made during execution (the plan names the run and its round count); the format 8 table of 2026-11-29 is replaced, not kept beside them".

### Docs (OPS-03)
- [Registry doc] Q: "What is in `docs/design/registry.md`?" -> Selected: "commits (layout, strong tree, weak parents, pruned, time and node), refs (UUIDv7 ID, kinds, properties, names, selectors), the registry (in RAM, the checkpoint in each `RootUpdate`, `RefPut`/`RefDel`, sync rule, caps and soft limit), GC roots (one function, the frozen capture, publish-then-verify, `put_ref_fresh`), per-root locks, temp refs and expiry, the `ctl/` spool, rehash and scrub over refs, and the crash tests that cover them. Each fact is checked against the code, and the SUMMARY lists each claim with its source function".
- [Format doc] Q: "What does `store-format.md` add?" -> Selected: "the byte layout of the commit object, of a registry entry and of the checkpoint, the `RootUpdate` payload, and the store files `roots/<id>.lock` and `ctl/`. No format change: format 9 stays".
- [Each code plan its own docs] The rehash, scrub and crash plans each update the doc and help text that they make false. The docs plan comes last and checks the whole set.

### Owner decision needed
- None for this phase as planned. Not done (it would be a public CLI contract change): the removal of the scrub JSON field `damaged[].files[].version` (always `null` since Phase 31) or a rename of `root`. The plan keeps both and only adds the `ref` field. If the owner wants the field gone, it is one small change after this phase.

### Claude's Discretion
- Exact text of the scrub ref line, the round-line field names, the actor's step draw weights, test names, and the layout of `registry.md`.

</decisions>

<deferral_ledger>
## Deferral ledger (each "Phase 36" item of Phases 31-35)

| Item | Source | Disposition |
|------|--------|-------------|
| Rehash parent mapping (parents first) | 31-CONTEXT OQ3, 31-09-SUMMARY | 36-01 |
| Per-ref scrub labels and per-ref findings | 31-08/31-09/31-10 | 36-02 |
| `FileUse.version` removal / "JSON key rename" | 31-REVIEW IN-04, 31-09-SUMMARY | Not done: no definition of the rename exists, and a removal is a public JSON change (see "Owner decision needed"); 36-02 documents the field as always `null` |
| A refs line in `stats` | 31-06 | Dropped: not in the success criteria; `root list` shows the refs |
| A second ref in the crash rounds (IN-06) | 31-REVIEW IN-06, 31-VERIFICATION | 36-03 (setup tag `t0`, checked each round). `powerloss.sh` does not exist in the tree, so nothing to change there |
| Crash rounds with the new mount paths (`--root`, temp) | 34-CONTEXT [Tests] | Real-process rounds mount the default branch; the tag/pin read-only mount is in the oracle (36-04). Owner replay and temp ends stay covered in-process (`mount_roots_tests.rs::crash_matrix`, `crash_on_b_then_mount_a_replays_onto_b`, `temp_branch_tests.rs::a_temp_mount_that_did_not_shut_down_keeps_its_ref`) |
| `kill -9` right after `root commit` returns | 35-VERIFICATION | 36-04 ([Oracle] 4) |
| Stale rehash text in `chunk-store.md`, `metadata-maps.md`, the `rehash.rs` module doc | 31-09-SUMMARY | 36-01 |
| Stale scrub text in `docs/user/scrub.md` ("live root" only) | 31-09/31-10 | 36-02 |
| Format 8 crash results in `write-log.md` and `docs/user/limits.md` | Phase 28 | 36-04 (new runs) |
| `docs/design/registry.md`, `store-format.md`, `write-log.md`, `docs/user/limits.md` | ROADMAP SC3 | 36-05 |

</deferral_ledger>

<canonical_refs>
## Canonical References

- `.planning/ROADMAP.md` Phase 36; `.planning/REQUIREMENTS.md` OPS-01..03 and "Decisions made at definition"
- `.planning/research/SUMMARY.md` D14, "Phase 7"; `.planning/research/PITFALLS.md` Pitfall 13, Pitfall 23
- `.planning/phases/31-registry-commits-and-format-9/31-09-SUMMARY.md` (rehash over refs, scrub tests)
- `.planning/phases/35-root-commit-and-live-operations/35-CONTEXT.md` (spool), `35-VERIFICATION.md` ("Later work")

</canonical_refs>

<code_context>
## Existing Code Insights

- `crates/slicefs-cli/src/rehash.rs`: `collect_old` (head commit, then each ref target, in registry order), `rewrite_and_switch` (one new commit per old commit with `parents: c.parents.clone()`), `Step` hooks for crash tests.
- `crates/slicefs-cli/src/scrub.rs`: `gc_roots_lenient` for the objects; `roots: Vec<(RootLabel, ObjectKey)>` holds only `LIVE`; `path_pass` per root; `FileUse { root, version, path, xattr, incomplete }`.
- `crates/metadata/src/registry.rs`: `Registry::iter`, `short_prefix_lens`, `remap_targets`, `gc_roots*`.
- `crates/slicefs-cli/src/ctl.rs`: `serve_once` (the `.running` file lives while the handler runs), `send` (the `Gone` texts).
- `scripts/docker-linux-test/crash.sh`: `setup`, `load_round`, `kill_round`, `check_round`, `stop_round`, `save_env`/`load_env`, `finish_round`; `crash-host.sh`: `CODE_PATHS`, the `-e` list of `DOPT`.
- `crates/slicefs-cli/examples/crash_load/`: `main.rs` (subcommands `plan`, `init`, `run`, `check`, `manifest`), `journal.rs`, `check.rs` (unit tests run by `cargo test --workspace`: `test = true`). Examples are outside the coverage floor (`coverage.sh` IGNORE).

</code_context>

<specifics>
## Specific Ideas

- Rehash fixture: `seeded_with_tag` already makes a chain (the tag is on the seed commit, and main's commit has the seed commit as its parent). After 36-01, main's new commit names the tag's new commit.
- Crash round line: `refs=<D count>/<S count>` and `live=yes|no` beside the fields that exist.

</specifics>

<deferred>
## Deferred Ideas

- A refs line in `stats`.
- Removal of the scrub JSON field `version` (owner call).
- Real-process crash rounds that mount a non-default branch or a temp branch.

</deferred>

---

*Phase: 36-rehash-crash-tests-and-docs*
*Context gathered: 2026-12-01*
