# Phase 52: Format-11 fixture and stability promise - Context

**Gathered:** 2026-12-15
**Status:** Ready for planning

<domain>
## Phase Boundary

Store format 11 of release `v2.6.0` stays readable by each later release, and CI proves it on each PR (issue #156; FMT-01, FMT-02, FMT-03). The phase delivers:
- a committed format-11 fixture store made by the official `v2.6.0` release binary;
- a CI check, run on each PR, that reads the fixture and compares the bytes and hashes of its files with a stored manifest. A test shows that a broken read path fails this check;
- a "Stability" section in `docs/design/store-format.md` and a README line that state the promise. The "preview" and "not frozen" text goes away.

Out of scope: any change to the format itself (format 11 is frozen), a conversion tool, and the read-path rewrite (Phase 54).

</domain>

<decisions>
## Implementation Decisions

### The promise
- Each later release reads a format-11 store made by `v2.6.0`, or converts it with a documented command. Each format change after 11 comes with a read path or a conversion, and a test against the `v2.6.0` fixture. No promise to keep writing format 11. — **Reversibility:** one-way — a published promise in the README and in store-format.md; users and the first program that embeds SliceFS will plan on it.

### The fixture
- One BLAKE3 store (the default hash), made once by the official `v2.6.0` `linux-x86_64-musl` release asset, checked against the release `SHA256SUMS`, and run in Docker. Contents: a branch (made by the first `seed` with the global `--branch fixture` and `--local-dir` outside the store), a named tag, a cloned ref (`root clone`), and files that cover a small file, a file over 1 chunk, a duplicate file (dedup), an empty file, a symlink, a subdirectory and a non-UTF-8 name. Target size under about 300 KiB. — **Reversibility:** one-way — node IDs and commit times are random, so the fixture cannot be made again with the same bytes; the committed bytes are the evidence.
- Kept in git as a plain directory under `crates/slicefs/tests/fixtures/store-v11/`, with only the shared names (`pack/`, `snap/`, `name/`, `branch/`, and `gc/`, `lease/`, `moved/` only if not empty). Add a `.gitattributes` entry that marks the path `-text binary`. — **Reversibility:** costly — moving the fixture to another form later means a new review of committed binary data.
- A `MAKE.md` next to the fixture records the asset name, its SHA-256, the exact commands, and the date. A manifest records `format 11`, `hash blake3-256`, `made-by v2.6.0 <asset sha256>`, the refs (name, kind, commit hash), one line per file (`path  sha256  size  mode`) for each ref, and a `SHA256SUMS` over the raw fixture files to catch accidental edits. — **Reversibility:** costly — the manifest format is the check contract that later releases test against.
- Note: `slicefs store create` is not in `v2.6.0` (it came in `v2.6.1`, commit `0fc6145a`). Make the store with `v2.6.0`'s own first `seed`.

### Decided autonomously
- [CI check] Q: "Where does the check run?" → Selected: "An in-process read in `cargo test --workspace` (Linux in Docker and the macOS runner), plus a Docker FUSE script that mounts a copy read-only (`--root <tag>` and `--read-only --branch fixture`) and runs `sha256sum -c`, added to the `run.sh` smoke/all lines" — tests and scripts only, local to the repo.
- [CI check] Q: "How do tests open the fixture?" → Selected: "Copy it into a temp dir first, then create the empty dirs git drops; never open the committed tree in place" — opening a store writes `lock-*`, dirs and lease records, and CI mounts the repo `:ro`.
- [CI check] Q: "Must a read leave the copy unchanged?" → Selected: "Yes, compare the shared names after the reads (the `records()` pattern of `tar_view_mount_tests.rs:111-130`), leaving out per-machine parts and lease records" — a test assertion, easy to relax.
- [Broken read path] Q: "How is a broken read shown to fail CI?" → Selected: "A test-only hook in the read path (style of `test_set_read_hook`, `filesystem.rs:1617`) corrupts or skips one decode step; the same fixture check function is run with the hook on and must return Err" — test code only.
- [Rule text] Q: "Where is the rule for later format changes written?" → Selected: "In the doc comment at the top of the fixture test file, modelled on `tar_golden_tests.rs:1-9` (each format change after 11 needs a read path or a conversion and a test against this fixture; never make this fixture again), plus a README in the fixture dir and a link from the Stability section" — text only.
- [Docs] Q: "Which docs change?" → Selected: "`README.md:40-41`, `docs/design/store-format.md:5-6` and `:1708` (the not-frozen lines), the new Stability section near Format policy (`:1688`), `docs/user/limits.md:9-10`, `docs/user/upgrade.md:3`, and a decision entry with date in `.planning/PROJECT.md`" — text only.

### Claude's Discretion
- Exact wording of the Stability section and README line, within the promise above. Docs go through af:plain (STE) and docs-check.
- Whether the fixture test also asserts `Access::ReadWrite` for the current build or only a successful read (the promise needs read; pick what keeps the test honest).

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- In-process read with no mount: `store_io_read_tag(app, store, tag, hold)` and `store_io_read_ref(..., branch, hold)` in `crates/slicefs/src/open.rs:381,403`; branch reads through `store_io_read_branch` (`:337`).
- Read-by-path helper: `crates/slicefs-cli/tests/seed_existing_tests.rs:55-62` (`metadata::commit::read_head` → `DictMetadataStore::load_from_root` → `lookup` → `get_manifest` → `content::get_all`). Ref listing: `open::ref_map`. Header: `header::read_parsed`.
- Fixture lookup pattern: `Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tar-v1")` in `crates/slicefs/tests/tar_golden_tests.rs:146`; `SHA256SUMS` check with `object_core::hash::Sha256` at `:254` (no new dependency).
- Store file listing that skips `local/`, `ctl/` and empty `lock-*`: `records()` in `crates/slicefs-cli/tests/tar_view_mount_tests.rs:111-130`.
- Read hook style: `test_set_read_hook` in `crates/slicefs/src/filesystem.rs:1617`.

### Established Patterns
- Format number 11 in two places: `FORMAT_NUMBER` and first header line `slicefs-store 11 (...)` at `crates/slicefs/src/header.rs:52,57`; snapshot `FORMAT: u32 = 11` at `crates/storage-engine/src/snapshot.rs:117`.
- Header is a create-once engine object under tag `sys/format` (`header.rs:1-32,46`); open path `read`/`read_text` (`:572-609`) → `parse` (`:681`), lower number refused at `:690`, higher at `:691`; required lines `:772-801`; flag classes `:860-912`; known flags `:97`.
- Store layout: `crates/storage/src/shared_dir.rs:1-13` and `docs/design/store-format.md:76-158`. Opening creates 8 dirs (`shared_dir.rs:125`). Value keys are percent-encoded (`storage/src/shared.rs:292`).
- Hash: default `blake3-256` (`crates/chunk-store/src/lib.rs:28`); `sha256` is opt-in with `incompat hash-sha256 v2.3` (`header.rs:67-72`).
- `v2.6.0` CLI: global `--branch NAME`, `--local-dir DIR`; `seed STORE SRC [--name T] [--hash ...]`; `root clone SOURCE --name N --kind branch|tag`; `mount STORE MNT --root TAG`; `--read-only --branch B` (`scripts/docker-linux-test/verify-phases.sh:278`).

### Integration Points
- CI: `.github/workflows/ci.yml:88-91` runs `scripts/docker-linux-test/run.sh all` (`cargo test --workspace` plus FUSE smoke, `run.sh:46`); `:105-108` runs `run.sh verify`; macOS runs `cargo test --workspace` (`ci.yml:159`). `run.sh:39` mounts the repo `:ro`.
- A new `scripts/docker-linux-test/fixture-v11.sh` joins the smoke/all lines of `run.sh`.
- Gates: `scripts/time-inventory.sh --gate` (a real sleep in a test needs a `// real time:` reason; prefer none).
- Release assets for `v2.6.0`: linux x86_64/aarch64 gnu and musl tarballs, deb, rpm, macos-universal, `SHA256SUMS` (`gh release view v2.6.0`).

</code_context>

<specifics>
## Specific Ideas

Standing owner rules the planner and executor must follow:
- No `cargo fmt`. No bare `git stash`. No `pkill -f`, `pgrep -f` or `killall`.
- Linux FUSE tests run only in Docker. FSKit/FUSE-T tests on the macOS host use fresh mount names and short timeouts.
- Every commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Coverage floor is 95.00.
- Store format 11 is frozen: no change to what is written.
- Virtual time in tests: injected clock or tokio pause, no fixed real waits.
- Every docs page written or changed goes through af:plain (STE) and docs-check.
- Never name the first user of SliceFS or the owner's work-side projects (say "a program that embeds SliceFS"). No license talk, no home paths, no e-mails in public text.
- Foreground commands stay under 600 s; every background wait is bounded.
- Cure causes; do not raise timeouts or add retries.
- Never name a branch `ci/...`.
- No tags and no releases (release only through `release.yml` on main with owner OK).

</specifics>

<deferred>
## Deferred Ideas

- A second fixture store made with `--hash sha256` (not chosen now; can be added later as an extra fixture without changing this one).
- A conversion command for a future format 12.

</deferred>
