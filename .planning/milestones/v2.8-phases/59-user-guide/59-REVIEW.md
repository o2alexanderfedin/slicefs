---
phase: 59-user-guide
reviewed: 2026-12-20T06:29:48Z
depth: standard
files_reviewed: 13
files_reviewed_list:
  - scripts/docs-check.py
  - scripts/docs-quick-start.py
  - scripts/docker-linux-test/run.sh
  - .github/workflows/ci.yml
  - .github/ISSUE_TEMPLATE/bug_report.yml
  - README.md
  - docs/user/README.md
  - docs/user/commands.md
  - docs/user/config.md
  - docs/user/quick-start.md
  - docs/user/reporting-bugs.md
  - docs/user/troubleshooting.md
  - docs/user/troubleshooting.facts
findings:
  critical: 2
  warning: 6
  info: 8
  total: 16
  necessity: 0
status: issues_found
---

# Phase 59: Code Review Report

**Reviewed:** 2026-12-20T06:29:48Z
**Depth:** standard
**Files Reviewed:** 13
**Status:** issues_found

## Summary

Scope: the diff 7b3edbc4..HEAD on branch gsd/phase-59-user-guide. I did not review the planning files. I read only the hand-written top part of `docs/user/commands.md`. The generated block was checked with the checker.

Local runs on macOS: `docs-check.py selftest`, `pages`, `index`, `facts` and `commands target/debug/slicefs` all exit 0. `docs-quick-start.py --self-test` also passes. I did not run the Docker quick-start run.

Main result: two of the new checkers can pass a stale or wrong page. Both cases are proven by a test run (see CR-01 and CR-02).

- The `facts` check never compares the text that `troubleshooting.md` quotes with the source. A page that tells the user `sudo rm -rf <mountpoint>` passes.
- The quick-start runner exits 0 when it finds no runnable commands. A changed fence info string can drop commands without an error.

The `commands` check is sound. It compares every line of the generated block with the `--help` output, and a stale block fails.

I checked the messages and facts in the docs against `crates/` and `vendor/fuser/`. Most are correct. The exceptions are WR-05, IN-06 and IN-07.

Project rules: I scanned all added lines outside `.planning/` with grep for home paths, e-mail addresses and license words, and found none. I checked for names of work-side projects by reading only, with no grep pattern, and found none. Each new wait has a limit. But the outer `timeout 300` can stop the runner before it cleans up or prints the error (WR-04).

CI/CD (`ci.yml`): the docs step runs in the `macos` job. That job has `timeout-minutes: 30` and runs on push and on pull requests to main and develop. The step builds the binary before it uses it. All actions are pinned to tags. There are no CI/CD pattern findings.

Necessity: I read the rubric and found no necessity findings.

## Narrative Findings (AI reviewer)

## Critical Issues

### CR-01: BLOCKER — the `facts` check does not compare the quoted messages with the source; a wrong page passes

**File:** `scripts/docs-check.py:432-469` (used by `.github/workflows/ci.yml:175`, `docs/user/troubleshooting.facts:3-9`)

**Issue:** `check_facts` does two things:

- It checks that each **token** of `troubleshooting.facts` is within ±2 lines of the cited source line.
- It checks that each `--flag`, path or `a::b` span of the page is in some row.

It never checks that the text in the `text` fences of `troubleshooting.md` equals a token or the source.

I tested this on a copy of the tree. I changed two quotes in the page:

- `Try: sudo umount -l <mountpoint>` → `Try: sudo rm -rf <mountpoint>`
- `reads format 11, and no migration tool exists` → `reads format 9, and a migration tool exists`

The command `python3 -I scripts/docs-check.py facts docs/user/troubleshooting.facts docs/user/troubleshooting.md` still printed `facts: ok` and exited 0.

The same gap applies in the other direction. When a message changes in the source, the author updates the token, the check passes again, and the page keeps the old quote. Several tokens cover only part of a message, so a source change outside the token is never seen:

- F10 is only `mountpoint {} is already in use:`.
- F22 is only the middle of the message.
- F8 is only the end of the message.

The comment at `ci.yml:162-165` says "each message that troubleshooting.md quotes is still in the cited source line". The header of `troubleshooting.facts` says the same. The check does not do this.

**Fix:** In `check_facts`, tie each quoted message on the page to a row, and compare the two. The page prints real values where a token has a placeholder (`format 11` for `{known}` in F1 and F4, `30 s` for `{} s` in F22). So do not compare `{}` with `{}`. Turn each `{...}` of the token into a wildcard and match the raw block against it:

```python
def token_regex(token):
    # Each {...} of the format! literal matches any text; the rest is literal.
    parts = re.split(r"\{[^}]*\}", token.strip("`"))
    return re.compile(".+?".join(re.escape(p) for p in parts))

for block in text_blocks(page):          # one message per fenced `text` block
    if not any(token_regex(r[4]).search(block) for r in mine):
        errs.append("%s: the quoted message %r matches no token" % (page, block[:60]))
```

Make each token the whole `format!` literal, not a part of it, so that the regex covers the whole quote. Add a selftest case that changes a word in a quoted message and expects a failure.

### CR-02: BLOCKER — the quick-start runner passes with zero commands, and a fence it cannot parse makes it skip commands without an error

**File:** `scripts/docs-quick-start.py:67-92`, `:207-210`

**Issue:** `run_page` prints `quick-start: N commands run and compared, ok` and returns no errors also when N is 0. I tested two cases:

1. I changed each ```` ```console ```` of `quick-start.md` to ```` ```sh ````. Result: `quick-start: 0 commands run and compared, ok`, exit 0.
2. A page with ```` ```console title ```` followed by a correct ```` ```console ```` fence with `$ false`. The opening regex `^(```|~~~)\s*(\S*)\s*$` does not match `console title`. The closing ```` ``` ```` is then read as an opening fence, and the fence parity flips. The `$ false` command is never run. Result: `0 commands run and compared, ok`, exit 0.

3. A non-console fence that opens and closes with 4 backticks (```` ```` ````), then a ```` ```console ```` fence with `$ false`. The 4-backtick closing line does not close the fence (the close needs exactly ```` ``` ````), so the console fence is read as the inside of the first one. Result: `0 commands run and compared, ok`, exit 0. (A console fence with 4 backticks gives `PageError: the page ends inside a fence`, which is a correct failure.)

Such a change to the page can remove the whole GUIDE-01 check and CI stays green.

**Fix:**

```python
steps = parse_page(text)
dollar = sum(1 for l in text.split("\n") if l.startswith("$ "))
if not steps:
    raise PageError("no `console` fence with a `$ ` command")
if dollar != len(steps):
    raise PageError("%d `$ ` lines on the page, %d in console fences" % (dollar, len(steps)))
if not any(c.startswith("slicefs mount ") for c, _, _ in steps):
    raise PageError("the page has no `slicefs mount` step")
```

Also accept an info string with more words (`^(`{3,}|~{3,})\s*(\S*)`). Close a fence only with the same marker or a longer one. Add selftest cases for these pages.

## Warnings

### WR-01: WARNING — possible flake: on Linux the ready line is printed before the FUSE mount exists

**File:** `scripts/docs-quick-start.py:157-166`; `crates/slicefs/src/mount.rs:1587-1588`, `:1703-1704`

**Issue:** On Linux, `run_mount` prints `SliceFS mounted at ...` at mount.rs:1588. The kernel mount is made later, in `serve()` → `fuser::Session::new` (mount.rs:1704), after the signal handlers and the pool are set up. The runner continues when it sees the line. The next steps are `mkdir`, `seq` and `cp`, and then `cp -R data ./mnt/`.

If `cp -R` runs before `Session::new`, the files go into the directory under the mount. Then `ls ./mnt/data` or `slicefs unmount` fails. The window is small. I did not see this flake happen; it follows from the code order.

The same order affects people who use the page: the line does not mean that the mount is ready.

**Fix:** In the runner, after the ready line, also wait (within the same 60 s limit) until `os.path.ismount(os.path.join(work, "mnt"))` is true, or until `/proc/self/mountinfo` has the path. A better fix is in the product: print the line on Linux after the session is mounted, as macOS does with its unmount watcher (mount.rs:1576-1585).

### WR-02: WARNING — the masks hide the size of CAS bytes and the overall ratio completely

**File:** `scripts/docs-quick-start.py:56-59`; `docs/user/quick-start.md:71-73`, `:84`

**Issue:** The `CAS bytes` mask replaces any number with `SIZE (N bytes)`, and the `Overall ratio` mask replaces any number with `R.RRx`. The reason given in the code is a 1-byte change between runs. But the masks accept any value.

If compression or chunk dedup breaks, CAS bytes goes up to about 589 KB and the ratio drops from 16.86x to about 2.00x. The check still passes. But the page says "Here the value is high, because the numbers compress well". That is the main point of the quick start, and the check does not cover it.

**Fix:** Do not use text masks for these two lines. Compare the numbers with a tolerance, for example:

```python
# A numeric mask: the actual value must be within ±1% of the expected value.
TOLERANT = [(r"^CAS bytes\s*: .*\((\d+) bytes\)", 0.01), (r"^Overall ratio\s*: (\d+\.\d+)x", 0.01)]
```

Make `match_lines` use these rows before it compares the text.

### WR-03: WARNING — the `...` line of the mount output also hides warning and error lines

**File:** `docs/user/quick-start.md:31-33`; `scripts/docs-quick-start.py:114-119`, `:154-155`

**Issue:** The mount runs with stderr merged into stdout. The expected output is `SliceFS mounted at ./mnt`, then `...`, then `SliceFS unmounted.`. The `...` accepts any lines. Examples of lines it hides:

- `[ts] WARNING: no signal handlers ...` (mount.rs:1610), which is printed after the ready line
- commit errors, GC errors and panic text from the workers

The mount only has to exit 0. The page explains `...` as "lines with times and counts", but the check does not enforce this.

**Fix:** Let `...` accept only lines that do not match `WARNING|ERROR|panicked|error:`. Or add a separate rule that fails when the masked mount output has such a line.

### WR-04: WARNING — the outer `timeout 300` is shorter than the inner limits; on timeout there is no FAIL line and no cleanup

**File:** `scripts/docker-linux-test/run.sh:52`, `:54`, `:60`; `scripts/docs-quick-start.py:45-48`, `:211-227`

**Issue:** The inner limits add up to more than 300 s: 60 s ready + 120 s for each of the 8 other commands + 60 s mount exit. When `timeout` sends SIGTERM, Python stops at once. It has no SIGTERM handler, so the `finally` block does not run, the mount output is not shown, and no `FAIL` line names the step. The mount runs in its own session (`start_new_session=True`), so it is not in the process group that `timeout` signals.

In CI, the container ends and removes the mount. But the log shows only that the chain failed, with no cause. Run by hand outside the container, the mount stays.

**Fix:** A handler that only calls `sys.exit(1)` runs `finally`, but `run_page` then never returns its errors, so no FAIL line is printed. Instead, raise an exception from the SIGTERM handler. Catch it in the step loop of `run_page`, and record it as an error of the current step (`line N: <cmd>: stopped by SIGTERM`), with the mount output so far. Then `finally` cleans up and `main` prints the FAIL lines. Also add a total time limit in the script, below 300 s, that stops at a step in the same way. Use `timeout -k 30 300`, so that the script has time to clean up.

### WR-05: WARNING — the advice for the "still in use 30 s later" message says to use `--store`, but that message only comes with `--store`

**File:** `docs/user/troubleshooting.md:147-151`; `crates/slicefs/src/unmount.rs:449-471`

**Issue:** The quoted message `<mountpoint> is unmounted, but <store> is still in use 30 s later ...` comes only from the `if let Some(store) = store` branch (unmount.rs:449-460). The user who sees it already gave `--store`. So the advice "Use `--store` with the unmount" is circular.

Without `--store`, the command prints another message: `<mountpoint> is unmounted, but the SliceFS daemon (pid [..]) still runs 30 s later. Wait for it, or end it.` (unmount.rs:464-469). The page does not quote that message.

**Fix:** Quote both messages and add a fact row for each (unmount.rs:454 and :466). Say that the first message comes with `--store` and the second without it. Remove the advice to "use `--store`" from the case where `--store` was already given. For that case, say how to find and end the daemon (the pid is recorded in `<store>/ctl/mounted.lock`).

### WR-06: WARNING — the fact rows point to fixed line numbers in large source files; unrelated pull requests will make the macOS job fail

**File:** `docs/user/troubleshooting.facts:15-44`; `scripts/docs-check.py:441-450`

**Issue:** Each row allows the line to move by only 2. The cited files are large and often changed: `mount.rs` has more than 2000 lines, and `header.rs`, `lease.rs`, `unmount.rs` and `ctl.rs` are also cited. A pull request that adds 3 lines above line 663 of `mount.rs`, and changes no message, makes the macOS CI job fail with a docs error. The fix then has to be a change to the `.facts` file.

`troubleshooting.facts:7-9` documents the ±2-line rule as intended. But it adds work to each pull request and teaches people to update tokens and line numbers without thought. This also makes CR-01 worse. It is a false fail, not a false pass, so it is WARNING and not BLOCKER.

**Fix:** Find the token anywhere in the cited file, and require that it occurs exactly once (`read(disk).count(token) == 1`). Without that rule, a token found anywhere in the file would let a second copy of the text in another place pass, which adds false passes. Keep the line number only as a hint for people. This change needs the whole-literal tokens of CR-01, because a short token is likely to occur more than once.

## Info

### IN-01: INFO — `subcommands()` is defined twice

**File:** `scripts/docs-check.py:265-277` and `:280-292`
**Issue:** There are two identical definitions, and the second one replaces the first (a copy and paste in plan 59-01). The first one is dead code. If someone edits only the first copy later, the edit has no effect.
**Fix:** Delete lines 280-292.

### IN-02: INFO — a begin marker on any page turns off the stale-term rule

**File:** `scripts/docs-check.py:198-214`
**Issue:** `check_page` stops the stale-term rule on each page from `COMMANDS_BEGIN` to `COMMANDS_END`. If the end marker is missing, the rule is off to the end of the page. Nothing limits the markers to `docs/user/commands.md`.
**Fix:** Apply the `generated` exception only when `page == COMMANDS_PAGE`. Report an error for a begin marker on any other page, or for a begin marker with no end marker.

### IN-03: INFO — `commands.md` says that the check runs "on each push and on each pull request"

**File:** `docs/user/commands.md:3`; `.github/workflows/ci.yml:8-12`
**Issue:** CI runs only on pushes to main and develop and on pull requests into them. A push to another branch does not run the check.
**Fix:** Write "on each pull request into develop or main, and on each push to them".

### IN-04: INFO — the cleanup unmount uses the fixed paths `./store ./mnt`

**File:** `scripts/docs-quick-start.py:214`
**Issue:** The cleanup does not use the paths of the page's mount command. If the page uses other paths, the cleanup unmount fails without a message, and only the SIGKILL remains. On Linux, the FUSE mount then stays as a dead entry, and `rmtree` fails on it without a message.
**Fix:** Take the store and mount point from the mount step (`shlex.split(cmd)`) and use them in the cleanup command. Report an error from the cleanup unmount.

### IN-05: INFO — "two steps later" is not exact

**File:** `docs/user/quick-start.md:36`
**Issue:** The unmount comes two sections later, but six commands later. A reader can count commands, not sections.
**Fix:** "The mount prints the last line after the unmount (in the section Unmount)."

### IN-06: INFO — the Linux FUSE section says that a mount always needs `fusermount3`

**File:** `docs/user/troubleshooting.md:119-125`; `vendor/fuser/src/mnt/fuse_pure.rs:117-127`, `:150-170`
**Issue:** The fuser code that SliceFS builds (the default, not libfuse) first tries a direct `mount(2)`. Run as root, for example in a container with `SYS_ADMIN`, a mount works with no helper. It uses the helper only after the direct mount is refused. The helpers it tries also include `mount_fusefs` and the paths in `/sbin` and `/bin`.
**Fix:** "As a normal user, the mount also needs the helper `fusermount3` (or `fusermount`)."

### IN-07: INFO — an empty `SLICEFS_FUSE_TRACE` turns the trace on, but `config.md` puts it next to "an empty value has no effect"

**File:** `docs/user/config.md:51-52`; `docs/user/reporting-bugs.md:47`; `crates/slicefs/src/fuse_callbacks.rs:47`
**Issue:** `trace_on()` is `var_os(..).is_some_and(|v| v != "0")`, so `SLICEFS_FUSE_TRACE=` (empty) turns the trace on. In `config.md`, the next bullet says "A variable with an empty value has no effect". That rule applies only to configuration keys, but a reader can apply it to the trace variable too.
**Fix:** In `reporting-bugs.md:47`, write: "Any value other than `0`, also an empty value, turns the trace on." Or change the code so that an empty value counts as off.

### IN-08: INFO — the quick-start output is from a glibc build; a musl build prints another `Allocator:` line

**File:** `docs/user/quick-start.md:29`, `:88-91`; `crates/slicefs/src/alloc_tune.rs:38-49`
**Issue:** `Allocator: mmap threshold 131072 bytes (fixed)` is printed only on Linux with glibc. The musl fallback build prints `Allocator: system default`, as macOS does. The notes mention macOS but not musl.
**Fix:** In the note at line 91, add "and on a musl build of Linux".

---

_Reviewed: 2026-12-20T06:29:48Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_

## Fixes

All 16 findings are fixed. Each fix has its own commit on gsd/phase-59-user-guide.

| Finding | Commit | Fix |
|---|---|---|
| CR-01 | 978d46a6, be323ad8 | Each `text` block of troubleshooting.md must match a whole-message token word for word. A placeholder matches only `<word>` or a declared value that another checked row holds. Each quoted row must have a block. An unknown fence info fails. The two reviewer edits fail, and so does `format 9` alone. The unchanged page passes. Follow-up: a `text` block on a page whose table has no quoted row fails. |
| CR-02 | fc9df90e | A fence opens with 3 or more backticks or tildes and any info text. Only the same marker, at least as long, closes it. The runner fails before it runs anything when the page has 0 commands, when the `$ ` line count is not the console command count, or when there is no mount or unmount step. There is a self-test for each of the three repros. |
| WR-01 | 87941a3b, a26e63d6 | Product fix: on Linux, `serve()` prints the ready line after `fuser::Session::new` returns (kernel mount and INIT handshake done). macOS does not change. quick-start.md now has a `...` line before the ready line, because the FUSE init lines come first. The note about `...` now covers both lines. No issue was filed. |
| WR-02 | 4f482772, 2d4730af | `CAS bytes` and `Overall ratio` must be within 1% of the page. The table records the page value and the values of the planning probe. |
| WR-03 | bd722f9f | `...` does not stand for a line with WARNING, ERROR, panicked or error:. |
| WR-04 | 2ba9753c | All steps share a total limit of 240 s. The cleanup is at most 15 s + 10 s. run.sh uses `timeout -k 30 300`. On SIGTERM, the runner prints a FAIL line with the mount output so far and cleans up. |
| WR-05 | 7da1cc21, 7f6c2afb | The page quotes both messages, the one with `--store` and the one without. The advice about `--store` is no longer circular. The page tells where the pid is. Follow-up: the second message can also come with `--store`, and the page now says so. Rows F34-F38 are new. |
| WR-06 | 1f8f2183, 00f8086f | The check finds a token by its text in the cited file, and the token must occur exactly one time. The line number is a hint (a NOTE line, no failure). The facts of reporting-bugs.md moved to docs/user/reporting-bugs.facts, and the CI docs step checks them. |
| IN-01 | 3ff1f7e9 | The second `subcommands()` is removed. |
| IN-02 | 8be32813 | Marker lines are allowed only on commands.md, and a begin marker needs an end marker. |
| IN-03 | cceeb0de | commands.md names the real CI triggers. |
| IN-04 | b3e50d76 | The cleanup unmounts the page's own store and mount point. Unmount and rmtree errors are FAIL lines. |
| IN-05 | 1042c709 | quick-start.md links the Unmount section. |
| IN-06 | b24dd194 | The helper is needed only as a normal user. |
| IN-07 | 2c3e6483 | reporting-bugs.md says that an empty value turns the trace on. config.md limits its empty-value rule to the variables of keys. |
| IN-08 | 39d4571c | A musl build of Linux also prints `Allocator: system default`. |

Checks after the fixes:

- On macOS: `docs-check.py` selftest, pages, index, both facts files and commands passed. `docs-quick-start.py --self-test` passed. `cargo clippy -p slicefs --all-targets -- -D warnings` passed. `cargo test -p slicefs --lib` passed (594 tests).
- On Linux through run.sh: `quick-start` passed (9 commands run and compared), `cli-test fuse_mount_tests` passed (5 tests) and `cli-test sigterm_mount_tests` passed (1 test).

Notes:

- CR-01, CR-02 and WR-01 to WR-04 change check logic or product logic. Their status is "fixed: requires human verification".
- Clippy ran on macOS only, for `-p slicefs`. The Docker build compiled the Linux branch of WR-01 but did not lint it.
- On Linux, only `quick-start` and the two `cli-test` files ran. The `smoke` and `all` chains of CI did not run.
- All checks ran in the main checkout, not in a worktree.
