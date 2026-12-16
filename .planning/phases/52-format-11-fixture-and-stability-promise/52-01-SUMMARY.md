---
phase: 52-format-11-fixture-and-stability-promise
plan: 01
subsystem: testing
status: complete
tags: [store-format, fixture, v2.6.0, compat]
requires: []
provides:
  - crates/slicefs/tests/fixtures/store-v11/ (format-11 store made once by v2.6.0)
  - MANIFEST grammar (check contract) and SHA256SUMS
  - scripts/docker-linux-test/fixture-list.py (list, section, refs, sums, selftest)
  - crates/slicefs/tests/store_v11_fixture.rs (listing helper, 2 tests)
affects: [52-02, 52-03, 52-04]
tech-stack:
  added: []
  patterns: [one-way fixture with MANIFEST + SHA256SUMS, temp copy before open, in-process tag mount]
key-files:
  created:
    - .gitattributes
    - scripts/docker-linux-test/fixture-list.py
    - crates/slicefs/tests/fixtures/store-v11/MANIFEST
    - crates/slicefs/tests/fixtures/store-v11/SHA256SUMS
    - crates/slicefs/tests/fixtures/store-v11/MAKE.md
    - crates/slicefs/tests/store_v11_fixture.rs
  modified:
    - scripts/docs-check.py
decisions:
  - "The format-11 fixture was made once on 2026-12-16 (UTC) by the attested v2.6.0 linux-x86_64-musl binary; FIXTURE_COMMIT eb8afee3"
  - "docs-check.py FLAGS_OTHER gains the gh, tar, docker and unshare flags that MAKE.md quotes verbatim"
metrics:
  duration: 12m
  completed: 2026-12-16
actuals:
  tokens: 9300
  tasks: 1
  commits: 6
plan_head_before: d413bbb9440747a34d1bde62d1fd4dbfc0e8830b
plan_head_after: f47b8a4d2978fcef9a1b6de787fb72240f4f11fb
---

# Phase 52 Plan 01: Format-11 fixture made by v2.6.0 Summary

A format-11 BLAKE3 store made once by the attested official `v2.6.0` musl release binary in Docker (branch `fixture`, tag `v1`, tag `fixture-clone`; 13 store files, 120,064 bytes) is committed with MANIFEST, SHA256SUMS and MAKE.md; the current build mounts tag `v1` of a temp copy in process and its listing equals the MANIFEST block.

## Results

- **Release asset:** `slicefs-v2.6.0-linux-x86_64-musl.tar.gz`, SHA-256 `39bfe0471169ffcd5457bfca7cd864aee2dab46bce86fc15c871980c9bbe276f`; `shasum -a 256 -c` gave `OK`.
- **Attestation:** `gh attestation verify` exit 0; `sourceRepositoryRef` `refs/heads/main`; signer `.github/workflows/release.yml@refs/heads/main`; source commit `c257befd29a458ef8442cbdc418964476e080fa0`.
- **Run:** 2026-12-16T01:07:00Z, `docker run` exit 0, container hostname `slicefs-fixture`, image `slicefs-fusetest` (rebuilt from the Dockerfile at `6a0ce702`).
- **v2.6.0 read-back of the committed bytes:** `stats` gives `Store format     : 11`, `Access           : read-write`; `scrub` gives `Status           : clean`, `Bad objects      : 0` (2 roots, 73 objects). The three v2.6.0 FUSE mounts listed the same lines as the source trees (cmp).
- **Size:** 120,064 bytes in 13 store files (5 packs, 4 snapshot objects, 3 name records, 1 branch record). Limit 307,200.
- **Empty dirs (not in the fixture):** `gc/`, `lease/`, `moved/`. Kept: `pack/`, `snap/`, `name/`, `branch/`.
- **Ref lines (order of `root list --json`):**
  ```
  ref fixture branch 1e2c05197e532a623d4f02af93380cc7ba608264a12f3eecdd98bc0da4ec3dd58f
  ref v1 tag 1e35f604c4b1d25e7b5c6999c59920805f12396d92edeebf1e6bd7e3857dad0f98
  ref fixture-clone tag 1e2c05197e532a623d4f02af93380cc7ba608264a12f3eecdd98bc0da4ec3dd58f
  ```
  `fixture-clone` has the same target as `fixture`.
- **FIXTURE_COMMIT:** `eb8afee3` (fixture data, MANIFEST, SHA256SUMS, MAKE.md and `.gitattributes` in one commit; `git log -- store-v11/pack store-v11/MANIFEST` gives exactly 1 hash).

## Test output

```
$ python3 -I scripts/docker-linux-test/fixture-list.py selftest
selftest ok

$ cargo test -p slicefs --test store_v11_fixture
running 2 tests
test sha256sums_match_the_fixture ... ok
test the_tag_v1_reads_back ... ok
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s

$ git check-attr text diff -- .../store-v11/SHA256SUMS .../store-v11/pack/00/probe
SHA256SUMS: text: unset / diff: set
pack/00/probe: text: unset / diff: unset
```

A negative probe (an extra untracked file `gc/extra` put beside the fixture for one run, then removed) made `sha256sums_match_the_fixture` fail with `SHA256SUMS lists each store file of the fixture once`. The fixture bytes were checked unchanged after it (`shasum -c`: all OK).

All acceptance criteria of the plan were checked after the commits: MANIFEST lines 1-3, 3 `ref` and 3 `entries` lines, `git ls-files` shows only store dirs and the text files, 5 pack files, no case-only name clash, no `/Users/`, `/home/` or host name in the fixture, no `sleep` in the test file, first line `//!`.

## Commits

| Task step | Commit | Message |
|-----------|--------|---------|
| 1 | `6a0ce702` | test(52-01): fixture-list.py, the lister of the format-11 fixture manifest |
| 5 (support) | `c90c0bce` | chore(52-01): docs-check knows the flags of gh, tar, docker and unshare |
| 7a | `eb8afee3` | test(52-01): the format-11 fixture store made by v2.6.0 |
| 7b | `2ecba70b` | test(52-01): read the v2.6.0 fixture tag in process |
| docs | `e28ed029` | docs(52-01): complete the format-11 fixture plan |
| 7b (fix) | `f47b8a4d` | test(52-01): portable mode bits in the fixture listing |

`commits: 6` is `git rev-list --count d413bbb9..f47b8a4d`; it counts the first SUMMARY commit `e28ed029` too.

## af:plain

| page | change | af:plain | docs-check |
|------|--------|----------|------------|
| crates/slicefs/tests/fixtures/store-v11/MAKE.md | new | yes | ok |

`same-facts DRAFT FINAL`: ok. `pages crates/slicefs/tests/fixtures/store-v11/MAKE.md`: ok.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The first maker run exited 32 after it had finished**
- **Found during:** Task 1, step 4
- **Issue:** the EXIT trap of `make.sh` ran `umount -l` under `set -e`; on a mount point that was already gone, `umount` returned 32 and the shell exited with it, after `make.sh: done`.
- **Fix:** the trap keeps the exit code of the script (`rc=$?; set +e; ...; exit $rc`). `$WORK/out` of the first run was deleted and the maker ran again (allowed before the fixture commit). The committed fixture and MAKE.md are from the second (final) run only; it exited 0.
- **Files modified:** `$WORK/mk/make.sh` (outside the repo; its final text is in MAKE.md)

**2. [Rule 3 - Blocking] docs-check `pages` refused MAKE.md**
- **Found during:** Task 1, step 5
- **Issue:** `scripts/docs-check.py pages` treats each `--flag` in a fenced block as a slicefs option; MAKE.md must quote the exact host commands, which use `--pattern`, `--dir` (gh release download), `--format` (gh attestation verify), `--strip-components` (tar), `--hostname` (docker run), `--propagation` (unshare).
- **Fix:** these six flags were added to `FLAGS_OTHER`, each with its program, as the table already does for docker and cargo. `docs-check.py selftest` still passes.
- **Files modified:** `scripts/docs-check.py`
- **Commit:** `c90c0bce` (a separate commit before the fixture commit; the plan commit order (a), (b) is kept)

**3. [Rule 1 - Bug] Mode bits in the test were not portable**
- **Found during:** final review
- **Issue:** `libc::S_IF*` is `u16` on macOS and `u32` on Linux; the `as u32` casts could trip `clippy::unnecessary_cast` under `-D warnings` on Linux. The key-link pattern `mount::start` was not in the file (a bare `start`).
- **Fix:** local `u32` consts as in `filesystem.rs:32`, and `slicefs::mount::start(...)` by its full path. Tests: 2 passed; clippy on the test target: clean (macOS).
- **Commit:** `f47b8a4d` (test file only; nothing under `store-v11/`)

**4. Requirements FMT-01 and FMT-02 not marked complete (protocol deviation)**
- The plan frontmatter lists both, but FMT-01 needs the CI read-only mount (52-03) and FMT-02 the broken-read-path test (52-02). `requirements.mark-complete` was run and then reverted; the orchestrator can mark them when 52-02 and 52-03 are done.

**5. `docs-check.py` edit is outside `files_modified`**
- Adding `--format` and `--dir` to `FLAGS_OTHER` means `pages` no longer flags those two strings on any docs page (neither is a slicefs option today).

### Notes

- The `slicefs-fusetest` image was rebuilt from the unchanged Dockerfile before the run (`docker build -q`, as `run.sh` does); the image ID changed because the old image was from 2026-12-09.
- The second seed reported `dedup-from: 2 objects found in the base snapshots`.
- The test makes no timed wait; the `App` runs on `ManualClock`.
- FMT-01 and FMT-02 stay open in REQUIREMENTS.md: the CI read-only mount (52-03) and the broken-read-path test (52-02) are still to come. `requirements.mark-complete` was run and then reverted.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs/tests/fixtures/store-v11/MANIFEST, SHA256SUMS, MAKE.md, .gitattributes, scripts/docker-linux-test/fixture-list.py, crates/slicefs/tests/store_v11_fixture.rs
- FOUND commits (ancestors of HEAD): 6a0ce702, c90c0bce, eb8afee3, 2ecba70b, e28ed029, f47b8a4d
