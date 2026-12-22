---
phase: 61-several-mounts-2
plan: 11
subsystem: host places, config, ctl spool, mount start, two-machine driver, docs
tags: [several-mounts, R8, MULTI-07, s3, run-dir, af:plain]
status: complete
requires:
  - phase: 61-10
    provides: the phase branch with the FSKit rounds
provides:
  - the key run_dir (SLICEFS_RUN_DIR, no flag) and its command-line default ($XDG_STATE_HOME/slicefs, else $HOME/.local/state/slicefs)
  - HostPlaces::ctl_dir of a URL store keyed by the store location and the normalized S3 endpoint, the same for every --local-dir
  - ctl::check_old_place (the read path of the v2.7.0 place) and ctl::NO_RUN_DIR_NOTE
  - two-machine.sh step s3-one-store-process and SLICEFS_RUN_DIR for every guest step
affects: [61-12, 61-13]
actuals:
  tokens: 13752
  tasks: 3
  commits: 3
plan_head_before: 1ce272a65882e429f8d60a8cf44ebbff334be6f7
plan_head_after: 83c518242135be881c60cc1f81d98ea7188e5804
tech-stack:
  added: []
  patterns:
    - "The CLI loader fills the default of a path key from HOME/XDG_STATE_HOME of the env it is given; the library builder stays empty, so library tests need no isolation"
    - "A key with no flag has arg NO_FLAG; the flag loop of the loader skips it"
key-files:
  created: []
  modified:
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/config.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/src/config_file.rs
    - crates/slicefs-cli/src/cmd/mount.rs
    - crates/slicefs-cli/tests/s3_front_tests.rs
    - crates/slicefs-cli/tests/store_spec_tests.rs
    - scripts/docker-linux-test/two-machine.sh
    - docs/user/config.md
    - docs/user/limits.md
    - docs/user/roots.md
    - docs/user/README.md
    - docs/user/troubleshooting.md
    - docs/user/troubleshooting.facts
    - docs/design/store-format.md
decisions:
  - "The file key and the variable follow the rule of the other host keys (local_dir, SLICEFS_LOCAL_DIR): run_dir and SLICEFS_RUN_DIR; the field is HostConfig::run_dir (host.run_dir of the decision)"
  - "The ctl/ digest key is home_key, a 0 byte, then the endpoint with the scheme and host in lower case and no trailing /; no endpoint (AWS) adds nothing"
  - "prepare and ensure_dir make the run folder and the store folder (mode 0700, recursive) only when ctl/ is in the run folder; the old place keeps the old rule (the journal folder is made by the store open)"
  - "With no run folder a mount of a URL store prints NO_RUN_DIR_NOTE once, before the role choice"
metrics:
  duration: about 70 min (wall time, the Docker runs included)
  completed: 2026-12-22
---

# Phase 61 Plan 11: ctl/ of an s3:// store in the run folder of the user (R8) Summary

The `ctl/` folder of a store at a URL is now `<run folder>/store-<digest>/ctl`, where the digest covers the store location (scheme, bucket, prefix) and the normalized S3 endpoint. It no longer depends on `--local-dir`, so every mount and command of one `s3://` store on one machine finds one store process: a second mount with another `--local-dir` joins it, and the D3 check refuses it with the existing message (`--local-dir: the store process has /local, this mount has /local2`). The run folder is the new key `run_dir` (`SLICEFS_RUN_DIR`), else `$XDG_STATE_HOME/slicefs`, else `$HOME/.local/state/slicefs` (the same rule on Linux and macOS; macOS normally has no `XDG_STATE_HOME`, so `~/.local/state/slicefs`). With none of them (a service), `ctl/` stays in the journal folder of `--local-dir` as in v2.7.0 and the mount prints a note. A live lock of an older release in that old place refuses the mount. The journals stay in `--local-dir`; nothing goes into the shared store; format 11, ctl schema 1 and JSON schema 2 are unchanged.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | `ctl/` of a URL store keyed by the store, in the run folder | 497aa284 | app.rs, config.rs, ctl.rs, mount.rs, config_file.rs, cmd/mount.rs |
| 2 | No test writes into the state folder; one store process on the S3 emulator | b5e63dc3 | s3_front_tests.rs, store_spec_tests.rs, two-machine.sh |
| 3 | The docs of the run folder, through af:plain | 83c51824 | config.md, limits.md, roots.md, README.md, troubleshooting.md, troubleshooting.facts, store-format.md |

## Tests

| Test | Result |
|---|---|
| `app::tests::the_ctl_folder_of_a_url_store_is_keyed_by_the_store_not_by_the_local_dir` | pass: `s3://b/p` with l1, l2 and none is one path under the run folder (`store-...`/`ctl`); `s3://b/q`, another port of the endpoint: another path; `HTTP://127.0.0.1:9000/` = `http://127.0.0.1:9000`; a folder store keeps `<store>/ctl`; no run folder: the journal folder |
| `mount::tests::a_mount_of_a_url_store_with_another_local_dir_joins` | pass: `prepare` with l1 makes run, store folder and `ctl` with mode 0700; `choose_role` with l2 gives `Join` (also `--read-only`); nothing in l1 or l2; with no run folder two `--local-dir` stay two store processes (`Own`) |
| `mount::tests::an_older_mount_in_the_old_place_is_refused` | pass: a held `server.lock` and a held `mounted.lock` in the old `ctl/` refuse with the exact message; free files do not; no run folder: the note is due; a folder store: nothing |
| `config::tests::the_builder_sets_each_key` | pass; the builder has no run folder |
| `config_file::tests::the_run_folder_has_a_key_and_a_default` | pass: none; `HOME`; `XDG_STATE_HOME` wins; an empty `XDG_STATE_HOME` is no value; `SLICEFS_RUN_DIR` and the file key win; `SLICEFS_RUN_DIR` is a report variable name, `HOME` is not |
| `config_file::tests::other_variables_are_not_read`, `the_key_table_matches_the_names_and_the_flags` | changed: `HOME` gives only the default run folder; 26 keys, `run_dir` has no flag |
| `cargo test -p slicefs --lib -- app:: config:: ctl:: mount:: store_host:: store_spec::` | 171 passed |
| `cargo test -p slicefs-cli --lib --bins` | 83 passed |
| slicefs-cli `config_file_tests`, `local_dir_tests`, `ctl_spool_tests` | 5, 12, 3 passed |
| `HOME=<empty temp> XDG_STATE_HOME= cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests --test tar_view_mount_tests --test report_tests` | exit 0 (8 passed; s3_front 6 ignored here, they need the emulator; 5; 9); `<temp>/.local/state/slicefs` does not exist |
| `scripts/safety/clippy.sh` | `result=ok`, `UNSAFE ... result=ok` |
| `storage-inventory.sh --gate`, `time-inventory.sh --gate` | ok (unclassified=0) |

## S3 emulator (Task 2)

`TREE=small STEP_TIMEOUT=900 timeout 3600 scripts/docker-linux-test/two-machine.sh versitygw`: exit 0.

```text
TWO ok step=m1-copy files=200 copy_s=10 hash=9ff2326f...
TWO ok step=s3-one-store-process
TWO ok step=m2-read hash=9ff2326f...
TWO ok step=kill-remount remount_ms=1003 at_once=yes machine_id=no files=20
TWO ok step=follow follow_ms=470
TWO ok step=packs before=3 after=14
TWO ok server=versitygw tree=small hash=9ff2326f... remount_s=1.00 follow_s=0.5 packs_before=3 packs_after=14 m1_peak_rss_mib=90 m2_peak_rss_mib=44
```

The step `s3-one-store-process` checks: the second mount (another branch, same `--local-dir /local`) is up and its process holds no `/dev/fuse`; a third mount with `--local-dir /local2` exits 1 with `--local-dir: the store process has /local, this mount has /local2` and is not mounted; `root list` with `--local-dir /local2` shows both mount points; both unmount, each process exits 0. With the code of 61-10, the third mount would start its own store process (its `ctl/` was in `/local2`), so the step catches a regression.

## Folder stores (Task 3)

`timeout 2400 scripts/docker-linux-test/run.sh multi-mount`: `RESULT multi-mount: PASS` (222 `ok` lines, no FAIL). Docs: `same-facts` ok for config.md and for each of the ten parts of the other pages; `pages` on the six pages, both facts checks (troubleshooting: 51 rows, F53 and F54 new, F51 changed; reporting-bugs: 18 rows), `commands target/debug/slicefs` (no help text changed), `selftest`, `inbound`, `index`: ok.

## Issue filed

The journal folder of an `s3://` store has the same endpoint gap: `journal_dir` keys only by scheme, bucket and prefix, so two stores with one bucket and prefix on two servers share a journal folder in one `--local-dir`. Moving the journals needs a read path for the write logs, so it is not changed here: https://github.com/o2alexanderfedin/slicefs/issues/745

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/config.md | changed (the key `run_dir`: table row and paragraph) | yes | ok |
| docs/design/store-format.md | changed (the S3 bullets and "The request spool") | yes | ok |
| docs/user/limits.md | changed (a URL store: one store process for each store and user) | yes | ok |
| docs/user/roots.md | changed (the MOUNT column and the `ctl` place of an S3 store) | yes | ok |
| docs/user/README.md | changed (the `ctl/` place of an S3 store) | yes | ok |
| docs/user/troubleshooting.md | changed (`--local-dir` of a URL store; the refusal beside an older mount; the note with no run folder) | yes | ok |

troubleshooting.facts is a fact table (F51 changed, F53 and F54 new), not prose.

## Deviations from Plan

**1. Key name.** The decision and the plan say `host.run_dir`. The other host keys have no `host.` prefix in the file and the variable (`local_dir`, `SLICEFS_LOCAL_DIR`), and the key table test derives the variable from the name. So the key is `run_dir` with the variable `SLICEFS_RUN_DIR`; the config field is `HostConfig::run_dir` (`host.run_dir` in the setter table).

**2. [Rule 2] The `KEYS` loader skips a key with no flag** (`NO_FLAG`) in its flag loop; clap would panic on an unknown id.

**3. [Rule 1] Two more pages named the old place** of `ctl/` of an S3 store: docs/user/README.md (S3 section) and docs/user/roots.md (the store process paragraph). Both changed through af:plain. The F51 fact row named it too.

**4. The plan named report_tests and tar_view_mount_tests for a temp run folder.** report_tests already gives the child a temp `HOME` (so its default run folder is temp), and tar_view_mount_tests runs in process with a builder Config (no run folder): neither needed a change. The run with an empty temp `HOME` proves it.

**5. The refusal message of the read path** is quoted in troubleshooting.md with fact row F54 (the plan asked only for the note).

## Known Stubs

None.

## Threat Flags

None new. T-61-25: the state folder of the user, never a temp folder. T-61-26: new folders with mode 0700; the owner check of `ctl/` stays. T-61-27: the normalized endpoint is part of the digest (test). T-61-29: the read path probes the old place and refuses (test).

## Self-Check: PASSED

- Files: the sixteen modified files exist.
- Commits: 497aa284, b5e63dc3, 83c51824 are ancestors of HEAD.
