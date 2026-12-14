---
phase: 41-mount-slicefs-on-the-new-store
plan: 36
subsystem: docs
tags: [docs, refs, af:plain, INT-05]
requires: [41-35, 41-21, 41-23]
provides:
  - "docs/user/roots.md: the commands for the engine model"
  - "docs/user/refs-overview.md: refs, leases, holds, journals, cleanup"
  - "docs/design/refs.md: how refs are stored on local disk and on S3"
  - "scripts/docs-check.py: pages, facts, same-facts, inbound, summary, stale and selftest checks"
key-files:
  created:
    - docs/user/refs-overview.md
    - docs/design/refs.md
    - scripts/docs-check.py
  modified:
    - docs/user/roots.md
    - docs/design/registry.md
    - docs/user/limits.md
    - README.md
status: complete
actuals:
  tokens: 16153   # chars/4 over the added lines of the pages and the script
  tasks: 3
  commits: 4      # measured: git rev-list --count plan_head_before..plan_head_after (this SUMMARY commit follows)
plan_head_before: d4422177f0bde4eb5ccd7dc09338b454c8445d56
plan_head_after: 69cfd49145fc99fe90e8036f5a412bcc9082ba21
---

# Phase 41 Plan 36: Docs for the ref model

The pages of refs now describe the engine model of the merged code: names are engine names, a branch has a writer lease, a delete leaves a tombstone, and the lease liveness text follows plans 41-35, 41-21, 41-23, 41-24 and 41-25. Branch `feature/41-36`, worktree `slicefs-41-36`. The PR is opened and is not merged here (the order of the launcher). No Rust file changed.

## What was built

1. **Task 1 (tracer).** `scripts/docs-check.py` (modes `selftest`, `pages`, `facts`, `same-facts`, `inbound`, `summary`, `stale`), written with its self-test first. `docs/user/refs-overview.md` (new). The README bullet "Commits and refs", one crate comment and one sentence of the architecture paragraph.
2. **Task 2.** `docs/design/refs.md` (new), `docs/design/registry.md` as a pointer stub of 7 lines, links to the design page from the README and the overview page.
3. **Task 3.** `docs/user/roots.md` rewritten (1,516 lines to 320). One edit of `docs/user/limits.md` (the named section "How long a request waits" is gone). This SUMMARY.

## Execution base

`d442217` (origin/develop). The SUMMARY files of plans 41-19 to 41-27, 41-34 and 41-35 were all there. I read 41-21, 41-23, 41-24, 41-25 and 41-35 in full, and I read the code at the base for every statement. The planning facts of the plan text were not copied: the line numbers, the lease record and the takeover rules come from the code at the base (the lease record has version 2: `slfslse2`, `slfsbrn2`, and it has the proof `alive`).

## The af:plain pass (what happened)

The skill `af:plain` loaded each time (it loads `writing-plainly`). Each call returned the rule text (ASD-STE100: no `-ing` forms, no perfect tenses, at most three nouns in a row, keep every fact) and **no rewrite**. As the owner order says, I applied the same rules by hand to each page and say so here. I wrote each page in a draft form first (outside the worktree), called the skill, applied the hand pass to the final text, and ran `same-facts` between the draft and the final text. What I changed by hand: `-ing` words and perfect tenses outside quoted messages and code, the table header word `Meaning`, a few long sentences, and the clause "has ended" of the tombstone rule.

What I passed to the skill (exact text of the final page, prose only: headings and the text of tables and fenced blocks stay as they are, as the plan says): `refs-overview.md` in 2 calls (all prose); `refs.md` in 2 calls (all prose); the stub in 1 call; the README in 2 calls (the three texts, and the last link sentence is inside the bullet); `roots.md` in 4 calls (all prose; the text of the call is the prose with the tables and code blocks taken out); the `limits.md` edit in 1 call (the edit removes the words `How long a request waits` and keeps the link). After each call I did a sentence-level pass by hand on that text: sentences of more than about 25 words are split, `-ing` forms and perfect tenses outside quoted messages are gone, and the table header word `Meaning` is `What it is` or `What it means`.

Two limits of the check, so that the owner can judge it: `same-facts` compares spans, numbers, link targets and code lines, not the grammar; and the texts inside the tables got no separate rewrite (a table cell that holds a message or a name stays as the code has it).

## Old-to-new map of `docs/user/roots.md`

| Old section | Result | Reason |
|---|---|---|
| the banner "Changed in phase 41" | delete | a page of the product has no change log |
| the first text and "What a ref is" | rewrite | the registry, the default branch and `main` are gone; the table of kinds is new |
| "Mount a ref" and "A tag or a pin mount" | rewrite (short) | verified again against `mount_target.rs` and `cli.rs` |
| "A read-only mount of a branch: `--read-only`" | keep, shortened | verified against `follow.rs` and `cli.rs` |
| "Temporary branches" and "At the unmount" | rewrite | verified; the text on the dead lease is new (plan 41-35) |
| "Keep a temporary branch" (both copies) | rewrite, one copy | one section `root keep` |
| "`root list`" | rewrite | `PARENT` is the parent ref, not a commit; `FLAGS` has `mounted` and `damaged`; no `default`; the lock file text is gone |
| "`root create`", "root create during a GC" | rewrite, delete the GC part | the GC refusal messages of the old registry are not in the code |
| "The `<ref>` argument", "What a refused command writes" | rewrite, shortened | the selector text is as before; the old cases of the checkpoint are gone |
| "`root set`", "`root unset`" | delete, one refusal paragraph | the commands are refused |
| "`root clone`" | rewrite | no property is copied; a clone of a mounted branch takes its last commit |
| "`root delete`", "root delete on a mounted store", "The owner branch and the default branch" | rewrite, delete the owner and default parts | the tombstone rule is new |
| "`root log`", "The end of a chain: `(pruned)`", "JSON output", "Scope" | rewrite | the end line is `older commits were removed by the collector` |
| "`root commit`" (all parts) | rewrite, shortened | the request files and the old registry steps are gone; the mount runs the command through `ctl` |
| "A store with no default branch" | delete | there is no default branch |
| "Pins", "`pin add`", "`--ttl`", "How the target is checked", "Errors", "`pin list`", "`pin rm`" | rewrite | verified against `pins.rs` |
| "On a mounted store" (the request files, the lists, files that a mount left, a store that this release can only read, how long a request waits) | delete, one short section | only `root commit` goes through the mount now |
| "Expiry" (all parts: the owner, the default branch, the lock files of refs) | rewrite | one section; the pass skips only a branch that a writer holds |
| "Space and GC" | rewrite | verified against `gc.rs` and `collector.rs` |
| "After a crash" | rewrite | the journal replay and the temp branch rules |
| "Exit status" | keep | verified against `main.rs` |
| (new) "A root on top of a branch" | new | the question of the owner |
| (new) "Names", "Properties" | new | the name rules and the write-once note |

## Mutation checks of the script (not committed)

| Mutation | Result |
|---|---|
| `24 hours` changed to `25 hours` in the final text of the overview page | `same-facts` fails: `number changed or lost: 24 (draft 2, final 1)` |
| the cited line of the row for `renew: Duration::from_secs(30)` changed to 400 | `facts` fails: `row 14 ... does not hold the token` |
| a home path added to a copy of the page | `pages` fails: `a home path` |
| a span removed (selftest) | `same-facts` fails |
| a page with no row (selftest) | `summary` fails |

## Samples

All samples of command output in the pages come from the binary that I built at the base (`cargo build -p slicefs-cli`, debug), on a scratch store outside the worktree, with `--branch host-a` and the commands that need no mount (`seed`, `root`, `pin`, `gc`). The pages show `<store>` for the path. No sample comes from a mount (a mount runs only in Docker). The IDs in the samples are real IDs of that scratch store.

## Deviations from Plan

**1. [Rule 3] The check script accepts `~/` in a fenced block.** The README quick start has `slicefs seed ./my-store ~/Documents`. A rule that refuses `~/` everywhere would make me change a command of the README that is no leak. `~/` in a fenced block is allowed; `/Users/`, `/home/<name>` and `~/` in prose are refused.

**2. [Rule 3] Flags of other programs.** `--reflink` (cp), `--release` and `--workspace` (cargo), `--help` and `--version` (clap) are in the allow-list, each with its program named.

**3. [Rule 3] Stale terms.** The list has `registry`, `RefPut`, `RefDel`, `checkpoint`, `default branch` (allowed on a line or the next line that says there is none), `root set` and `root unset` (allowed with "refus" or "not supported" on the line or the next line), `collection is off`, `plan 41-`, `phase 41`, `mount.lock` and `roots/<id>.lock` (the base has no such file: plan 41-23 removed it). `RootUpdate`, `store format 9`, `GC mark`, `segments` and `--full` are in a second list ("later") that the `stale` mode reports and `pages` does not refuse, because the README (line 173), the limits pages and the other design pages still have them (see "Left stale").

**4. [Rule 3] The fact generator** (kept outside the worktree) takes the first line of the cited file that holds the token; `facts` then looks 2 lines around it, as the plan says. A token with a `|` is not allowed (it breaks a table cell); I use a part of the line.

**5. The takeover table of `refs-overview.md`** has seven rows, one for each case that the code tells apart, each with the function and the tests that prove it.

**6. The PR is not merged and CI is not watched.** The order of the launcher overrides rule 8 of the plan.

**7. Branch and commit rules.** The branch is `feature/41-36` (the order), not `feature/41-36-ref-docs`. The `agent-*` branch-name check of the commit protocol was skipped (as in plans 41-21 to 41-35): only the protected-branch and detached-HEAD checks ran. The commit trailer is `Claude Opus 5.5` (owner rule), not the trailer of the harness reminder.

**8. [Review fix] Facts that a first draft had wrong.** A review of the first draft found: the lock `ctl/mounted.lock` is taken by a tag mount and a pin mount too (`mount.rs`: `Access::ReadWrite` with no follow setup), so the page now says "a mount takes the lock, except a `--read-only` mount"; a pin has an optional end time (README and overview said it always has one); two samples were not real output (the `root list` sample lacked the row `v1`, and the `gc:` line came from the old page); the sentence that all records end with a hash is wrong for a tombstone.

## Left stale, not in this plan

`grep -ciE` of the stale words, by file (the owner is Phase 43 for the design pages named in the plan):

| File | Lines with a stale word | Owner |
|---|---|---|
| `docs/design/store-format.md` | 54 | Phase 43 |
| `docs/design/write-log.md` | 42 | Phase 43 |
| `docs/design/chunk-store.md` | 14 | Phase 43 |
| `docs/design/limits.md` | 14 | a later plan |
| `docs/design/metadata-maps.md` | 7 | a later plan |
| `docs/user/limits.md` | 9 | a later plan (it describes `roots/<id>.lock`, the default branch and a registry in RAM) |
| `docs/user/scrub.md` | 2 | a later plan (`gc --full`, `GC mark`) |
| `docs/research/gc-memory.md`, `ref-scale.md`, `prolly-trees.md`, `nvme2.md` | 18, 7, 4, 2 | research notes of the old model; no change planned |
| `README.md` | 2 lines: line 61 (`segments`, `GC mark` in the crate comment) and line 173 (`RootUpdate`, `store format 9`, segment files) | a later plan |

`docs/design/storage-backends.md` has no stale ref word in my grep. The five pages that linked `registry.md` (README, `write-log.md`, `store-format.md`, `docs/design/limits.md`, `docs/user/limits.md`) keep a working link to the stub; the README link was replaced by the links to the new pages.

## Open gaps for the owner

1. **A root on top of a branch.** There is no single command that makes a branch at an old commit of a branch. `root clone` and `root commit --snapshot` take only the last commit. The way that starts at an old commit is `mount --commit HASH --temp` followed by `root keep`, and it works only for a temp branch that a mount left behind: a clean unmount deletes the temp branch, and `root keep` refuses a temp branch that a live writer holds. To keep the writes of a temp mount while it runs, use `root commit <temp> --snapshot` (a tag) or `root clone <temp>` (a branch). If the owner wants `root keep` to work while the mount runs, or `root clone` to take a commit hash, that is a code change. The page says all of this in the table "A root on top of a branch".
2. **Dead leases of other kinds.** A killed mount on this machine (same boot) is proven dead at once; after a restart it needs a machine id and one watch of `renew + poll` (32 s). A killed mount of another machine, of a copied folder, or with no boot id or store id stays a "writer" for `root list` and blocks `root keep` and `root delete` until the collector ends it after `expire` (15 min). The test `a_crashed_temp_mount_is_removed_by_the_expiry_sweep` has no `#[ignore]` now (only its child has).
3. **A deleted name is freed only by a long collector process.** The grace of a tombstone counts on the clock of one collector process, and a new process starts again (`Another process counted: this one starts again`, `collect.rs`). `slicefs gc` with the default `--name-grace` (24 h) frees no name unless the process lives that long (I ran it: `names freed 0`, and `--name-grace 0` gave `names freed 2`). The mount thread uses `CollectOptions::default()` (24 h) and has no option for the grace. So a name of a deleted ref is in practice free only after a mount with `--gc-interval` ran for 24 h, or after `slicefs gc --name-grace SECS`. The page says so. Whether this is the wanted behavior is an owner decision.
4. **Stale doc comments in the code (not fixed, as the order says).** They show in `slicefs --help`: `RootCmd::Delete` in `crates/slicefs-cli/src/cli.rs` says "The command frees no object: object collection is off for now" (plan 41-21 made `slicefs gc` free space); the help of `root` and `pin` says that `root list` and `pin list` ask the mount and that the mount runs the commands that change refs (only `root commit` goes through the mount; the list commands read the names); `Store::delete_tag` and `Store::delete_branch` in `crates/storage-engine/src/store.rs` say "Its name is never free again" (the collector removes a tombstone); the help of `root keep` says that the new branch can have "the ID of the temporary branch", but `RefMap::clone_ref` gives it a new ID (the page says a new ID). No code bug that changes behavior was found.
5. **No option for the lease times.** The pages state the defaults of the engine `Tuning` (renew 30 s, expire 15 min, poll 2 s). I found no option in `cli.rs` to change them (a test can).
6. **The skill `af:plain` returns rule text, not a rewrite** (see "The af:plain pass").

## Fact check

| id | page | claim | source | token |
|---|---|---|---|---|
| 1 | docs/user/refs-overview.md | SliceFS names are engine names; a branch is an engine branch and a tag is an engine tag | crates/metadata/src/names.rs:3 | `A SliceFS branch is an engine branch` |
| 2 | docs/user/refs-overview.md | the space `branch/` has the directory name branch | crates/storage/src/shared.rs:132 | `Space::Branch => "branch"` |
| 3 | docs/user/refs-overview.md | the space `name/` has the directory name name | crates/storage/src/shared.rs:129 | `Space::Name => "name"` |
| 4 | docs/user/refs-overview.md | the space `lease/` has the directory name lease | crates/storage/src/shared.rs:130 | `Space::Lease => "lease"` |
| 5 | docs/user/refs-overview.md | a branch record holds the lease of the writer | crates/storage-engine/src/record.rs:69 | `pub lease: Option<Lease>,` |
| 6 | docs/user/refs-overview.md | a branch record holds the head commit | crates/storage-engine/src/record.rs:70 | `pub head: Option<Commit>,` |
| 7 | docs/user/refs-overview.md | a tag is made once (create-once) | crates/storage-engine/src/store.rs:378 | `pub(crate) fn create_tag` |
| 8 | docs/user/refs-overview.md | a pin is a tag with the name pin/uuid and an end time | crates/metadata/src/names.rs:1063 | `let engine_name = format!("pin/{}", props.id);` |
| 9 | docs/user/refs-overview.md | a temp branch is a branch with the name tmp/uuid and an end time | crates/metadata/src/names.rs:986 | `let engine_name = format!("tmp/{}", props.id);` |
| 10 | docs/user/refs-overview.md | the prefix `sys/` is for the store itself | crates/metadata/src/names.rs:6 | `is for the store itself` |
| 11 | docs/user/refs-overview.md | a user cannot make a name with pin/, tmp/ or sys/ at the start | crates/metadata/src/names.rs:163 | `pub const RESERVED_PREFIXES: [&str; 3]` |
| 12 | docs/user/refs-overview.md | a mount writes the branch of the host name; there is no default branch; `--branch` names another | crates/slicefs-cli/src/cli.rs:48 | `Default: the host name (made a valid branch name)` |
| 13 | docs/user/refs-overview.md | the global option `--branch` | crates/slicefs-cli/src/cli.rs:51 | `pub branch: Option<String>,` |
| 14 | docs/user/refs-overview.md | renew default is 30 seconds | crates/storage-engine/src/store.rs:98 | `renew: Duration::from_secs(30)` |
| 15 | docs/user/refs-overview.md | expire default is 15 minutes | crates/storage-engine/src/store.rs:97 | `expire: Duration::from_secs(15 * 60)` |
| 16 | docs/user/refs-overview.md | poll default is 2 seconds | crates/storage-engine/src/store.rs:99 | `poll: Duration::from_secs(2)` |
| 17 | docs/user/refs-overview.md | a lease that does not change for expire is of a dead process | crates/storage-engine/src/store.rs:61 | `A lease that does not change for this time is of a dead process` |
| 18 | docs/user/refs-overview.md | poll is the time between two looks of somebody who waits | crates/storage-engine/src/store.rs:70 | `The time between two looks of somebody who waits` |
| 19 | docs/user/refs-overview.md | the mount renews the lease every Tuning::renew | crates/slicefs-cli/src/lease.rs:4 | `renews the lease every `Tuning::renew`` |
| 20 | docs/user/refs-overview.md | the mount uses the default times of the engine | crates/slicefs-cli/src/lease.rs:15 | `a mount takes the` |
| 21 | docs/user/refs-overview.md | text of the busy event | crates/slicefs-cli/src/lease.rs:192 | `is held by a live writer; use --branch to mount another branch, or stop that mount` |
| 22 | docs/user/refs-overview.md | text of the wait event | crates/slicefs-cli/src/lease.rs:198 | `waiting up to {} for it to renew (waited {}); if that process is dead, use --force-takeover` |
| 23 | docs/user/refs-overview.md | text of the lost-lease event | crates/slicefs-cli/src/lease.rs:222 | `lost: another writer took it; new writes fail with EIO; unmount this mount` |
| 24 | docs/user/refs-overview.md | after a lost lease reads of committed data go on and writes fail with EIO | crates/slicefs-cli/src/lease.rs:7 | `reads of committed data go on` |
| 25 | docs/user/refs-overview.md | test of the lost lease | crates/slicefs-cli/tests/lease_tests.rs:214 | `fn a_lost_lease_makes_writes_eio_and_keeps_reads` |
| 26 | docs/user/refs-overview.md | `--force-takeover` takes the branch at once, with no wait | crates/slicefs-cli/src/cli.rs:232 | `Take the branch at once, with no wait` |
| 27 | docs/user/refs-overview.md | the old writer loses the data that no commit has; its next commit fails | crates/slicefs-cli/src/cli.rs:235 | `that no commit has; its next commit fails` |
| 28 | docs/user/refs-overview.md | text printed by `--force-takeover` | crates/slicefs-cli/src/lease.rs:208 | `--force-takeover: taking branch {branch} from writer {holder}; that writer loses the data that no commit has` |
| 29 | docs/user/refs-overview.md | the proof is made of keyed BLAKE3 digests | crates/storage-engine/src/liveness.rs:12 | `The digests are keyed BLAKE3 digests` |
| 30 | docs/user/refs-overview.md | the digests are salted with the store id and the branch name | crates/storage-engine/src/liveness.rs:13 | `salted with the id of the store and the name of the` |
| 31 | docs/user/refs-overview.md | nothing raw (machine id, boot id, device, inode) leaves the process | crates/storage-engine/src/liveness.rs:14 | `Nothing raw (machine id, boot id, device, inode) leaves the process` |
| 32 | docs/user/refs-overview.md | test that the store has no raw host ids | crates/slicefs-cli/tests/lease_tests.rs:691 | `fn the_store_has_no_raw_host_ids` |
| 33 | docs/user/refs-overview.md | row 1 of the takeover table: same kernel and same lock file is dead at once (judge) | crates/storage-engine/src/liveness.rs:235 | `Verdict::SameKernel` |
| 34 | docs/user/refs-overview.md | the lease keeps the proof in kernel_file, kernel and machine | crates/storage-engine/src/liveness.rs:234 | `if old.kernel_file == new.kernel_file` |
| 35 | docs/user/refs-overview.md | test: a dead writer of the same kernel and lock is taken at once | crates/storage-engine/tests/takeover.rs:131 | `fn a_dead_writer_of_the_same_kernel_and_lock_is_taken_at_once` |
| 36 | docs/user/refs-overview.md | test: a remount after a kill needs no machine id | crates/slicefs-cli/tests/lease_tests.rs:564 | `fn a_remount_after_a_kill_needs_no_machine_id` |
| 37 | docs/user/refs-overview.md | test: same-host remount after a kill is fast | crates/slicefs-cli/tests/lease_tests.rs:473 | `fn a_same_host_remount_after_a_kill_is_fast` |
| 38 | docs/user/refs-overview.md | a live writer of the same journal home gives BranchBusy at once; the journal lock is DirHome::lock | crates/storage-engine/src/branch_log.rs:96 | `Err(TryLockError::WouldBlock) => Err(Error::BranchBusy)` |
| 39 | docs/user/refs-overview.md | DirHome::lock takes the flock of the lock file of the journal | crates/storage-engine/src/branch_log.rs:47 | `fn lock(&self, key: &str) -> Result<Locked>` |
| 40 | docs/user/refs-overview.md | test: a live writer is busy at once on the same host | crates/storage-engine/tests/takeover.rs:426 | `fn a_live_writer_is_busy_at_once_on_the_same_host` |
| 41 | docs/user/refs-overview.md | test: a busy branch gives the busy message at once | crates/slicefs-cli/tests/lease_tests.rs:287 | `fn a_busy_branch_gives_the_busy_message_at_once` |
| 42 | docs/user/refs-overview.md | the restart case: the same machine and another kernel is Restarted | crates/storage-engine/src/liveness.rs:238 | `Verdict::Restarted` |
| 43 | docs/user/refs-overview.md | proven_dead watches the record for renew plus poll | crates/storage-engine/src/writer.rs:1637 | `let most = store.t.renew + store.t.poll;` |
| 44 | docs/user/refs-overview.md | a record that does not change in the watch is dead | crates/storage-engine/src/writer.rs:1645 | `Some((_, v)) if v == *i.version =>` |
| 45 | docs/user/refs-overview.md | a record that changes in the watch is Live (busy, never a takeover) | crates/storage-engine/src/writer.rs:1649 | `_ => out[n] = Proven::Live,` |
| 46 | docs/user/refs-overview.md | the open returns BranchBusy for a Live lease | crates/storage-engine/src/writer.rs:555 | `Proven::Live => return Err(Error::BranchBusy),` |
| 47 | docs/user/refs-overview.md | test: a restart waits one renew then takes over | crates/storage-engine/tests/takeover.rs:214 | `fn a_restart_waits_one_renew_then_takes_over` |
| 48 | docs/user/refs-overview.md | test: a restart with a configured machine id is taken after one renew | crates/slicefs-cli/tests/lease_tests.rs:580 | `fn a_restart_with_a_configured_machine_id_is_taken_after_one_renew` |
| 49 | docs/user/refs-overview.md | test: a live clone with the same machine id is not evicted | crates/storage-engine/tests/takeover.rs:232 | `fn a_live_clone_with_the_same_machine_id_is_not_evicted` |
| 50 | docs/user/refs-overview.md | a copy of the journal folder has another lock file and gets no row 1 | crates/storage-engine/tests/takeover.rs:647 | `it never counts as the same kernel and file` |
| 51 | docs/user/refs-overview.md | test: a copied journal folder waits for expire | crates/storage-engine/tests/takeover.rs:649 | `fn a_copied_journal_folder_waits_for_expire` |
| 52 | docs/user/refs-overview.md | test: a copied store does not take over at once | crates/slicefs-cli/tests/lease_tests.rs:616 | `fn a_copied_store_does_not_take_over_at_once` |
| 53 | docs/user/refs-overview.md | test: a copied journal of a live writer is busy | crates/storage-engine/tests/takeover.rs:180 | `fn a_copied_journal_of_a_live_writer_is_busy` |
| 54 | docs/user/refs-overview.md | with no proof the open waits for expire in take_branch; no wait if the record changes | crates/storage-engine/src/writer.rs:556 | `No proof: a writer that does not renew for `expire` is dead.` |
| 55 | docs/user/refs-overview.md | test: another machine waits for expire | crates/storage-engine/tests/takeover.rs:170 | `fn another_machine_waits_for_expire` |
| 56 | docs/user/refs-overview.md | test: a missing boot id waits for expire | crates/storage-engine/tests/takeover.rs:157 | `fn a_missing_boot_id_waits_for_expire` |
| 57 | docs/user/refs-overview.md | test: a machine id on one side only waits for expire | crates/storage-engine/tests/takeover.rs:275 | `fn a_machine_id_on_one_side_only_waits_for_expire` |
| 58 | docs/user/refs-overview.md | test: no store id waits for expire | crates/storage-engine/tests/takeover.rs:290 | `fn no_store_id_waits_for_expire` |
| 59 | docs/user/refs-overview.md | test: a stopped writer stays busy, also after expire | crates/slicefs-cli/tests/lease_tests.rs:646 | `fn a_stopped_writer_stays_busy` |
| 60 | docs/user/refs-overview.md | the machine id sources on Linux | crates/storage-engine/src/liveness.rs:58 | `Path::new("/etc/machine-id"), Path::new("/var/lib/dbus/machine-id")` |
| 61 | docs/user/refs-overview.md | the machine id on macOS is the platform UUID | crates/storage-engine/src/liveness.rs:359 | `The IOPlatformUUID, as `gethostuuid` gives it.` |
| 62 | docs/user/refs-overview.md | the global option `--machine-id-file` | crates/slicefs-cli/src/cli.rs:69 | `pub machine_id_file: Option<std::path::PathBuf>,` |
| 63 | docs/user/refs-overview.md | the variable `SLICEFS_MACHINE_ID_FILE` gives the same when the option is not there | crates/slicefs-cli/src/cli.rs:67 | `gives the same when this option is not there` |
| 64 | docs/user/refs-overview.md | the option wins over the variable | crates/slicefs-cli/src/host.rs:68 | `option.map(Path::to_path_buf).or_else` |
| 65 | docs/user/refs-overview.md | the system id wins over the file | crates/slicefs-cli/src/lease.rs:158 | `Ok(if system.has_machine() { system }` |
| 66 | docs/user/refs-overview.md | the file holds 32 hex digits | crates/slicefs-cli/src/lease.rs:157 | `does not hold 32 hex digits` |
| 67 | docs/user/refs-overview.md | the file must be outside the store and the journal folder | crates/slicefs-cli/src/lease.rs:152 | `is inside the store or its journal folder` |
| 68 | docs/user/refs-overview.md | without a machine id on both sides the case is Unknown (wait for expire) | crates/storage-engine/src/liveness.rs:238 | `(Some(a), Some(b)) if a == b && old.kernel != new.kernel` |
| 69 | docs/user/refs-overview.md | the journal lock is a flock; flock over NFS or SMB is not reliable (help of `--local-dir`) | crates/slicefs-cli/src/cli.rs:56 | `flock, and a flock over NFS or SMB is not reliable.` |
| 70 | docs/user/refs-overview.md | the global option `--local-dir` | crates/slicefs-cli/src/cli.rs:59 | `pub local_dir: Option<std::path::PathBuf>,` |
| 71 | docs/user/refs-overview.md | root keep uses end_dead (the same rule as the open) | crates/slicefs-cli/src/roots.rs:328 | `if !refs.end_dead(&[&temp])?[0] {` |
| 72 | docs/user/refs-overview.md | root delete uses end_dead | crates/slicefs-cli/src/roots.rs:374 | `if !refs.end_dead(&[&info])?[0] {` |
| 73 | docs/user/refs-overview.md | the expiry pass uses end_dead | crates/slicefs-cli/src/expiry.rs:90 | `let free = match refs.end_dead(&ended)` |
| 74 | docs/user/refs-overview.md | end_dead takes the journal lock for each branch and ends the dead leases | crates/storage-engine/src/branch_log.rs:320 | `pub fn end_dead_leases` |
| 75 | docs/user/refs-overview.md | the open ends a lease only when proven_dead says Dead | crates/storage-engine/src/writer.rs:1670 | `if !matches!(p, Proven::Dead(_)) {` |
| 76 | docs/user/refs-overview.md | any other lease counts as live; with no journal home a lease counts as live | crates/metadata/src/names.rs:913 | `a lease counts as live: true only when there is none` |
| 77 | docs/user/refs-overview.md | test: root keep takes a killed temp mount | crates/slicefs-cli/tests/temp_branch_tests.rs:585 | `fn root_keep_takes_a_killed_temp_mount` |
| 78 | docs/user/refs-overview.md | test: root delete takes a killed temp mount | crates/slicefs-cli/tests/temp_branch_tests.rs:605 | `fn root_delete_takes_a_killed_temp_mount` |
| 79 | docs/user/refs-overview.md | test: a crashed temp mount is removed by the expiry sweep | crates/slicefs-cli/tests/temp_branch_tests.rs:531 | `fn a_crashed_temp_mount_is_removed_by_the_expiry_sweep` |
| 80 | docs/user/refs-overview.md | root list reads the record; a dead lease shows as a writer | crates/metadata/src/names.rs:900 | `dead writer shows until an open or the collector ends its lease` |
| 81 | docs/user/refs-overview.md | text of the refusal for a lease with no proof | crates/metadata/src/names.rs:711 | `is held by a writer (a mount): unmount it first` |
| 82 | docs/user/refs-overview.md | the collector ends a lease after it did not change for expire | crates/storage-engine/src/store.rs:350 | `or the collector ends it` |
| 83 | docs/user/refs-overview.md | test: a dead writer lease is expired by the collector | crates/slicefs-cli/tests/collector_tests.rs:494 | `fn a_dead_writer_lease_is_expired` |
| 84 | docs/user/refs-overview.md | a reader hold keeps the commit while the reader lives, also when the tag is deleted | crates/storage-engine/src/reader.rs:47 | `the collector keeps the` |
| 85 | docs/user/refs-overview.md | the hold is a lease record in the space Lease | crates/storage-engine/src/reader.rs:106 | `let mut version = swap_sure(values, Space::Lease, &key, None, &lease.to_bytes())?;` |
| 86 | docs/user/refs-overview.md | RefMap holds a commit for each command that reads it | crates/metadata/src/names.rs:953 | `fn hold(&self, info: &RefInfo) -> Result<Reader, RefError>` |
| 87 | docs/user/refs-overview.md | a tag mount renews its hold in a thread | crates/slicefs-cli/src/lease.rs:262 | `pub fn start_hold` |
| 88 | docs/user/refs-overview.md | text of a lost hold | crates/slicefs-cli/src/lease.rs:231 | `the hold on {name} is lost: reads of data that the collector freed fail with an error; unmount this mount` |
| 89 | docs/user/refs-overview.md | a lost hold reads as an I/O error and never as wrong data | crates/chunk-store/tests/front_parity.rs:636 | `fn a_lost_hold_reads_as_io_not_corrupt` |
| 90 | docs/user/refs-overview.md | test: a reader mount renews its hold | crates/slicefs-cli/tests/mount_roots_tests.rs:290 | `fn a_reader_mount_renews_its_hold` |
| 91 | docs/user/refs-overview.md | the journal folder is the folder of `--local-dir`; default local in the store folder | crates/slicefs-cli/src/cli.rs:54 | `Default: `local` in the store directory` |
| 92 | docs/user/refs-overview.md | the journal is a directory named key.journal | crates/storage-engine/src/branch_log.rs:82 | `format!("{}.journal", key_of(branch)?)` |
| 93 | docs/user/refs-overview.md | the lock file is named key.lock | crates/storage-engine/src/branch_log.rs:89 | `File::create(self.dir.join(format!("{key}.lock")))` |
| 94 | docs/user/refs-overview.md | the default `--wal-strategy` is per-op: each request is written to the log at once | crates/slicefs-cli/src/cli.rs:123 | `per-op (default): each completed request is written to the log file` |
| 95 | docs/user/refs-overview.md | fsync or a commit makes a request survive a power loss | crates/slicefs-cli/src/cli.rs:124 | `fsync, fsyncdir or a` |
| 96 | docs/user/refs-overview.md | the global option `--wal-strategy` of mount | crates/slicefs-cli/src/cli.rs:136 | `wal_strategy: Option<String>,` |
| 97 | docs/user/refs-overview.md | a commit records the journal and the position that it covers | crates/storage-engine/src/record.rs:33 | `pub cover: Option<(u128, u64)>,` |
| 98 | docs/user/refs-overview.md | the next mount replays the requests that no commit covers | crates/slicefs-cli/src/mount.rs:293 | `fn recover_pending(` |
| 99 | docs/user/refs-overview.md | a journal that another machine superseded is set aside | crates/storage-engine/src/branch_log.rs:13 | `the journal is set aside, and [`BranchLog::set_aside`] says where.` |
| 100 | docs/user/refs-overview.md | when the disk is lost the branch is at its last commit | crates/storage-engine/src/branch_log.rs:4 | `the branch is at its last commit (D2)` |
| 101 | docs/user/refs-overview.md | a live tag keeps its commit | crates/storage-engine/src/collect.rs:781 | `Some((Tag::Live(c), _)) => Some(c),` |
| 102 | docs/user/refs-overview.md | a pin is a tag, so a pin keeps its commit | crates/metadata/src/names.rs:778 | `(false, n) if n.starts_with("pin/") => Some(RefKind::Pin),` |
| 103 | docs/user/refs-overview.md | a branch keeps its head commit | crates/storage-engine/src/collect.rs:785 | `Some((Some(b), _)) => b.head,` |
| 104 | docs/user/refs-overview.md | a lease keeps the commits it holds | crates/storage-engine/src/collect.rs:752 | `for c in &f.lease.holds {` |
| 105 | docs/user/refs-overview.md | a lease keeps the packs it saves | crates/storage-engine/src/collect.rs:761 | `saved.extend(f.lease.saved.iter().copied());` |
| 106 | docs/user/refs-overview.md | a tag that is being published keeps its commit | crates/storage-engine/src/collect.rs:749 | `if let Some((_, c)) = &f.lease.committing {` |
| 107 | docs/user/refs-overview.md | a writer that makes a branch, a tag or a pin from an older commit pins each object of that commit | crates/metadata/src/names.rs:1110 | `new ref pins each object of the closure of the commit` |
| 108 | docs/user/refs-overview.md | commit parents are weak links; the collector does not follow them | crates/metadata/src/refs.rs:109 | `The parents are weak links: they are not returned,` |
| 109 | docs/user/refs-overview.md | root log prints the text for a parent that the collector removed | crates/slicefs-cli/src/roots.rs:47 | `pub(crate) const GONE_LINE: &str = "older commits were removed by the collector";` |
| 110 | docs/user/refs-overview.md | a tombstone has 24 bytes | crates/storage-engine/src/record.rs:18 | `pub const TOMBSTONE: u64 = 24;` |
| 111 | docs/user/refs-overview.md | a tombstone is skipped as a root (it keeps no data) | crates/storage-engine/src/collect.rs:776 | `if len <= TOMBSTONE {` |
| 112 | docs/user/refs-overview.md | the collector removes a tombstone when the grace time has passed and each writer has ended | crates/storage-engine/src/collect.rs:638 | `if now.saturating_sub(t.since) >= grace && self.all_ended(&t.writers)? {` |
| 113 | docs/user/refs-overview.md | each writer that lived when the collector first saw the tombstone must have ended | crates/storage-engine/src/record.rs:105 | `The writers that lived when a collector first saw it.` |
| 114 | docs/user/refs-overview.md | the time counts on the clock of one collector process; another process starts again | crates/storage-engine/src/collect.rs:613 | `Another process counted: this one starts again` |
| 115 | docs/user/refs-overview.md | the tombstone grace default is 24 hours | crates/storage-engine/src/collect.rs:48 | `tombstone_grace: Duration::from_secs(24 * 60 * 60),` |
| 116 | docs/user/refs-overview.md | the collector handles tombstones of branch names and of tag names | crates/storage-engine/src/collect.rs:591 | `for (n, space) in [(0u8, Space::Name), (1, Space::Branch)] {` |
| 117 | docs/user/refs-overview.md | the option `--name-grace` of gc | crates/slicefs-cli/src/cli.rs:323 | `name_grace: u64,` |
| 118 | docs/user/refs-overview.md | the option `--for` of gc | crates/slicefs-cli/src/cli.rs:326 | `long = "for"` |
| 119 | docs/user/refs-overview.md | the gc default name grace is 24 hours on the clock of this process | crates/slicefs-cli/src/cli.rs:321 | `the clock of this process (default 24 h)` |
| 120 | docs/user/refs-overview.md | the mount thread uses the default collector options | crates/slicefs-cli/src/mount.rs:1051 | `storage_engine::CollectOptions::default()` |
| 121 | docs/user/refs-overview.md | slicefs gc runs rounds until a round does nothing | crates/slicefs-cli/src/collector.rs:79 | `Runs rounds until one does nothing` |
| 122 | docs/user/refs-overview.md | slicefs gc takes no store lock | crates/slicefs-cli/src/cli.rs:308 | `command takes no lock: it is safe beside mounts` |
| 123 | docs/user/refs-overview.md | the mount thread runs a round every `--gc-interval` seconds | crates/slicefs-cli/src/cli.rs:152 | `Run the engine collector in a thread of the mount every SECS` |
| 124 | docs/user/refs-overview.md | the default of `--gc-interval` is 0 (off) | crates/slicefs-cli/src/cli.rs:116 | `default_value_t = 0)]` |
| 125 | docs/user/refs-overview.md | only a mount that writes runs the thread | crates/slicefs-cli/src/cli.rs:154 | `Only a mount that` |
| 126 | docs/user/refs-overview.md | the option `--gc-interval` | crates/slicefs-cli/src/cli.rs:157 | `gc_interval: u64,` |
| 127 | docs/user/refs-overview.md | the hold keeps the commit also when the tag is deleted (reader doc) | crates/storage-engine/src/reader.rs:48 | `also when the tag is deleted` |
| 128 | README.md | a branch is an engine branch and a tag is an engine tag | crates/metadata/src/names.rs:3 | `A SliceFS branch is an engine branch` |
| 129 | README.md | a pin is a tag with an end time (expires) | crates/metadata/src/names.rs:493 | `pub fn expires_at(&self) -> Option<u64>` |
| 130 | README.md | slicefs root and slicefs pin work on branches, tags and pins | crates/slicefs-cli/src/cli.rs:382 | `Branches, tags and pins of a store.` |
| 131 | README.md | slicefs mount --root mounts a branch writable and a tag or a pin read-only | crates/slicefs-cli/src/cli.rs:216 | `a branch mounts writable, a tag or a pin` |
| 132 | README.md | a commit names its tree root | crates/metadata/src/commit.rs:4 | `A commit names its tree root` |
| 133 | README.md | refs and leases decide what the collector keeps | crates/storage-engine/src/collect.rs:752 | `for c in &f.lease.holds {` |
| 134 | docs/design/refs.md | store format 10 | crates/slicefs-cli/src/header.rs:51 | `pub const FORMAT_NUMBER: u32 = 10;` |
| 135 | docs/design/refs.md | code map: names and properties of refs are in crates/metadata/src/names.rs | crates/metadata/src/names.rs:1 | `//! SliceFS refs on engine names.` |
| 136 | docs/design/refs.md | code map: the commit object is in crates/metadata/src/commit.rs | crates/metadata/src/commit.rs:1 | `//! The commit object: one immutable, content-addressed record per commit` |
| 137 | docs/design/refs.md | code map: the records are in crates/storage-engine/src/record.rs | crates/storage-engine/src/record.rs:1 | `//! The small values of the protocol, and their bytes.` |
| 138 | docs/design/refs.md | code map: operations on names are in crates/storage-engine/src/store.rs | crates/storage-engine/src/store.rs:395 | `pub fn delete_tag` |
| 139 | docs/design/refs.md | code map: operations on names are in crates/storage-engine/src/writer.rs | crates/storage-engine/src/writer.rs:405 | `pub fn open_branch_new` |
| 140 | docs/design/refs.md | code map: removal of tombstones is in crates/storage-engine/src/collect.rs | crates/storage-engine/src/collect.rs:581 | `fn tombstones(&mut self)` |
| 141 | docs/design/refs.md | code map: spaces, keys and the Values trait are in crates/storage/src/shared.rs | crates/storage/src/shared.rs:143 | `pub trait Values: Send + Sync {` |
| 142 | docs/design/refs.md | code map: values on a local disk are in crates/storage/src/shared_dir.rs | crates/storage/src/shared_dir.rs:1 | `//! A shared store in a directory of a local disk.` |
| 143 | docs/design/refs.md | code map: values on S3 are in crates/storage-s3/src/lib.rs | crates/storage-s3/src/lib.rs:534 | `fn swap_value(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version>` |
| 144 | docs/design/refs.md | code map: values on S3 are in crates/storage-s3/src/shared.rs | crates/storage-s3/src/shared.rs:167 | `impl Values for S3Store {` |
| 145 | docs/design/refs.md | a SliceFS branch is an engine branch and a tag is an engine tag; the engine keeps the names | crates/metadata/src/names.rs:7 | `The engine keeps the names, so a` |
| 146 | docs/design/refs.md | kind_of: a branch in the branch space | crates/metadata/src/names.rs:777 | `(true, _) => Some(RefKind::Branch),` |
| 147 | docs/design/refs.md | kind_of: a name with tmp/ in the branch space is a temp branch | crates/metadata/src/names.rs:776 | `(true, n) if n.starts_with("tmp/") => Some(RefKind::Temp),` |
| 148 | docs/design/refs.md | kind_of: a name with pin/ in the tag space is a pin | crates/metadata/src/names.rs:778 | `(false, n) if n.starts_with("pin/") => Some(RefKind::Pin),` |
| 149 | docs/design/refs.md | kind_of: a tag in the tag space | crates/metadata/src/names.rs:779 | `(false, _) => Some(RefKind::Tag),` |
| 150 | docs/design/refs.md | kind_of: a name with sys/ is no ref | crates/metadata/src/names.rs:775 | `(_, n) if n.starts_with("sys/") => None,` |
| 151 | docs/design/refs.md | the format tag is sys/format | crates/slicefs-cli/src/header.rs:45 | `pub const FORMAT_TAG: &str = "sys/format";` |
| 152 | docs/design/refs.md | the marker of a rehash is sys/rehash-done | crates/slicefs-cli/src/header.rs:49 | `pub const REHASH_DONE_TAG: &str = "sys/rehash-done";` |
| 153 | docs/design/refs.md | a pin has the engine name pin/uuid | crates/metadata/src/names.rs:1063 | `let engine_name = format!("pin/{}", props.id);` |
| 154 | docs/design/refs.md | a temp branch has the engine name tmp/uuid | crates/metadata/src/names.rs:986 | `let engine_name = format!("tmp/{}", props.id);` |
| 155 | docs/design/refs.md | engine_name_of gives the name, else the text of the ID | crates/metadata/src/names.rs:1295 | `props.name.clone().unwrap_or_else(` |
| 156 | docs/design/refs.md | check_user_name refuses the reserved prefixes | crates/metadata/src/names.rs:170 | `if RESERVED_PREFIXES.iter().any(` |
| 157 | docs/design/refs.md | the properties are written once in the note of the commit (Props) | crates/metadata/src/names.rs:11 | `The properties of a ref are written once, when the ref is made, in the` |
| 158 | docs/design/refs.md | a writer copies the note of its head into each new commit | crates/metadata/src/names.rs:14 | `A writer of a branch copies the note of its head` |
| 159 | docs/design/refs.md | note layout: version byte NOTE_VERSION | crates/metadata/src/names.rs:250 | `pub const NOTE_VERSION: u8 = 1;` |
| 160 | docs/design/refs.md | note layout table | crates/metadata/src/names.rs:31 | `(bit 0: name, bit 1: expires, bit 2: parent; other bits must be 0)` |
| 161 | docs/design/refs.md | note layout: integers are little endian | crates/metadata/src/names.rs:24 | `//! Integers are little endian.` |
| 162 | docs/design/refs.md | note layout: at most MAX_PROPS properties | crates/metadata/src/names.rs:244 | `pub const MAX_PROPS: usize = 64;` |
| 163 | docs/design/refs.md | note layout: the property rows | crates/metadata/src/names.rs:37 | `key length (1), key, value length (2), value; keys in ascending order` |
| 164 | docs/design/refs.md | a note whose kind differs from the name is damaged (fallback) | crates/metadata/src/names.rs:842 | `let why = format!("its note says {}, its name says {}", p.kind.name(), kind.name());` |
| 165 | docs/design/refs.md | a damaged ref has the ID of its name or NIL and no other property | crates/metadata/src/names.rs:476 | `A damaged ref is listed, with` |
| 166 | docs/design/refs.md | there are five spaces: name, lease, gc, branch, moved | crates/storage/src/shared.rs:112 | `pub enum Space {` |
| 167 | docs/design/refs.md | the Space directory names | crates/storage/src/shared.rs:133 | `Space::Moved => "moved",` |
| 168 | docs/design/refs.md | a value has a version, and a swap works only with the version that the value has now | crates/storage/src/shared.rs:146 | `/// Writes `new` when the version is `expected` (`None`: there is no value)` |
| 169 | docs/design/refs.md | a tag key is the encoded name | crates/storage-engine/src/store.rs:327 | `match self.get_tag(&key_of(name)?)? {` |
| 170 | docs/design/refs.md | the key of a lease is the ID of a writer | crates/storage-engine/src/writer.rs:444 | `&id.to_string(),` |
| 171 | docs/design/refs.md | a branch writer puts a marker with its branch key in lease/ | crates/storage-engine/src/writer.rs:436 | `branch: Some(key.clone()),` |
| 172 | docs/design/refs.md | the state of the collector has the key state | crates/storage-engine/src/store.rs:17 | `pub const GC_KEY: &str = "state";` |
| 173 | docs/design/refs.md | moved/ is keyed by the encoded pack name | crates/storage-engine/src/store.rs:263 | `match self.get(Space::Moved, &encode(&pack.to_string()))? {` |
| 174 | docs/design/refs.md | a value is at most 16 MiB | crates/storage/src/lib.rs:43 | `pub const MAX_ROOT: usize = 16 << 20;` |
| 175 | docs/design/refs.md | a key is at most 240 bytes | crates/storage/src/shared.rs:139 | `pub const MAX_KEY: usize = 240;` |
| 176 | docs/design/refs.md | encode keeps a-z, 0-9, _ and - | crates/storage/src/shared.rs:181 | `=> out.push(b as char),` |
| 177 | docs/design/refs.md | encode keeps a dot except in the first place | crates/storage/src/shared.rs:182 | `b'.' if i > 0 => out.push('.'),` |
| 178 | docs/design/refs.md | encode writes every other byte as %xx in lower case | crates/storage/src/shared.rs:183 | `_ => out.push_str(&format!("%{b:02x}")),` |
| 179 | docs/design/refs.md | a key never differs only by case; a prefix of the text is a prefix of the key | crates/storage/src/shared.rs:175 | `No two texts have one key, also where the case of` |
| 180 | docs/design/refs.md | example encode of B/x.1 | crates/storage/src/shared.rs:306 | `assert_eq!(encode("B/x.1"), "%42%2fx.1");` |
| 181 | docs/design/refs.md | example: the key of a prefix is a prefix of the key | crates/storage/src/shared.rs:307 | `assert!(encode("ab/cd").starts_with(&encode("ab/")));` |
| 182 | docs/design/refs.md | decode refuses every key that encode does not give | crates/storage/src/shared.rs:205 | `(encode(&text) == key).then_some(text)` |
| 183 | docs/design/refs.md | the unit test named keys | crates/storage/src/shared.rs:300 | `fn keys() {` |
| 184 | docs/design/refs.md | key_of: 1 to 240 bytes after the encoding | crates/storage-engine/src/store.rs:490 | `"a name has 1 to 240 bytes; other characters than a-z 0-9 . _ - count as 3",` |
| 185 | docs/design/refs.md | local layout: folders of values and the version before each value | crates/storage/src/shared_dir.rs:6 | `//! name/ branch/ lease/ gc/ moved/` |
| 186 | docs/design/refs.md | local layout: temp folder | crates/storage/src/shared_dir.rs:8 | `//! temp/                       values that are being written` |
| 187 | docs/design/refs.md | local layout: lock files | crates/storage/src/shared_dir.rs:9 | `//! lock-pack lock-name ...     held by one change at a time` |
| 188 | docs/design/refs.md | the version is 24 bytes before the value | crates/storage/src/shared_dir.rs:40 | `const VERSION: usize = 24;` |
| 189 | docs/design/refs.md | the lock file of a space is lock-space | crates/storage/src/shared_dir.rs:140 | `let f = File::create(self.dir.join(format!("lock-{name}")))?;` |
| 190 | docs/design/refs.md | swap step 1: take the lock of the space | crates/storage/src/shared_dir.rs:254 | `let _lock = self.lock(space.dir()).map_err(io_err(op))?;` |
| 191 | docs/design/refs.md | swap step 2: compare the version; a different version is CasConflict | crates/storage/src/shared_dir.rs:256 | `if now.as_ref() != expected {` |
| 192 | docs/design/refs.md | swap step 3: new random version, temp file temp/space | crates/storage/src/shared_dir.rs:261 | `let temp = self.dir.join("temp").join(space.dir());` |
| 193 | docs/design/refs.md | swap step 3: write the version and the value and sync (fsync) | crates/storage/src/shared_dir.rs:266 | `self.synced(&file)` |
| 194 | docs/design/refs.md | the sync is sync_all (fsync) | crates/storage/src/shared_dir.rs:77 | `Self::with_sync(dir, File::sync_all)` |
| 195 | docs/design/refs.md | swap step 4: rename and sync the folder | crates/storage/src/shared_dir.rs:270 | `fs::rename(&temp, self.value(space, key))` |
| 196 | docs/design/refs.md | a failure after the rename is Ambiguous | crates/storage/src/shared_dir.rs:272 | `StoreError::with(ErrorKind::Ambiguous, op, e)` |
| 197 | docs/design/refs.md | swap_sure reads again after an unclear answer | crates/storage/src/shared.rs:234 | `/// A swap whose result is certain: after an unclear answer it reads, and when` |
| 198 | docs/design/refs.md | a read (get) takes no lock | crates/storage/src/shared_dir.rs:397 | `let file = match File::open(self.value(space, key)) {` |
| 199 | docs/design/refs.md | a list takes the lock so no swap renames a file during the list | crates/storage/src/shared_dir.rs:460 | `// No swap renames a file while the directory is read.` |
| 200 | docs/design/refs.md | remove takes the lock and deletes the file | crates/storage/src/shared_dir.rs:430 | `match fs::remove_file(self.value(space, key)) {` |
| 201 | docs/design/refs.md | remove_if compares the version and deletes only when it is the same | crates/storage/src/shared_dir.rs:442 | `Some((_, v)) if v != *version => Err(StoreError::new(ErrorKind::CasConflict, op)),` |
| 202 | docs/design/refs.md | S3: a value is one object with the key prefix/space/key | crates/storage-s3/src/shared.rs:24 | `format!("{}/{}/{key}", self.prefix, space.dir())` |
| 203 | docs/design/refs.md | S3: the mark is 24 bytes before the value | crates/storage-s3/src/lib.rs:51 | `const MARK: usize = 24;` |
| 204 | docs/design/refs.md | S3: the mark makes the ETag new for each write | crates/storage-s3/src/lib.rs:542 | `An ETag comes from the bytes. The mark makes it new for each write.` |
| 205 | docs/design/refs.md | S3: the version is the ETag | crates/storage-s3/src/lib.rs:554 | `Ok(Version(tag.into_bytes()))` |
| 206 | docs/design/refs.md | S3: create is a PUT with If-None-Match: * | crates/storage-s3/src/lib.rs:548 | `None => put.if_none_match("*"),` |
| 207 | docs/design/refs.md | S3: swap is a PUT with If-Match | crates/storage-s3/src/lib.rs:549 | `Some(tag) => put.if_match(tag),` |
| 208 | docs/design/refs.md | S3: a delete with a version is a DELETE with If-Match | crates/storage-s3/src/shared.rs:202 | `let sent = self.rt.block_on(delete.if_match(&tag).send());` |
| 209 | docs/design/refs.md | S3: the delete is tried again without quotes | crates/storage-s3/src/shared.rs:211 | `tag = tag.trim_matches('"').to_string();` |
| 210 | docs/design/refs.md | S3: Unsupported when the server cannot do a conditional delete | crates/storage-s3/src/shared.rs:220 | `Some(now) if now == *version => ErrorKind::Unsupported,` |
| 211 | docs/design/refs.md | S3: a plain delete has no condition | crates/storage-s3/src/shared.rs:187 | `self.delete("remove", &[self.value(space, key)])` |
| 212 | docs/design/refs.md | S3: a list uses start-after | crates/storage-s3/src/shared.rs:38 | `let list = list.set_start_after(after.map(str::to_string));` |
| 213 | docs/design/refs.md | S3: after an unclear answer the client looks for its own mark | crates/storage-s3/src/lib.rs:558 | `Some((v, version)) if v.starts_with(&mark) => Found::Mine(version),` |
| 214 | docs/design/refs.md | S3: when the old value is still there the client sends again (Found::Free goes on) | crates/storage-s3/src/lib.rs:273 | `Ok(Found::Free) => {}` |
| 215 | docs/design/refs.md | S3: another writer won gives CasConflict | crates/storage-s3/src/lib.rs:268 | `Ok(Found::Other) if taken == ErrorKind::CasConflict => return Err(error(taken)),` |
| 216 | docs/design/refs.md | magic: Tag live | crates/storage-engine/src/record.rs:9 | `const TAG: &[u8; 8] = b"slfstag1";` |
| 217 | docs/design/refs.md | magic: tombstone | crates/storage-engine/src/record.rs:10 | `const DEAD: &[u8; 8] = b"slfsdead";` |
| 218 | docs/design/refs.md | magic: lease | crates/storage-engine/src/record.rs:11 | `const LEASE: &[u8; 8] = b"slfslse2";` |
| 219 | docs/design/refs.md | magic: branch | crates/storage-engine/src/record.rs:12 | `const BRANCH: &[u8; 8] = b"slfsbrn2";` |
| 220 | docs/design/refs.md | magic: gc | crates/storage-engine/src/record.rs:13 | `const GC: &[u8; 8] = b"slfsgc01";` |
| 221 | docs/design/refs.md | magic: moved | crates/storage-engine/src/record.rs:14 | `const MOVED: &[u8; 8] = b"slfsmov1";` |
| 222 | docs/design/refs.md | a record ends with 16 bytes of a BLAKE3 hash | crates/storage-engine/src/pack.rs:57 | `h.copy_from_slice(&blake3::hash(data).as_bytes()[..16]);` |
| 223 | docs/design/refs.md | a reader refuses a wrong magic or a wrong hash | crates/storage-engine/src/record.rs:224 | `if short_hash(body) != *hash {` |
| 224 | docs/design/refs.md | a tombstone has 24 bytes: slfsdead and a 16-byte mark | crates/storage-engine/src/record.rs:355 | `Tag::Dead(mark) => [&DEAD[..], &mark.to_le_bytes()].concat(),` |
| 225 | docs/design/refs.md | TOMBSTONE is 24 bytes | crates/storage-engine/src/record.rs:18 | `pub const TOMBSTONE: u64 = 24;` |
| 226 | docs/design/refs.md | Tag::Live and Tag::Dead are the two Tag values | crates/storage-engine/src/record.rs:350 | `Tag::Live(c) => {` |
| 227 | docs/design/refs.md | a deleted branch uses the same tombstone (Tag::Dead) | crates/storage-engine/src/store.rs:424 | `let dead = Tag::Dead(mark).to_bytes();` |
| 228 | docs/design/refs.md | a list tells a tombstone by its length | crates/storage-engine/src/store.rs:470 | `// A deleted one has the length of a tombstone.` |
| 229 | docs/design/refs.md | Commit field mark | crates/storage-engine/src/record.rs:23 | `/// Random: no two commits have the same.` |
| 230 | docs/design/refs.md | Commit field number | crates/storage-engine/src/record.rs:25 | `/// The count of the commits of a branch, from 1. 1 for a tag.` |
| 231 | docs/design/refs.md | Commit field root | crates/storage-engine/src/record.rs:27 | `pub root: ObjectId,` |
| 232 | docs/design/refs.md | Commit field kind | crates/storage-engine/src/record.rs:28 | `/// How to read the root, for the walk of the collector.` |
| 233 | docs/design/refs.md | Commit field note | crates/storage-engine/src/record.rs:30 | `/// Bytes of the caller.` |
| 234 | docs/design/refs.md | Commit field cover | crates/storage-engine/src/record.rs:32 | `/// The journal of the writer, and the position that the commit covers.` |
| 235 | docs/design/refs.md | Commit field packs | crates/storage-engine/src/record.rs:34 | `/// The packs that have all objects of the commit. A pack that is gone has` |
| 236 | docs/design/refs.md | Branch field last | crates/storage-engine/src/record.rs:66 | `/// The last writer, also when it closed the branch.` |
| 237 | docs/design/refs.md | Branch field lease | crates/storage-engine/src/record.rs:68 | `/// The writer that has the branch now.` |
| 238 | docs/design/refs.md | Branch field marks | crates/storage-engine/src/record.rs:71 | `/// The marks of the last commits.` |
| 239 | docs/design/refs.md | a branch remembers 16 commits (MARKS) | crates/storage-engine/src/record.rs:16 | `pub const MARKS: usize = 16;` |
| 240 | docs/design/refs.md | Lease field seq | crates/storage-engine/src/record.rs:43 | `/// Each swap raises it.` |
| 241 | docs/design/refs.md | Lease field reader | crates/storage-engine/src/record.rs:45 | `/// A reader writes no pack and has no hits.` |
| 242 | docs/design/refs.md | Lease field saw | crates/storage-engine/src/record.rs:47 | `/// The last round of the collector that the owner saw.` |
| 243 | docs/design/refs.md | Lease field floor | crates/storage-engine/src/record.rs:49 | `/// The first own pack that can have unpublished data.` |
| 244 | docs/design/refs.md | Lease field saved | crates/storage-engine/src/record.rs:51 | `/// The condemned packs that must stay.` |
| 245 | docs/design/refs.md | Lease field holds | crates/storage-engine/src/record.rs:53 | `/// The commits that must stay.` |
| 246 | docs/design/refs.md | Lease field committing | crates/storage-engine/src/record.rs:55 | `/// The tag that is being published, and its key.` |
| 247 | docs/design/refs.md | Lease field branch (only a marker) | crates/storage-engine/src/record.rs:57 | `/// Only a marker: the lease is in the record of this branch.` |
| 248 | docs/design/refs.md | Lease field alive | crates/storage-engine/src/record.rs:59 | `/// What an opener of the branch can use to tell that the writer is dead.` |
| 249 | docs/design/refs.md | the proof has up to three digests (flag 1 or 2) | crates/storage-engine/src/record.rs:192 | `// 0: no proof. 1: `kernel_file` and `kernel`. 2: and `machine`.` |
| 250 | docs/design/refs.md | each digest is 32 bytes | crates/storage-engine/src/record.rs:335 | `fn digest(&mut self) -> Result<[u8; 32]> {` |
| 251 | docs/design/refs.md | make a tag: the lease steps (commit in the lease, tag made, lease forgets it) | crates/storage-engine/src/writer.rs:1301 | `/// The lease steps of a tag: the commit is in the lease, then the tag is` |
| 252 | docs/design/refs.md | make a tag: a swap that expects no value | crates/storage-engine/src/store.rs:380 | `match swap_sure(&*self.values, Space::Name, key, None, &new) {` |
| 253 | docs/design/refs.md | another writer finishes the tag of a dead writer (finish_tag) | crates/storage-engine/src/writer.rs:1706 | `/// Finishes the tag that a dead writer started to publish.` |
| 254 | docs/design/refs.md | make a branch: the swap that makes the branch expects no value | crates/storage-engine/src/writer.rs:520 | `match swap_sure(&*store.values, Space::Branch, key, None, &new.to_bytes()) {` |
| 255 | docs/design/refs.md | make a branch: a name with a record, also a deleted one, gives NameTaken | crates/storage-engine/src/writer.rs:401 | `/// Makes a new branch with no commit and its writer. The name must have no` |
| 256 | docs/design/refs.md | commit: only this swap makes the new root visible | crates/storage-engine/src/writer.rs:1397 | `/// Commits to the branch. Only this makes the new root visible, with one` |
| 257 | docs/design/refs.md | delete a tag swaps in a tombstone | crates/storage-engine/src/store.rs:402 | `match swap_sure(&*self.values, Space::Name, &key, Some(&version), &dead) {` |
| 258 | docs/design/refs.md | delete a branch swaps in a tombstone | crates/storage-engine/src/store.rs:425 | `match swap_sure(&*self.values, Space::Branch, &key, Some(&version), &dead) {` |
| 259 | docs/design/refs.md | delete a branch with a lease gives BranchBusy | crates/storage-engine/src/store.rs:420 | `if b.lease.is_some() {` |
| 260 | docs/design/refs.md | the collector removes a tombstone with remove_if on the version that it read | crates/storage-engine/src/collect.rs:639 | `match self.store.values.remove_if(space, &key, &version) {` |
| 261 | docs/design/refs.md | a create in between wins (CasConflict means it was made again) | crates/storage-engine/src/collect.rs:641 | `// It was made again.` |
| 262 | docs/design/refs.md | a tombstone goes only when the grace time and the ended writers say so | crates/storage-engine/src/collect.rs:638 | `if now.saturating_sub(t.since) >= grace && self.all_ended(&t.writers)? {` |
| 263 | docs/design/refs.md | the grace default is 24 hours | crates/storage-engine/src/collect.rs:48 | `tombstone_grace: Duration::from_secs(24 * 60 * 60),` |
| 264 | docs/design/refs.md | the clock of one collector process | crates/storage-engine/src/collect.rs:613 | `Another process counted: this one starts again` |
| 265 | docs/design/refs.md | the root of each engine commit is one slicefs-commit-v1 object | crates/metadata/src/commit.rs:32 | `pub const COMMIT_PREFIX: &[u8; 18] = b"slicefs-commit-v1\0";` |
| 266 | docs/design/refs.md | commit object layout: version 1 byte | crates/metadata/src/commit.rs:35 | `pub const COMMIT_VERSION: u8 = 1;` |
| 267 | docs/design/refs.md | commit object layout table | crates/metadata/src/commit.rs:20 | `message len` |
| 268 | docs/design/refs.md | the tree is 33 bytes | crates/metadata/src/commit.rs:15 | `KEY_BYTES` |
| 269 | docs/design/refs.md | the tree link is strong, the parents are weak | crates/metadata/src/commit.rs:4 | `//! A commit names its tree root (a strong link: GC keeps the tree alive),` |
| 270 | docs/design/refs.md | the collector does not follow parents | crates/metadata/src/refs.rs:109 | `/// The tree of a commit. The parents are weak links: they are not returned,` |
| 271 | docs/design/refs.md | the commit path writes one parent: the head before it | crates/metadata/src/store.rs:1348 | `parents: head.map(` |
| 272 | docs/design/refs.md | limit: name of a ref 255 bytes | crates/metadata/src/names.rs:141 | `pub const MAX_NAME: usize = 255;` |
| 273 | docs/design/refs.md | limit: a note 8192 bytes | crates/metadata/src/names.rs:253 | `pub const MAX_NOTE: usize = 8192;` |
| 274 | docs/design/refs.md | limit: a property key is 64 bytes | crates/metadata/src/names.rs:246 | `pub const MAX_PROP_KEY: usize = 64;` |
| 275 | docs/design/refs.md | limit: a property value is 1024 bytes | crates/metadata/src/names.rs:248 | `pub const MAX_PROP_VALUE: usize = 1024;` |
| 276 | docs/design/refs.md | limit: the end time option `--ttl` is at most 3650 days | crates/metadata/src/names.rs:647 | `pub const MAX_TTL_SECS: u64 = 3650 * 86_400;` |
| 277 | docs/design/refs.md | limit: a commit message is 64 KiB | crates/metadata/src/commit.rs:38 | `pub const MAX_MESSAGE: usize = 64 * 1024;` |
| 278 | docs/design/refs.md | the option `--ttl` of pin add | crates/slicefs-cli/src/cli.rs:628 | `ttl: Option<String>,` |
| 279 | docs/design/refs.md | RefMap::list keeps every ref in one vector | crates/metadata/src/names.rs:854 | `let mut out = Vec::new();` |
| 280 | docs/design/refs.md | RefMap::list pushes each ref into that vector | crates/metadata/src/names.rs:860 | `out.push(info);` |
| 281 | docs/design/registry.md | a pin is the tag pin/uuid | crates/metadata/src/names.rs:1063 | `let engine_name = format!("pin/{}", props.id);` |
| 282 | docs/design/registry.md | a temp branch is the branch tmp/uuid | crates/metadata/src/names.rs:986 | `let engine_name = format!("tmp/{}", props.id);` |
| 283 | docs/design/registry.md | a branch is an engine branch and a tag is an engine tag | crates/metadata/src/names.rs:3 | `A SliceFS branch is an engine branch` |
| 284 | docs/design/registry.md | the registry is gone: refs are engine names now | crates/metadata/src/names.rs:1 | `//! SliceFS refs on engine names.` |
| 285 | docs/user/roots.md | a ref table: kinds are branch, tag, pin and temp | crates/metadata/src/names.rs:218 | `Temp = 3,` |
| 286 | docs/user/roots.md | a pin has the engine name pin/uuid | crates/metadata/src/names.rs:1063 | `let engine_name = format!("pin/{}", props.id);` |
| 287 | docs/user/roots.md | a temp branch has the engine name tmp/uuid | crates/metadata/src/names.rs:986 | `let engine_name = format!("tmp/{}", props.id);` |
| 288 | docs/user/roots.md | a branch or a tag has its name, else the text of the ID, as its engine name | crates/metadata/src/names.rs:1295 | `props.name.clone().unwrap_or_else(` |
| 289 | docs/user/roots.md | a branch has one writer at a time (the lease) | crates/storage-engine/src/writer.rs:555 | `Err(Error::BranchBusy)` |
| 290 | docs/user/roots.md | a tag is made once | crates/storage-engine/src/store.rs:378 | `pub(crate) fn create_tag` |
| 291 | docs/user/roots.md | a temp branch has an end time of 24 hours | crates/slicefs-cli/src/mount_target.rs:105 | `pub(crate) const TEMP_TTL_SECS: u64 = 86_400;` |
| 292 | docs/user/roots.md | a temp branch is mounted writable only through --commit HASH --temp | crates/slicefs-cli/src/cli.rs:223 | `Mount the commit HASH (66 hex digits) through a new temporary` |
| 293 | docs/user/roots.md | a store is a directory or s3://BUCKET/PREFIX | crates/slicefs-cli/src/cli.rs:57 | ``s3://BUCKET/PREFIX` has no directory of its own` |
| 294 | docs/user/roots.md | the s3 feature of the build | crates/slicefs-cli/Cargo.toml:27 | `s3 = ["dep:storage-s3"]` |
| 295 | docs/user/roots.md | a name is not empty | crates/metadata/src/names.rs:146 | `#[error("a name must not be empty")]` |
| 296 | docs/user/roots.md | a name does not start with a dash | crates/metadata/src/names.rs:148 | `#[error("a name must not start with '-' (a command would read it as an option)")]` |
| 297 | docs/user/roots.md | a name has no control character | crates/metadata/src/names.rs:150 | `#[error("a name must not hold a control character")]` |
| 298 | docs/user/roots.md | a name has at most 255 bytes | crates/metadata/src/names.rs:141 | `pub const MAX_NAME: usize = 255;` |
| 299 | docs/user/roots.md | a name does not look like an ID | crates/metadata/src/names.rs:154 | `#[error("a name must not look like a ref ID (a UUID, hyphenated or as 32 hex digits)")]` |
| 300 | docs/user/roots.md | a refused name gives the message the name X is refused | crates/slicefs-cli/src/roots.rs:246 | `format!("the name {} is refused: {e}", printable(name))` |
| 301 | docs/user/roots.md | the reserved prefixes message | crates/metadata/src/names.rs:156 | `#[error("the prefixes pin/, tmp/ and sys/ are reserved")]` |
| 302 | docs/user/roots.md | the store uses sys/ for itself | crates/metadata/src/names.rs:6 | `is for the store itself` |
| 303 | docs/user/roots.md | the name is taken message | crates/metadata/src/names.rs:709 | `#[error("the name {0} is taken: a ref has this name, or it was deleted and the collector has not freed the name yet")]` |
| 304 | docs/user/roots.md | a branch and a tag can have the same name (ambiguity is listed) | crates/metadata/src/names.rs:557 | `branch and a tag can have the same name` |
| 305 | docs/user/roots.md | a mount writes the branch of the host, no default branch, and --branch names another | crates/slicefs-cli/src/cli.rs:48 | `Default: the host name (made a valid branch name)` |
| 306 | docs/user/roots.md | the global option --branch names the branch that a command works on | crates/slicefs-cli/src/cli.rs:46 | `The branch of the store that a command works on` |
| 307 | docs/user/roots.md | selector step 1: a full ID | crates/metadata/src/names.rs:554 | `/// 1. a full ID (hyphenated or 32 hex digits): that ref, or `NotFound`, or` |
| 308 | docs/user/roots.md | selector step 2: an exact name, Ambiguous when more than one | crates/metadata/src/names.rs:556 | `/// 2. an exact name among the accepted kinds: one ref, or `Ambiguous` (a` |
| 309 | docs/user/roots.md | selector step 3: a prefix of at least 6 hex digits, hyphens ignored | crates/metadata/src/names.rs:559 | `/// 3. a prefix of the ID of at least 6 hex digits (hyphens ignored): one ref,` |
| 310 | docs/user/roots.md | a name is tried before a prefix; a prefix matches all kinds | crates/metadata/src/names.rs:562 | `/// A name is tried before a prefix, so a ref named `deadbeef` is found by that` |
| 311 | docs/user/roots.md | the ambiguous list shows at most 20 matches | crates/metadata/src/names.rs:515 | `const MAX_CANDIDATE_LINES: usize = 20;` |
| 312 | docs/user/roots.md | the ambiguous message | crates/metadata/src/names.rs:535 | `fn ambiguous_text(` |
| 313 | docs/user/roots.md | no ref matches message | crates/metadata/src/names.rs:501 | `#[error("no ref matches \"{}\"", escape_ctl(.sel))]` |
| 314 | docs/user/roots.md | too short message | crates/metadata/src/names.rs:503 | `#[error("\"{}\" is too short: an ID prefix needs at least 6 hex digits", escape_ctl(.sel))]` |
| 315 | docs/user/roots.md | wrong kind message | crates/metadata/src/names.rs:510 | `#[error("ref {id}{} is a {}; this command does not take that kind", wrong_kind_name(.name), .kind.name())]` |
| 316 | docs/user/roots.md | the properties are written once in the note of the commit | crates/metadata/src/names.rs:11 | `The properties of a ref are written once, when the ref is made, in the` |
| 317 | docs/user/roots.md | the note holds ID, kind, name, creation time, end time, parent and free properties | crates/metadata/src/names.rs:12 | `//! note of its engine commit ([`Props`]): its ID, its kind, its name, the time` |
| 318 | docs/user/roots.md | a free property key has at most 64 bytes | crates/metadata/src/names.rs:246 | `pub const MAX_PROP_KEY: usize = 64;` |
| 319 | docs/user/roots.md | a free property value has at most 1024 bytes | crates/metadata/src/names.rs:248 | `pub const MAX_PROP_VALUE: usize = 1024;` |
| 320 | docs/user/roots.md | root create passes no free property | crates/slicefs-cli/src/roots.rs:280 | `let info = refs.create_branch(name.as_deref(), BTreeMap::new(), None, now.fresh()?)?;` |
| 321 | docs/user/roots.md | root clone has only --name | crates/slicefs-cli/src/cli.rs:490 | `No property of the source is copied, only `--name`` |
| 322 | docs/user/roots.md | root set is refused with the text | crates/slicefs-cli/src/roots.rs:44 | `pub(crate) const SET_REFUSAL: &str = "not supported on this store: properties are written once, when the ref is made";` |
| 323 | docs/user/roots.md | root set and root unset run the refusal | crates/slicefs-cli/src/roots.rs:630 | `=> run_set_refused(),` |
| 324 | docs/user/roots.md | root error prefix on stderr | crates/slicefs-cli/src/main.rs:157 | `eprintln!("slicefs root error: {e}");` |
| 325 | docs/user/roots.md | root create makes a branch with an empty root and no parent | crates/metadata/src/names.rs:970 | `/// Makes a branch with an empty root directory and no parent. `name` is the` |
| 326 | docs/user/roots.md | root create prints the ID | crates/slicefs-cli/src/roots.rs:264 | `print_line(format_args!("{}", c.id))?;` |
| 327 | docs/user/roots.md | root create with --json prints the JSON of id and target | crates/slicefs-cli/src/roots.rs:262 | `print_line(format_args!("{}", serde_json::to_string(c)?))?;` |
| 328 | docs/user/roots.md | root create works beside a mount | crates/slicefs-cli/src/cli.rs:430 | `the prefixes pin/, tmp/ and sys/. The command runs beside a mount.` |
| 329 | docs/user/roots.md | test: create, clone and delete run beside a mount | crates/slicefs-cli/tests/root_commands_tests.rs:275 | `fn create_clone_and_delete_run_beside_a_mount` |
| 330 | docs/user/roots.md | root list takes no lock and does not ask a mount; it reads the names | crates/slicefs-cli/src/cli.rs:443 | `Takes no lock and asks no mount: it reads the engine names, so a ref` |
| 331 | docs/user/roots.md | root list --kind option | crates/slicefs-cli/src/cli.rs:449 | `/// Show only refs of this kind (default: all kinds).` |
| 332 | docs/user/roots.md | the kind values branch, tag, pin, temp | crates/slicefs-cli/src/cli.rs:403 | `pub enum KindArg {` |
| 333 | docs/user/roots.md | the columns of the list | crates/slicefs-cli/src/roots.rs:156 | `["ID", "KIND", "NAME", "TARGET", "PARENT", "CREATED", "EXPIRES", "WRITER", "FLAGS", "PROPS"]` |
| 334 | docs/user/roots.md | the ID column is the shortest unique prefix, at least 6, not equal to a name | crates/metadata/src/names.rs:612 | `const MIN_PREFIX: usize = 6;` |
| 335 | docs/user/roots.md | the prefix is made longer when it equals a name | crates/metadata/src/names.rs:635 | `while len < 32 && names.contains(&hex[..len]) {` |
| 336 | docs/user/roots.md | TARGET shows hex digits 3 to 14 of the commit hash | crates/slicefs-cli/src/roots.rs:171 | `e.commit_key().to_hex()[2..14].to_owned(),` |
| 337 | docs/user/roots.md | PARENT shows the first 12 hex digits of the parent ref ID | crates/slicefs-cli/src/roots.rs:172 | `p.hex()[..12].to_owned()` |
| 338 | docs/user/roots.md | CREATED and EXPIRES are in UTC | crates/slicefs-cli/src/roots.rs:67 | `/// `YYYY-MM-DDTHH:MM:SSZ` for Unix seconds (UTC, proleptic Gregorian).` |
| 339 | docs/user/roots.md | WRITER shows 12 hex digits of the writer ID | crates/slicefs-cli/src/roots.rs:175 | `w.to_string()[..WRITER_SHORT].to_owned()` |
| 340 | docs/user/roots.md | WRITER is 12 digits | crates/slicefs-cli/src/roots.rs:40 | `const WRITER_SHORT: usize = 12;` |
| 341 | docs/user/roots.md | FLAGS mounted when a writer has the lease | crates/slicefs-cli/src/roots.rs:160 | `flags.push("mounted");` |
| 342 | docs/user/roots.md | FLAGS damaged | crates/slicefs-cli/src/roots.rs:163 | `flags.push("damaged");` |
| 343 | docs/user/roots.md | PROPS as key=value | crates/slicefs-cli/src/roots.rs:165 | `format!("{}={}", printable(k), printable(v))` |
| 344 | docs/user/roots.md | control characters are shown as escapes | crates/slicefs-cli/src/roots.rs:84 | `/// `s` with each control character written as an escape (`\u{1b}`), so a` |
| 345 | docs/user/roots.md | a dead writer shows until an open, a command or the collector ends its lease | crates/metadata/src/names.rs:900 | `dead writer shows until an open or the collector ends its lease.` |
| 346 | docs/user/roots.md | JSON schema is 2 | crates/slicefs-cli/src/roots.rs:36 | `const JSON_SCHEMA: u32 = 2;` |
| 347 | docs/user/roots.md | the JSON row fields | crates/slicefs-cli/src/roots.rs:105 | `engine_name: &'a str,` |
| 348 | docs/user/roots.md | the JSON field expires_at | crates/slicefs-cli/src/roots.rs:109 | `expires_at: Option<u64>,` |
| 349 | docs/user/roots.md | the JSON field writer is the whole ID or null | crates/slicefs-cli/src/roots.rs:147 | `writer: writer.map(` |
| 350 | docs/user/roots.md | the global option --json | crates/slicefs-cli/src/cli.rs:44 | `pub json: bool,` |
| 351 | docs/user/roots.md | root clone makes a ref at the last commit of the source, in O(1), no object copied | crates/slicefs-cli/src/cli.rs:485 | `Make a new ref at the commit of another ref, in O(1).` |
| 352 | docs/user/roots.md | the clone has the source as its parent ref | crates/slicefs-cli/src/cli.rs:488 | `SOURCE as its parent ref. No object is copied (the engine keeps the` |
| 353 | docs/user/roots.md | the source can be of any kind | crates/slicefs-cli/src/roots.rs:304 | `let src = refs.resolve(source,` |
| 354 | docs/user/roots.md | the kind of a clone is branch or tag, default branch | crates/slicefs-cli/src/cli.rs:505 | `#[arg(long, value_enum, default_value_t = CloneKind::Branch)]` |
| 355 | docs/user/roots.md | the clone kind option --kind | crates/slicefs-cli/src/cli.rs:506 | `kind: CloneKind,` |
| 356 | docs/user/roots.md | a clone of a mounted branch takes its last commit and runs beside the mount | crates/slicefs-cli/src/cli.rs:491 | `a mounted branch takes its last commit, and the command runs beside the` |
| 357 | docs/user/roots.md | root clone keeps the packs of the commit for the new name | crates/metadata/src/names.rs:1043 | `/// takes the packs of the commit that a hold of the source keeps.` |
| 358 | docs/user/roots.md | root clone prints the ID and the target as JSON | crates/slicefs-cli/src/roots.rs:281 | `print_created(&Created { id: info.id.to_string(), target: info.commit_key().to_hex() }, json)` |
| 359 | docs/user/roots.md | root commit without a ref commits the branch of this host | crates/slicefs-cli/src/cli.rs:570 | `/// Without REF: the branch of this host (`--branch` names another).` |
| 360 | docs/user/roots.md | root commit: a tag or a pin is refused | crates/slicefs-cli/src/roots.rs:512 | `"ref {} is a {}: a tag or a pin names a fixed commit and takes no commit; commit a branch or a temporary branch",` |
| 361 | docs/user/roots.md | on a mounted store the mount runs root commit | crates/slicefs-cli/src/roots.rs:563 | `let (reply, notes) = crate::ctl::send(store, op)?;` |
| 362 | docs/user/roots.md | the mount commits the mounted branch or prints the head of another ref | crates/slicefs-cli/src/ctl.rs:339 | `(info.commit_key(), false)` |
| 363 | docs/user/roots.md | a mount that lost its lease refuses with the text | crates/slicefs-cli/src/lease.rs:226 | `pub const LOST_REFUSAL: &str = "the lease of the branch of this mount is lost: another writer took it; a lost mount changes no ref; unmount it";` |
| 364 | docs/user/roots.md | a lost lease makes the mount refuse root commit | crates/slicefs-cli/src/ctl.rs:320 | `return Err(crate::lease::LOST_REFUSAL.into());` |
| 365 | docs/user/roots.md | offline root commit replays the journal of the crash and commits it | crates/slicefs-cli/src/roots.rs:604 | `if let Some(recovered) = crate::mount_target::recover_pending_log(store, &host, &opts)? {` |
| 366 | docs/user/roots.md | the Replayed line goes to stderr | crates/slicefs-cli/src/roots.rs:605 | `eprintln!("{}", recovered.line);` |
| 367 | docs/user/roots.md | the Replayed line starts with Replayed | crates/slicefs-cli/src/mount_target.rs:72 | `format!("Replayed {} request(s) from the write log of the branch {branch} ({} skipped).", stats.applied, stats.skipped)` |
| 368 | docs/user/roots.md | the branch of this host is not in the store: give the ref | crates/slicefs-cli/src/roots.rs:581 | `is not in the store; give the ref: slicefs root commit` |
| 369 | docs/user/roots.md | no change: the note and the message is not stored | crates/slicefs-cli/src/roots.rs:524 | `eprintln!("note: ref {} has no change since commit {}; the message is not stored", c.id, c.commit);` |
| 370 | docs/user/roots.md | the commit message has at most 65536 bytes | crates/metadata/src/commit.rs:38 | `pub const MAX_MESSAGE: usize = 64 * 1024;` |
| 371 | docs/user/roots.md | the option -m and --message | crates/slicefs-cli/src/cli.rs:588 | `#[arg(short = 'm', long = "message", value_name = "MSG", allow_hyphen_values = true)]` |
| 372 | docs/user/roots.md | an empty message is no message | crates/slicefs-cli/src/roots.rs:558 | `let message = message.filter(` |
| 373 | docs/user/roots.md | --snapshot makes a tag at the printed commit and prints its ID on a second line | crates/slicefs-cli/src/cli.rs:575 | `also makes a tag at the printed commit and prints the ID of the tag on` |
| 374 | docs/user/roots.md | --snapshot also when there was no change | crates/slicefs-cli/src/cli.rs:590 | `/// Also make a tag at the commit that the command prints, also when` |
| 375 | docs/user/roots.md | --name N names the snapshot tag | crates/slicefs-cli/src/cli.rs:594 | `/// A name for the tag of --snapshot (the name rules of root create).` |
| 376 | docs/user/roots.md | the JSON of root commit has ref, commit, new and tag | crates/slicefs-cli/src/roots.rs:487 | `tag: Option<String>,` |
| 377 | docs/user/roots.md | new is true when the command wrote a commit object | crates/slicefs-cli/src/roots.rs:484 | `/// True when this command wrote a commit object for the ref.` |
| 378 | docs/user/roots.md | root keep makes a branch at the last commit of the temp branch with no end time, then deletes the temp | crates/slicefs-cli/src/cli.rs:511 | `Makes the branch NAME (or a branch with the ID of the temporary` |
| 379 | docs/user/roots.md | root keep takes only a temp branch | crates/slicefs-cli/src/roots.rs:327 | `let mut temp = refs.resolve(sel,` |
| 380 | docs/user/roots.md | root keep refuses a temp branch with a live writer | crates/slicefs-cli/src/roots.rs:328 | `if !refs.end_dead(&[&temp])?[0] {` |
| 381 | docs/user/roots.md | the refusal text is held by a writer | crates/metadata/src/names.rs:711 | `#[error("{0} is held by a writer (a mount): unmount it first")]` |
| 382 | docs/user/roots.md | root keep makes the branch from the temp branch by clone_ref | crates/slicefs-cli/src/roots.rs:351 | `let info = refs.clone_ref(&temp, RefKind::Branch, name, now.fresh()?)?;` |
| 383 | docs/user/roots.md | root keep deletes the temp branch | crates/slicefs-cli/src/roots.rs:352 | `refs.delete(&temp).map_err(` |
| 384 | docs/user/roots.md | the journal of a crash on a temp branch is not replayed; keep takes the last commit only | crates/slicefs-cli/src/mount_target.rs:220 | `opens a temporary branch again` |
| 385 | docs/user/roots.md | test: root keep turns a temp branch into a branch | crates/slicefs-cli/tests/temp_branch_tests.rs:349 | `fn root_keep_turns_a_temp_branch_into_a_branch` |
| 386 | docs/user/roots.md | root delete refuses a branch that a live writer has, also with --force | crates/slicefs-cli/src/cli.rs:531 | `A branch that a mount holds is refused, also with `--force`. The last` |
| 387 | docs/user/roots.md | root delete ends a dead lease first | crates/slicefs-cli/src/roots.rs:374 | `if !refs.end_dead(&[&info])?[0] {` |
| 388 | docs/user/roots.md | the last branch needs --force | crates/slicefs-cli/src/roots.rs:380 | `return Err(format!("ref {} is the last branch of the store; delete it with --force", info.id).into());` |
| 389 | docs/user/roots.md | the option --force of root delete | crates/slicefs-cli/src/cli.rs:542 | `/// Delete the last branch.` |
| 390 | docs/user/roots.md | the delete output text | crates/slicefs-cli/src/roots.rs:389 | `Some(n) => print_line(format_args!("deleted {} ({}); last commit {last}", info.id, printable(n)))?,` |
| 391 | docs/user/roots.md | the delete JSON has deleted and last_commit | crates/slicefs-cli/src/roots.rs:362 | `last_commit: String,` |
| 392 | docs/user/roots.md | the engine leaves a tombstone; the name is taken until a collector run frees it | crates/slicefs-cli/src/cli.rs:533 | `taken until a collector run frees it. The command frees no object:` |
| 393 | docs/user/roots.md | root log prints the chain, newest first | crates/slicefs-cli/src/cli.rs:547 | `/// Print the history of a ref: its first-parent chain, newest first.` |
| 394 | docs/user/roots.md | root log line: short hash, time, node, message | crates/slicefs-cli/src/roots.rs:439 | `writeln!(out, "{}  {}  {node}  {msg}", short_hash(&key), utc(c.time))?;` |
| 395 | docs/user/roots.md | the node is 8 hex digits | crates/slicefs-cli/src/roots.rs:437 | `let node: String = c.node[..4]` |
| 396 | docs/user/roots.md | no message shows as - | crates/slicefs-cli/src/roots.rs:438 | `let msg = c.message.as_deref().map_or_else(` |
| 397 | docs/user/roots.md | the end of a chain text | crates/slicefs-cli/src/roots.rs:47 | `pub(crate) const GONE_LINE: &str = "older commits were removed by the collector";` |
| 398 | docs/user/roots.md | a parent whose objects do not read is an error | crates/metadata/src/names.rs:1238 | `is in the store but does not read` |
| 399 | docs/user/roots.md | the JSON of log has commit, time, node, message and gone | crates/slicefs-cli/src/roots.rs:434 | `let row = serde_json::json!({ "commit": key.to_hex(), "time": c.time, "node": node, "message": c.message });` |
| 400 | docs/user/roots.md | root log takes no lock | crates/slicefs-cli/src/cli.rs:556 | `It takes no lock, so it also runs` |
| 401 | docs/user/roots.md | pin add takes a full hash of 66 hex digits or --ref | crates/slicefs-cli/src/cli.rs:605 | `/// Give a full commit hash (66 hex digits) or `--ref`, the ref whose` |
| 402 | docs/user/roots.md | an object hash never takes a prefix | crates/slicefs-cli/src/cli.rs:612 | `/// The full hash of the commit (66 hex digits). An object hash never` |
| 403 | docs/user/roots.md | pin add with a hash takes the first ref whose history has the commit | crates/slicefs-cli/src/pins.rs:80 | `(Some(target), None) => (target, holder_of(&refs, &target)?),` |
| 404 | docs/user/roots.md | no ref has the commit: the message | crates/slicefs-cli/src/pins.rs:41 | `format!("no branch, tag or pin has the commit {} in its history; give the ref with --ref", target.to_hex())` |
| 405 | docs/user/roots.md | a commit that is not whole is refused | crates/metadata/src/names.rs:1148 | `"the commit {} is not whole in the store: {e}"` |
| 406 | docs/user/roots.md | --ttl is a number and one unit s, m, h, d or w | crates/slicefs-cli/src/cli.rs:624 | `/// How long the pin lasts: a number and one unit of s, m, h, d or w` |
| 407 | docs/user/roots.md | the TTL units | crates/metadata/src/names.rs:678 | `'w' => 604_800,` |
| 408 | docs/user/roots.md | the most is 3650 days | crates/metadata/src/names.rs:647 | `pub const MAX_TTL_SECS: u64 = 3650 * 86_400;` |
| 409 | docs/user/roots.md | the store keeps the end time, not the duration | crates/slicefs-cli/src/cli.rs:625 | `(for example 30m, 24h, 7d), at most 3650 days. It is stored as an` |
| 410 | docs/user/roots.md | a pin with no --ttl has no end time | crates/slicefs-cli/src/pins.rs:75 | `None => None,` |
| 411 | docs/user/roots.md | the bad hash message | crates/slicefs-cli/src/pins.rs:59 | `"{} is not a commit hash: a commit hash is 66 hex digits; `slicefs root log --json` shows full hashes, or use --ref",` |
| 412 | docs/user/roots.md | the bad TTL message | crates/slicefs-cli/src/pins.rs:72 | `let secs = parse_ttl(t).map_err(` |
| 413 | docs/user/roots.md | the TTL needs a unit message | crates/metadata/src/names.rs:654 | `#[error("a TTL needs a unit after the number: s, m, h, d or w, for example 24h")]` |
| 414 | docs/user/roots.md | pin add JSON has id, target, expires_at | crates/slicefs-cli/src/pins.rs:27 | `expires_at: Option<u64>,` |
| 415 | docs/user/roots.md | the option --ref of pin add | crates/slicefs-cli/src/cli.rs:618 | `#[arg(long = "ref", value_name = "REF", allow_hyphen_values = true)]` |
| 416 | docs/user/roots.md | the option --name of pin add | crates/slicefs-cli/src/cli.rs:620 | `/// A name for the pin (not empty, no leading `-`, no control` |
| 417 | docs/user/roots.md | the option --ttl of pin add | crates/slicefs-cli/src/cli.rs:628 | `ttl: Option<String>,` |
| 418 | docs/user/roots.md | the pin error prefix on stderr | crates/slicefs-cli/src/main.rs:172 | `eprintln!("slicefs pin error: {e}");` |
| 419 | docs/user/roots.md | pin list prints the pins with the columns of root list | crates/slicefs-cli/src/pins.rs:121 | `e.kind == RefKind::Pin, json)` |
| 420 | docs/user/roots.md | pin list takes no lock | crates/slicefs-cli/src/cli.rs:633 | `/// Takes no lock. When a mount runs, it asks the mount for its refs;` |
| 421 | docs/user/roots.md | pin rm takes only a pin | crates/slicefs-cli/src/pins.rs:103 | `let pin = refs.resolve(sel,` |
| 422 | docs/user/roots.md | pin rm output | crates/slicefs-cli/src/pins.rs:109 | `print_line(format_args!("removed pin {}; commit {}", removed.removed, removed.commit))?;` |
| 423 | docs/user/roots.md | pin rm JSON has removed and commit | crates/slicefs-cli/src/pins.rs:33 | `removed: String,` |
| 424 | docs/user/roots.md | root commit --snapshot works on a mounted branch (test of the snapshot tag of a temp mount) | crates/slicefs-cli/tests/temp_branch_tests.rs:226 | `fn a_temp_mount_can_keep_its_writes_with_a_snapshot_tag` |
| 425 | docs/user/roots.md | a temp mount can start at an older commit | crates/slicefs-cli/tests/temp_branch_tests.rs:256 | `fn a_temp_mount_of_an_older_commit` |
| 426 | docs/user/roots.md | the temp mount finds the holder ref by find_holder | crates/slicefs-cli/src/mount_target.rs:136 | `pub(crate) fn find_holder` |
| 427 | docs/user/roots.md | fork_temp makes the temp branch from the held commit without copying objects | crates/metadata/src/names.rs:992 | `No object is copied` |
| 428 | docs/user/roots.md | a commit that is not the head is checked whole first | crates/metadata/src/names.rs:1115 | `A commit that is not whole, or whose` |
| 429 | docs/user/roots.md | the parent of the temp branch is the ref that had the commit | crates/metadata/src/names.rs:996 | ``from` is the parent of the new ref` |
| 430 | docs/user/roots.md | a clean unmount deletes the temp branch (finish_temp) | crates/slicefs-cli/src/mount_target.rs:216 | `/// End the temporary branch `temp` of a temp mount at its stop (TMP-01).` |
| 431 | docs/user/roots.md | the temp branch is kept when the mount did not end cleanly | crates/slicefs-cli/src/mount_target.rs:239 | `return Err("the mount did not end cleanly".to_owned());` |
| 432 | docs/user/roots.md | the temp branch is kept when the final commit failed | crates/slicefs-cli/src/mount_target.rs:242 | `return Err("the final commit failed".to_owned());` |
| 433 | docs/user/roots.md | test: a failed final commit keeps the temp branch | crates/slicefs-cli/tests/temp_branch_tests.rs:431 | `fn a_failed_final_commit_keeps_the_temp_branch` |
| 434 | docs/user/roots.md | test: a temp mount that did not shut down keeps its branch | crates/slicefs-cli/tests/temp_branch_tests.rs:308 | `fn a_temp_mount_that_did_not_shut_down_keeps_its_branch` |
| 435 | docs/user/roots.md | test: a clean unmount deletes the temp branch and prints its line | crates/slicefs-cli/tests/temp_branch_tests.rs:201 | `fn a_clean_unmount_deletes_the_temp_branch_and_prints_its_line` |
| 436 | docs/user/roots.md | the unmount line text, as temp_end_line makes it | crates/slicefs-cli/src/mount.rs:739 | `TempEnd::Removed { id, commit } => format!("temp branch {id} removed; final commit {}", commit.to_hex()),` |
| 437 | docs/user/roots.md | the unmount line as JSON with final_commit, removed and temp_branch | crates/slicefs-cli/src/mount.rs:737 | `serde_json::json!({ "temp_branch": id.to_string(), "removed": true, "final_commit": commit.to_hex() }).to_string()` |
| 438 | docs/user/roots.md | the unit test that names the page for this text | crates/slicefs-cli/src/mount.rs:2176 | `the text in docs/user/roots.md` |
| 439 | docs/user/roots.md | a kept temp branch prints a note with its end time and the command that keeps it | crates/slicefs-cli/src/mount_target.rs:208 | `"note: temporary branch {} was kept: {why}; the next mount of the commit starts a new one; this one {ends}; keep it, with the writes in its write log on this machine, with: slicefs root keep {} {} --name NAME",` |
| 440 | docs/user/roots.md | killed mount: root keep takes it with no wait (test) | crates/slicefs-cli/tests/temp_branch_tests.rs:585 | `fn root_keep_takes_a_killed_temp_mount` |
| 441 | docs/user/roots.md | killed mount: root delete takes it (test) | crates/slicefs-cli/tests/temp_branch_tests.rs:605 | `fn root_delete_takes_a_killed_temp_mount` |
| 442 | docs/user/roots.md | a live temp mount stays after its end time (test) | crates/slicefs-cli/tests/temp_branch_tests.rs:567 | `fn a_live_temp_mount_stays_after_its_end_time` |
| 443 | docs/user/roots.md | a lease of another machine or with no proof waits for expire (open) | crates/storage-engine/tests/takeover.rs:170 | `fn another_machine_waits_for_expire` |
| 444 | docs/user/roots.md | the machine restart case waits one renew and one poll | crates/storage-engine/tests/takeover.rs:214 | `fn a_restart_waits_one_renew_then_takes_over` |
| 445 | docs/user/roots.md | the mount option --root | crates/slicefs-cli/src/cli.rs:216 | `/// The ref to mount: a branch mounts writable, a tag or a pin` |
| 446 | docs/user/roots.md | a tag or pin mount is read-only with Read-only file system | crates/slicefs-cli/src/cli.rs:217 | `read-only (a write gives "Read-only file system"). A tag mount` |
| 447 | docs/user/roots.md | a tag mount holds its commit, also when the tag is deleted | crates/slicefs-cli/src/cli.rs:218 | `holds its commit, so the collector keeps it while the mount runs,` |
| 448 | docs/user/roots.md | a temp branch is refused with --root: keep it first | crates/slicefs-cli/src/mount_target.rs:187 | `"ref {} is a temporary branch and is not mounted with --root; keep it as a branch first: slicefs root keep {} {} --name NAME",` |
| 449 | docs/user/roots.md | --root with a branch and another --branch is refused | crates/slicefs-cli/src/mount_target.rs:181 | `format!("--root names the branch {} and --branch names {}; give one of them", crate::roots::printable(&info.engine_name), crate::roots::printable(b))` |
| 450 | docs/user/roots.md | a ref that does not exist is refused with cannot mount | crates/slicefs-cli/src/mount_target.rs:174 | `format!("cannot mount {}: {e}"` |
| 451 | docs/user/roots.md | a store that this release can only read refuses --root and --commit --temp | crates/slicefs-cli/src/mount.rs:802 | `needs a store that this release can write; mount a branch with --branch NAME` |
| 452 | docs/user/roots.md | without --root a mount takes the branch of this host and makes it if needed | crates/slicefs-cli/src/mount_target.rs:109 | `/// The branch of this host, or `--branch`: the caller makes it if it is` |
| 453 | docs/user/roots.md | the Ref line of a mount of a tag, a pin or a temp branch | crates/slicefs-cli/src/mount_target.rs:128 | `Some(format!("Ref: {} ({}), {}, {mode}.", info.id, info.name().unwrap_or("-"), info.kind.name()))` |
| 454 | docs/user/roots.md | a thread renews the hold of a tag or a pin mount | crates/slicefs-cli/src/lease.rs:263 | `Self::spawn(cs, name, sink, hold_lost_text)` |
| 455 | docs/user/roots.md | the hold lost text | crates/slicefs-cli/src/lease.rs:231 | `the hold on {name} is lost: reads of data that the collector freed fail with an error; unmount this mount` |
| 456 | docs/user/roots.md | a mount takes ctl/mounted.lock, except a --read-only mount; the second mount is refused with the text | crates/slicefs-cli/src/ctl.rs:216 | `is held by another process: another mount of this store runs on this machine` |
| 457 | docs/user/roots.md | the lock is a file in the host-local ctl folder | crates/slicefs-cli/src/ctl.rs:68 | `MOUNTED_LOCK` |
| 458 | docs/user/roots.md | the option --commit needs --temp and conflicts with --root | crates/slicefs-cli/src/cli.rs:225 | `#[arg(long, value_name = "HASH", requires = "temp", conflicts_with = "root")]` |
| 459 | docs/user/roots.md | the option --temp needs --commit | crates/slicefs-cli/src/cli.rs:230 | `#[arg(long, requires = "commit")]` |
| 460 | docs/user/roots.md | the temp mount takes 66 hex digits | crates/slicefs-cli/src/cli.rs:223 | `/// Mount the commit HASH (66 hex digits) through a new temporary` |
| 461 | docs/user/roots.md | the temp branch has no name | crates/metadata/src/names.rs:999 | `let props = self.new_props(RefKind::Temp, None, BTreeMap::new(), expires, Some(from.id), fresh)?;` |
| 462 | docs/user/roots.md | the end time is TEMP_TTL_SECS after the start | crates/slicefs-cli/src/mount_target.rs:166 | `.fork_temp(commit, &from, Some(now.secs + TEMP_TTL_SECS), now.fresh()?)` |
| 463 | docs/user/roots.md | the mount lock is a lock of the machine; read-only mount takes no ctl lock | crates/slicefs-cli/src/mount.rs:952 | `header::Access::ReadWrite if follow_setup.is_none() => Some(crate::ctl::prepare(store_path)?),` |
| 464 | docs/user/roots.md | the option --read-only | crates/slicefs-cli/src/cli.rs:246 | `#[arg(long, conflicts_with_all = ["root", "commit", "temp", "force_takeover"])]` |
| 465 | docs/user/roots.md | the read-only mount holds its newest commit through a reader | crates/slicefs-cli/src/cli.rs:241 | `read-only, through a reader that holds its newest commit. The` |
| 466 | docs/user/roots.md | the read-only mount takes no lease and writes nothing | crates/slicefs-cli/src/cli.rs:242 | `mount takes no lease and writes nothing, so the writer of the` |
| 467 | docs/user/roots.md | the option --follow-interval and its default of 10 | crates/slicefs-cli/src/follow.rs:58 | `pub const DEFAULT_INTERVAL_SECS: u64 = 10;` |
| 468 | docs/user/roots.md | the option --follow-interval | crates/slicefs-cli/src/cli.rs:255 | `follow_interval: Option<u64>,` |
| 469 | docs/user/roots.md | 0 shows only the commit that the mount opened | crates/slicefs-cli/src/cli.rs:250 | `the commit that the mount opened).` |
| 470 | docs/user/roots.md | one look reads one small record | crates/slicefs-cli/src/cli.rs:250 | `One look reads one small record.` |
| 471 | docs/user/roots.md | a new commit shows within the interval and the attribute cache time of one second | crates/slicefs-cli/src/cli.rs:253 | `SECS seconds and the attribute cache time of one second.` |
| 472 | docs/user/roots.md | an open file or folder keeps its commit | crates/slicefs-cli/src/cli.rs:251 | `A file that is open keeps reading the commit that it was opened` |
| 473 | docs/user/roots.md | a following mount opens files with direct I/O | crates/slicefs-cli/src/fuse_callbacks.rs:349 | `let open_flags = if fs.is_following() { FopenFlags::FOPEN_DIRECT_IO } else { FopenFlags::empty() };` |
| 474 | docs/user/roots.md | the mount refuses a branch with no commit | crates/slicefs-cli/src/follow.rs:237 | `has no commit; a read-only mount shows a commit, so the writer must make one first` |
| 475 | docs/user/roots.md | --follow-interval needs --read-only | crates/slicefs-cli/src/mount.rs:770 | `--follow-interval needs --read-only: a mount that writes does not follow another commit` |
| 476 | docs/user/roots.md | --read-only cannot go with --root, --commit, --temp or --force-takeover | crates/slicefs-cli/src/mount.rs:773 | `--read-only mounts a branch (--branch NAME); it cannot be used with --root, --commit, --temp or --force-takeover` |
| 477 | docs/user/roots.md | a deleted branch keeps the last commit and prints one note | crates/slicefs-cli/src/follow.rs:247 | `format!("branch {branch} has no commit now; the mount keeps the last commit that it has")` |
| 478 | docs/user/roots.md | the option --force-takeover takes the branch at once | crates/slicefs-cli/src/cli.rs:239 | `force_takeover: bool,` |
| 479 | docs/user/roots.md | the old writer loses the data that no commit has | crates/slicefs-cli/src/cli.rs:235 | `that no commit has; its next commit fails. Without this option, a` |
| 480 | docs/user/roots.md | expiry: a pin and a temp branch can have an end time | crates/slicefs-cli/src/expiry.rs:4 | `has an end time` |
| 481 | docs/user/roots.md | expiry: a branch and a tag of a user have no end time and are never swept | crates/slicefs-cli/src/expiry.rs:8 | `//! no end time and are never swept.` |
| 482 | docs/user/roots.md | expiry only lists pins and temp branches | crates/slicefs-cli/src/expiry.rs:68 | `let listed = refs.list(&[RefKind::Pin, RefKind::Temp])?;` |
| 483 | docs/user/roots.md | the pass runs at the start of each command that changes refs | crates/slicefs-cli/src/roots.rs:237 | `let report = expiry::sweep(&refs, now.secs)?;` |
| 484 | docs/user/roots.md | the pass runs at the start of a writable mount | crates/slicefs-cli/src/mount.rs:1002 | `crate::content::ref_map(store_path).map_err(` |
| 485 | docs/user/roots.md | the pass runs in slicefs gc | crates/slicefs-cli/src/gc.rs:131 | `let report = crate::expiry::sweep(&refs, now)` |
| 486 | docs/user/roots.md | the pass deletes a ref whose end time is now or earlier | crates/slicefs-cli/src/expiry.rs:87 | `e.props.expires.is_some_and(` |
| 487 | docs/user/roots.md | the pass deletes by name | crates/slicefs-cli/src/expiry.rs:104 | `match refs.delete(e) {` |
| 488 | docs/user/roots.md | a mounted expired ref stays with a note | crates/slicefs-cli/src/expiry.rs:100 | `report.notes.push(format!("note: expired ref {} ({name}) stays: it is mounted", e.id));` |
| 489 | docs/user/roots.md | a dead lease is ended first so the pass deletes the temp branch | crates/slicefs-cli/src/expiry.rs:89 | `// (a killed mount of this machine) is ended, any other lease counts as live.` |
| 490 | docs/user/roots.md | the pass note for a removed ref | crates/slicefs-cli/src/expiry.rs:106 | `report.notes.push(format!("note: removed expired ref {} ({name})", e.id));` |
| 491 | docs/user/roots.md | the clock-behind note | crates/slicefs-cli/src/expiry.rs:80 | `"note: expiry skipped: the clock ({}) is behind the newest ref of this store ({}); ended refs stay until the clock passes it",` |
| 492 | docs/user/roots.md | the newest creation time is the clock check | crates/slicefs-cli/src/expiry.rs:77 | `let newest = listed.iter().filter(` |
| 493 | docs/user/roots.md | a damaged note never ends | crates/slicefs-cli/src/expiry.rs:71 | `"note: ref {} has a note that does not read ({}); it never ends",` |
| 494 | docs/user/roots.md | create, clone, delete, pin add and pin rm need no mount | crates/slicefs-cli/src/roots.rs:7 | `they run beside a mount and a second machine sees the change at once.` |
| 495 | docs/user/roots.md | only root commit goes through the mount | crates/slicefs-cli/src/ctl.rs:100 | `Commit { sel: Option<String>, message: Option<String>, snapshot: bool, name: Option<String> },` |
| 496 | docs/user/roots.md | the mount holds the writer of its branch, so a commit goes through it | crates/slicefs-cli/src/roots.rs:16 | `is the one command that needs the mount` |
| 497 | docs/user/roots.md | the slicefs gc steps: the expiry pass first | crates/slicefs-cli/src/gc.rs:15 | `//! 2. Run the expiry pass (PIN-02): delete each pin and each temporary branch` |
| 498 | docs/user/roots.md | gc ends the lease of each branch whose writer is dead on this machine, by the proof of the same boot only (end_dead_now) | crates/slicefs-cli/src/gc.rs:168 | `if let Err(e) = refs.end_dead_now(&leased) {` |
| 499 | docs/user/roots.md | gc runs rounds until one does nothing and --for seconds more | crates/slicefs-cli/src/collector.rs:80 | `/// `stay` more (a round that does nothing waits `Tuning::poll` first). Each` |
| 500 | docs/user/roots.md | the round line | crates/slicefs-cli/src/collector.rs:68 | `"gc: freed {} packs, {} bytes; copied {} bytes; expired {}; names freed {}; damaged {}; missing {}",` |
| 501 | docs/user/roots.md | --grace is the time between the choice of a pack and its delete; default 0 | crates/slicefs-cli/src/cli.rs:316 | `/// Seconds between the choice of a pack and its delete. A reader with` |
| 502 | docs/user/roots.md | the option --grace | crates/slicefs-cli/src/cli.rs:319 | `grace: u64,` |
| 503 | docs/user/roots.md | the option --name-grace default 24 hours on the clock of the process | crates/slicefs-cli/src/cli.rs:322 | `default_value_t = 24 * 60 * 60)]` |
| 504 | docs/user/roots.md | a new process starts the name count again | crates/storage-engine/src/collect.rs:613 | `Another process counted: this one starts again` |
| 505 | docs/user/roots.md | the option --for | crates/slicefs-cli/src/cli.rs:326 | `#[arg(long = "for", value_name = "SECS", default_value_t = 0)]` |
| 506 | docs/user/roots.md | gc takes no lock and is safe beside mounts | crates/slicefs-cli/src/cli.rs:308 | `command takes no lock: it is safe beside mounts of this and of other` |
| 507 | docs/user/roots.md | a busy collector skips the round with the note | crates/slicefs-cli/src/collector.rs:30 | `pub const BUSY_NOTE: &str = "gc: another collector runs; this round is skipped";` |
| 508 | docs/user/roots.md | the exit status is 1 when a pack does not read or a live object has no pack | crates/slicefs-cli/src/gc.rs:152 | `return Err(format!("gc: {} packs do not read and {} live objects have no pack: run slicefs scrub", total.damaged, total.missing).into());` |
| 509 | docs/user/roots.md | the mount runs the collector thread only when it writes and --gc-interval is not 0 | crates/slicefs-cli/src/mount.rs:982 | `let collector_store = if mount_writable && args.gc_interval_secs != 0 {` |
| 510 | docs/user/roots.md | the option --gc-interval default 0 | crates/slicefs-cli/src/cli.rs:157 | `gc_interval: u64,` |
| 511 | docs/user/roots.md | a pin keeps its commit | crates/storage-engine/src/collect.rs:781 | `Some((Tag::Live(c), _)) => Some(c),` |
| 512 | docs/user/roots.md | a crash leaves a journal that the next mount of the branch replays | crates/slicefs-cli/src/mount.rs:916 | `let recovered = recover_pending(store_path, &io, &log, &state, &opts)?;` |
| 513 | docs/user/roots.md | exit status: a closed stdout ends with code 0 | crates/slicefs-cli/src/main.rs:151 | `if roots::is_broken_pipe(&*e) {` |
| 514 | docs/user/roots.md | exit status 1 on an error | crates/slicefs-cli/src/main.rs:39 | `std::process::exit(1);` |
| 515 | docs/user/roots.md | exit status 2 for a wrong command line (clap) | crates/slicefs-cli/src/cli.rs:39 | `#[derive(Parser, Debug)]` |
| 516 | docs/user/roots.md | the temp mount is refused when no ref has the commit | crates/slicefs-cli/src/mount_target.rs:162 | `format!("cannot mount the commit {}: no branch, tag or pin has it in its history (a commit hash is a commit, not a tree or a file)", commit.to_hex())` |
| 517 | docs/user/roots.md | the mount option --store names the store | crates/slicefs-cli/src/cli.rs:105 | `Mount a SliceFS store at the given mountpoint.` |
| 518 | docs/user/roots.md | a clean unmount by SIGTERM, SIGINT or SIGHUP ends the session and runs destroy | crates/slicefs-cli/src/mount.rs:1312 | `SIGTERM, SIGINT and SIGHUP` |
| 519 | docs/user/roots.md | a mount of a tag or a pin has write access to the store and takes the ctl lock; only a branch follow mount does not | crates/slicefs-cli/src/mount.rs:952 | `header::Access::ReadWrite if follow_setup.is_none() => Some(crate::ctl::prepare(store_path)?),` |

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/refs-overview.md | new | yes | ok |
| docs/design/refs.md | new | yes | ok |
| docs/design/registry.md | stub | yes | ok |
| docs/user/roots.md | rewritten; the gc step 2 (fix/lease-row1-only) | yes | ok |
| README.md | paragraph | yes | ok |
| docs/user/limits.md | paragraph; later the engine model (docs/41-stale); the #170 bullet and #141 (docs/41-close-2) | yes | ok |
| docs/user/scrub.md | reworded (41-21, 41-23 text; one hold sentence); later the GC part (docs/41-stale); the `saturated_blocks` row (docs/41-close-2) | yes | ok |
| docs/design/storage-many-writers.md | reworded (41-21 bullet, #355, #358 parts); row 1 only for the collector and gc (fix/lease-row1-only) | yes | ok |

`yes` means: the skill was called and its rules were applied by hand (see "The af:plain pass"). `ok` means `scripts/docs-check.py same-facts DRAFT FINAL` exited 0. The `limits.md` row is a deletion of the words `How long a request waits` from one sentence (the link stays); `same-facts` is the diff (no word is added). The README row was checked with `same-facts` on its three texts (draft against the lines of the README).

Later pass (branch `docs/41-plain`): `limits.md`, `scrub.md`, `roots.md`, `refs-overview.md` and the 41-21, #355 and #358 parts of `storage-many-writers.md` went through `af:plain` again, wording only. Each page passed `same-facts` against its draft. `scrub.md` got one new fact: a hold has a lease record and a lock file `lease+<id>.lock`, and scrub removes both at the end.

Stale pass (branch `docs/41-stale`): the old-model text of `scrub.md` and `limits.md` now describes the engine model. `scrub.md`: the GC part (no `gc --full`, no `GC mark` error; a copy checks the hash of each object, so GC never copies a bad record; the `unreadable` error of `collect.rs`; exit 1 on a damaged pack or a missing live object). `limits.md`: store format 10; the replay of the journal of the branch; refs are one record each, with no ref limit (the registry numbers are gone); `mounted` comes from the lease; only `root commit` goes through the mount; the branch of this host in place of a default branch; the end time of a temp branch. Each page went through `af:plain` and passed `same-facts` against its draft. `docs-check.py stale` counts 0 for both pages. Row 427 now cites the new comment of `fork_temp` (`names.rs:978`).

Close pass (branch `docs/41-close-2`): two claims were false for the engine model. `scrub.md`: the `saturated_blocks` row said that GC never removes such blocks. The collector of the engine marks what the live roots, tags and pins reach and does not read refcounts (`collect.rs` `mark`; a leaf of the refcount map names no object, `kinds.rs`), so the row now says that GC removes a block when no file or ref uses it. `limits.md`: the #170 bullet named a write-behind of the write log (8 MiB, 24 MiB, a 40 MB/s result). The segment writer that had it is gone, and the journal (`storage/src/journal.rs`) has none, so the bullet now says that, and the busy store is the 10 s wait for an upload slot (`Tuning::slot_wait`). The #141 bullet is removed: the index merge left with the old chunk index (INT-02). Both texts went through `af:plain` and passed `same-facts` against the draft.

## Self-Check

- Files exist: `docs/user/roots.md`, `docs/user/refs-overview.md`, `docs/design/refs.md`, `docs/design/registry.md` (7 lines) and `scripts/docs-check.py`.
- Commits `b2058e7`, `d2a305b`, `64a9d09` and `69cfd49` are in `git log` (checked with `git merge-base --is-ancestor`).
- Checks at the head `69cfd49` (`python3 -I scripts/docs-check.py`): `selftest` ok; `pages` ok for the four pages and the README; `pages --no-stale` ok for the stub; `facts` ok with 235 rows for `roots.md`, 127 for the overview, 147 for `refs.md` and 4 for the stub; `inbound` ok; `summary` ok. `git diff --name-only origin/develop...HEAD` lists only `docs/`, `README.md`, `scripts/docs-check.py` and `.planning/`.

## Self-Check: PASSED
