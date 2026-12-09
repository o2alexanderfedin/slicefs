# Phase 38: Lab, mocks and conformance suite - Context

**Gathered:** 2026-12-03
**Status:** Ready for planning (no discussion; the owner asked for fast implementation)

<domain>
Build `labs/storage-lab/` (LAB-01 to LAB-06). No product code change.
</domain>

<decisions>
## Owner
- 2026-12-02/03: "I need this implementations yesterday. Postpone your lengthy tests till tomorrow." The Phase 37 baseline queue is stopped (five full cells plus a partial `index10m-linux`). Phase 38 code starts before Phase 37 closes.
- The baseline stays valid for unmodified code: it runs from the pinned worktree `../slicefs-p37-src` (`830b8f2`). Never change that worktree.
- BASE-03 holds: no prototype measurement before the owner approves and freezes PREREG.md. Code and correctness tests are allowed.
- D12: excluded workspace, own target directory, own `Cargo.lock`. D4: `aws-sdk-s3`. No NVMe backend code; a device mock only.

## Decided autonomously (reversible)
- D9: sync traits. D10: VersityGW 1.11.0 main, RustFS 1.0.7 second.
- Few, large plans. Tests that take long (1 GiB stream, emulator race, bench driver runs) are written now with `#[ignore]` or a by-hand script. They run after the owner permits long tests; until then they are reported as NOT RUN, never as passed.
- Short gate for each commit: `cargo test` and clippy in the lab workspace. The lab is excluded from the product workspace, so a lab-only commit needs no product test run; a commit that touches a product file does.
</decisions>

<canonical_refs>
- `.planning/ROADMAP.md` Phase 38 (success criteria), `.planning/REQUIREMENTS.md` LAB-01..06
- `.planning/research/ARCHITECTURE.md`, `PITFALLS.md`, `STACK.md`, `FEATURES.md`
- `.planning/phases/37-baseline-and-pre-registration/PREREG.md` (draft: workloads, gates), `INVENTORY.md` (MemIo switches)
- `crates/chunk-store/src/pack_io.rs`
</canonical_refs>
