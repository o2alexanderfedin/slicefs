---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 02
subsystem: tar view
status: complete
tags: [tar, canonical-writer, golden-vectors, pax, D-3, D-4, Q-49-1]
requires: []
provides:
  - "slicefs::tar::canon: TarEntry, EntryKind, header_bytes, padding, END_BLOCKS, TarWriter (canonical tar writer v1)"
  - "golden vectors crates/slicefs/tests/fixtures/tar-v1/ with SHA256SUMS"
affects: [49-08, 49-17]
tech-stack:
  added: []
  patterns: ["golden fixtures made by an independent hand-packing generator, compared byte for byte"]
key-files:
  created:
    - crates/slicefs/src/tar/mod.rs
    - crates/slicefs/src/tar/canon.rs
    - crates/slicefs/tests/tar_golden_tests.rs
    - crates/slicefs/tests/fixtures/tar-v1/{tree,links,long,numbers,rawname,rawlong}.tar
    - crates/slicefs/tests/fixtures/tar-v1/size8g.hdr
    - crates/slicefs/tests/fixtures/tar-v1/SHA256SUMS
  modified:
    - crates/slicefs/src/lib.rs
decisions:
  - "Rule 14 (Q-49-1): hdrcharset=BINARY is the FIRST pax record (before path), written only when a pax path or linkpath value is not UTF-8"
  - "A directory path may come with or without its trailing /; the writer adds it when missing (same bytes); an empty, absolute, NUL-holding or slash-ended file path is TarError::BadPath"
  - "Raw-name vectors are only listed (not extracted) on macOS: APFS refuses non-UTF-8 names (EILSEQ); Linux extracts them"
metrics:
  duration: "about 1 h 10 min"
  completed: 2026-12-12
actuals:
  tokens: 8400    # chars/4 of the source and test files (fixtures are binary, not counted)
  tasks: 3
  commits: 7
plan_head_before: f86baf2ad6758dd3036fad97f03dd8518130f9bf
plan_head_after: cf550a15da266931823115e4bef137495d5b4449
---

# Phase 49 Plan 02: Canonical tar writer v1 Summary

A std-only canonical tar writer (POSIX ustar, pax only for overflow, raw non-UTF-8 names with `hdrcharset=BINARY`), fixed by seven golden fixtures that an independent generator made, and cross-checked with GNU tar 1.34 and bsdtar 3.5.3.

- PR: #536 (https://github.com/o2alexanderfedin/slicefs/pull/536), base develop, head `cf550a15`, branch `feature/49-02-tar-writer`. Not merged.
- Crash run: not dispatched. It is optional, and the exec rules name it only for lease/GC/journal/commit/shutdown/store wiring/mount/pool code; this plan touches none of that.
- Task 3: done (Q-49-1 answered in 49-OWNER-DECISIONS: `hdrcharset=BINARY`).

## Commits

| Task | Commit | Message |
|---|---|---|
| 1 RED | 88621755 | test(49-02): one empty file, hand-derived header (RED) |
| 1 GREEN | c925f46f | feat(49-02): canonical tar writer v1, ustar headers |
| 2 RED | 75b429a8 | test(49-02): golden vectors of the canonical tar writer (RED) |
| 2 GREEN | a6c053c9 | feat(49-02): pax overflow records and the v1 rules |
| 3 RED | ed18a514 | test(49-02): non-UTF-8 names over 100 bytes, hdrcharset vector (RED) |
| 3 GREEN | a9e36b18 | feat(49-02): non-UTF-8 pax values (Q-49-1) |
| review | cf550a15 | fix(49-02): a directory path may come with its slash; bad path tests |

## Vectors and SHA-256

| Fixture | SHA-256 |
|---|---|
| tree.tar | 425b2a31beaa574eda11b45adb17c5716d51b2299afe31ebc521991ccc5fe6aa |
| links.tar | f3563ad9cd1948646ba744f64c28db9862a155ef994049ddd2d2bd0b78445b78 |
| long.tar | c398d8818ac77f242b2a5c6d4f1a3f68ba53e8f2c2466dbf6250d09d69d4802e |
| numbers.tar | 7dba4e632840d3f7e32882675497289bfc09edf41f583c97d21d5e04dfb4843b |
| rawname.tar | 70270c17a7bc50eb9854b3b2c141327814340941541defabe106dd6c54231617 |
| rawlong.tar | cc58348cdae819aaeeb9a95a6b80e36c500a0a01d5930ae15d22593c553988dd |
| size8g.hdr | e904c23fa6461d50aa89613dff7ccd23ee87caffcf0abc45899d7cf07a07c5ea |

The fixtures were made one time by a throwaway Python program (not committed) that packs each field from rules 1-14 by hand (no `tarfile` module, no Rust code). The Rust writer then matched every fixture byte for byte on the first GREEN run, so the two implementations agree.

## Review checklist (each header of each vector, by a field parser)

For every header block of every fixture: checksum = sum with field as 8 spaces, 6 octal digits + NUL + space (rule 3) - ok; magic `ustar\0` + `00` (rule 1) - ok; uname/gname all NUL (rule 4) - ok; prefix and pad all NUL (rule 1) - ok; two zero end blocks, length a multiple of 512, no 10,240 padding (rule 7) - ok; devmajor/devminor 7 zeros + NUL except devices (rule 3) - ok.

| Rule | Offset (in header) | Seen |
|---|---|---|
| 1 pax only on overflow | 156 typeflag | `x` only before long/b..., long/c..., long/s, numbers m, n, u, rawlong both, size8g |
| 2 pax header fields | 0, 100-148 | `././@PaxHeader`, `0000644`, uid/gid/mtime zeros; record order `hdrcharset`, `path`, `linkpath` (long/c, rawlong) and `uid`, `gid`, `mtime` (numbers u) |
| 2 record length | pax data | `111 path=` (101-byte path), `135 path=`, `164 linkpath=`, `19 size=8589934592`, `12 mtime=-1`, `20 mtime=8589934592`, `21 hdrcharset=BINARY` |
| 4 mode & 0o7777 | 100 | numbers n: mode 0o1770644 written `0000644` |
| 5 dir `/` | 0 | `B/`, `c/`, `c/d/`, `long/` |
| 6 types | 156 | `0 1 2 3 4 5 6` in tree/links |
| 10 fields under pax | 0, 124, 108, 116, 136 | first 100 bytes of path/target; size/uid/gid/mtime octal zeros |
| 11 size 0 for non-files | 124 | dirs, links, FIFO, devices all `00000000000` |
| 13 100-byte name | 0..100 | long/a... fills all 100 bytes, no NUL |
| 14 raw bytes | 0, pax data | rawname `66 ff 2e 62 69 6e` raw in name, no pax; rawlong `raw\xfe...`/`tgt\xfd...` raw in records |

### tree.tar, header at 0 (dir `B/`, uid/gid 1000 = 0o1750)
```
00000000: 422f 0000 0000 0000 0000 0000 0000 0000  B/..............
00000060: 0000 0000 3030 3030 3735 3500 3030 3031  ....0000755.0001
00000070: 3735 3000 3030 3031 3735 3000 3030 3030  750.0001750.0000
00000080: 3030 3030 3030 3000 3134 3532 3437 3730  0000000.14524770
00000090: 3430 3000 3030 3734 3632 0020 3500 0000  400.007462. 5...
00000100: 0075 7374 6172 0030 3000 0000 0000 0000  .ustar.00.......
00000140: 0000 0000 0000 0000 0030 3030 3030 3030  .........0000000
00000150: 0030 3030 3030 3030 0000 0000 0000 0000  .0000000........
```
### links.tar, header at 1024 (block device 8, 0o7777777)
```
00000400: 6465 762d 626c 6f63 6b00 0000 0000 0000  dev-block.......
00000460: 0000 0000 3030 3030 3636 3000 3030 3030  ....0000660.0000
00000490: 3430 3000 3031 3131 3132 0020 3400 0000  400.011112. 4...
00000540: 0000 0000 0000 0000 0030 3030 3030 3130  .........0000010
00000550: 0037 3737 3737 3737 0000 0000 0000 0000  .7777777........
```
### long.tar, header at 1536 (pax header of the 101-byte path, size 0o157 = 111)
```
00000600: 2e2f 2e2f 4050 6178 4865 6164 6572 0000  ././@PaxHeader..
00000660: 0000 0000 3030 3030 3634 3400 3030 3030  ....0000644.0000
00000680: 3030 3030 3135 3700 3030 3030 3030 3030  0000157.00000000
00000690: 3030 3000 3031 3134 3736 0020 7800 0000  000.011476. x...
```
### numbers.tar, header at 6144 (`u`: uid, gid, mtime all zeros under pax)
```
00001800: 7500 0000 0000 0000 0000 0000 0000 0000  u...............
00001860: 0000 0000 3030 3030 3634 3400 3030 3030  ....0000644.0000
00001870: 3030 3000 3030 3030 3030 3000 3030 3030  000.0000000.0000
00001880: 3030 3030 3030 3100 3030 3030 3030 3030  0000001.00000000
00001890: 3030 3000 3030 3733 3633 0020 3000 0000  000.007363. 0...
```
### rawname.tar, header at 0 (raw `f\xff.bin`, no pax)
```
00000000: 66ff 2e62 696e 0000 0000 0000 0000 0000  f..bin..........
00000080: 3030 3030 3030 3400 3134 3532 3437 3730  0000004.14524770
00000090: 3430 3000 3031 3035 3537 0020 3000 0000  400.010557. 0...
```
### rawlong.tar, header at 0 (pax, size 0o435 = 285 = 21 + 130 + 134)
```
00000000: 2e2f 2e2f 4050 6178 4865 6164 6572 0000  ././@PaxHeader..
00000080: 3030 3030 3433 3500 3030 3030 3030 3030  0000435.00000000
00000090: 3030 3000 3031 3134 3735 0020 7800 0000  000.011475. x...
records: "21 hdrcharset=BINARY\n130 path=raw\xfeyyy...\n134 linkpath=tgt\xfdzzz...\n"
```
### size8g.hdr, header at 0 (pax, size 0o23 = 19), then ustar size `00000000000`
```
00000000: 2e2f 2e2f 4050 6178 4865 6164 6572 0000  ././@PaxHeader..
00000080: 3030 3030 3032 3300 3030 3030 3030 3030  0000023.00000000
00000090: 3030 3000 3031 3134 3636 0020 7800 0000  000.011466. x...
00000200: 3139 2073 697a 653d 3835 3839 3933 3435  19 size=85899345
```

## Cross-check outputs

- macOS (bsdtar 3.5.3): `cargo test -p slicefs --test tar_golden_tests` - 8 passed. Raw-name vectors listed only (APFS: `[Errno 92] Illegal byte sequence` for `f\xff.bin`). bsdtar mtree output showed the exact bytes: `./raw\376yyy... link=tgt\375zzz...`, `./raw\377xxx...`, `./f\377.bin`, `./l\376 link=f\377.bin`.
- Linux Docker (GNU tar 1.34, image slicefs-fusetest): `cargo test -p slicefs --test tar_golden_tests` - 8 passed as root; the same binary as uid 65534 - 8 passed.
- GNU tar 1.34 prints `tar: Ignoring unknown extended header keyword 'hdrcharset'` (once per such entry), exits 0, and extracts the raw bytes correctly (checked with `od -c`). The test asserts exit status and names, not empty stderr.

## Other checks

- `cargo test -p slicefs` (macOS): all binaries ok, 545 tests passed, 0 failed.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- `scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE ... result=ok`.
- `git diff origin/develop -- crates/slicefs/Cargo.toml`: empty. Forbidden pax key grep: 0.

## Deviations from Plan

1. **[Rule 3 - Blocking] SHA-256 in the test via `object_core::hash::Sha256`.** The plan said "with `sha2`, already in the workspace", but `slicefs` has no direct `sha2` dependency and the acceptance needs an empty `Cargo.toml` diff. `object-core` (already a dependency) exposes SHA-256 through `ObjectHasher::digest`.
2. **[Rule 3 - Blocking] tree.tar has no file `b`.** "B/" and "b" collide on the case-insensitive APFS of macOS (bsdtar: "Can't replace existing directory with non-directory"). The size-1 file is named `e`; "B" before "a" is still tested.
3. **[Rule 3 - Platform] Raw-name vectors are only listed on macOS.** APFS refuses non-UTF-8 names; the Linux run extracts them and compares bytes with `OsStrExt`.
4. **Devices in links.tar:** the whole archive is listed with `tar -tvf`, and the rest (symlink, hard link, FIFO, file) is extracted with `--exclude dev-*`, so links are checked by extraction too.
5. **Extra tests:** `pax_record_length_crosses_a_power_of_ten` (989-byte path gives `999 path=`, 990 gives `1001 path=`), and `TarError::BadPath`/`BadTarget` checks for empty, absolute, slash-ended and NUL-holding paths (Rule 2: a NUL would cut a name).
6. **Byte choices not in the decision text (named in the PR body):** `hdrcharset=BINARY` first; written only when a pax path/linkpath value is not UTF-8; writer adds the directory `/` when the caller leaves it out (a path with the `/` is accepted too, same bytes; fix commit cf550a15 after the first push).
7. **Crash run not dispatched** (plan said rounds=10, exec rules say optional and only for lease/GC/journal/mount areas).
8. STATE.md, ROADMAP.md and REQUIREMENTS.md are not updated (plan execution rule 1: never edit them).

## Known Stubs

None.

## Threat Flags

None. No network, auth or store surface; T-49-03 and T-49-04 are mitigated (fixtures + SHA256SUMS, no rewrite path; pax for every overflow, data length mismatch is an error).

## Self-Check: PASSED

- Files: canon.rs, mod.rs, tar_golden_tests.rs, 6 .tar, size8g.hdr, SHA256SUMS exist in the worktree.
- Commits 88621755, c925f46f, 75b429a8, a6c053c9, ed18a514, a9e36b18, cf550a15 are ancestors of the PR head.
- `shasum -a 256 -c SHA256SUMS` in the fixture folder: all 7 OK.
