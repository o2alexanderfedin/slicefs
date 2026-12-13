---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 12
subsystem: tar view
status: complete
tags: [tar, import, scanner, pax, gnu, base-256, D-5, OBJ-07]
requires:
  - "49-02: slicefs::tar::canon (TarEntry, EntryKind, BLOCK, padding, TarWriter)"
provides:
  - "slicefs::tar::scan: Scanner, ScanEvent, ScanError, DataReader, Span, MAX_META, normalize_path, PathError"
  - "fixtures crates/slicefs/tests/fixtures/tar-import/ with SHA256SUMS and README"
affects: [49-18]
tech-stack:
  added: []
  patterns: ["streaming block scanner with spans that tile the input", "one shared 1 MiB metadata budget checked before each read", "seeded splitmix64 mutation loop with a peak-held counter"]
key-files:
  created:
    - crates/slicefs/src/tar/scan.rs
    - crates/slicefs/tests/tar_scan_tests.rs
    - crates/slicefs/tests/fixtures/tar-import/{gnu-long,pax-global,base256,trailer,ustar-prefix,sparse,multivolume}.tar
    - crates/slicefs/tests/fixtures/tar-import/SHA256SUMS
    - crates/slicefs/tests/fixtures/tar-import/README
  modified:
    - crates/slicefs/src/tar/mod.rs
decisions:
  - "Spans are half-open (start, end) and tile the input: a member's header_span starts where the last member's padding ends and holds any g, x, L, K, V headers; end_span holds trailing g/V headers and the two zero blocks; only data padding is in no span"
  - "One shared 1 MiB budget (MAX_META) for all held metadata (pending x, L, K and the g values), checked before each read"
  - "Empty values of used pax keys (path, linkpath, size, uid, gid, mtime) are refused: POSIX says 'remove', GNU tar 1.34 says error"
  - "Data on a member that is not a file is refused: GNU tar skips it for links/devices, libarchive does not"
  - "pax g records merge per key (POSIX); bsdtar ignores g entirely, GNU tar applies it"
  - "Path precedence: pax x path > GNU L > pax g path > ustar prefix/name (prefix only with the POSIX magic); same for linkpath/K/linkname"
  - "S and M type flags are refused before the magic check: GNU tar writes M headers with no magic"
  - "A lone zero block (then EOF or a member) is an error; unknown type flags are refused; V labels are skipped into the next header span"
  - "mode holds mode & 0o7777; a NUL type flag with a path ending in / is a directory"
  - "pax mtime with a fraction is its floor (GNU tar tv_sec): -1.5 gives -2"
metrics:
  duration: "about 1 h 30 min"
  completed: 2026-12-12
actuals:
  tokens: 16800   # chars/4 of scan.rs, tar_scan_tests.rs and the fixture README (fixtures are binary, not counted)
  tasks: 3
  commits: 19     # git rev-list --count plan_head_before..HEAD; 8 first-parent commits of this plan (7 + 1 merge), 11 came in with the merge of develop (#551)
plan_head_before: fcd6dd4b6f44e78ca0636c5e2370d7ff52057af6
plan_head_after: 6cf1737ba95da51410872fceb5c51533745561b5
pr: 552
crash_run: none
---

# Phase 49 Plan 12: Tar import scanner Summary

A std-only streaming scanner of ustar, GNU and pax archives: one event per member with the resolved `TarEntry` and exact header and data spans, an end event with end and trailer spans, every header checked, at most 1 MiB of metadata in RAM, and the D-5 path rules as `normalize_path`.

- PR: #552 (https://github.com/o2alexanderfedin/slicefs/pull/552), base develop, head `6cf1737b`, branch `feature/49-12-tar-scan` (the plan named `feature/49-12-tar-scanner`; the coordinator gave this name). It contains `develop` at `cb088da0`. Not merged.
- Crash run: not dispatched. It is optional (owner, 2026-12-10); the exec rules name it for lease/GC/journal/commit/shutdown/store wiring/mount/pool code, and this plan touches none of it.

## Commits (first parent)

| Task | Commit | Message |
|---|---|---|
| 1 RED | def99017 | test(49-12): scan system tar output (RED) |
| 1 GREEN | cfc86eb4 | feat(49-12): tar import scanner |
| 2 RED | daee5fe1 | test(49-12): pax, GNU long records, base-256, path rules (RED) |
| 2 GREEN | 28c69f53 | feat(49-12): pax, GNU long records, base-256 and path rules in the scanner (D-5) |
| 3 | 1dd1bc20 | test(49-12): bad headers and mutation loop for the scanner |
| clippy | 4965790c | test(49-12): clippy: a type for the bad-input cases, a byte string of flags |
| merge | 69d47d3e | Merge origin/develop into feature/49-12-tar-scan |
| review | 6cf1737b | fix(49-12): a negative pax mtime with a fraction is its floor, as in GNU tar |

## API for plan 49-18 (`slicefs::tar::scan`)

- `pub type Span = (u64, u64)`: half-open byte range of the input.
- `pub const MAX_META: usize = 1 << 20`.
- `Scanner::new(r: R) where R: Read`; `next_event(&mut self) -> Result<Option<ScanEvent>, ScanError>` (`None` after `End`; after an error each call gives `ScanError::Failed`); `data_reader(&mut self) -> DataReader<'_, R>` (a `Read` bounded to the data of the last member; EOF inside the data is `UnexpectedEof`, then the next event is `Truncated`); unread data and padding are skipped by the next `next_event`; `peak_held(&self) -> usize` (header block + most metadata held).
- `ScanEvent::Member { entry: TarEntry, header_span: Span, data_span: Span }` and `ScanEvent::End { end_span: Span, trailer_span: Span }`.
- Spans tile the input: `header_span.0` = end of the last member's padding (0 first); `data_span = (header_span.1, header_span.1 + size)`; then padding to 512; `end_span.0` = end of the last member; `end_span.1` = after the two zero blocks; `trailer_span = (end_span.1, EOF)`.
- `entry.path` and link targets are the raw resolved bytes (a directory path usually ends with `/`); 49-18 must call `normalize_path` on paths (and on hard-link targets). `entry.mode` is `mode & 0o7777`.
- `ScanError` kinds (each with `offset`, also via `ScanError::offset()`): `Io`, `Truncated`, `MissingEnd`, `LoneZeroBlock`, `BadChecksum`, `BadMagic`, `BadNumber { field }`, `BadPax { reason }`, `TooBig { what, size }`, `Unsupported { what, typeflag }`, `Orphan`; plus `Failed` (no offset).
- `normalize_path(&[u8]) -> Result<Vec<u8>, PathError>`; `PathError::{Absolute, DotDot, Nul}`; `.`, `./` and empty give the root (empty vector).

## Fixtures (tests/fixtures/tar-import, SHA256SUMS)

| Fixture | Made by | SHA-256 |
|---|---|---|
| base256.tar | hand packer (Python, no tarfile) | 0e5ceaa3e373486a36f227d6f2e3e856e84cdd2e069d4c5b815f3905f6da4693 |
| gnu-long.tar | GNU tar 1.34, debian:bookworm | c39d04f10cd3d9f968d965873cde69690f9c21b51b87fbe031793da012026e67 |
| multivolume.tar | GNU tar 1.34 -M (volume 2) | 619999c032aa6ee1f72739f86f1e779c700e05b91a730fc49ea6bb84a1aa29f9 |
| pax-global.tar | hand packer | 40399eb80b53d981c23bfe19c52ed0b83b20391485dec076a5f17a1047e8f3a8 |
| sparse.tar | GNU tar 1.34 -S | b4dbdd32faa72b45292628a15cb0bdb043d2638b5060a9d1bc26f548d1f5d23f |
| trailer.tar | hand packer | 038af32d177a930e496da921cfe9f614318e8dc6b46fd2d255198102d96498a0 |
| ustar-prefix.tar | hand packer | 0197654e4c04cbcb6e0783af298a1cab463bbe44fd6ce69cfaf236a13b547deb |

GNU tar 1.34 lists pax-global.tar as uid 7 with mtimes 1000000000, 1700000123.75, 1000000000, 1600000000 (the same as the scanner); bsdtar ignores the `g` records. GNU tar rejects empty pax values (`invalid uid=`), which led to the refusal rule.

## Tests

- `cargo test -p slicefs --test tar_scan_tests` (macOS, bsdtar 3.5.3) at `6cf1737b`: 20 passed.
- Same in Docker (slicefs-fusetest, GNU tar 1.34, as root) at `6cf1737b`, with `--test tar_golden_tests`: 20 passed and 8 passed. (A run as uid 65534 was tried at `1dd1bc20` and did not start: the binary glob failed; root only.)
- `mutations_never_panic` with `TAR_SCAN_SEED` 1..20 and the default seed: all pass (28,000 cases per seed; default seed: 5,908 scans to the end, 22,092 errors).
- `cargo test -p slicefs` (whole crate, macOS) at `69d47d3e`: exit 0; every `test result` ok (530 lib tests and all integration tests).
- `scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE ... result=ok`.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0. `scripts/time-inventory.sh --gate`: exit 0.
- CI snapshot after the first push (no wait): Release scripts pass; Linux and macOS pending.
- `shasum -a 256 -c SHA256SUMS` in tar-import: 7 OK.
- No flaky test seen; no issue filed.

## Deviations from Plan

1. **TDD order.** The Task 1 GREEN commit already held the pax, GNU long record, base-256 parsers and `normalize_path`, so the Task 2 RED failed only on the missing fixtures and the Task 3 tests passed on their first run (the error offsets were in Task 1). Task 2 GREEN added the fixtures and one real fix (S and M refused before the magic check, found by the multivolume fixture).
2. **Empty pax values refused** (not the POSIX "remove" rule): GNU tar 1.34 treats them as errors, so an import that accepts them would give a tree that GNU tar does not give.
3. **Extra fixture** `ustar-prefix.tar` (7 fixtures, the plan asked for 6 or more).
4. **Workspace tests:** the plan Task 3 asked for `cargo test --workspace`; the exec rules ask for the crates touched, so `cargo test -p slicefs` ran (one crate touched).
5. **Branch name** `feature/49-12-tar-scan` (from the coordinator), not `feature/49-12-tar-scanner`.
6. **Clippy fix commit** (type alias for the test case tuple, byte string of flags).
7. **mtime floor** (plan said "fractions truncated"): GNU tar 1.34 lists `mtime=-1.5` as 1969-12-31 23:59:59.5 (tv_sec -2), so a negative time with a fraction is floored; a positive one is truncated as before.

## Notes for plan 49-18

- The scanner hands out only member data (through `data_reader`). Header, padding, end and trailer bytes are not given to the caller: the importer must tee the reader (keep every byte it reads) or read the spans again from the source.
- `peak_held` counts the header block and the held metadata. The path and link target of an event are copies for the caller, outside the 1 MiB limit, so RAM can hold up to about 2 MiB for a short time.
- Probe (hand-packed, both tars): data on a symlink is skipped by GNU tar; after a hard link or a directory GNU tar reads it as a header ("Skipping to next header", exit 2); bsdtar says "Damaged tar archive" for all three. This confirms the refusal. POSIX allows a directory with a size and no data; such archives are refused too.
- Refusals stricter than the plan (all reversible): empty pax values; data on a member that is not a file; a lone zero block; unknown type flags; headers with no ustar/GNU magic (old v7); a `g` header whose path and link path, once copied, with the held records exceed 1 MiB.

## Known Stubs

None.

## Threat Flags

None. T-49-26 (normalize_path refuses absolute, `..`, NUL), T-49-27 (1 MiB shared budget checked before the read; data never held; peak counter in the mutation loop) and T-49-28 (checked parsing; 2,000 seeded mutations per input) are mitigated with tests.

## Self-Check: PASSED

- FOUND: crates/slicefs/src/tar/scan.rs, crates/slicefs/tests/tar_scan_tests.rs, tests/fixtures/tar-import/SHA256SUMS (in the worktree and on the PR branch).
- FOUND: def99017, cfc86eb4, daee5fe1, 28c69f53, 1dd1bc20, 4965790c, 69d47d3e, 6cf1737b are ancestors of the PR head.
