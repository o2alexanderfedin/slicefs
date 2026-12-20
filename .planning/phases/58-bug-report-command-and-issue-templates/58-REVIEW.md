---
phase: 58-bug-report-command-and-issue-templates
reviewed: 2026-12-20T03:35:58Z
depth: standard
files_reviewed: 19
files_reviewed_list:
  - crates/slicefs/src/report.rs
  - crates/slicefs/src/ctl.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/lib.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/cmd/mod.rs
  - crates/slicefs-cli/src/cmd/mount.rs
  - crates/slicefs-cli/src/cmd/offline.rs
  - crates/slicefs-cli/src/config_file.rs
  - crates/slicefs-cli/build.rs
  - crates/slicefs-cli/tests/report_tests.rs
  - crates/slicefs-cli/tests/fuse_mount_tests.rs
  - crates/slicefs-cli/tests/ctl_spool_tests.rs
  - scripts/release/build.sh
  - scripts/storage-inventory.sh
  - scripts/macos-mount-test/report-check.sh
  - .github/workflows/macos-mounts.yml
  - .github/ISSUE_TEMPLATE/bug_report.yml
  - .github/ISSUE_TEMPLATE/feature_request.yml
findings:
  critical: 0
  warning: 8
  info: 8
  total: 16
  necessity: 1
status: issues_found
---

# Phase 58: Code Review Report

**Reviewed:** 2026-12-20
**Depth:** standard (with call chains into stats, lease, config load and fuser)
**Files Reviewed:** 19
**Status:** issues_found

## Summary

Scope: `git diff 5153691c..HEAD -- crates scripts .github`. I also read the code that
the new paths call: `stats::store_stats`, `lease::RenewThread`, `config_file::load`,
`store_spec::check_stores`, `content::require_store`, `App::build` and
`vendor/fuser/src/mnt/fuse_pure.rs`.

When the report runs to the end, its stdout is clean. Each value is a number, a fixed
word, or a value that passes `token` (ASCII `A-Z a-z 0-9 . _ + -`, 1 to 64 bytes).
Unicode, control characters, `\`, `:`, `/`, spaces, line ends and long values all become
`unknown`. I found no bypass of the character filter. The mount record goes through a
typed struct, and at read it goes through `token`/`fuse_word` again, so a hostile record
cannot put text into the report. The probes run no shell.

There is no BLOCKER. The problems are on the paths around the main path:

- A config error stops the report, and the error text has the variable value or the
  `--config` path. Plan rule PD-02 accepts this boundary, but the help text and the bug
  template promise more (WR-01; verified by a run).
- The stats part can print the branch name (the host name by default) and error text
  to stderr (WR-02).
- The report prints nothing until every part is done (WR-03).
- Three states get wrong words: an access failure prints `no-store` (WR-04), a record
  from another release prints `unreadable` (WR-05), and a starting or ending mount
  prints `recorded: no` (WR-06).

The privacy tests are a deny-list of canaries (WR-08), and they did not catch WR-01 or
WR-02.

References: `necessity-review.md` was read and applied (one Info item has the tag
`necessity`). `cicd-review-patterns.md` was read and applied to
`.github/workflows/macos-mounts.yml`. The job has `timeout-minutes: 240`, the actions
are pinned to `@v4`, and there is no deploy. The only pipeline item is IN-07.

## Narrative Findings (AI reviewer)

## Warnings (WARNING)

### WR-01: A bad config value or a bad config file stops `report`, and the error shows the value or the path

**File:** `crates/slicefs-cli/src/lib.rs:34`; `crates/slicefs-cli/src/config_file.rs:48`, `:110`, `:118`, `:141`
**Issue:** `run_main` loads the config before every command. A load error goes to `cmd::fail` with its full text. That text has the value of a variable that does not parse (`invalid value {s:?}`) or the path that the user gave with `--config` (`the config file {path}: ...`). Then the process exits 1 and prints no report. Verified with the debug binary at HEAD:

```
$ SLICEFS_POOLS=envvalue-canary slicefs report <store>
slicefs error: the variable SLICEFS_POOLS: invalid value "envvalue-canary"; use true or false
$ slicefs report --config <absolute path>/config-canary-C2.toml <store>
slicefs error: the config file <absolute path>/config-canary-C2.toml: line 1, column 9: ...
```

The other start errors do not name a path: the `StoreSpec::parse` texts, `NO_FEATURE`, `NEEDS_LOCAL` and the endpoint check (`config.rs:210`) are fixed texts, and `App::build` returns no error text. There is no default config file, so a path shows only when the user gives `--config`.
**Why WARNING, not BLOCKER:** 58-01-PLAN PD-02 accepts this: "a config error can name the config file or a bad value and prints no report. These checks are not part of the report." But the `--help` of `report` says "no paths ... no values of variables. Thus you can paste the output into an issue", and the template says "Paste all of the output". The owner can raise this to BLOCKER if that boundary is not wanted.
Failure scenario: the bug is caused by a wrong `SLICEFS_*` value or a broken config file. The user runs `slicefs report`, gets only this line, and pastes it. The line has the value, or an absolute config path that contains the home folder and the user name. The facts that the maintainer needs are not printed.
**Fix:** For `Cmd::Report`, do not stop on a config or `check_stores` error. Run the report with `Config::default()` and print a fixed fact such as `config.status: error`, with the key name only when it is in `KEYS`, and never the text of the error. Sketch for `lib.rs`:

```rust
let config = match config_file::load(&matches, &cli, std::env::vars_os()) {
    Ok(c) => c,
    Err(_) if matches!(cli.command, Cmd::Report { .. }) => { config_failed = true; Config::default() }
    Err(why) => cmd::fail(json, "", &why, 1),
};
```

As an alternative, keep PD-02 and change the help text and the template so that they say a config error is printed as it is. Add a `report_tests` case for each choice.

### WR-02: The stats walk can print the branch name (the host name) and error text to stderr

**File:** `crates/slicefs/src/stats.rs:299-307`; `crates/slicefs/src/lease.rs:39`, `:189-203`, `:286-300`; called from `crates/slicefs/src/report.rs:691`
**Issue (found by reading the code; not run):** `stats_part` calls `stats::store_stats`. That function starts `RenewThread::start_hold(.., branch.clone(), lease.sink)` with `LeaseSetup::default()`, and its sink is `stderr_sink()`. When a renew fails during the walk, `renew_failed_text` prints `cannot renew the lease of branch {branch}: {why}`. When the hold is lost, `hold_lost_text` prints the name. With no `--branch`, the branch is `host::default_branch()` (`app.rs:190`), which comes from the host name. `{why}` is an engine error text, and such texts can name the store path.
Failure scenario: a large store on S3 or on a slow disk. The walk takes longer than one renew interval, and one renew fails (a short S3 error). The user pastes the terminal output, and it shows the host name and maybe the store path.
**Fix:** Give `store_stats` a sink parameter (or a `LeaseSetup`). In `report`, pass a sink that only counts lines, and print a fixed fact such as `stats.lease_warnings: N`. `slicefs stats` keeps `stderr_sink()`.

### WR-03: The report prints nothing until every part is done, and it has no time limit and no panic guard

**File:** `crates/slicefs/src/report.rs:556-576`, `:908-916`
**Issue:** `run_report` builds the whole `Report` before it prints anything. The stats part walks the whole tree of the branch (`DictMetadataStore::load_from_root` and `content_stats`, `stats.rs:327-335`), so the time grows with the store, and there is no limit. The S3 calls in `require_store`, `header::read` and the walk also have no limit at the report level. The binary has no panic hook for the main thread (`main.rs`; the hook at `pool.rs:258` covers only request threads). A panic in the walk prints the default `thread 'main' panicked at ...` message, and the report is lost.
Failure scenario: the bug is "stats hangs" or "the tree of my store is damaged". The user runs `slicefs report`. It hangs or panics, and it prints none of the version, OS or FUSE facts that the template asks for.
**Fix:** Print the build, OS, kernel, FUSE and env parts first, before the store opens. In text mode, flush each part when it is done. Run the stats part in `std::panic::catch_unwind`, map a panic to `stats.status: error` and `stats.error: panic`, and keep the default hook message off during that call. Add `--no-stats`, or a time limit that gives `stats.status: skipped`.

### WR-04: An S3 failure or a permission failure is reported as "not a SliceFS store"

**File:** `crates/slicefs/src/report.rs:608-610`; `crates/slicefs/src/content.rs:39-54`; `crates/slicefs/src/backend/dir.rs:58-60`
**Issue:** `store_part` maps every `require_store` error to `no-store`. `run_report` then exits 1 with "no SliceFS store at the given path". For S3, `require_store` returns `Err` when `has_data` fails (network, credentials, TLS). For a directory, `looks_like_store` uses `is_dir()`/`is_file()`, which return `false` on `EACCES`.
Failure scenario: the S3 credentials have expired, or the store directory belongs to another user. The report prints `store.status: no-store` and exits 1. The maintainer looks for a wrong path, but the store is there and the real fault is access.
**Fix:** Keep the cases apart. For S3, a `has_data` `Err` gives `store.status: unreadable` and a kind word through `error_word`. For a directory, use `std::fs::metadata` on `pack`, `name`, `branch` and `FORMAT`, and give `unreadable` for `PermissionDenied`. Only a clean "not there" gives `no-store` and exit 1.

### WR-05: A record written by another release reads as `unreadable`

**File:** `crates/slicefs/src/ctl.rs:685-745` (closed enums), `:747-750` (doc), `:891-905` (`read_record`)
**Issue:** The doc of `MountRecord` says "a reader ignores the fields that it does not know, so a newer record with more fields still reads". But each word field is a closed serde enum (`RefKindWord`, `WalWord`, `PoolsWord`, ...), and most fields are required. A new word or a missing field fails the whole parse while `schema` is still 1. The 58-04 SUMMARY accepts the enum case, but the doc promises more than the code does.
Failure scenario: the user upgrades SliceFS (for example with `brew upgrade`) while a mount of the old release still runs, and then runs `slicefs report`. If the new release added a required field, or the old one wrote a word that the new one does not have, the live mount shows `mount.1.recorded: unreadable` with no options. This is exactly when users file bugs.
**Fix:** The read side already filters each value again through `token`/`fuse_word` (`report.rs:515-527`), so the typed parse at read adds no safety. Parse the record as a `serde_json::Map` and check `schema`. Keep only the keys of `MOUNT_KEYS`. Pass strings through `token` and arrays through `fuse_word`, keep numbers and booleans, and drop all other values. Keep the typed struct for the write side. Add a test with a schema-1 record that has an unknown `wal_strategy` word and a missing field.

### WR-06: `recorded: no` also appears for a mount that is starting or ending, but the docs say it means an older release

**File:** `crates/slicefs/src/report.rs:463-465`, `:738-748`; `crates/slicefs/src/ctl.rs:624-636`; `crates/slicefs/src/mount.rs:1192`, `:1330-1333`, `:1441`
**Issue:** `mounts_part` probes `mounted.lock` (one `try_lock_shared`, then the file closes) and then lists `ctl/`. Its comment says the records are read "while the lock is held", but nothing keeps the lock live between the two steps. A report sees `Live` and no record in three cases:
1. The mount takes the lock in `prepare` (`mount.rs:1192`), but it writes the record only at `mount.rs:1330`, after the expiry sweep and the collector open. This window can be long on S3.
2. `Started::stop` removes the record before it drops the lock (`mount.rs:1441`). A report that runs between its probe and its listing sees no record.
3. The record write fails (`mount.rs:1332` prints only a warning).
All three print `mount.1.recorded: no`, and `MountEntry` documents that word as "a release before the record".
Failure scenario: a mount hangs during its start, which is a real bug-report case. The report says the mount is from an older release, and the maintainer looks for the wrong cause.
**Fix:** Write the record directly after `prepare` (the run fields can be filled later, as now). After the listing, probe again, and if the lock is no longer live, print `mounts: 0`. Rename the word to `none` and document it as "a mount holds the lock and has no record: an older release, a mount that is starting or ending, or a failed record write".

### WR-07: The FUSE helper probe does not use the search order of fuser, and no probe has a time limit

**File:** `crates/slicefs/src/report.rs:106`, `:142-155`, `:269-274`; `vendor/fuser/src/mnt/fuse_pure.rs:142-160`
**Issue:** (a) fuser tries 8 candidates: `fusermount3`, `fusermount` and `mount_fusefs` through PATH, then `/sbin/` and `/bin/` with the same names. The report tries only the 2 bare names through PATH (`HELPERS`). So it can print `fuse.helper: none` on a host where the mount works. (b) `Command::output()` for `fusermount3 --version`, `fusermount --version`, `sw_vers` and `uname` waits with no limit and reads all output. This is a hang risk only: no shell runs, and the output goes through `token` or `parse_helper_version`. PATH trust is the same as for the mount, which also runs bare names through PATH. A false program in PATH can only give wrong facts, not private text, because of the filter.
Failure scenario: on a host where the helper is only `/sbin/fusermount3` and `/sbin` is not in the PATH of the user, the mount works (fuser finds `/sbin/fusermount3`), but the report prints `fuse.helper: none`. The maintainer then treats the bug as a missing helper.
**Fix:** Use one candidate list in the same order as `detect_fusermount_bin` (an export from vendor/fuser, or a copied constant with a test that compares the two). Run each probe through a helper that spawns, polls `try_wait` for at most about 2 s, kills the process on time-out, and reads at most 4 KiB.

### WR-08: The privacy tests are a deny-list and miss the paths above

**File:** `crates/slicefs-cli/tests/report_tests.rs:134-152`, `:161`, `:334`, `:432-475`
**Issue:** `report_keys_are_the_table` (`:203`) checks the exact key list, but no test checks the values against the allowlist. The privacy checks (`assert_private`, `assert_lines`) look only for known canaries and a `/` in a value. A private value with no `/` that is not in the canary list passes. These cases are missing:
- a bad variable value or a bad `--config` file (WR-01);
- in `report_tests.rs`, a report on a real store with no `--branch`. Every such call passes `--branch BRANCH`. The only run without it is the Linux FUSE test `report_lists_the_live_mount_without_its_path` (`fuse_mount_tests.rs`), which returns early when FUSE is not available and runs only by hand in Docker;
- a lease line on stderr (WR-02).
Also, `report_lists_a_running_mount_without_private_data` calls `record_run_facts(.., Some((1, 2, 9)))` on every OS (`:442`) and asserts `mount.1.backend: fskit` (`:465`). On Linux, `run_mount` never writes that, so the test checks a state that cannot occur there.
**Fix:** Add an `assert_allowlisted(stdout)` that checks each text value against the token or word-list grammar (`^[A-Za-z0-9._+=-]+(,[A-Za-z0-9._+=-]+)*$` or a number) and each JSON string in the same way. Add the cases above. In the running-mount test, make the backend and FUSE-T facts depend on `cfg!(target_os = "macos")`.

## Info (INFO)

### IN-01: The allowlist filters characters, not sources

**File:** `crates/slicefs/src/report.rs:281-284`, `:533-540`
**Issue:** `token` accepts `alice`, `alice-macbook` and `branch-x`. So privacy depends on each source not being private. Today the FUSE options are fixed (`FSName("slicefs")` at `mount.rs:519`; `Started.config` is built inside `start` before the record is written). But some values still come from outside SliceFS: `uname -r` (a custom kernel `LOCALVERSION` can contain a name), the os-release `ID` and `VERSION_ID`, the header flag names and the hash name (any token from `--format-line`), and the `k=v` values of `fuse_word`.
**Fix:** Write this limit in the module doc. For FUSE options, use a fixed list of known option names, and print any other option as `custom`.

### IN-02: build.rs gives two commit lengths, no dirty mark, and runs again on every build when `logs/HEAD` is missing

**File:** `crates/slicefs-cli/build.rs:47-57`, `:59-77`; `scripts/release/build.sh:41-44`
**Issue:**
- `build.sh` exports the full 40-digit commit, but the git path gives 12 digits, so release builds and developer builds print different lengths.
- A build from a changed working tree prints the HEAD commit with no dirty mark.
- `git_commit` writes `rerun-if-changed` for `logs/HEAD` also when that file does not exist (reflog off, or a new repository). Verified with a small crate in the scratchpad: cargo then says "Dirty ...: the file `.../logs/HEAD` is missing" and runs the build script and recompiles the crate on every build. The value is correct, but the build is slower.
- When git is not there at the first build, the script writes no git `rerun-if-changed` line. The value `unknown` then stays until `build.rs` or `SLICEFS_GIT_COMMIT` changes, also after git is added.
- `build.sh` continues with no message when `git rev-parse` fails.
**Fix:** Cut the variable to 12 digits too. If you want a dirty mark, add `+dirty` when `git diff --quiet HEAD` fails (`+` is a token character). Write `rerun-if-changed` only for paths that exist. In `build.sh`, print a warning when git fails.

### IN-03: The refusal word and the error word carry little information

**File:** `crates/slicefs/src/report.rs:623-627`, `:648-656`, `:717-727`; `crates/slicefs/src/stats.rs:308`, `:315`, `:330-332`
**Issue:** `decide` also returns `Err` for an io error in `rehash_done`. `refused_word` then prints `rehash-copy`, as if the copy were not done. Most errors of `store_stats` are `format!` strings (`failed to load the branch: ...`), so `error_word` gives `other` for nearly every stats failure.
**Fix:** In `store_stats`, keep the `io::Error` kind (wrap with `io::Error::new(kind, ..)`). In `store_part`, check the kind of the `decide` error before `refused_word`.

### IN-04: `slicefs.features` lists only `s3`

**File:** `crates/slicefs-cli/src/cmd/offline.rs:77`
**Issue:** `lock-stats` and `deadlock-detect` change the behavior at run time, but the report does not show them.
**Fix:** Add them with `cfg!(feature = ...)`.

### IN-05: The command layer reads the process environment a second time

**File:** `crates/slicefs-cli/src/cmd/offline.rs:80-81`
**Issue:** `config_file::load` already reads `std::env::vars_os()` in the composition root (`lib.rs:34`). The report reads the environment again in the command layer. This is a small step away from the rule "Config from flags, env and TOML in one place".
**Fix:** Let `config_file::load` record the names of the set variables, and whether `FUSERMOUNT_PATH` is set, in the `Config` or in a value beside it, and pass that in.

### IN-06: On a file system with no `flock`, a live mount shows as `mounts: 0`

**File:** `crates/slicefs/src/ctl.rs:633`; `crates/slicefs-cli/src/cli.rs` (report help)
**Issue:** `probe_file` maps `Unsupported` to `Absent`, but the mount still wrote a record (it writes one whenever `ctl` is `Some`). The help lists the mounts that the list cannot show, but not this case.
**Fix:** Map `Unsupported` to `mounts: unknown` in `mounts_part`, or add the case to the help.

### IN-07: The CI step time limit is shorter than the limits inside the script

**File:** `.github/workflows/macos-mounts.yml:85`; `scripts/macos-mount-test/report-check.sh:69`, `:74`, `:82`, `:91`, `:95`, `:102`
**Issue:** `timeout-minutes: 5` (300 s) is less than the sum of the limits in the script: seed 120 + mount 30 + report 60 + unmount 60 + exit 60 + report 60 = 390 s. On a slow runner, the step can be stopped before the `EXIT` trap unmounts, and the FSKit mount can then stay for the Boost step.
**Fix:** Set `timeout-minutes: 8`, or make the script limits add up to less than 300 s.

### IN-08: Generality without instantiation: a list of mounts where at most one can exist

**File:** `crates/slicefs/src/report.rs:738-748`, `:855-875`; `crates/slicefs/src/ctl.rs:874-888`
**Category:** necessity
**Issue:** `take_lock` takes `mounted.lock` exclusive (`ctl.rs:263-280`), and `prepare` removes every record before it takes the lock (`ctl.rs:202-218`). So at most one live record can exist today. The sorted list, the `mount.<i>` numbers and `mounts: 2` occur only when a test writes the files by hand. ROADMAP v2.8 ("several mounts", Phase 60) plans more than one mount, so this is judgment, not proof.
**Fix:** Keep it if Phase 60 is firm. Else, use one optional mount until a second one can exist.

---

_Reviewed: 2026-12-20_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
