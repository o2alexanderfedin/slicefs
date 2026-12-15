# Phase 48: Remote store layout: packs and snapshot metadata - Pattern Map

**Mapped:** 2026-12-11
**Files analyzed:** 12 plans (about 30 files)
**Analogs found:** 11 of 12 plans (the snapshot object writer has only a partial analog)

All paths are under `/Users/alexanderfedin/projects/slicefs/crates/` unless they start with `docs/` or `.github/`. All were checked as git-tracked (no install mirrors). Line numbers are from `develop` on 2026-12-11; `writer.rs` and `collect.rs` move fast, so the executor must re-check them.

## File Classification

| Plan | New/Modified file | Role | Data flow | Closest analog | Match |
|------|-------------------|------|-----------|----------------|-------|
| 48-01 | `metadata/src/store.rs`, `refs.rs`, `kinds.rs`, `pmap.rs`, `closure.rs`, `rehash/*` | model | CRUD | itself: the `xattr` map is the sibling that stays | exact (removal) |
| 48-01 | `slicefs/src/{filesystem,scrub,stats,rehash,content}.rs` | service | request-response | itself (callers of refcount) | exact (removal) |
| 48-01 | `metadata/tests/refcount_tests.rs` and 13 test files that mention refcount | test | CRUD | delete or trim | n/a |
| 48-02 | `docs/design/store-format.md` (layout section) | doc | n/a | existing sections of the same file | exact |
| 48-03 | checkpoint plan; writes `store-format.md`, `storage-many-writers.md` | doc | n/a | none (process) | n/a |
| 48-04 | new `storage-engine/src/snapshot.rs` | utility (format, stream writer, ranged reader) | streaming, file-I/O | `storage-engine/src/pack.rs` (format) and `object-core/src/extsort.rs` (sort, spill) | role-match |
| 48-05 | `storage/src/shared.rs`, `shared_dir.rs` | model + service | file-I/O | `PackName` and `writer_dir` in the same files | exact |
| 48-05 | `storage-s3/src/shared.rs`, `lib.rs` | service | request-response | `put_pack` in `storage-s3/src/shared.rs` | exact |
| 48-05 | `layout_parity` test (new) | test | request-response | `storage/src/conformance.rs` `shared()` plus `storage-s3/tests/stub.rs` | role-match |
| 48-06 | `storage-engine/src/pack.rs`, `writer.rs` (pack part) | service | event-driven (seal, write, retry) | `Writer::write_pack` | exact |
| 48-07 | `storage-engine/src/writer.rs` (split), `store.rs` (`Tuning`) | service + config | transform | `Tuning` in `store.rs` and `State::hit`/`put` in `writer.rs` | exact |
| 48-08 | `writer.rs` (publish), `reader.rs`, `record.rs` | service | request-response | `Commit.packs` coding in `record.rs` | role-match |
| 48-09 | `storage-engine/src/collect.rs` | service | batch | `collect.rs` step 3 (`tables`) and `pick` | exact |
| 48-10 | new `storage-engine/src/dedup.rs` | utility | transform | `storage-engine/src/index.rs` (RAM budget `index_in_ram`) | role-match |
| 48-11 | `slicefs/src/header.rs`, `backend/dir.rs`, `rehash.rs` | config | request-response | itself (format 9 to 10 bump) | exact |
| 48-12 | emulator test, stub test, `.github/workflows/storage-s3.yml`, docs | test | request-response | `storage-s3/tests/stub.rs`, `tests/emulator.rs` | exact |

## Pattern Assignments

### 48-01 Refcount removal

**Analog:** the code itself. Delete these sites, keep the sibling maps.

Sites found (read each file in full before deleting; `content.rs` first, as the research says):
- `metadata/src/store.rs`: `refcounts` field (:336), `refcount_root`/`refcounts: Taken` in the cut (:192-194), `refcount_error` (:285, :450), `MapTree::new("refcounts", Site::Refcounts, empty)` (:462), `root_rec::REFCOUNTS` (:82) and `LOGICAL_BYTES = REFCOUNTS + D` (:83).
- `metadata/src/refs.rs:105` `at(root_rec::REFCOUNTS, K_MAP_REFCOUNT),` and the match arm at :130.
- `metadata/src/kinds.rs:42` `pub const K_MAP_REFCOUNT: u8 = 5;` and `:62` `Site::Refcounts => K_MAP_REFCOUNT`.
- `slicefs/src/scrub.rs`: `saturated_refcount_count` call (:627), the warning (:1039), the field (:158).
- `slicefs/src/stats.rs`: `RefcountDist` (:34), `refcount_distribution` (:105, :304, :325, :584).
- `slicefs/src/rehash.rs:743` stale refcount line; `metadata/src/rehash/{map,mod}.rs`.

Pattern for the root record: `LOGICAL_BYTES` follows the last map slot, so removing `REFCOUNTS` moves `LOGICAL_BYTES` up one slot. Remove the slot, do not zero it (D-17). The root record size changes, so the tests that pin its length must change in the same plan.

Bench: reuse the pool bench from Phase 21 (`metadata/tests/commit_bench.rs`; the macOS workflow is `.github/workflows/pool-bench-macos.yml`). Record 1, 4 and 8 workers before and after.

---

### 48-04 `storage-engine/src/snapshot.rs` (utility, streaming)

**Analog (format and reader):** `storage-engine/src/pack.rs`. Copy these conventions:

```rust
// pack.rs:1-30
//! table: per object, id 33, offset u32, stored u32, raw u32, kind u8
//! tail:  magic 8, count u32, data length u32, hash of the table 16
pub const ID: usize = 33;
pub const ENTRY: usize = ID + 13;
pub const TAIL: usize = 32;
const MAGIC: &[u8; 8] = b"slfspak1";
const FIRST_READ: u64 = 64 << 10;
```
- Own magic (`slfsmeta1`), a tail with a hash of the index, `corrupt(op)` for every mismatch (`pack.rs:47`), `short_hash` for the check (`pack.rs:54-58`).
- Reads use an absolute range after a length is known, as `read_object` in `storage-s3/src/lib.rs:529` (`format!("bytes={off}-{}", ...)`). The S3 stub has no suffix range.

**Analog (sorted stream with bounded RAM):** `object-core/src/extsort.rs` and its use in `collect.rs`: `Sorter<ID>`, `SortCfg`, `TmpDir`, `SORT_CHUNK_BYTES` (`collect.rs:15`, :295, :943 `self.sorter("places")`). Use it for "sorted by node id" (research recommends option b).

**Analog (spool to scratch while hashing):** `TempScratch` at `collect.rs:941` and the `Scratch` trait (`storage/src/scratch.rs`).

**Test analog:** the pack tests in `pack.rs` and `storage::conformance::pages` (`conformance.rs:181`) and `bounded_memory` (`:625`) for the RAM bound check.

---

### 48-05 Key type and one layout (both backends)

**Analog:** `PackName` and its text form.

```rust
// storage/src/shared.rs:34-60
pub struct PackName { pub writer: WriterId, pub num: u64, pub len: u64 }
impl PackName {
    pub fn tail(self) -> String { format!("{:016x}-{:x}", self.num, self.len) }
    pub fn of_tail(writer: WriterId, tail: &str) -> Option<PackName> { ... (name.tail() == tail).then_some(name) }
```
Copy the round-trip rule: the parser returns `Some` only when the text is exactly what the printer gives. Apply it to the new lowercase-hex 33-byte key, so a bad name in a listing is skipped, not trusted.

**Directory backend:** `storage/src/shared_dir.rs`
```rust
// :95-101  dirs made at open
for d in ["pack", "name", "lease", "gc", "branch", "moved", "temp"] { make_dir(&dir.join(d))... }
// :145-153 path and temp name
fn writer_dir(&self, w) -> PathBuf { self.dir.join("pack").join(w.to_string()) }
fn paths(&self, name) -> [PathBuf; 2] { ...[dir.join(&tail), dir.join(tail + NEW)] }
```
The `<h2>/<hex>` fan-out (D-17) replaces `writer_dir`; keep the `NEW` temp name pattern (create under `temp/`, then rename or link).

**S3 backend:** `storage-s3/src/shared.rs`
```rust
// :15-17 prefix  format!("{}/packs/", self.prefix)
// :24-26 values  format!("{}/{}/{key}", self.prefix, space.dir())
// :96-98 create-once
let put = self.client.put_object().bucket(&self.bucket).key(&key);
let put = put.if_none_match("*").metadata(MARK_KEY, &mark);
```
Change the `packs/` prefix to `pack/<h2>/<hex>`. The `Found::Other => AlreadyExists` branch (:110-ish) is where the new rule goes: for a pack key a 412 is an error (D-16 answer 2), and values keep the mark rule. Delete the old layer `format!("{}/pack/", ...)` in `storage-s3/src/lib.rs:440-445` only after a grep shows nothing uses it (D-17).

**Conformance test analog:** `storage/src/conformance.rs:370-380`
```rust
pub fn shared(handle: &(dyn Fn() -> Shared + Sync), conditional_delete: bool) {
    let (p, v) = handle();
    shared_packs(&*p); values(&*v, conditional_delete); value_race(handle);
}
```
Called from `storage/tests/backends.rs:53` (directory), `storage/tests/mem_shared.rs:8`, `storage-s3/tests/stub.rs:70` and `tests/emulator.rs:64`. Add `layout_parity` as one more function here, run through the same three callers. For the name list of the S3 stub, `Stub::seen()` and its stored objects (`storage-s3/tests/common/stub.rs`) give the keys; for the directory, walk the dir and drop `temp/`, `lock-*`, `local/`.

---

### 48-06 Pack tail and `write_pack`

**Analog:** `Writer::write_pack`, `storage-engine/src/writer.rs:1034-1074`.
```rust
fn write_pack(&self, job: &Job) -> Result<()> {
    let len = job.data.len() as u64;
    // After an unclear answer the same bytes go out under a new number.
    for _ in 0..4 {
        let num = { let mut st = self.state(); let num = st.next; st.next += 1; st.writing.insert(num); num };
        let name = PackName { writer: self.id, num, len };
        let wrote = self.store.packs.write_shared(name, Arc::clone(&job.data));
        ...
        match wrote {
            Ok(()) => { st.own.insert(num, (generation, name)); st.add(name, &job.entries)?; ... return Ok(()); }
            Err(e) if unclear(e.kind) => done = Err(e.into()),
            Err(e) => { done = Err(e.into()); break; }
        }
        drop(st);
        self.store.clock.sleep(Duration::from_millis(20));
```
Keep this loop. With variant B the tail now holds writer id and number, so the bytes change on every retry and the key changes with them. The job data must be sealed again per try (the tail depends on `num`), so move the tail write inside the loop. Keep `clock.sleep` (virtual time in tests, D-14).

The 412 read-back is `look_pack` (`storage-s3/src/shared.rs`, after the `put_pack` excerpt). Under variant B, `Found::Other` stays an error.

The collector's "pack of a live writer" test is `collect.rs:930`:
```rust
let of_writer = floors.get(&l.name.writer).is_some_and(|f| l.name.num >= *f);
```
It reads the writer from the name. With a hash key it must read the writer and number from the tail (the collector already reads the table in step 3, `collect.rs:945-949`, `self.store.tables(part, ...)` in chunks of 64).

---

### 48-07 Size and kind routing, `Tuning`

**Analog (config):** `storage-engine/src/store.rs:195-225`, the `Tuning` struct. Add `small_object_max`, `large_object_min`, `small_pack_bytes` next to `pack_bytes` and `max_object`, each with a doc line in the same plain style. Find the `Default` impl in the same file and add the defaults there (8 MiB, 1 MiB, profile minimum).

**Analog (routing):** `writer.rs` `State::hit` (:269) and `put`/`store_new`; `put_node` and `pin` (:799-824) for the node pack class routed by `K_MAP_*` kinds (`metadata/src/kinds.rs`).

**Limits to respect:** `MAX_PACK: u64 = 64 << 20` (`shared_dir.rs:41`), `max_write: 64 << 20` and `min_part: 5 << 20` (`storage-s3/src/lib.rs:49-53`); `ChunkProfile::MAX_LIMIT = 16 << 20` (`object-core/src/lib.rs:94`).

---

### 48-08 Publish path, commit record, reader node source

**Analog:** `storage-engine/src/record.rs`.
```rust
// :36-38
/// The packs that have all objects of the commit. A pack that is gone has
/// a record that says where its objects are now.
pub packs: Vec<PackName>,
// :142-153 coding groups by writer, number deltas
fn packs(&mut self, packs: &[PackName]) { ... self.short(p.num - last); ... }
```
A hash key cannot be delta-coded. Add the snapshot key and length as new fields beside `packs`, coded the same way as the other fields of that file (look at the encode/decode pair and the round-trip tests at the bottom of `record.rs`). `MAX_ROOT = 16 << 20` (`storage/src/lib.rs:43`) bounds the record.

**Reader node source:** `storage-engine/src/reader.rs` `read_located` and `read_pack`. The new source tries the snapshot page index first, then falls back to packs. Test it by opening a branch on a tag, reading and changing a file (research: the largest unknown).

---

### 48-09 Collector

**Analog:** `storage-engine/src/collect.rs`: mark walk (:1004), step 3 table read (:913-973), `pick` (:1105-1125), `copy` (:1130), `write_moved` (:1245), `clean_moved` (:1270). Under O1 the change is small: add a set of "packs named by a retained snapshot" before `pick`, and skip `pick` for them. Read the pack dictionary of each retained snapshot object (a small section; never the pages). Mirror how the commits' `packs` are collected at :343-350.

---

### 48-10 Dedup map

**Analog:** `storage-engine/src/index.rs` for how a RAM budget is honoured (`Index::new(scratch, index_in_ram, index_cache)`, used at `collect.rs:942`). The map is a plain bounded structure; a dropped entry costs a duplicate only. Hook: `State::hit` at `writer.rs:269`, which is checked before packing. The writer index stays the authority (D-10).

Test shape: delete one entry, write the same small file, assert two copies exist and the read returns the right bytes.

---

### 48-11 Format bump

**Analog:** the bump to 10 itself, `slicefs/src/header.rs`.
```rust
// :52-54
pub const FORMAT_NUMBER: u32 = 10;
pub const FORMAT: &str = "slicefs-store 10 (engine store: header with feature flags, commits and refs)\n";
// :438 msg_older(store, n) ; :445 msg_interim_flat_maps (says "format 10 only") ; :450 msg_newer
```
Change the three constants, and the literal "10" in `msg_interim_flat_maps` and any test that pins the first line. Then `grep -rn "slicefs-store 10\|FORMAT_NUMBER"` across `crates/` and `docs/`. `STORE_DIRS` is `backend/dir.rs:15`; it must match the directories made at `shared_dir.rs:99-100`. Rehash (`slicefs/src/rehash.rs`, `docs/design/chunk-store.md` section Rehash) must write new pack keys and snapshot objects under the new hash.

---

### 48-12 Emulator test and docs

**Analog:** `storage-s3/tests/stub.rs` (fast, in-process, `start_paused`; imports at :1-15, `puts` counter at :84) and `storage-s3/tests/emulator.rs` (versitygw and rustfs; run by `.github/workflows/storage-s3.yml` and `scripts/storage-s3/emulator.sh`).
```rust
// stub.rs:84  count the PUT requests the stub saw
let puts = |stub: &Stub| stub.seen().iter().filter(|r| r.starts_with("PUT")).count();
```
Use that to show few packs and no overwrite (assert every key got one PUT, and every PUT carried `If-None-Match: *`). Per D-19, run `storage-s3.yml` by `workflow_dispatch` on the branch and link the run in the PR. Docs go through af:plain.

## Shared Patterns

### Virtual time and a watchdog (all tests)
**Source:** `storage-engine/src/manual_clock.rs` (`ManualClock`); `storage-s3/tests/common` (`paused_store`, `paused_shared`, `tokio_now`). **Apply to:** every new test. No real sleep.

### Create-once and lost answers
**Source:** `storage-s3/src/shared.rs:96-110` (`if_none_match("*")`, mark, `look_pack`). **Apply to:** 48-05, 48-06, snapshot upload in 48-08. Values keep the mark rule; packs change as D-16 says.

### Corruption is an error, never wrong bytes
**Source:** `pack.rs:47` `corrupt(op)` with `ErrorKind::Corrupt`. **Apply to:** `snapshot.rs`, the location table check, the dedup map.

### Backend conformance
**Source:** `storage/src/conformance.rs` `shared()`; callers in `storage/tests/backends.rs`, `mem_shared.rs`, `storage-s3/tests/stub.rs`. **Apply to:** 48-05, 48-06 (one function, three backends).

### Bounded memory
**Source:** `storage/src/conformance.rs:625` `bounded_memory`, `storage/tests/bounded_memory.rs`. **Apply to:** `snapshot.rs` and the dedup map (owner rule: no whole snapshot table in RAM).

### Tuning values, no globals
**Source:** `store.rs` `Tuning` (:195). **Apply to:** all new sizes and budgets.

## No Analog Found

| File | Role | Data flow | Reason |
|------|------|-----------|--------|
| `snapshot.rs` multipart stream upload | service | streaming | The S3 backend has multipart for packs (`max_parts`, `min_part` at `storage-s3/src/lib.rs:49-53`), but nothing uploads a spooled file with a doubling part size. Use RESEARCH.md "Writing as a stream". |
| Two-level page index above about 64,000 pages | utility | file-I/O | Nothing like it. `index.rs` has fence pages and `level_bases` (:149), a loose cousin for the layered lookup. |
| Pack tail with writer id and number | format | n/a | New. Extend `pack.rs` TAIL; `TAIL` is 32 bytes now and the research says 24 bytes more. |

## Notes for the planner

- Wave 1 files are disjoint (`metadata/*` and `slicefs/*` for 48-01, docs for 48-02/03, a new file for 48-04).
- 48-05 and 48-11 both touch the directory list (`shared_dir.rs:99` and `backend/dir.rs:15`). Keep them in different waves as suggested.
- 48-06 and 48-08 both touch `writer.rs`. Split by function: `write_pack` (:1034) against publish.
- All the dependent plans wait for the D-16 answers; a different answer re-plans them, not wave 1.

## Metadata

**Analog search scope:** `crates/storage`, `storage-s3`, `storage-engine`, `metadata`, `slicefs`, `object-core`, workflows.
**Files scanned:** about 25 (targeted reads and greps).
**Pattern extraction date:** 2026-12-11
