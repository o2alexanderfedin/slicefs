---
phase: "33"
slug: "offline-root-and-pin-commands"
status: draft
nyquist_compliant: true
wave_0_complete: false
created: "2026-11-30"
---

# Phase 33 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust built-in test harness (libtest); `proptest` in `metadata`; `tempfile`; binary tests through `env!("CARGO_BIN_EXE_slicefs")` (no FUSE mount) |
| **Config file** | none (workspace `Cargo.toml`, `.cargo/config.toml`) |
| **Shell setup** | `export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"` before every command: cargo is in `~/.cargo/bin`, `timeout` is in `~/.local/bin` |
| **Quick run command** | `export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH" && timeout 900 cargo test -p <crate> --test <file> </dev/null` (or `--lib <filter>`), plus `cargo check --workspace --all-targets </dev/null` |
| **Full suite command** | `scripts/docker-linux-test/run.sh test` (always pass the mode) |
| **Commit gate** | `cargo test --workspace` green on the host before every commit; `scripts/safety/clippy.sh` clean (pinned CI toolchain, `-D warnings`, lint reasons, `unsafe` count) |
| **Long jobs** | no foreground call over 10 minutes; a longer job (the IN-04 release run) runs in the background and is polled through its log |
| **Estimated runtime** | under 60 s per quick command after the build (a test binary can take about 16 s to start in the large main-tree `target/`); full suite several minutes |

---

## Sampling Rate

- **After every task commit:** the quick command(s) of the task (listed below)
- **After every plan (one plan per wave):** `scripts/docker-linux-test/run.sh test`
- **Before `/gsd-verify-work`:** full suite green
- **Max feedback latency:** 60 seconds (the IN-04 release run of 33-11 Task 1 is by hand, in the background, and is not a feedback gate)
- **No sleeps:** expiry tests inject `now` (library) or plant past/future times with the library (binary); no environment clock

---

## Per-Task Verification Map

From the RESEARCH.md "Validation Architecture" test map, adjusted to the plans. Every command also runs `cargo check --workspace --all-targets`; each plan ends with `scripts/docker-linux-test/run.sh test`.

| Requirement / criterion | Behavior | Test file | Command |
|-------------------------|----------|-----------|---------|
| ROOT-02 (SC1) | `root list` columns, `--kind`, `--json` schema 1, full IDs and hashes, default, mounted; no lock taken | `crates/slicefs-cli/tests/root_commands_tests.rs` (new, 33-01) | `cargo test -p slicefs-cli --test root_commands_tests` |
| ROOT-02 / D16, REG-04 names | shortest unique prefix; name rules; ID text; UTC text; escaping; read retry bounded | `registry.rs`, `roots.rs` unit tests | `cargo test -p metadata --lib registry`; `cargo test -p slicefs-cli --lib roots` |
| MNT-02 (SC5) | held `roots/<id>.lock` = mounted; bare lock file and bare crash marker = not mounted | `root_commands_tests.rs` | `... --test root_commands_tests` |
| ROOT-01 (SC1) | `root create` prints a UUIDv7 ID; target commit has no parent; tree is inode 1 with `.` and `..` | `root_commands_tests.rs` (33-02) | `... --test root_commands_tests create` |
| Offline scope, Pitfall 1, A1 spike | empty log: offline commit keeps owner and head, store mounts; pending log kept and replays; held store refuses changes | `root_commands_tests.rs` | `... --test root_commands_tests` |
| ROOT-03, OQ2, OQ3, OQ5 | checkpoint v2 (high-water, default and expires as reserved properties); default move is one durable RefPut; commits raise the high-water | `registry.rs` unit tests, `segment_registry_tests.rs`, `commit_tests.rs` | `cargo test -p metadata` |
| REG-04 (SC2) | full ID, unique name, prefix >= 6; ambiguous lists candidates; wrong kind | `registry.rs` unit tests (33-04); `root_commands_tests.rs` (33-05) | `cargo test -p metadata --lib registry::tests::resolve`; `... --test root_commands_tests` |
| PIN-01 | TTL grammar; full 66-hex hash only | `registry.rs`, `key.rs` unit tests | `cargo test -p metadata --lib registry::tests::parse_ttl`; `cargo test -p slicefs-traits --lib key` |
| ROOT-03 (SC1) | `set/unset` rename and properties, no commit hash change; default move; reserved keys | `root_commands_tests.rs` | `... --test root_commands_tests` |
| ROOT-04 (SC3) | clone O(1), parent = source commit, no property copied, independent; data kept after source delete + GC | `root_commands_tests.rs` | `... --test root_commands_tests clone`; `... --test root_commands_tests` (33-06) |
| ROOT-05 (SC3) | delete prints last hash; default/last branch need `--force`; mounted ref refused; owner delete detaches; `--gc` and owner delete refused with a pending log; no-default mount refusal; each crash state of a forced owner delete scans, lists, refuses the mount and is repairable | `root_commands_tests.rs` | `... --test root_commands_tests delete`; whole file |
| ROOT-07 (SC3) | `root log` chain newest first; `(pruned)` after GC; damaged parent is an error; no lock | `roots.rs` unit test; `root_commands_tests.rs` | `cargo test -p slicefs-cli --lib roots`; `... --test root_commands_tests log_` |
| PIN-01 (SC4) | `pin add` by ref and by hash; `pin list` pins only; pin keeps data through GC; `pin rm` then GC frees; bad targets write nothing; TTL absolute | `crates/slicefs-cli/tests/pin_expiry_tests.rs` (new, 33-08) | `cargo test -p slicefs-cli --test pin_expiry_tests` |
| PIN-02 (SC4) | injected `now`: ended refs removed one RefDel each (pins and temps); clock behind skips; equal proceeds; held/owner/default skipped; high-water survives commit and reload; pass at command start with a second decide; readers never expire | `pin_expiry_tests.rs` | `... --test pin_expiry_tests expir`; whole file |
| MNT-02 (SC5), PIN-02 | a writable mount holds its ref's lock until `stop()`; a held lock refuses the mount; a read-only mount creates no lock file and shows mounted only when the file exists (known limit); mount start and offline gc run the pass first | `pin_expiry_tests.rs`; `mount.rs` and `roots.rs` unit tests | `... --test pin_expiry_tests`; `cargo test -p slicefs-cli --lib mount`; `--lib roots` |
| CLI parse | nested `root` and `pin` subcommands, global `--json`, hyphen values | `cli.rs` unit tests | `cargo test -p slicefs-cli --lib cli` |
| IN-04 | raw-hash verify time at 1M files | `crates/metadata/tests/ref_scale_bench.rs` (`#[ignore]`) | by hand, in the background (33-11 Task 1) |
| Docs | every command on `docs/user/roots.md`; the read-only mount limit; stale sentences gone; no home paths | docs | doc gates of 33-11 Task 2 |

Per task (planner, 2026-11-30, revised after the plan check):

| Plan-Task | Requirement | Command | Status |
|-----------|-------------|---------|--------|
| 33-01-T1 (tracer, read path) | ROOT-02 | `cargo test -p slicefs-cli --test root_commands_tests`; `--lib cli` | ⬜ |
| 33-01-T2 | ROOT-02, REG-04 | `cargo test -p metadata --lib registry`; `cargo test -p slicefs-cli --lib roots` | ⬜ |
| 33-01-T3 | ROOT-02, MNT-02 | `cargo test -p slicefs-cli --test root_commands_tests` (5 or more); `--test registry_gc_tests` | ⬜ |
| 33-02-T1 (tracer, write path) | ROOT-01 | `cargo test -p slicefs-cli --test root_commands_tests create`; `--lib cli` | ⬜ |
| 33-02-T2 | ROOT-01, REG-04 | `cargo test -p slicefs-cli --test root_commands_tests` (10 or more); `--test registry_gc_tests --test mount_lifecycle_tests` | ⬜ |
| 33-03-T1 | ROOT-03, PIN-02 | `cargo test -p metadata --lib registry` | ⬜ |
| 33-03-T2 | ROOT-03, PIN-02 | `cargo test -p metadata`; `cargo test -p slicefs-cli --test registry_gc_tests --test rehash_tests --test store_header_tests --test commit_object_tests --test root_commands_tests` | ⬜ |
| 33-04-T1 | REG-04 | `cargo test -p metadata --lib registry::tests::resolve`; `... registry::tests::ambiguous` | ⬜ |
| 33-04-T2 | PIN-01 | `cargo test -p metadata --lib registry::tests::parse_ttl`; `cargo test -p slicefs-traits --lib key` | ⬜ |
| 33-05-T1 | ROOT-03, REG-04 | `cargo test -p slicefs-cli --test root_commands_tests`; `--lib cli` | ⬜ |
| 33-05-T2 | ROOT-04 | `cargo test -p slicefs-cli --test root_commands_tests clone`; `--lib cli` | ⬜ |
| 33-06-T1 | ROOT-05, MNT-02 | `cargo test -p slicefs-cli --test root_commands_tests delete`; `--lib cli`; `--test mount_lifecycle_tests --test registry_gc_tests --test rehash_tests --test crash_recovery_tests` | ⬜ |
| 33-06-T2 | ROOT-05, ROOT-04 | `cargo test -p slicefs-cli --test root_commands_tests` | ⬜ |
| 33-07-T1 | ROOT-07 | `cargo test -p slicefs-cli --lib roots`; `--lib cli` | ⬜ |
| 33-07-T2 | ROOT-07 | `cargo test -p slicefs-cli --test root_commands_tests log_`; whole file | ⬜ |
| 33-08-T1 | PIN-01 | `cargo test -p slicefs-cli --test pin_expiry_tests`; `--lib cli` | ⬜ |
| 33-08-T2 | PIN-01 | `cargo test -p slicefs-cli --test pin_expiry_tests` (9 or more) | ⬜ |
| 33-09-T1 | PIN-02 | `cargo test -p slicefs-cli --test pin_expiry_tests expir`; `... the_pass_time` | ⬜ |
| 33-09-T2 | PIN-02 | `cargo test -p slicefs-cli --test pin_expiry_tests --test root_commands_tests` | ⬜ |
| 33-10-T1 | MNT-02, PIN-02 | `cargo test -p slicefs-cli --test pin_expiry_tests mount`; `--lib mount` (keeps `ro_compat_mount_writes_nothing` green); `--lib roots`; `--test mount_lifecycle_tests --test chunk_profile_tests --test store_busy_tests --test store_header_tests` | ⬜ |
| 33-10-T2 | PIN-02 | `cargo test -p slicefs-cli --test pin_expiry_tests offline_gc`; `--test pin_expiry_tests --test gc_cli_tests --test registry_gc_tests --test gc_sweep_tests` | ⬜ |
| 33-11-T1 | IN-04 | `cargo test -p metadata --test ref_scale_bench` (2 ignored); smoke `FILES=3000 ... raw_hash_verify -- --ignored`; one background release run to `target/raw-hash-verify-bench.log`, polled until the table header | ⬜ |
| 33-11-T2 | all (docs) | doc gates (every command named, read-only mount limit, stale sentence gone, links, no home paths, no licensing text) | ⬜ |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `crates/slicefs-cli/src/roots.rs` and `crates/slicefs-cli/tests/root_commands_tests.rs` — created by 33-01 (tracer, read path), extended by 33-02, 33-05, 33-06 and 33-07
- [ ] `RefId::parse`, `RefId::hex`, `validate_name`, `Registry::short_prefix_lens`, `RefEntry::expires_at`, `RootLock` — 33-01
- [ ] `with_offline_store`, `open_offline`, `Now` — 33-02
- [ ] checkpoint v2, `DictMetadataStore::{high_water, note_time, owner}` — 33-03
- [ ] `Registry::resolve`, `parse_ttl`, `ObjectKey::from_hex` — 33-04
- [ ] `crates/slicefs-cli/src/pins.rs` and `crates/slicefs-cli/tests/pin_expiry_tests.rs` — 33-08, extended by 33-09 and 33-10
- [ ] `crates/slicefs-cli/src/expiry.rs` — 33-09
- [ ] `RootLock::try_acquire_existing`, `Started.root_lock` — 33-10
- [ ] `raw_hash_verify` `#[ignore]` case in `crates/metadata/tests/ref_scale_bench.rs` — 33-11

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| raw-hash `put_ref` verify time on a 1,000,000-file state | IN-04 (Phase 32 review) | a release build plus a 1M-file fixture; test-time budget (long runs by hand only) | in the background: `FILES=1000000 timeout 3600 cargo test --release -p metadata --test ref_scale_bench raw_hash_verify -- --ignored --nocapture > target/raw-hash-verify-bench.log 2>&1`; poll with `timeout 540 bash -c 'until grep -q "raw-hash put_ref ms" target/raw-hash-verify-bench.log; do sleep 20; done'` (33-11 Task 1) |

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references
- [x] No watch-mode flags
- [x] Feedback latency < 60s (except the by-hand bench)
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
