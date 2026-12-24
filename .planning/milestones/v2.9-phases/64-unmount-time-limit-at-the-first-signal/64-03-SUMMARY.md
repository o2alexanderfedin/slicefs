---
phase: 64-unmount-time-limit-at-the-first-signal
plan: 03
subsystem: signals
status: complete
tags: [signals, unmount, fskit, fuse-t, docs]
requires:
  - "64-01: store_host::stop_all, the late line (signals::late_text)"
  - "64-02: force_after_limit (macOS forced unmount, then end_own_server), the key mount.unmount_limit"
provides:
  - "fuset_watch: a volume is gone only when the kernel list of mounts (vfs.generic.vfsidlist) no longer has its fsid"
  - "multi-mount.sh signal-limit: FSKit round 8 (signal-busy-limit) with its own CI step"
  - "docs: help of mount, commands.md, config.md (key row + paragraph), troubleshooting.md (F55, F52 rewritten), README.md, install.md"
affects: [phase 65 (release notes: the watcher fix also covers a failed `slicefs unmount` of a busy macOS mount)]
tech-stack:
  added: []
  patterns:
    - "macOS: getfsstat hides a mount while an unmount of it runs; confirm a miss with sysctl vfs.generic.vfsidlist by fsid"
key-files:
  created: []
  modified:
    - crates/slicefs/src/fuset_watch.rs
    - scripts/macos-mount-test/multi-mount.sh
    - .github/workflows/macos-mounts.yml
    - crates/slicefs-cli/src/cli.rs
    - docs/user/commands.md
    - docs/user/config.md
    - docs/user/troubleshooting.md
    - docs/user/troubleshooting.facts
    - docs/user/README.md
    - docs/user/install.md
decisions:
  - "The FUSE-T unmount watcher takes a volume as gone only when the kernel list of mounts (sysctl vfs.generic.vfsidlist) no longer has its file system id; getfsstat alone hides a mount while a failed unmount of a busy volume runs. When the sysctl fails, the mount table alone decides, as before."
metrics:
  duration: about 25 min (14:04 to 14:29 UTC)
  completed: 2026-12-22
estimate:
  tokens: 140000
  tasks: 3
actuals:
  tokens: 9000
  tasks: 3
  commits: 6
plan_head_before: bf67eba121f866de1cdd75c66a46c64c9eea0a12
plan_head_after: 263e84ee8a4215ed1bf5e160676d3e401b0c126d
---

# Phase 64 Plan 03: FSKit check of the unmount limit, and the user docs Summary

On macOS FSKit, a busy joined mount now ends after the unmount limit through the forced unmount, with its final commit, and the process exits in about 3 s with a limit of 2 s. The first FSKit run found a real bug: the FUSE-T unmount watcher ended the server of a busy volume when a soft unmount of it failed. The cause was found and fixed (see below). The help of `slicefs mount`, the commands page, the config page, the troubleshooting page with its fact table, the guide README and the Docker stop on the install page now state the rule of Phase 64, the default limit of 5 s and the key `mount.unmount_limit`.

## Tasks

| Task | Name | Commit |
|---|---|---|
| fix | The FUSE-T watcher keeps a volume that a failed unmount hides | aeae9733 |
| 1 | FSKit round 8 as the mode `signal-limit`, its CI step | 4e34f841 |
| 2 | Help of mount, commands.md, config.md | f26bdb46 |
| 3 | troubleshooting.md + F55, README.md, install.md | 665fb970 |
| fix | The limit sentences of the guide README come before the later-mount sentence | 263e84ee |

## The FSKit bug, and its cure (commit aeae9733)

First run of `signal-limit` (debug binary, FUSE-T 1.2.9): FAIL, `limit stop time: 1522 ms`. B ended at about 1.3 s with no late line, and in a traced run the volume of B stayed mounted with no server after the exit.

What happened, from a run with logging wrappers for `umount` and `diskutil` (run 61108):

- `umount <B>` rc=1 `Resource busy`, as expected (the holder has `f.bin` open).
- About 200 ms later, the log of A has `[unmount-watch] <B> is unmounted; ending FUSE-T server pid ...`, but B is still mounted.
- Each later `umount <B>` gives `Connection reset by peer`. The session of B ends at once (no late line), and the volume stays as a dead entry.

Cause, measured with a small C probe that polls `getfsstat` every 0.5 ms during busy unmounts of a single FSKit mount (no signal): `getfsstat` returned the table with the volume missing for a few ms inside each failed `umount` (for example `n=9 ... found=0`, 3 ms later `n=10 ... found=1`). XNU skips a mount in `getfsstat` while an unmount of it runs, also an unmount that then fails with EBUSY (about 60 ms on FSKit). The watcher polls every 50 ms, so it sometimes saw the volume as gone and killed its server. The signal stop tries a busy mount every 200 ms, so this happened in most runs. It also predates Phase 64: one failed `umount` or `slicefs unmount` of a busy macOS mount could do the same (probe3 showed it with no signal).

Proof of the cure: in the same probe, `sysctl vfs.generic.vfsidlist` (the kernel list of mount ids) still had the fsid at all 16 misses of `getfsstat` during the busy tries, and lost it only after the real `diskutil unmount force` ended (957 misses after it, all absent from the list).

Cure: the watcher remembers the fsid of the volume when it first sees it. When the table does not show the volume, the watcher takes it as gone only when the kernel list no longer has that fsid. When the sysctl fails, the table alone decides, as before. No wait, poll or bound changed.

Tests: `fuset_watch::tests::the_kernel_list_of_mounts_has_the_id_of_the_root` (real sysctl: the fsid of `/` is listed, an unused id is not) and `fuset_watch::tests::a_volume_hidden_by_a_failed_unmount_is_still_mounted` (the decision, with an injected list). These did not compile before the change (RED by absence; no failing run of the old watcher logic in a unit test, the FSKit runs above are the failing evidence).

## FSKit results (this Mac, FUSE-T 1.2.9, debug binary)

- **Round 8, mode `signal-limit`: PASS** (no SKIP). Two runs after the fix, both `RESULT signal-limit-fskit: PASS` with `ok` at every step:
  - run 1: limit stop time **2810 ms** (signal to the end of A), whole mode 11 s.
  - run 2: limit stop time **3034 ms**.
- The late line from the log of A (run 1): `Signal 15: <run>/busy-b-2532 did not unmount in 2 s. Its FUSE session stops now, and its final commit follows. Programs with open files in it get I/O errors.` The run folder is under the scratch area and resolved with `pwd -P`, so the canonical point is the same path.
- Log of A in run 1, in order: the signal line; A unmounts and its watcher ends its server; A's final commit; the late line of B; `[unmount-watch] <B> is unmounted` (after the forced unmount, about 1.6 s after the late line); B's final commit; `SliceFS unmounted.`. The path that ended B was `diskutil unmount force`, not `end_own_server`.
- `diskutil unmount force` on a busy live FSKit volume, measured by hand under `timeout 60`: **441 ms** (rc 0). It fits the 2 s of `FORCE_LIMIT`. No bound was changed.
- **Default mode (rounds 1-7): `RESULT multi-mount-fskit: PASS`, `EXIT 0`** (background run, `timeout 1500`, on the fixed binary).
- After every run, `mount | grep scratchpad/work` was empty. During the diagnosis (before the fix), three dead volumes stayed (two from the bug, one from a probe); I removed them with `diskutil unmount force` (about 300-420 ms each). In one pre-fix run, the cleanup trap's own `diskutil unmount force` failed (rc 1) on such a dead volume. With the fix, no dead volume was left.

## Other checks

- `cargo test -p slicefs --lib -- fuset_watch::`: 6 passed. `cargo test -p slicefs --lib`: 700 passed.
- clippy `-p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0.
- `scripts/time-inventory.sh --gate`: exit 0.
- `docs-check.py commands target/debug/slicefs`: ok. `pages` (the five changed docs pages and README.md): ok. `index`: ok. `facts` (troubleshooting, 52 rows; reporting-bugs, 18 rows): ok (only old line-hint notes of other rows).
- Plan greps: `signal-busy-limit` in the script, one "Signal limit check (fskit)" step, "Multi-mount check (fskit)" keeps `timeout-minutes: 24`, the 1400 s sum line stays, F55 once, the old Docker sentence and the E3 sentence of the help are gone.
- Linux: not run in this plan. The fix is macOS only (`fuset_watch` is `cfg(target_os = "macos")`); the docs changes do not touch Linux code.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| crates/slicefs-cli/src/cli.rs | help text of `slicefs mount` (signal paragraph) | yes | ok |
| docs/user/commands.md | made from the help (`commands --write`) | yes | ok |
| docs/user/config.md | key row + paragraph of `mount.unmount_limit` | yes | ok |
| docs/user/troubleshooting.md | new subsection (late line), rewritten busy subsection | yes | ok |
| docs/user/troubleshooting.facts | rows F52 (claim, line hint) and F55; table cells and source literals, not prose: not sent through af:plain | no | n/a (the facts check passed) |
| docs/user/README.md | signal paragraph | yes | ok |
| docs/user/install.md | "Known limits" bullet of the Docker stop | yes | ok |
| docs/design/unsafe-review.md | review fixes: the `mount_table` entry and the new `mount_ids` entry (count line 2: not prose) | yes | ok |

## Deviations from Plan

1. **[Rule 1 - Bug] The FUSE-T watcher fix (crates/slicefs/src/fuset_watch.rs, commit aeae9733).** The plan's step 9 allows a fix in the code of 64-02 (fuset_watch.rs). The cause is a kernel behavior that the watcher did not handle: see above. It is not the "known case" of the plan (`diskutil unmount force` too slow); that case did not occur (441 ms).
2. **Holder wait.** Round 8 waits up to 5 s for a marker file that the holder writes after it opened `f.bin`, so the signal cannot come before the file is open. The sum of the mode includes these 5 s: 320 s + 20 s of the EXIT trap = 340 s, so the CI step has 6 min (the plan said 335 s; the difference is these 5 s).
3. **Stop time in ms.** `date` of macOS has no `%N`, so the script measures with `perl -MTime::HiRes` (the plan said `date +%s`). The check is 2000-10000 ms.
4. **Extra checks in round 8**, as in the Linux check: exactly one late line, and `mounted "$MA"` is false too.
5. **Order in the docs.** As the correction of 64-02 says, the docs give the code's order: the late line, then the step after the limit (lazy unmount on Linux, forced unmount on macOS), then the session stop.
6. **ROADMAP.** Phase 63 (merged in #755) is marked complete with its plan list, as asked by the orchestrator.
7. **Commit guard.** The generic executor guard allows only `agent-*` worktree branches. The launcher named `gsd/phase-64-unmount-limit` (not protected), as for 64-01 and 64-02. No re-home.

## Notes

- **ADR 0002 is not changed.** docs/design/adr/0002-composition-root.md already lacks `run_dir` in its key table; docs/user/config.md is the reference of the keys.
- **#608 is fixed by this phase** (a busy mount in Docker now gets its last commit within the 10 s stop timeout). It is not closed here; install.md keeps the link as the issue of the old behavior.
- **Flake rule:** the watcher bug was seen in the first FSKit run and is fixed in this plan (aeae9733), with the cause measured. No GitHub issue was filed: the fix is in this branch, and this agent must not push. The orchestrator can file one if the owner wants the old `slicefs unmount` effect tracked for v2.8.0 notes.
- **Open item, checked by hand: the stop workers still read the bare mount table.** On macOS, `unmount::in_mount_table` is still `getfsstat` only. `unmount_or_gone_within` counts `Some(false)` as unmounted, and `force_after_limit` calls `end_own_server` only on `Some(true)`. Round 8 cannot hit the hidden-mount window there, because only the store process unmounts B, and each read comes after its own `umount` returned. A second unmounter of the same mount could open the window (for example a signal to the whole process group). I checked that case by hand: round 8 with `kill -TERM "$PA" "$PB"` together, 3 runs under `timeout 120`: each run PASS, B status 0, A ended in 2811, 2818 and 2813 ms, one late line, no mount point left, `mount | grep scratchpad/work` empty. Not changed in this plan; a later change can use the fsid rule of the watcher in `in_mount_table` too.
- Coverage: not measured. `mounted_fsid`, `fsid_listed` and `still_mounted` have unit tests; the watcher loop change has no unit test of its own (it runs in the FSKit check).

## Known Stubs

None.

## Threat Flags

None. T-64-10: `docs-check.py pages` ok; the docs use placeholders in angle brackets. T-64-11: round 8 uses fresh mount names in a new run folder; `cleanup` ends the holder by pid with no wait, then force-unmounts each mount point and ends each recorded pid. The new sysctl read is read-only and takes no input from outside.

## Self-Check: PASSED

- FOUND: commits aeae9733, 4e34f841, f26bdb46, 665fb970, 263e84ee in HEAD; 6 commits from the ledger bf67eba1 (the summary commit 2278ce70 included)
- FOUND: scripts/macos-mount-test/multi-mount.sh (`signal-busy-limit`), docs/user/config.md (`mount.unmount_limit`), docs/user/troubleshooting.facts (`| F55 ` once), crates/slicefs/src/fuset_watch.rs (`fn fsid_listed`)

## State updates

- `roadmap.update-plan-progress 64`: 3/3 plans executed. The checkbox of Phase 64 stays open for the phase verification.
- Phase 63 marked complete in ROADMAP.md (checkbox, 1/1 plans, plan list), and the v2.9 row of the progress table counts 4 plans.
- `requirements.mark-complete SIGU-01 SIGU-02 SIGU-03`: done (plans 64-01, 64-02 and 64-03 together cover them).
- `state.record-metric`, `state.add-decision` (one decision), `state.record-session`: done. `state.advance-plan`: refused (`plan_position_unreadable`), `state.update-progress`: skipped (no `Progress:` line), as in 64-01 and 64-02.

## Review fixes

The findings of 64-REVIEW.md (1 critical, 3 warnings, 4 info) are fixed. 64-REVIEW.md has a line for each finding.

Commits:
- 20cae94d fix(64): the stop workers use the fsid rule of the watcher on macOS (CR-01, WR-01, IN-01, IN-02, IN-04)
- ce938318 fix(64): a mount whose stop worker cannot start is stopped on the stop thread (WR-02, IN-03 indent)
- 1102acc9 docs(64): the doc comment of stop_text says who prints which form (IN-03)
- a1e9fe1b test(64): the Linux signal rounds wait for the holder before the signal (WR-03)
- 1086a9ac docs(64): unsafe review entries of the two kernel reads of fuset_watch
- bdda995d docs(64): line hints of F52 and F55 after the stop_text comment
- 38be36dd fix(64): no panic when a stop thread cannot start a reader; the client keeps the table rule

What changed:
- macOS: the stop workers use the rule of the watcher. The open item of this summary ("the stop workers still read the bare mount table") is closed. The stop reads the fsid before the first unmount. A mount is gone only when getfsstat does not show it and vfsidlist does not have the fsid. With no fsid, a mount is gone only when no volume is hidden. When a table cannot be read, the mount counts as busy, and the force step then ends the FUSE-T server. `slicefs unmount` is unchanged. The one try of a joined client keeps the bare table: at a signal to the process group, the store's own unmount hides the volume, and the fsid rule would make the client print the busy line for a mount that then unmounts.
- A host that always hides a volume from getfsstat (one that is in vfsidlist but not in the table) makes a mount whose fsid was never read count as busy. It then ends through the late line and the force step (bounded). On this Mac, both tables had the same 9 ids (a C probe); no logic was added for that case.
- WR-02: when a worker thread cannot start, the stop thread tries that mount every poll until the limit. Then it names the mount, forces it with the rest of the bound, and stops its session. If more than one mount has no thread, their forces run one after another and share the time to the bound. `stdout_within` starts its threads with `thread::Builder`; when no thread can start, the program counts as not started and nothing panics (38be36dd).
- IN-01: `stdout_within` bounds the exit after stdout EOF. The time-inventory row of `stdout_within` lists the new `Instant::now` and `thread::sleep(REAP_POLL)` hits (class other-process).

Results (at 38be36dd, the last code commit, unless a line says other):
- `cargo test -p slicefs --lib`: 707 passed (also at 1086a9ac).
- `cargo test -p slicefs-cli --test signal_tests`: 1 passed.
- clippy `-p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0.
- `scripts/time-inventory.sh --gate`: exit 0; `--self-test`: ok. `scripts/safety/unsafe-count.sh`: ok (it failed before 1086a9ac).
- `docs-check.py commands target/debug/slicefs`: ok. `pages` (README, commands, config, install, troubleshooting, unsafe-review): ok. `facts` (troubleshooting, 52 rows): ok. The only note is the old line hint of F49.
- Linux, at 38be36dd: `cargo check -p slicefs -p slicefs-cli --all-targets` in the Docker image: exit 0, no warning in SliceFS code. The image has no clippy, so Linux clippy did not run.
- Linux, at a1e9fe1b (before 38be36dd): `scripts/docker-linux-test/run.sh multi-mount`: `RESULT multi-mount: PASS`, EXIT 0. The new `limit-holder-ready` and `second-holder-ready` steps passed. The limit stop time was 2520 ms. The Linux build had no new warning.
- FSKit (this Mac, debug binary), at 1086a9ac (before 38be36dd): `multi-mount.sh signal-limit` once, with a fresh work folder and `timeout 400`: `RESULT signal-limit-fskit: PASS`, no SKIP. The limit stop time was 3034 ms, with one late line for B and no mount point left. The forced unmount ended B (watcher line `is unmounted`); `end_own_server` was not needed.
- 38be36dd changed only the thread starts of `stdout_within` (no change when a thread starts) and the joined client's one try (back to the code that these runs had before the review fixes). The Linux and FSKit rounds were not run again.
- Not done: the extra CI rounds that the review suggests (round 8 with `kill -TERM "$PA" "$PB"`, and with the default limit). The task did not ask for them.
