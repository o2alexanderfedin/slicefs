# Phase 42: Reference S3 backend - Context

**Gathered:** 2026-12-07
**Status:** Ready for planning
**Base:** `b7f362c` (origin/develop)

<domain>
## Phase Boundary

SliceFS has a reference S3 backend on `aws-sdk-s3`. It passes the same conformance suite as the local backend, loses no object in GC, and is not in the default daemon build (S3-01 to S3-04). INT-06 and INT-07 also hold on S3.

Most of the code exists. It was written before Phase 41 and outside GSD plans:

- `crates/storage-s3` (the backend: `Packs`, `Roots`, `SharedPacks`, `Values`),
- `crates/storage-engine` (design C: writers, leases, the collector),
- the conformance code in `crates/storage` (`conformance.rs`) and in `crates/storage-engine` (`conformance/`),
- the CI workflow `.github/workflows/storage-s3.yml` (VersityGW 1.11.0 and RustFS 1.0.7 in Docker, plus the two-machine jobs). The last green run is 47736929281 at `ec00498` (develop, by dispatch).

</domain>

<decisions>
## Owner Decisions

- **Verify first (owner, 2026-12-07).** Phase 42 starts with a goal-backward check of the code that exists. Each criterion gets the code, the test and the CI job that prove it. New code comes only for a PARTIAL or GAP item, with the smallest change that closes it. The table is `42-GAPS.md`.
- **Design C (ADR 0001, owner, 2026-12-03).** The product uses the engine of design C (`docs/design/adr/0001-storage-design-c.md`). On S3 the engine stores packs and values through `SharedPacks` and `Values` of `storage-s3`. GC is the engine collector (`storage_engine::collect`, `docs/design/storage-many-writers.md`, part "Collect").
- **Unfinished uploads go to a lifecycle rule (owner, 2026-12-03).** SliceFS does not look for the multipart uploads of others. The bucket needs the rule `AbortIncompleteMultipartUpload` (`docs/design/storage-backends.md`, "The lifecycle rule"). There is no sweep in the code. This is correct.
- **S3-04 has new words (owner, 2026-12-07).** The owner answered the open question below: change the text of S3-04. The new text in `.planning/REQUIREMENTS.md` is: "GC on S3 uses the engine collector protocol: it condemns packs, waits for each writer lease, waits `grace`, then deletes; a test parks a writer between a dedup hit and the root publish and no object is lost." The `RetireList` primitive is not part of S3-04 now. The ROADMAP (Phase 42, criterion 4) and `docs/design/storage-backends.md` use the same words.
- **D4.** The S3 backend is an optional crate behind the cargo feature `s3` of `slicefs-cli`. It is not in the default daemon build.
- **D1/D2.** The write log (journal) and the scratch files stay on the local disk of each host, also for an S3 store.

## Facts that the plans use

- The product does not use `Packs`, `Roots`, `PartWriter` or `RetireList`. A search for `open_writer|PartWriter|.begin(|RetireList` outside `crates/storage` and `crates/storage-s3` finds nothing. These are primitives. Their tests on S3 do not prove the product path.
- The product writes each pack with one conditional PUT of at most 64 MiB (`crates/storage-s3/src/shared.rs:92-115`, `LIMITS.max_write` at `lib.rs:45`). So the daemon never starts a multipart upload. Data larger than the memory bound goes as many packs, with at most `seals_in_flight` packs in RAM.
- The engine collector: condemn (step 6), wait for each writer lease to answer the round or to expire (step 7), then wait `grace` (`crates/storage-engine/src/collect.rs:351-357`), then doom and delete. `grace` is 0 by default (`collect.rs:45`, `slicefs gc --grace`, `crates/slicefs-cli/src/cli.rs:319-321`). A writer with a dedup hit in a condemned pack saves that pack in its lease.
- The lease lock files of #358 are local files in the journal folder (`crates/slicefs-cli/src/content.rs:476-482`, `journal_dir`). No bucket key holds them.

## Open for the owner

- **The words of S3-04 (answered 2026-12-07: change the text, see Owner Decisions).** S3-04 said "retire-then-purge with a grace bound". The `RetireList` primitive (`crates/storage/src/retire.rs`) does that, and its test passes on S3. But the product GC is the engine collector. In the engine, "retire" is condemn, "purge" is doom and delete, and the bound is the lease wait of step 7 (at most `expire`, 15 min) plus `grace` (0 by default). The plan 42-01 proves the product path on S3. The question was: does this mapping meet S3-04, or must the text of S3-04 change? The owner chose a new text.
- `RetireList` and the `Packs`/`Roots` multipart path have no user in the product. Phase 43 (QUAL-04, dead code) can delete them or keep them as primitives. This phase does not touch them.

## Decided autonomously

- [Scope] One plan for each real gap, not one plan for each lab property. The lab suite (`labs/storage-lab`) cannot drive the product crates (the lab is isolated, `labs/storage-lab/scripts/check-isolation.sh`). `42-GAPS.md` maps each lab property that applies to S3 to a product test.
- [Test place] The new S3 test goes into `crates/storage-s3/tests/emulator.rs`. `scripts/storage-s3/emulator.sh` already runs that file on both servers, so no script or workflow change is necessary.

</decisions>

<canonical_refs>
## Canonical References

- `.planning/ROADMAP.md` Phase 42, `.planning/REQUIREMENTS.md` S3-01 to S3-04, INT-06, INT-07
- `docs/design/adr/0001-storage-design-c.md`
- `docs/design/storage-backends.md`, `docs/design/storage-many-writers.md`
- `.planning/phases/41-mount-slicefs-on-the-new-store/41-VERIFICATION.md` (INT-06, INT-07)

</canonical_refs>
