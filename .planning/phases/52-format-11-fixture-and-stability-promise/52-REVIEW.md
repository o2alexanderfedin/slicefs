---
phase: 52-format-11-fixture-and-stability-promise
reviewed: 2026-12-16T01:37:14Z
depth: standard
files_reviewed: 16
files_reviewed_list:
  - .gitattributes
  - README.md
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/tests/fixtures/store-v11/MAKE.md
  - crates/slicefs/tests/fixtures/store-v11/MANIFEST
  - crates/slicefs/tests/fixtures/store-v11/README.md
  - crates/slicefs/tests/fixtures/store-v11/SHA256SUMS
  - crates/slicefs/tests/store_v11_fixture.rs
  - docs/design/store-format.md
  - docs/design/tar-view.md
  - docs/user/limits.md
  - docs/user/upgrade.md
  - scripts/docker-linux-test/fixture-list.py
  - scripts/docker-linux-test/fixture-v11.sh
  - scripts/docker-linux-test/run.sh
  - scripts/docs-check.py
findings:
  critical: 0
  warning: 6
  info: 7
  total: 13
  necessity: 1
status: issues_found
fix_status: 12 of 13 fixed (IN-07 not fixed)
---

# Phase 52: Code Review Report

**Reviewed:** 2026-12-16T01:37:14Z
**Depth:** standard
**Files Reviewed:** 16
**Status:** issues_found

## Summary

Scope: the files changed against `origin/develop`, without `.planning/` and
without the binary store files of the fixture (`pack/`, `snap/`, `name/`,
`branch/`). A scan of the readable strings of those binary files found only
the fixture file names and contents and the object magic strings: no home
path, no e-mail, no user name, no host name and no work-side name. The pack
payloads look encoded, so this scan is not a full proof.

No Critical issue was found. The fixture, MANIFEST, SHA256SUMS and MAKE.md
agree: 13 store files, the `created_at` value 1797383220 is
2026-12-16 01:07 UTC as MAKE.md says, the host is x86_64, and the lister
commit `6a0ce702` is an ancestor of HEAD with no later change to
`fixture-list.py`. `follow_interval_secs: Some(0)` starts no follower thread
(`mount.rs:1185`), so the in-process branch check has no timed loop. The test
uses `ManualClock` and has no real wait. No timeout or retry was raised. The
public text of the change has no owner-rule break.

The main concerns:

- The test-only read bytes hook adds a shared mutex lock and an `Arc` clone
  to each `read_root` call in release builds (WR-01).
- The in-process check can hang on a broken reader (WR-02). It also does not
  check the size attribute, so on macOS a wrong `st_size` passes (WR-03).
- `docs-check.py` now accepts `--format`, `--dir`, `--pattern` and
  `--hostname` on every docs page (WR-04).
- `fixture-v11.sh` can block on `mountpoint` with a hung daemon, until the
  CI job timeout (WR-05; not reproduced).

The necessity rubric (`necessity-review.md`) was read and applied.

## Narrative Findings (AI reviewer)

## Warnings

### WR-01: Test-only hook costs a mutex lock on each read in release builds

**Fix status:** fixed in 0abcbf77. A flag `read_bytes_hook_on` (AtomicBool) is set by the setter; `read_root` locks the hook only when the flag is set. The setter still forwards to the served view.

**File:** `crates/slicefs/src/filesystem.rs:3213-3219`
**Issue:** `read_root` now calls `self.read_bytes_hook.lock().clone()` on
every call, in every build. Every read worker locks this one mutex. The
existing `read_hook` is locked only on the shared-reader branch of
`read_root_cached`. The new lock is on all paths: the first-open path, the
private-reader path, the stream-clone path (line 4173), and once for each base
fragment of an overlay read (line 4189). The hook is always `None` outside
tests, so release builds pay for a lock they never use. In a release build
the ranked mutex does no rank check, so the cost is one lock and unlock of a
mutex that all read workers share, beside the `readers` map lock. Nobody
measured the cost.
**Fix:** Check a flag before the lock, so that the normal path has only a
relaxed atomic load:
```rust
// field
read_bytes_hook_on: AtomicBool,

// test_set_read_bytes_hook
self.read_bytes_hook_on.store(hook.is_some(), Ordering::Release);
*self.read_bytes_hook.lock() = hook.clone();

// read_root
let mut out = self.read_root_cached(ino, root, offset, size)?;
if self.read_bytes_hook_on.load(Ordering::Relaxed) {
    if let Some(hook) = self.read_bytes_hook.lock().clone() {
        hook(ino, &mut out);
    }
}
Ok(out)
```
Another fix is a `test-hooks` cargo feature that only dev-dependencies turn
on.

### WR-02: The in-process read loop is unbounded

**Fix status:** fixed in d85b3f22. `read_all` stops when the data passes the size attribute and returns an error. A test hook that adds a byte to each reply shows it.

**File:** `crates/slicefs/tests/store_v11_fixture.rs:189-198`
**Issue:** `read_all` stops only on an empty block. Some reader regressions
never return an empty block, for example a reader that ignores `offset` or
pads past the end. A later format change is exactly when such a bug can
occur. Then the test loops forever, and `out` grows without limit. The test
hangs or runs out of memory, and it gives no error with the ref and path.
This breaks the owner rule that every wait is bounded.
**Fix:** Bound the loop with the size from `lookup_bytes`, and fail when the
reader returns more:
```rust
fn read_all(fs: &SliceFsFilesystem, ino: u64, size: u64, path: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while (out.len() as u64) <= size {
        match handlers::handle_read(fs, ino, out.len() as u64, PIECE) {
            handlers::DataResult::Ok(block) if block.is_empty() => return Ok(out),
            handlers::DataResult::Ok(block) => out.extend_from_slice(&block),
            handlers::DataResult::Error(e) => return Err(format!("read {path}: errno {e}")),
        }
    }
    Err(format!("read {path}: more than {size} bytes"))
}
```

### WR-03: The in-process check does not check the size attribute

**Fix status:** fixed in 9f1b5c4c. The line holds `meta.size`, and a read with a different byte count is an error. A test hook that drops a byte shows it.

**File:** `crates/slicefs/tests/store_v11_fixture.rs:232-234`
**Issue:** The size field of a regular file line is `data.len()`, the number
of bytes read. It is not `meta.size`, the stored inode size that
`lookup_bytes` and `getattr` report (`get_inode`, `filesystem.rs:5366`). The committed read path (`test_read`, line 4194 onward) does not clamp
the read to `meta.size`. A regression in the decode of the inode size
therefore passes this check. On macOS this test is the only fixture check,
so a wrong `st_size` there passes CI. The Linux script checks it, because
`fixture-list.py` writes `st.st_size` (line 75).
**Fix:** Compare both values. Put the attribute in the line, and fail when
the data length differs:
```rust
S_IFREG => {
    let data = read_all(fs, ino, meta.size, &path)?;
    if data.len() as u64 != meta.size {
        return Err(format!("{path}: size attribute {} but {} bytes read", meta.size, data.len()));
    }
    format!("{path}  {}  {}  {mode:o}", sha256_hex(&data), meta.size)
}
```

### WR-04: docs-check now accepts four generic flags on every page

**Fix status:** fixed in dfbc2c8d. The six flags are accepted only when their program (gh, tar, docker, unshare) is the last command word before the flag in the same code line or span. The selftest has cases for both sides. On all docs pages, README.md and the fixture pages the only new report is `--dir` of a python script in `docs/research/prolly-trees.md:1005` (that page already fails on `--stem`).

**File:** `scripts/docs-check.py:60-65`
**Issue:** `FLAGS_OTHER` is a global allow list (line 180). The new entries
`--format`, `--dir`, `--pattern` and `--hostname` are not slicefs options.
They are common words that a docs page can use in a wrong slicefs command,
for example `slicefs root list --format json` (the real flag is `--json`) or
`--dir` in place of `--local-dir`. Before this change `pages` reported such a
line. Now it accepts the line on every page. The only reason for the change
is the host commands in one file, `store-v11/MAKE.md`. The 52-01 summary
(deviation 5) records this side effect, but nothing fixed it.
**Fix:** Allow these flags only on the line of their own program. For
example, accept a flag of `FLAGS_OTHER` only when the line also has its
program name:
```python
OWNER_WORD = {"--pattern": "gh release download", "--dir": "gh release download",
              "--format": "gh attestation", "--strip-components": "tar ",
              "--hostname": "docker run", "--propagation": "unshare"}
...
if flag not in known and flag not in FLAGS_OTHER:
    errs.append(...)
elif flag not in known and flag in OWNER_WORD and OWNER_WORD[flag] not in line:
    errs.append("%s:%d: %s is no option of slicefs" % (page, n, flag))
```

### WR-05: `mountpoint -q` runs with no timeout

**Fix status:** fixed in 7a3c1146. `timeout -s KILL 10 mountpoint -q`; on exit 137 the wait stops and a FAIL line names the ref. The same bound is in `tar-view.sh` and `raw-names.sh` (Docker runs pass).

**File:** `scripts/docker-linux-test/fixture-v11.sh:50-51`
**Issue:** `mountpoint` calls `stat()` on the mount point (util-linux; the
hang was not reproduced here). On a FUSE mount
the kernel sends this to the daemon as GETATTR. If a reader regression makes
the daemon hang in INIT or in the root getattr, `mountpoint` blocks. Thus the
loop of 20 x 0.5 s is bounded in count, but not in time. The script then
stops at this line until the CI job timeout (30 min), with no `: FAIL` line
that names the ref. The later steps all use `timeout -s KILL`, and step c even
wraps `test -e`. Only this check, which runs first, has no limit. The same
pattern is in `tar-view.sh` and `raw-names.sh`. This script is the one that
must detect reader regressions on old data.
**Fix:**
```bash
for i in $(seq 1 20); do timeout -s KILL 2 mountpoint -q $R/mnt && break; sleep 0.5; done
if ! timeout -s KILL 2 mountpoint -q $R/mnt; then
```

### WR-06: Impossible-state guard — the sums count check equals the regular file count by construction

**Fix status:** fixed in 2e087004 (requires human verification: a necessity finding, fixed on owner request). NREG is now counted by awk on MANIFEST itself, not by the lister; a sums file with one line less fails the test (checked in a shell).

**File:** `scripts/docker-linux-test/fixture-v11.sh:60-61`
**Category:** necessity
**Issue:** `NREG` counts the lines of `$NAME.want` whose 4th field starts
with `100` (`awk -F'  ' '$4 ~ /^100/'`). `NSUM` counts the lines of
`$NAME.sums`. `fixture-list.py sums` uses the same block and the same test
(`mode.startswith("100")`, line 139). It writes its output only at the end
(line 216). If it stops early (`sys.exit(2)` at line 144, or a `ValueError`
at line 138), it writes nothing. Thus `NSUM` is either 0 or `NREG`, and
`NSUM -eq NREG` can never be false when `NSUM -gt 0` is true. The test
`NSUM -gt 0` alone already catches the empty case. The extra test and its
detail line suggest a protection that does not exist.
**Fix:** Keep `[ "$NSUM" -gt 0 ]` and remove the `-eq` test and `NREG`. Or,
if the count must be independent, count the regular files on the mount
(`find $R/mnt -type f | wc -l`) and compare with that number.

## Info

### IN-01: The hook docs say "committed content" and "reply bytes", but the hook also sees uncommitted data and fragments

**Fix status:** fixed in e4c63099 (type, field and setter docs).

**File:** `crates/slicefs/src/filesystem.rs:379-382, 1346-1347, 1630-1631`
**Issue:** `ReadBytesHook` says argument 2 is "the reply bytes". The field
says "each read of committed content". But `read_root` is also called on the
root of a finished stream clone (uncommitted data, line 4173). It is also
called once for each base fragment of an overlay read (line 4189), before the
zeros and the extent parts are put on top. In these cases the hook sees part
of the reply, not the whole reply, and the data can be uncommitted.
**Fix:** Write "the bytes of each read through the per-inode reader (on an
open write handle, a part of the reply before the pending writes go on top)".

### IN-02: The selftest of `fixture-list.py` never runs

**Fix status:** fixed in c4f88631 (`fixture-v11.sh` runs the selftest first).

**File:** `scripts/docker-linux-test/fixture-list.py:163-200`
**Issue:** `selftest` checks `enc`, `dec`, the modes and `sums`. No script,
no workflow and no test calls it. The Rust `enc` and `dec` in
`store_v11_fixture.rs` must stay equal to these, because MANIFEST is the
contract. A change to the Python encoder is not checked automatically.
**Fix:** Run `python3 -I $L selftest || { echo "  lister: FAIL"; F=1; }`
near the top of `fixture-v11.sh`.

### IN-03: The `binary` macro also unsets `merge` for the text files

**Fix status:** fixed in d7176d89. The `.md` pages set `merge` again; all fixture paths keep `-text`; `git status` shows no changed fixture file.

**File:** `.gitattributes:2-5`
**Issue:** `binary` is `-diff -merge -text`. Lines 3-5 set `diff` again but
not `merge`. `git check-attr` shows `merge: unset` for `MANIFEST`. For
MANIFEST and SHA256SUMS this is good, because they must never change. But
`README.md` and `MAKE.md` are docs pages that STE rewrites and docs-check
fixes can change. Two branches that both edit them get a binary conflict
with no line merge. Also, `-text` on line 2 repeats what `binary` sets.
**Fix:** `crates/slicefs/tests/fixtures/store-v11/*.md -text diff merge`, and
`crates/slicefs/tests/fixtures/store-v11/** binary` on line 2.

### IN-04: Duplicate MANIFEST lines merge with no error

**Fix status:** fixed in 69f56314. Two ref lines or blocks for one name, two entry lines with one path, and a bad `%XX` are errors.

**File:** `crates/slicefs/tests/store_v11_fixture.rs:119-121, 274-282, 252-270`
**Issue:** A second `entries NAME` block replaces the first one
(`blocks.insert`). Two entry lines with the same path collapse into one key
in `by_path`. Thus an edited MANIFEST with a duplicate line or block still
passes. Also, the Rust `dec` keeps a bad `%XX` as literal text, but the
Python `dec` raises an error. MANIFEST is frozen and SHA256SUMS does not
cover it, so a strict parser is the only guard against such an edit.
**Fix:** Return an error when `blocks.insert` or the `by_path` collect finds
a key that already exists, and when `dec` finds a `%` with no two hex digits.

### IN-05: A `.DS_Store` in the fixture dir fails the checks on macOS

**Fix status:** fixed in 61cbfcb3 (`.DS_Store` skipped in `files()` and `copy_tree()`, and in `.gitignore`).

**File:** `crates/slicefs/tests/store_v11_fixture.rs:420-441, 134-146`
**Issue:** `sha256sums_match_the_fixture` requires the files on disk to be
exactly the SHA256SUMS list plus the four text files. `copy_tree` copies
every file into the temp store. If a developer opens the fixture dir in
Finder, Finder writes `.DS_Store` files. Then the test fails with "SHA256SUMS
lists each store file", and the full check fails with "the read made the
store file". `.gitignore` has no `.DS_Store` line, so such a file can also
get committed by mistake.
**Fix:** Add `.DS_Store` to `.gitignore`. In `files()`, skip names that start
with `.DS_Store`, or say in the failure text that a stray file is the cause.

### IN-06: An old present-tense sentence reads as if format 11 is not frozen

**Fix status:** fixed in 2b5c5a04 (af:plain; docs-check same-facts and pages pass).

**File:** `docs/design/store-format.md:194-195`
**Issue:** "The format number changes from 10 to 11. Only the number
changes. This change is not the format freeze of #156." The fact is still
true (the number change was not the freeze), but in the present tense a
reader can take it as "format 11 is not frozen". Line 5 and the Stability
section say that format 11 is frozen. The 52-04 plan fixed the same kind of sentence at line 197 ("was not
released at that time"), but not this one.
**Fix:** "At that time, this change was not the format freeze of #156. The
freeze came later (see [Stability](#stability))."

### IN-07: The write probe counts any error as "refused"

**Fix status:** not fixed: not in the requested set.

**File:** `scripts/docker-linux-test/fixture-v11.sh:73-77`
**Issue:** Any exit code other than 0 and 137 counts as a refused write.
This includes `ENOTCONN` from a daemon that stopped and `EIO`. The probe
does not check that the refusal is `EROFS`. Step d will probably catch a
daemon that stopped, so the risk is low.
**Fix:** Keep the error text and check it:
`timeout -s KILL 10 sh -c "echo x > $P" 2>$R/probe.err; RC=$?` and then
`grep -q 'Read-only file system' $R/probe.err`.

## Fix verification

All checks ran in the main checkout (`workflow.use_worktrees` is false), at 2b5c5a04:

- `cargo test -p slicefs --test store_v11_fixture`: 4 passed.
- `cargo clippy --locked -p slicefs --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0.
- `scripts/time-inventory.sh --gate`: exit 0.
- `timeout 590 scripts/docker-linux-test/run.sh fixture-v11`: exit 0 (lister, sums, and all 3 refs ok). `tar-view` and `raw-names` Docker runs: exit 0 (at c4f88631, after the WR-05 change).
- `scripts/docs-check.py selftest`: ok. `pages` on all docs pages, README.md and the fixture pages: the same 32 old reports in `docs/research/` and `docs/superpowers/`, plus the one new `--dir` report of WR-04.
- No fixture store byte changed.

---

_Reviewed: 2026-12-16T01:37:14Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
