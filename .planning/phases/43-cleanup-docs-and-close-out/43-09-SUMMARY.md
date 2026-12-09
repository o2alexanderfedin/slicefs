---
phase: 43-cleanup-docs-and-close-out
plan: 09
subsystem: docs
status: complete
tags: [qual-05, docs, storage-backends, nvme, af-plain]
requires: [43-07, 43-08]
provides:
  - "docs/design/storage-backends.md describes the traits, the backends, how the composition root selects a backend, and the NVMe 2.0 path as designed"
  - "ADR 0001 says that the move into SliceFS is done"
affects: []
key-files:
  created:
    - .planning/phases/43-cleanup-docs-and-close-out/43-09-SUMMARY.md
  modified:
    - docs/design/storage-backends.md
    - docs/design/adr/0001-storage-design-c.md
requirements: [QUAL-05, QUAL-01, QUAL-03, QUAL-04]
metrics:
  completed: 2026-12-08
actuals:
  tokens: 33000
  tasks: 3
  commits: 5
plan_head_before: 4d0d9579d2ca106835d151de0f99454a79937a41
plan_head_after: 85329ca33be1e6ade81d6b3765a621ec30e7abfb
---

# Phase 43 Plan 09: storage-backends.md as built, with the NVMe 2.0 path Summary

Tasks 1, 2 and 3 are done. The branch is rebased onto `develop` at `4d0d9579` (after plan 43-08, PR #396 and PR #395). `plan_head_before` is that base; `commits` and `plan_head_after` are measured before the commit of this SUMMARY.

## Fact check

| id | page | claim | source | token |
|---|---|---|---|---|
| 1 | docs/design/storage-backends.md | the crate storage has the traits, the directory backend and the memory backend | crates/storage/Cargo.toml:6 | Storage traits (packs, roots, journal, scratch) with a local and an in-memory backend |
| 2 | docs/design/storage-backends.md | the crate storage-s3 is the S3 backend | crates/storage-s3/Cargo.toml:6 | Reference S3 backend for the storage traits |
| 3 | docs/design/storage-backends.md | storage-engine has tags, branches, leases and the collector | crates/storage-engine/Cargo.toml:6 | tags, branches, leases and a collector |
| 4 | docs/design/storage-backends.md | storage-cli is the tool slicefs-store | crates/storage-cli/Cargo.toml:9 | name = "slicefs-store" |
| 5 | docs/design/storage-backends.md | slicefs has the trait Backend | crates/slicefs/src/backend.rs:31 | pub trait Backend: Send + Sync { |
| 6 | docs/design/storage-backends.md | slicefs has DirBackend | crates/slicefs/src/backend.rs:47 | pub struct DirBackend; |
| 7 | docs/design/storage-backends.md | slicefs has S3Backend | crates/slicefs/src/backend/s3.rs:32 | pub struct S3Backend { |
| 8 | docs/design/storage-backends.md | ChunkStore is a front over the engine | crates/chunk-store/src/lib.rs:2 | front over the storage engine |
| 9 | docs/design/storage-backends.md | every call site of SliceFS uses ChunkStore | crates/chunk-store/src/lib.rs:4 | Every call site of SliceFS |
| 10 | docs/design/storage-backends.md | the engine keeps the packs through SharedPacks | crates/storage-engine/src/store.rs:157 | pub packs: Arc<dyn SharedPacks>, |
| 11 | docs/design/storage-backends.md | the engine keeps the values through Values | crates/storage-engine/src/store.rs:158 | pub values: Arc<dyn Values>, |
| 12 | docs/design/storage-backends.md | the journal of a branch is a Journal | crates/storage-engine/src/branch_log.rs:49 | fn journal(&self, key: &str) -> Result<Arc<dyn Journal>>; |
| 13 | docs/design/storage-backends.md | a FileJournal is the journal of a branch on one machine | crates/storage-engine/src/branch_log.rs:1 | The journal of a branch on one machine. |
| 14 | docs/design/storage-backends.md | the engine imports FileJournal | crates/storage-engine/src/branch_log.rs:29 | use storage::{FileJournal, Journal, Lsn, WriterId}; |
| 15 | docs/design/storage-backends.md | the index runs are in scratch files | crates/storage-engine/src/index.rs:2 | becomes a sorted run in a scratch file |
| 16 | docs/design/storage-backends.md | TempScratch keeps the index runs | crates/storage-engine/src/writer.rs:1529 | let scratch = Arc::new(TempScratch::new(&store.scratch)); |
| 17 | docs/design/storage-backends.md | the trait SharedPacks | crates/storage/src/shared.rs:85 | pub trait SharedPacks: Send + Sync { |
| 18 | docs/design/storage-backends.md | the trait Values | crates/storage/src/shared.rs:143 | pub trait Values: Send + Sync { |
| 19 | docs/design/storage-backends.md | the protocol is in storage-many-writers.md | crates/storage/src/shared.rs:3 | docs/design/storage-many-writers.md |
| 20 | docs/design/storage-backends.md | packs by writer and number | crates/storage/src/shared.rs:37 | pub writer: WriterId, |
| 21 | docs/design/storage-backends.md | the request of a write is sent one time only | crates/storage/src/shared.rs:89 | is sent one time |
| 22 | docs/design/storage-backends.md | small values with compare and swap | crates/storage/src/shared.rs:141 | Small values with compare and swap |
| 23 | docs/design/storage-backends.md | lists in the order of the keys | crates/storage/src/shared.rs:163 | in order, and the |
| 24 | docs/design/storage-backends.md | the kinds of values (Space) name and lease | crates/storage/src/shared.rs:129 | Space::Lease => "lease", |
| 25 | docs/design/storage-backends.md | the kinds of values gc, branch and moved | crates/storage/src/shared.rs:132 | Space::Moved => "moved", |
| 26 | docs/design/storage-backends.md | a key has at most 240 bytes (MAX_KEY) | crates/storage/src/shared.rs:139 | pub const MAX_KEY: usize = 240; |
| 27 | docs/design/storage-backends.md | a value has at most 16 MiB (MAX_ROOT) | crates/storage/src/lib.rs:43 | pub const MAX_ROOT: usize = 16 << 20; |
| 28 | docs/design/storage-backends.md | a value of Values is checked against MAX_ROOT | crates/storage/src/shared.rs:218 | match value.len() > crate::MAX_ROOT { |
| 29 | docs/design/storage-backends.md | such a value is in RAM as a whole | crates/storage/src/lib.rs:42 | Such a value is in RAM as a whole. |
| 30 | docs/design/storage-backends.md | SharedDir is a backend of SharedPacks | crates/storage/src/shared_dir.rs:277 | impl SharedPacks for SharedDir { |
| 31 | docs/design/storage-backends.md | MemShared is SharedPacks and Values in RAM, for tests | crates/storage/src/mem_shared.rs:3 | [`MemShared`] is [`SharedPacks`] and [`Values`] in RAM |
| 32 | docs/design/storage-backends.md | S3Store implements SharedPacks | crates/storage-s3/src/shared.rs:117 | impl SharedPacks for S3Store { |
| 33 | docs/design/storage-backends.md | S3Store implements Values | crates/storage-s3/src/shared.rs:167 | impl Values for S3Store { |
| 34 | docs/design/storage-backends.md | the trait Packs | crates/storage/src/lib.rs:166 | pub trait Packs: Send + Sync { |
| 35 | docs/design/storage-backends.md | the trait Roots | crates/storage/src/lib.rs:218 | pub trait Roots: Send + Sync { |
| 36 | docs/design/storage-backends.md | the trait Journal is the write log of this host | crates/storage/src/lib.rs:231 | The write log of this host. |
| 37 | docs/design/storage-backends.md | the trait Scratch has files of this host that can be lost | crates/storage/src/lib.rs:246 | Files of this host that nothing durable needs |
| 38 | docs/design/storage-backends.md | Packs and Roots are in a directory, in memory or on S3 | crates/storage/src/lib.rs:5 | local directory, memory or S3 |
| 39 | docs/design/storage-backends.md | all calls block | crates/storage/src/lib.rs:10 | All calls block. |
| 40 | docs/design/storage-backends.md | D9 is the rule of sync traits | labs/storage-lab/crates/proto-c/RULES.md:28 | D9: sync traits |
| 41 | docs/design/storage-backends.md | open_writer opens all four | crates/storage/src/lib.rs:267 | pub fn open_writer(packs: Arc<dyn Packs>, roots: Arc<dyn Roots> |
| 42 | docs/design/storage-backends.md | open_writer opens a FileJournal and a TempScratch | crates/storage/src/lib.rs:271 | scratch: Arc::new(TempScratch::new(local)), |
| 43 | docs/design/storage-backends.md | the engine writer imports no Packs, Roots, RetireList or open_writer | crates/storage-engine/src/writer.rs:29 | use storage::{ErrorKind, Listed, PackName, Space, TempScratch, Version, WriterId, swap_sure}; |
| 44 | docs/design/storage-backends.md | the conformance tests run Packs, Roots and RetireList on each backend | crates/storage/src/conformance.rs:6 | encode, ErrorKind, Journal, Lsn, PackId, PackName, Packs, Result, RetireList, RootKey, Roots, |
| 45 | docs/design/storage-backends.md | a write of a taken name gives AlreadyExists; readers see all or none | crates/storage/src/lib.rs:169 | Readers see all of it or none of it. AlreadyExists when |
| 46 | docs/design/storage-backends.md | a PackName is never used again | crates/storage/src/shared.rs:34 | The name of a pack. It is never used again. |
| 47 | docs/design/storage-backends.md | a PackName has the id of its writer | crates/storage/src/shared.rs:37 | pub writer: WriterId, |
| 48 | docs/design/storage-backends.md | the number of a PackId is never used again | crates/storage/src/lib.rs:45 | The name of a pack. The number is never used again. |
| 49 | docs/design/storage-backends.md | the upper 32 bits of a PackId number are the epoch of the writer | crates/storage/src/lib.rs:48 | The epoch of the writer in the upper 32 bits |
| 50 | docs/design/storage-backends.md | max_pack() of SharedPacks | crates/storage/src/shared.rs:87 | fn max_pack(&self) -> u64; |
| 51 | docs/design/storage-backends.md | SharedDir: 64 MiB | crates/storage/src/shared_dir.rs:41 | const MAX_PACK: u64 = 64 << 20; |
| 52 | docs/design/storage-backends.md | MemShared: 64 MiB | crates/storage/src/mem_shared.rs:35 | const MAX_PACK: u64 = 64 << 20; |
| 53 | docs/design/storage-backends.md | S3Store: 64 MiB | crates/storage-s3/src/lib.rs:45 | max_write: 64 << 20, |
| 54 | docs/design/storage-backends.md | the max_pack of S3Store is LIMITS.max_write | crates/storage-s3/src/shared.rs:119 | LIMITS.max_write |
| 55 | docs/design/storage-backends.md | Tuning::pack_bytes is the most bytes of a pack, in RAM | crates/storage-engine/src/store.rs:48 | The most bytes of a pack, which RAM holds. |
| 56 | docs/design/storage-backends.md | Tuning::pack_bytes is 32 MiB by default | crates/storage-engine/src/store.rs:90 | pack_bytes: 32 << 20, |
| 57 | docs/design/storage-backends.md | the engine fills a pack up to the smaller of pack_bytes and max_pack | crates/storage-engine/src/writer.rs:888 | let most = (t.pack_bytes as u64).min(self.store.packs.max_pack()) as usize; |
| 58 | docs/design/storage-backends.md | Packs writes a pack in parts and reads it in ranges | crates/storage/src/lib.rs:11 | parts and read in ranges |
| 59 | docs/design/storage-backends.md | the most bytes of one part | crates/storage/src/lib.rs:89 | The most bytes of one `write` or one `part`. |
| 60 | docs/design/storage-backends.md | one part has at most 64 MiB | crates/storage/src/local.rs:27 | max_write: 64 << 20, |
| 61 | docs/design/storage-backends.md | a test writes 256 MiB in parts of 4 MiB and checks the memory | crates/storage/tests/bounded_memory.rs:14 | bounded_memory(&local, 256 * MIB as u64, 4 * MIB, 32 * MIB as u64); |
| 62 | docs/design/storage-backends.md | no two writes have the same version, also with the same bytes | crates/storage/src/lib.rs:78 | have the same version, also when they write the same bytes. |
| 63 | docs/design/storage-backends.md | NotFound is certain | crates/storage/src/error.rs:10 | The thing does not exist. This is certain. |
| 64 | docs/design/storage-backends.md | AlreadyExists is certain | crates/storage/src/error.rs:12 | A create found that the name is taken by another write. This is certain. |
| 65 | docs/design/storage-backends.md | CasConflict is certain | crates/storage/src/error.rs:16 | CasConflict, |
| 66 | docs/design/storage-backends.md | Ambiguous: the change can be there or not, or can still arrive | crates/storage/src/error.rs:27 | The outcome is unknown: the change is there as a whole or not at all, |
| 67 | docs/design/storage-backends.md | with Ambiguous the caller reads before it tries again | crates/storage/src/error.rs:28 | The caller reads before it tries again. |
| 68 | docs/design/storage-backends.md | Transient: nothing changed | crates/storage/src/error.rs:21 | Nothing changed. A new try can work. |
| 69 | docs/design/storage-backends.md | a pack of SharedPacks is durable when the write gives Ok | crates/storage/src/shared.rs:84 | A pack is durable when its write gives Ok. |
| 70 | docs/design/storage-backends.md | a change of Values is durable when the call gives Ok | crates/storage/src/shared.rs:141 | A change is durable when its call gives |
| 71 | docs/design/storage-backends.md | a pack of Packs is durable after barrier | crates/storage/src/lib.rs:190 | After Ok all writes before it are durable. |
| 72 | docs/design/storage-backends.md | a root of Roots is durable after barrier | crates/storage/src/lib.rs:225 | After Ok all swaps before it are durable. |
| 73 | docs/design/storage-backends.md | on S3 a pack or a root is durable when the call returns | crates/storage-s3/src/lib.rs:8 | A pack or a root that a call wrote is durable when the call returns. |
| 74 | docs/design/storage-backends.md | a journal record is durable after sync | crates/storage/src/lib.rs:234 | After Ok all records before it are durable. |
| 75 | docs/design/storage-backends.md | after a failed sync each later call that changes the journal fails | crates/storage/src/lib.rs:235 | call that changes the journal fails. |
| 76 | docs/design/storage-backends.md | Packs::abort drops the parts of its own writer after an error | crates/storage/src/lib.rs:180 | Drops the parts of this writer, after an error. |
| 77 | docs/design/storage-backends.md | nobody looks for the parts of others | crates/storage/src/lib.rs:181 | Nobody looks for parts that a killed process left. |
| 78 | docs/design/storage-backends.md | an open of LocalPacks removes the part files with no lock | crates/storage/src/local.rs:6 | An open removes part files |
| 79 | docs/design/storage-backends.md | the open of LocalPacks calls remove_dead | crates/storage/src/local.rs:137 | remove_dead(&p.parts, "") |
| 80 | docs/design/storage-backends.md | SharedDir: many processes can use one directory | crates/storage/src/shared_dir.rs:1 | Many processes can use it. |
| 81 | docs/design/storage-backends.md | each writer has its directory pack/<writer>; a pack is first a .part file | crates/storage/src/shared_dir.rs:5 | pack/<writer>/<pack>.part |
| 82 | docs/design/storage-backends.md | the .part file has a lock | crates/storage/src/shared_dir.rs:232 | new_locked(&part)? |
| 83 | docs/design/storage-backends.md | after the sync the pack gets the name with .new | crates/storage/src/shared_dir.rs:236 | fs::rename(&part, &new)?; |
| 84 | docs/design/storage-backends.md | the directory is synced, then the name loses .new | crates/storage/src/shared_dir.rs:237 | self.sync_dir(&dir)?; |
| 85 | docs/design/storage-backends.md | the last rename to the final name | crates/storage/src/shared_dir.rs:239 | fs::rename(&new, &last) |
| 86 | docs/design/storage-backends.md | only a pack with no .new gives dedup hits | docs/design/storage-many-writers.md:410 | Only a pack without `.new` gives dedup hits |
| 87 | docs/design/storage-backends.md | the link to the part A local directory | docs/design/storage-many-writers.md:402 | ## A local directory |
| 88 | docs/design/storage-backends.md | a value file has its version before the value | crates/storage/src/shared_dir.rs:39 | The bytes of a version, before its value. |
| 89 | docs/design/storage-backends.md | a swap holds a file lock | crates/storage/src/shared_dir.rs:254 | let _lock = self.lock(space.dir()) |
| 90 | docs/design/storage-backends.md | a swap writes and syncs a temporary file | crates/storage/src/shared_dir.rs:266 | self.synced(&file) |
| 91 | docs/design/storage-backends.md | a swap renames the file and syncs the directory | crates/storage/src/shared_dir.rs:270 | fs::rename(&temp, self.value(space, key)) |
| 92 | docs/design/storage-backends.md | LocalPacks: a pack file gets its name with a hard link | crates/storage/src/local.rs:152 | fs::hard_link(&temp, self.packs.join(id.name())) |
| 93 | docs/design/storage-backends.md | LocalPacks: the hard link comes after the bytes are synced | crates/storage/src/local.rs:3 | gets its name with a hard link, after its bytes are |
| 94 | docs/design/storage-backends.md | LocalRoots: a root is replaced by a rename under a file lock | crates/storage/src/local.rs:8 | A root is a file that a rename replaces, under a lock of the directory |
| 95 | docs/design/storage-backends.md | FileJournal is one append file | crates/storage/src/journal.rs:1 | The journal as one append file. |
| 96 | docs/design/storage-backends.md | the file starts with slfsjrn1 | crates/storage/src/journal.rs:24 | const MAGIC: &[u8; 8] = b"slfsjrn1"; |
| 97 | docs/design/storage-backends.md | each record has a CRC, its length and its position | crates/storage/src/journal.rs:4 | each with a CRC, its length and |
| 98 | docs/design/storage-backends.md | an open cuts the file at the first record that is not right | crates/storage/src/journal.rs:7 | An open cuts the file at the first record that is not right. |
| 99 | docs/design/storage-backends.md | TempScratch: a file has no name after the open | crates/storage/src/scratch.rs:1 | A file has no name in the directory after it is |
| 100 | docs/design/storage-backends.md | nothing stays when the process ends | crates/storage/src/scratch.rs:2 | open, so nothing stays when the process ends. |
| 101 | docs/design/storage-backends.md | MemShared keeps whole packs in RAM | crates/storage/src/mem_shared.rs:4 | Packs are in RAM as whole |
| 102 | docs/design/storage-backends.md | MemShared switch: reads fail | crates/storage/src/mem_shared.rs:168 | pub fn fail_reads(&self, on: bool) { |
| 103 | docs/design/storage-backends.md | MemShared switch: writes fail | crates/storage/src/mem_shared.rs:195 | pub fn fail_writes(&self, on: bool) { |
| 104 | docs/design/storage-backends.md | MemShared switch: swaps fail | crates/storage/src/mem_shared.rs:210 | pub fn fail_next_swaps(&self, n: u32) { |
| 105 | docs/design/storage-backends.md | MemShared switch: hold writes | crates/storage/src/mem_shared.rs:220 | pub fn hold_writes(&self, on: bool) { |
| 106 | docs/design/storage-backends.md | MemShared switch: limit the free space | crates/storage/src/mem_shared.rs:163 | pub fn set_space_left(&self, bytes: Option<u64>) { |
| 107 | docs/design/storage-backends.md | MemStore keeps names and states in RAM; pack bytes in one file with no name | crates/storage/src/mem.rs:3 | Names and states are in RAM. The bytes of packs are in one file with no |
| 108 | docs/design/storage-backends.md | MemStore is also a journal | crates/storage/src/mem.rs:372 | impl Journal for MemStore { |
| 109 | docs/design/storage-backends.md | MemStore switch: torn write | crates/storage/src/mem.rs:8 | torn write |
| 110 | docs/design/storage-backends.md | MemStore switch: failed sync | crates/storage/src/mem.rs:9 | failed sync |
| 111 | docs/design/storage-backends.md | MemStore switch: lost answer | crates/storage/src/mem.rs:10 | lost answer |
| 112 | docs/design/storage-backends.md | MemStore switch: CAS conflict | crates/storage/src/mem.rs:11 | CAS conflict |
| 113 | docs/design/storage-backends.md | MemStore switch: a crash drops what is not synced | crates/storage/src/mem.rs:12 | unsynced data is dropped |
| 114 | docs/design/storage-backends.md | S3Store implements Packs | crates/storage-s3/src/lib.rs:581 | impl Packs for S3Store { |
| 115 | docs/design/storage-backends.md | S3Store implements Roots | crates/storage-s3/src/lib.rs:726 | impl Roots for S3Store { |
| 116 | docs/design/storage-backends.md | packs and roots are objects | crates/storage-s3/src/lib.rs:1 | packs and roots as objects |
| 117 | docs/design/storage-backends.md | a value is an object under its kind and key | crates/storage-s3/src/shared.rs:24 | format!("{}/{}/{key}", self.prefix, space.dir()) |
| 118 | docs/design/storage-backends.md | the journal and the scratch files stay on the host (D1, D2) | .planning/REQUIREMENTS.md:10 | D1/D2: the write log stays a local journal on each host. |
| 119 | docs/design/storage-backends.md | a pack of the engine is one request | crates/storage-s3/src/shared.rs:90 | Sends the pack with one request. The request is sent one time. |
| 120 | docs/design/storage-backends.md | the pack request has If-None-Match: * | crates/storage-s3/src/shared.rs:96 | put.if_none_match("*").metadata(MARK_KEY, &mark) |
| 121 | docs/design/storage-backends.md | a swap of a value goes through swap_value | crates/storage-s3/src/shared.rs:182 | self.swap_value(&self.value(space, key), expected, new) |
| 122 | docs/design/storage-backends.md | swap: If-None-Match: * for a create | crates/storage-s3/src/lib.rs:548 | None => put.if_none_match("*"), |
| 123 | docs/design/storage-backends.md | swap: If-Match for a change | crates/storage-s3/src/lib.rs:549 | Some(tag) => put.if_match(tag), |
| 124 | docs/design/storage-backends.md | a remove of a value with its version has If-Match | crates/storage-s3/src/shared.rs:190 | A delete with `If-Match`. |
| 125 | docs/design/storage-backends.md | the SDK does not retry; the backend does, because only it can tell | crates/storage-s3/src/lib.rs:4 | The SDK does not retry. This crate does, because only it can tell if an |
| 126 | docs/design/storage-backends.md | the retry of the SDK is off | crates/storage-s3/src/lib.rs:361 | .retry_config(RetryConfig::disabled()) |
| 127 | docs/design/storage-backends.md | each write carries a mark; the backend reads the object and looks for it | crates/storage-s3/src/lib.rs:6 | Each write carries a mark that no other write has. When an answer does |
| 128 | docs/design/storage-backends.md | the async runtime is private; do not call it from a worker | crates/storage-s3/src/lib.rs:3 | runtime is private. Never call this from a |
| 129 | docs/design/storage-backends.md | plain HTTP only for this host, or when the caller asks | crates/storage-s3/src/lib.rs:10 | Plain HTTP is only for this host, or when the caller asks |
| 130 | docs/design/storage-backends.md | the option allow_http | crates/storage-s3/src/lib.rs:88 | pub allow_http: bool, |
| 131 | docs/design/storage-backends.md | the login chain: variables, profiles, SSO, web identity | crates/storage-s3/src/lib.rs:12 | variables, profiles, SSO, web |
| 132 | docs/design/storage-backends.md | containers and instances; the login is never in an error text | crates/storage-s3/src/lib.rs:13 | identity, containers and instances. It is never in an error text. |
| 133 | docs/design/storage-backends.md | Packs of S3Store makes a multipart upload | crates/storage-s3/src/lib.rs:607 | let begin = self.client.create_multipart_upload(); |
| 134 | docs/design/storage-backends.md | a lost answer or a killed process leaves an upload; the lifecycle rule removes it | crates/storage-s3/src/lib.rs:600 | A lost answer, or a killed process, leaves an upload. The lifecycle rule |
| 135 | docs/design/storage-backends.md | NotFound when the parts are gone; then the pack starts again | crates/storage/src/lib.rs:175 | NotFound when somebody removed the parts: then the pack starts again. |
| 136 | docs/design/storage-backends.md | the end gives NotFound when the parts are gone | crates/storage/src/lib.rs:178 | NotFound when the parts are gone. |
| 137 | docs/design/storage-backends.md | the feature s3 of slicefs | crates/slicefs/Cargo.toml:16 | s3 = ["dep:storage-s3"] |
| 138 | docs/design/storage-backends.md | the feature s3 of slicefs-cli | crates/slicefs-cli/Cargo.toml:29 | s3 = ["dep:storage-s3", "slicefs/s3"] |
| 139 | docs/design/storage-backends.md | off by default; the default daemon has no async runtime, no TLS, no HTTP and no S3 crate; scripts/storage-s3/check-daemon.sh checks it | crates/slicefs/Cargo.toml:15 | async runtime, no TLS, no HTTP and no S3 crate (`scripts/storage-s3/check-daemon.sh`) |
| 140 | docs/design/storage-backends.md | the check of scripts/storage-s3/check-daemon.sh | scripts/storage-s3/check-daemon.sh:2 | the default daemon has no async runtime, no TLS, no HTTP and no S3 |
| 141 | docs/design/storage-backends.md | the trait Backend in crates/slicefs/src/backend.rs is a kind of storage | crates/slicefs/src/backend.rs:30 | A kind of storage. |
| 142 | docs/design/storage-backends.md | scheme(): the URL scheme; "" for a directory | crates/slicefs/src/backend.rs:32 | The URL scheme that this backend serves (`""` for a directory). |
| 143 | docs/design/storage-backends.md | home_key(at): the bytes that name the place | crates/slicefs/src/backend.rs:37 | fn home_key(&self, at: &Location) -> Vec<u8>; |
| 144 | docs/design/storage-backends.md | a keyed digest of them names the host-local folder | crates/slicefs/src/backend.rs:35 | names the host-local folder of the store |
| 145 | docs/design/storage-backends.md | connect(at, home) gives the Parts | crates/slicefs/src/backend.rs:40 | fn connect(&self, at: &Location, home: &Path) -> io::Result<Parts>; |
| 146 | docs/design/storage-backends.md | Parts: packs (SharedPacks) and values (Values) | crates/slicefs/src/backend.rs:24 | pub packs: Arc<dyn SharedPacks>, |
| 147 | docs/design/storage-backends.md | Parts: scratch, a folder of this machine | crates/slicefs/src/backend.rs:27 | pub scratch: PathBuf, |
| 148 | docs/design/storage-backends.md | the connect of DirBackend calls chunk_store::engine::dir_store | crates/slicefs/src/backend.rs:65 | chunk_store::engine::dir_store(dir) |
| 149 | docs/design/storage-backends.md | dir_store: one SharedDir for packs and values, scratch in local/scratch | crates/chunk-store/src/engine.rs:211 | Ok(Store::new(shared.clone(), shared, path.join("local").join("scratch"))) |
| 150 | docs/design/storage-backends.md | S3Backend serves s3:// (scheme s3) | crates/slicefs/src/backend/s3.rs:78 | "s3" |
| 151 | docs/design/storage-backends.md | S3Backend in crates/slicefs/src/backend/s3.rs only with the feature s3 | crates/slicefs/src/backend.rs:18 | pub mod s3; |
| 152 | docs/design/storage-backends.md | S3Backend keeps one S3Store for each bucket and prefix | crates/slicefs/src/backend/s3.rs:20 | The key of a handle in the cache: the bucket and the prefix. |
| 153 | docs/design/storage-backends.md | the cache of S3Store handles | crates/slicefs/src/backend/s3.rs:34 | handles: Mutex<HashMap<Key, Arc<S3Store>>>, |
| 154 | docs/design/storage-backends.md | the scratch folder of S3Backend is scratch in the host-local folder | crates/slicefs/src/backend/s3.rs:101 | scratch: home.join("scratch") |
| 155 | docs/design/storage-backends.md | App::open_store finds the backend for the scheme | crates/slicefs/src/opener.rs:52 | let backend = self.backend(scheme) |
| 156 | docs/design/storage-backends.md | App::open_store: an unknown scheme is an error that names it | crates/slicefs/src/opener.rs:40 | An unknown scheme is an |
| 157 | docs/design/storage-backends.md | a store at a URL needs --local-dir | crates/slicefs/src/opener.rs:54 | store needs --local-dir DIR |
| 158 | docs/design/storage-backends.md | the CLI flag --local-dir | crates/slicefs-cli/src/cli.rs:99 | pub local_dir: Option<std::path::PathBuf>, |
| 159 | docs/design/storage-backends.md | AppBuilder::backend adds a backend | crates/slicefs/src/app.rs:212 | pub fn backend(mut self, b: Arc<dyn Backend>) -> Self { |
| 160 | docs/design/storage-backends.md | AppBuilder::backend replaces the backend of the same scheme | crates/slicefs/src/app.rs:213 | self.backends.retain( |
| 161 | docs/design/storage-backends.md | an App has DirBackend when no backend of the scheme "" is given | crates/slicefs/src/app.rs:211 | directory backend for `""`). |
| 162 | docs/design/storage-backends.md | the build adds DirBackend | crates/slicefs/src/app.rs:243 | backends.push(Arc::new(DirBackend)); |
| 163 | docs/design/storage-backends.md | the CLI adds S3Backend with the feature s3 | crates/slicefs-cli/src/lib.rs:51 | builder.backend(std::sync::Arc::new(slicefs::backend::S3Backend::new(s3))) |
| 164 | docs/design/storage-backends.md | the link to the part Location, Backend and Parts | docs/design/composition-root.md:81 | ### Location, Backend and Parts |
| 165 | docs/design/storage-backends.md | the link to the part How to add a backend | docs/design/composition-root.md:208 | ## How to add a backend |
| 166 | docs/design/storage-backends.md | crates/slicefs/src/backend/dir.rs: free functions of the directory backend | crates/slicefs/src/backend/dir.rs:4 | These are free functions of the directory |
| 167 | docs/design/storage-backends.md | not methods of a backend trait; a command calls them only for a directory store | crates/slicefs/src/backend/dir.rs:5 | backend, not methods of a backend trait: a command calls them only for a |
| 168 | docs/design/storage-backends.md | old_format_line | crates/slicefs/src/backend/dir.rs:21 | pub fn old_format_line(dir: &Path) |
| 169 | docs/design/storage-backends.md | old_format_line reads at most 256 bytes | crates/slicefs/src/backend/dir.rs:28 | f.take(256) |
| 170 | docs/design/storage-backends.md | old_format_line: the first line of the FORMAT file of an older store, for its refusal | crates/slicefs/src/backend/dir.rs:19 | For the refusal of an older store |
| 171 | docs/design/storage-backends.md | has_names: the directory has name/, so it can hold a header | crates/slicefs/src/backend/dir.rs:37 | pub fn has_names(dir: &Path) -> bool { |
| 172 | docs/design/storage-backends.md | has_names checks name/ | crates/slicefs/src/backend/dir.rs:38 | dir.join("name").is_dir() |
| 173 | docs/design/storage-backends.md | has_name_or_branch: name/ or branch/, a tag or a branch | crates/slicefs/src/backend/dir.rs:42 | or a branch. With neither |
| 174 | docs/design/storage-backends.md | looks_like_store: pack/, name/ or branch/, or a FORMAT file | crates/slicefs/src/backend/dir.rs:51 | ["pack", "name", "branch"].iter().any( |
| 175 | docs/design/storage-backends.md | only_store_dirs: each entry is a directory of STORE_DIRS; a rehash target that a crash left | crates/slicefs/src/backend/dir.rs:56 | (a rehash target that a crash left). |
| 176 | docs/design/storage-backends.md | missing_or_empty: not there or empty; a new rehash target | crates/slicefs/src/backend/dir.rs:68 | such a directory is a new store. |
| 177 | docs/design/storage-backends.md | same_place: two paths resolve to one directory | crates/slicefs/src/backend/dir.rs:81 | pub fn same_place(a: &Path, b: &Path) -> bool { |
| 178 | docs/design/storage-backends.md | space: statvfs, and statfs when statvfs gives no block count | crates/slicefs/src/backend/dir.rs:86 | `statvfs` gives no block count |
| 179 | docs/design/storage-backends.md | the function space | crates/slicefs/src/backend/dir.rs:87 | pub fn space(path: &Path) |
| 180 | docs/design/storage-backends.md | STORE_DIRS: pack, name, lease, gc, branch, moved, temp, local | crates/slicefs/src/backend/dir.rs:15 | ["pack", "name", "lease", "gc", "branch", "moved", "temp", "local"] |
| 181 | docs/design/storage-backends.md | RetireList: how a GC removes packs | crates/storage/src/retire.rs:1 | Retire, then purge: how a GC removes packs. |
| 182 | docs/design/storage-backends.md | the list is a root; each step is one swap | crates/storage/src/retire.rs:3 | Each step is one swap of it. |
| 183 | docs/design/storage-backends.md | retire puts packs on the list with a time; they still can be read | crates/storage/src/retire.rs:5 | `retire` puts packs on the list with a time. They still can be read. |
| 184 | docs/design/storage-backends.md | rescue takes packs off the list before a root that needs the pack | crates/storage/src/retire.rs:7 | old pack calls it before it publishes a root that needs the pack. |
| 185 | docs/design/storage-backends.md | purge first marks, then removes, then takes them off the list | crates/storage/src/retire.rs:9 | `purge` first marks the packs that are longer than the grace bound on |
| 186 | docs/design/storage-backends.md | a marked pack cannot be rescued; a rescue and a purge never both work | crates/storage/src/retire.rs:13 | So a rescue and a purge of one pack never both work |
| 187 | docs/design/storage-backends.md | claim fences; an older epoch gives CasConflict | crates/storage/src/retire.rs:17 | `claim` fences: after the claim of an epoch each call of an older epoch |
| 188 | docs/design/storage-backends.md | the GC of the product is the engine collector | crates/storage-engine/src/lib.rs:6 | deletes what nobody needs, beside all of them. |
| 189 | docs/design/storage-backends.md | the collector condemns packs | docs/design/storage-many-writers.md:302 | **Condemn** |
| 190 | docs/design/storage-backends.md | it waits until each writer lease saw the round | docs/design/storage-many-writers.md:303 | Wait until each of them is gone, is |
| 191 | docs/design/storage-backends.md | then it deletes the doomed packs | docs/design/storage-many-writers.md:310 | Delete the doomed packs. |
| 192 | docs/design/storage-backends.md | the link to the part Collect | docs/design/storage-many-writers.md:286 | ## Collect |
| 193 | docs/design/storage-backends.md | storage::conformance: the tests that every backend must pass | crates/storage/src/conformance.rs:1 | The tests that every backend must pass. |
| 194 | docs/design/storage-backends.md | crates/storage/tests/backends.rs: memory and a directory | crates/storage/tests/backends.rs:1 | The conformance tests on the memory backend and on a directory. |
| 195 | docs/design/storage-backends.md | crates/storage-s3/tests/stub.rs: a small S3 server in the test process | crates/storage-s3/tests/stub.rs:1 | The backend on a small S3 server in this process. |
| 196 | docs/design/storage-backends.md | crates/storage-s3/tests/emulator.rs: a real S3 server | crates/storage-s3/tests/emulator.rs:1 | The conformance tests on a real S3 server. |
| 197 | docs/design/storage-backends.md | crates/slicefs/tests/backend_conformance.rs: the shared suite on the Parts of DirBackend | crates/slicefs/tests/backend_conformance.rs:18 | let parts = DirBackend.connect(&at, home).unwrap(); |
| 198 | docs/design/storage-backends.md | crates/storage/tests/bounded_memory.rs: a large pack, the memory of the process | crates/storage/tests/bounded_memory.rs:1 | a large pack takes little memory |
| 199 | docs/design/storage-backends.md | scripts/storage-s3/emulator.sh test: real S3 servers in Docker | scripts/storage-s3/emulator.sh:3 | on real S3 servers in Docker |
| 200 | docs/design/storage-backends.md | two servers by default | scripts/storage-s3/emulator.sh:6 | emulator.sh test [server...]   run the ignored tests (default: both servers) |
| 201 | docs/design/storage-backends.md | storage-s3.yml runs on a push to main | .github/workflows/storage-s3.yml:9 | branches: [main] |
| 202 | docs/design/storage-backends.md | storage-s3.yml runs by hand | .github/workflows/storage-s3.yml:10 | workflow_dispatch: |
| 203 | docs/design/storage-backends.md | storage-engine has a store with faults | crates/storage-engine/src/conformance/mod.rs:1 | For tests: a store with faults, and a model with a checker. |
| 204 | docs/design/storage-backends.md | faults from a seed | docs/design/storage-many-writers.md:526 | faults from a seed |
| 205 | docs/design/storage-backends.md | the link to the part Tests | docs/design/storage-many-writers.md:521 | ## Tests |
| 206 | docs/design/storage-backends.md | Location::parse knows only the scheme s3:// | crates/slicefs/src/location.rs:6 | const S3_SCHEME: &str = "s3://"; |
| 207 | docs/design/storage-backends.md | Location::parse refuses another scheme | crates/slicefs/src/location.rs:28 | a store is a directory or s3://BUCKET/PREFIX |
| 208 | docs/design/storage-backends.md | App::open_store refuses the scheme nvme in a test | crates/slicefs/src/opener.rs:122 | scheme: "nvme".into() |
| 209 | docs/design/storage-backends.md | the error names the scheme nvme | crates/slicefs/src/opener.rs:124 | assert!(e.contains("\"nvme\"") |
| 210 | docs/design/storage-backends.md | NVMe code is postponed, but NVMe 2.0 shapes the design | .planning/REQUIREMENTS.md:9 | NVMe 2.0 backend code is postponed, but NVMe 2.0 shapes the design |
| 211 | docs/design/storage-backends.md | KV: Store, Retrieve, Delete, Exist and List by key | docs/research/nvme2.md:19 | Store, Retrieve, Delete, Exist, List by key |
| 212 | docs/design/storage-backends.md | KV: a key has at most 16 bytes; a BLAKE3-256 digest has 32 | docs/research/nvme2.md:19 | Key at most 16 bytes (a BLAKE3-256 digest is 32) |
| 213 | docs/design/storage-backends.md | KV: Retrieve gives the start of a value | docs/research/nvme2.md:19 | Retrieve returns the start of a value |
| 214 | docs/design/storage-backends.md | KV: atomic for each key, no order across keys | docs/research/nvme2.md:19 | per-key atomicity, no ordering across keys |
| 215 | docs/design/storage-backends.md | KV: the order of List is not defined | docs/research/nvme2.md:19 | List order is not defined |
| 216 | docs/design/storage-backends.md | programs with SLM: a program runs on the drive, on data in the memory of the device | docs/research/nvme2.md:20 | Run a program on the drive over data copied into device memory |
| 217 | docs/design/storage-backends.md | the programs are specific to a device; none runs BLAKE3 or FastCDC; bit for bit | docs/research/nvme2.md:20 | Programs are device-specific; nothing runs BLAKE3 or FastCDC; results must match host hashing bit for bit |
| 218 | docs/design/storage-backends.md | no drive to buy; macOS has no API to send NVMe commands | docs/research/nvme2.md:7 | No drive that implements the standard command sets can be bought, macOS has no NVMe passthrough API |
| 219 | docs/design/storage-backends.md | "was found": the claim rests on a few searches | docs/research/nvme2.md:26 | rests on a few searches: medium confidence. |
| 220 | docs/design/storage-backends.md | on Linux only raw passthrough | docs/research/nvme2.md:19 | Raw passthrough only |
| 221 | docs/design/storage-backends.md | the limits of the stock KV command set are information, not constraints | .planning/REQUIREMENTS.md:9 | The stock KV command set limits are information, not constraints |
| 222 | docs/design/storage-backends.md | with computational storage SliceFS could run its own store logic on the device | .planning/REQUIREMENTS.md:9 | SliceFS could run its own store logic on the device |
| 223 | docs/design/storage-backends.md | the engine runs on the host | labs/storage-lab/crates/proto-c/RULES.md:47 | The engine itself runs on the host |
| 224 | docs/design/storage-backends.md | the device does single steps: check, sweep filter, exists, decompress, cut | labs/storage-lab/crates/proto-c/RULES.md:48 | single steps (check, sweep filter, exists, decompress, cut) |
| 225 | docs/design/storage-backends.md | nothing moves inside the device; packs are blobs and not zones | labs/storage-lab/crates/proto-c/RULES.md:49 | because the packs are blobs and not zones |
| 226 | docs/design/storage-backends.md | each step has a host path; the host checks the results of the device | labs/storage-lab/crates/proto-c/RULES.md:17 | R9: host path for each operation, results can be checked |
| 227 | docs/design/storage-backends.md | the host checks dead ids, found ids, bad objects, all bytes of a get, a sample of the rest | labs/storage-lab/crates/proto-c/RULES.md:17 | The host checks each id that the device calls dead, each found id, each bad object, all bytes of a get, and a sample of the rest. |
| 228 | docs/design/storage-backends.md | the host never trusts a device alone (D6) | labs/storage-lab/crates/proto-c/RULES.md:26 | D6: the host never trusts a device alone |
| 229 | docs/design/storage-backends.md | the write log stays a local journal on each host (D1, D2) | .planning/REQUIREMENTS.md:10 | the write log stays a local journal on each host |
| 230 | docs/design/storage-backends.md | the scratch files stay on this host | crates/storage/src/lib.rs:244 | Files of this host that nothing durable needs. |
| 231 | docs/design/storage-backends.md | N2: no host-only thing in the contract; N4: host path and host check | .planning/REQUIREMENTS.md:12 | NVMe N2 (no host-only assumptions in the contract) and N4 (host fallback and host check of device results) |
| 232 | docs/design/storage-backends.md | an object id has 33 bytes | crates/object-core/src/lib.rs:25 | pub const ID_LEN: usize = 1 + DIGEST_LEN; |
| 233 | docs/design/storage-backends.md | a digest has 32 bytes | crates/object-core/src/lib.rs:22 | pub const DIGEST_LEN: usize = 32; |
| 234 | docs/design/storage-backends.md | SharedPacks::read reads from an offset | crates/storage/src/shared.rs:102 | fn read(&self, name: PackName, off: u64, buf: &mut [u8]) |
| 235 | docs/design/storage-backends.md | Values::list gives the keys in order | crates/storage/src/shared.rs:166 | fn list( |
| 236 | docs/design/storage-backends.md | Values::swap compares a version | crates/storage/src/shared.rs:153 | expected: Option<&Version>, |
| 237 | docs/design/storage-backends.md | the lab: two mocks in memory | labs/storage-lab/crates/devices/src/lib.rs:1 | Two devices in memory |
| 238 | docs/design/storage-backends.md | DeviceMock has the form of NVMe 2.0 computational storage | labs/storage-lab/crates/devices/src/lib.rs:2 | [`DeviceMock`] has the form of NVMe 2.0 computational storage |
| 239 | docs/design/storage-backends.md | KvLowerMock has the limits of a stock NVMe KV device | labs/storage-lab/crates/devices/src/lib.rs:3 | [`KvLowerMock`] has the limits of a stock NVMe KV device. |
| 240 | docs/design/storage-backends.md | no timing model, not a backend | labs/storage-lab/crates/devices/src/lib.rs:5 | They are mocks. They have no timing model, and they are not a backend. |
| 241 | docs/design/storage-backends.md | the facts come from the research notes and were not checked again | labs/storage-lab/crates/devices/src/lib.rs:8 | come from the research notes. They were not checked again |
| 242 | docs/design/storage-backends.md | the programs of labs/storage-lab/crates/facade/src/device.rs work on range sets of SLM | labs/storage-lab/crates/facade/src/device.rs:4 | A program works on a range set of the device memory (SLM: subsystem local |
| 243 | docs/design/storage-backends.md | the programs VerifyHash, Decompress, GcFilter | labs/storage-lab/crates/facade/src/device.rs:26 | Decompress, |
| 244 | docs/design/storage-backends.md | the programs ExistsBatch, CompactCopy, Chunk | labs/storage-lab/crates/facade/src/device.rs:29 | CompactCopy, |
| 245 | docs/design/storage-backends.md | the trait KvSpace in labs/storage-lab/crates/facade/src/kv.rs | labs/storage-lab/crates/facade/src/kv.rs:28 | pub trait KvSpace: Send + Sync { |
| 246 | docs/design/storage-backends.md | KvSpace has store | labs/storage-lab/crates/facade/src/kv.rs:32 | fn store(&self, key: &[u8], value: &[u8], cond: KvCond) |
| 247 | docs/design/storage-backends.md | KvSpace has retrieve and exist | labs/storage-lab/crates/facade/src/kv.rs:35 | fn exist(&self, key: &[u8]) |
| 248 | docs/design/storage-backends.md | KvSpace has delete and list | labs/storage-lab/crates/facade/src/kv.rs:40 | fn list(&self, start: Option<&[u8]>, max: usize) |
| 249 | docs/design/storage-backends.md | KvSpace has flush | labs/storage-lab/crates/facade/src/kv.rs:43 | fn flush(&self) -> Result<()>; |
| 250 | docs/design/storage-backends.md | the conditions IfExists and IfAbsent | labs/storage-lab/crates/facade/src/kv.rs:12 | IfAbsent, |
| 251 | docs/design/storage-backends.md | the order of list can change at each write | labs/storage-lab/crates/facade/src/kv.rs:40 | in an order of the store that can change at each write. |
| 252 | docs/design/storage-backends.md | the lab maps the device onto its own contract (ObjectEngine) | labs/storage-lab/crates/proto-c/RULES.md:3 | The contract is `ObjectEngine` |
| 253 | docs/design/storage-backends.md | open point: is a completed KV Store durable before Flush | docs/research/nvme2.md:115 | Is a completed KV Store durable before Flush? |
| 254 | docs/design/storage-backends.md | open point: 16-byte keys cannot hold a full id | docs/research/nvme2.md:52 | 16-byte keys force truncated digests |
| 255 | docs/design/storage-backends.md | the NVMe scores (N1 to N5) were not computed | docs/design/adr/0001-storage-design-c.md:30 | The NVMe scores (N1 to N5) were not computed |
| 256 | docs/design/storage-backends.md | the NVMe facts were not checked again (DEC-02) | docs/design/adr/0001-storage-design-c.md:31 | checked again (DEC-02). |
| 257 | docs/design/storage-backends.md | no local copy of the index: each open makes it again from the pack tables | crates/storage-engine/src/index.rs:3 | pack tables at each open, so nothing of it must survive. |
| 258 | docs/design/storage-backends.md | a store has one hash: BLAKE3-256 or SHA-256 | crates/chunk-store/src/lib.rs:3 | hash (BLAKE3-256 or SHA-256) |
| 259 | docs/design/storage-backends.md | one hash for all its life | crates/slicefs/src/content.rs:271 | One store has one hash for all its life |
| 260 | docs/design/storage-backends.md | slicefs rehash makes a copy with another hash | crates/slicefs/src/content.rs:272 | `slicefs rehash` makes a copy with another |
| 261 | docs/design/storage-backends.md | the engine has one hash for the store | crates/storage-engine/src/store.rs:165 | The one hash of this store |
| 265 | docs/design/storage-backends.md | N2 and N4 are hard gates of the design | .planning/REQUIREMENTS.md:12 | Hard gates: no local bench loss |
| 266 | docs/design/storage-backends.md | FastCDC is the chunk algorithm of SliceFS | crates/object-core/src/lib.rs:75 | A FastCDC v2020 profile: the min, average and max chunk size in bytes. |
| 267 | docs/design/storage-backends.md | a store at a URL needs a local folder: --local-dir, or local_dir of the configuration | crates/slicefs/src/app.rs:117 | local.or(self.inner.config.host.local_dir.as_deref()) |
| 268 | docs/design/storage-backends.md | the check of the local folder of a URL store | crates/slicefs/src/opener.rs:53 | self.local(mode.local.as_deref()).is_none() |
| 269 | docs/design/storage-backends.md | storage-s3 is on aws-sdk-s3 | crates/storage-s3/Cargo.toml:10 | aws-sdk-s3 = { version = "=1.163.0" |
| 270 | docs/design/storage-backends.md | the tokio runtime is private; do not call it from a tokio worker | crates/storage-s3/src/lib.rs:3 | The tokio runtime is private. Never call this from a tokio worker. |
| 271 | docs/design/storage-backends.md | the TLS library is rustls | crates/storage-s3/src/lib.rs:10 | TLS is rustls. |
| 272 | docs/design/storage-backends.md | the login is the standard chain of AWS | crates/storage-s3/src/lib.rs:12 | The login is the standard chain of AWS |
| 273 | docs/design/storage-backends.md | the two S3 servers are VersityGW 1.11.0 and RustFS 1.0.7 | scripts/storage-s3/emulator.sh:19 | VersityGW 1.11.0 and RustFS 1.0.7 |
| 274 | docs/design/storage-backends.md | rustls is a dependency of storage-s3 | crates/storage-s3/Cargo.toml:13 | rustls = { version = "0.23" |
| 275 | docs/design/storage-backends.md | tokio is a dependency of storage-s3 | crates/storage-s3/Cargo.toml:17 | tokio = { version = "1" |
| 276 | docs/design/adr/0001-storage-design-c.md | PREREG.md was frozen on 2026-12-07 at 18:35:02 UTC | .planning/phases/37-baseline-and-pre-registration/PREREG.freeze:1 | frozen=2026-12-07T18:35:02Z |
| 277 | docs/design/adr/0001-storage-design-c.md | PREREG.freeze records the commit | .planning/phases/37-baseline-and-pre-registration/PREREG.freeze:2 | prereg_commit=d2eef50826eb586b43aedccdd771b25a846d2a64 |
| 278 | docs/design/adr/0001-storage-design-c.md | the baseline was for QUAL-02; the owner removed QUAL-02 on 2026-12-08 | .planning/REQUIREMENTS.md:78 | **Dropped from v2.5** (owner decision, 2026-12-08) |
| 279 | docs/design/adr/0001-storage-design-c.md | QUAL-02 was the check that C is not slower than the old SliceFS | .planning/v2.5-reconcile-37-40.md:22 | QUAL-02 dropped. QUAL-02 was the "no bench loss against the |
| 280 | docs/design/adr/0001-storage-design-c.md | prototype A is in labs/storage-lab/crates/proto-a/ | labs/storage-lab/crates/proto-a/Cargo.toml:2 | name = "lab-proto-a" |
| 281 | docs/design/adr/0001-storage-design-c.md | prototype B is in labs/storage-lab/crates/proto-b/ | labs/storage-lab/crates/proto-b/Cargo.toml:2 | name = "lab-proto-b" |
| 282 | docs/design/adr/0001-storage-design-c.md | A and B have no tags; keep in the lab on develop is an option for the owner (owner accepted it on 2026-12-08, coordinator message) | .planning/v2.5-reconcile-37-40.md:486 | Or accept "kept in the |
| 283 | docs/design/adr/0001-storage-design-c.md | A and B are not archived as tags | .planning/v2.5-reconcile-37-40.md:458 | The losers are not archived as tags. |
| 284 | docs/design/adr/0001-storage-design-c.md | DEC-02 moves to the NVMe backend milestone (owner decision 2026-12-08, coordinator message; the option is in the reconcile file) | .planning/v2.5-reconcile-37-40.md:482 | or move it to the NVMe milestone |
| 285 | docs/design/adr/0001-storage-design-c.md | DEC-02 is the check of the NVMe 2.0 facts again against the ratified texts | .planning/REQUIREMENTS.md:43 | are checked again against the ratified texts |
| 286 | docs/design/storage-backends.md | the facts of nvme2.md were not checked again against the ratified texts yet; DEC-02 is planned for the NVMe backend milestone | .planning/v2.5-reconcile-37-40.md:482 | or move it to the NVMe milestone |
| 287 | docs/design/storage-backends.md | DEC-02: the NVMe 2.0 facts checked again against the ratified texts | .planning/REQUIREMENTS.md:43 | are checked again against the ratified texts |
| 262 | docs/design/adr/0001-storage-design-c.md | the mount runs on the engine: every call site of SliceFS uses ChunkStore, a front over the engine | crates/chunk-store/src/lib.rs:2 | front over the storage engine |
| 263 | docs/design/adr/0001-storage-design-c.md | with the directory backend | crates/slicefs/src/backend.rs:47 | pub struct DirBackend; |
| 264 | docs/design/adr/0001-storage-design-c.md | with the S3 backend | crates/slicefs/src/backend/s3.rs:32 | pub struct S3Backend { |

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/storage-backends.md | rewritten | yes | ok |
| docs/design/adr/0001-storage-design-c.md | paragraph | yes | ok |

The page went through the af:plain skill in two passes.

- First pass, four calls, one for each part: (1) the title to "The guarantees", (2) "The backends", (3) "How SliceFS selects a backend" to "Tests", (4) "NVMe 2.0" to the end. Calls 1 and 2 had the full text of their part (call 2 had a placeholder for the fenced JSON block, which does not change). Calls 3 and 4 had only a pointer to the part in the tree, not the text.
- Second pass, two calls with the full text inline: part 3 (after the fixes of the `--local-dir` sentence and the collector sentence), and part 4 together with the changed Status line of ADR 0001.
- Third pass (after the rebase onto `9f466eb8`), one call with the full text of the changed lines: the crate table row of `storage-s3`, the first paragraph and three bullets of the S3 part, and the test bullet with the two S3 servers. DRAFT3 is the page before these edits; `same-facts` gives `ok` against it.
- Fourth pass (after the rebase onto `4d0d9579`), one call with the full text of the changed lines: the two fixed lines of "What this replaces" and the new "Note, 2026-12-08" of ADR 0001, and the DEC-02 lines of the NVMe open points. DRAFT4 (page) and the second ADR draft are the texts before these edits; `same-facts` gives `ok` against both.

The STE edits of each call are in the page and in the ADR. The drafts are in the scratch folder and are not committed: DRAFT is the page after the last fact fix and before the first pass; DRAFT2 is the page before the second pass. `same-facts` gives `ok` for DRAFT and DRAFT2 against the page, and for the ADR draft against the ADR.

## Checks

At `85329ca3` (base `4d0d9579`):

```
$ python3 -I scripts/docs-check.py facts .planning/phases/43-cleanup-docs-and-close-out/43-09-SUMMARY.md docs/design/storage-backends.md docs/design/adr/0001-storage-design-c.md
docs/design/storage-backends.md: 274 fact rows
docs/design/adr/0001-storage-design-c.md: 13 fact rows
facts: ok                                   (exit 0)
$ python3 -I scripts/docs-check.py same-facts DRAFT  docs/design/storage-backends.md   (also DRAFT2, DRAFT3, DRAFT4)
same-facts: ok                              (exit 0)
$ python3 -I scripts/docs-check.py same-facts ADR-DRAFT2 docs/design/adr/0001-storage-design-c.md
same-facts: ok                              (exit 0)
$ python3 -I scripts/docs-check.py pages docs/design/storage-backends.md docs/design/store-format.md docs/design/write-log.md docs/design/chunk-store.md docs/design/adr/0001-storage-design-c.md
pages: ok                                   (exit 0)
$ python3 -I scripts/docs-check.py inbound docs/design/storage-backends.md docs/design/store-format.md docs/design/write-log.md docs/design/chunk-store.md docs/design/adr/0001-storage-design-c.md
inbound: ok                                 (exit 0)
$ python3 -I scripts/docs-check.py summary .planning/phases/43-cleanup-docs-and-close-out/43-09-SUMMARY.md
summary: ok                                 (exit 0)
```

## Deviations from Plan

1. **Launcher rule over the plan: the precondition of Task 1.** `43-08-SUMMARY.md` is not on `develop` at the base. The launcher runs plan 43-08 in parallel and said to start. `crates/slicefs/src/backend/dir.rs` exists at the base.
2. **Launcher rule over the plan: the four-page `pages` check and the follow-up issue move to Task 3.** See "Checks".
3. **Branch name.** The launcher named `docs/43-09-backends` (the plan says `docs/43-09-backends-close-out`).
4. **Launcher rule over the plan: no STATE.md, ROADMAP.md or REQUIREMENTS.md update, no merge.**
5. **[Rule 1 - Bug] The old page described the one-writer contract as the product path.** At the base the engine uses `SharedPacks` and `Values` for the store, and `Journal` and `Scratch` on the host; it does not use `Packs`, `Roots`, `RetireList` or `open_writer`. The new page says this. The directory backend of the engine is `SharedDir` (`.part`, then `.new`, then the final name), not the hard link of `LocalPacks`. The memory backend of the engine is `MemShared`, which keeps whole packs in RAM. `SharedPacks` and `Values` are durable when the call gives Ok, not after `barrier`.
6. **[Rule 1 - Bug] The lifecycle rule is scoped.** The engine sends each pack to S3 in one request (`crates/storage-s3/src/shared.rs:90`); only the one-writer `Packs` makes a multipart upload. The section stays, because `crates/storage-s3/src/lib.rs:601` points to it.
7. **Lines with no source cut.** the line that no test ran against the public S3 service, "7 days is a good value" (now: "The example has 7 days"), and "Parts of one pack go up one after the other". No line of the tree gives them.
8. **Outside names: put back on the coordinator's correction.** The first version of the page cut the names of the two S3 servers, `aws-sdk-s3`, `tokio`, `rustls` and AWS. The coordinator said that the rule covers only the owner's work-side projects, not open-source dependencies or public S3 servers. The names are back where the code gives them (rows 269 to 275), and the changed lines went through af:plain.
9. **Two facts fixed after the first af:plain pass.** "A store at a URL needs `--local-dir`" now also names `local_dir` of the configuration (`crates/slicefs/src/app.rs:117`). The collector sentence now says "is gone, is ended, or saw the round" (`docs/design/storage-many-writers.md:303`). Rows 265 to 268 are new (hard gates N2 and N4, FastCDC, the local folder).
10. **Owner decisions of 2026-12-08 in ADR 0001 (coordinator addition to Task 3).** ADR 0001 now says that PREREG.md was frozen on 2026-12-07 (`PREREG.freeze`), and that the baseline is not necessary because QUAL-02 was removed. A dated note records three decisions: A and B stay in the lab on `develop` with no tags; the freeze; DEC-02 moves to the milestone of the NVMe backend. The decisions on the tags and on DEC-02 came in the coordinator message; no file in the tree records them as decided. Their fact rows (282, 284) cite the options in `.planning/v2.5-reconcile-37-40.md`. The NVMe section of the backends page says that the facts of `nvme2.md` were not checked again yet, and that DEC-02 is planned for the NVMe backend milestone. The ADR keeps its decision text; only the stale lines and the note changed. This is more than the plan's "change only the Status line".

## Follow-up issue

#398: "docs: stale lines outside the store-format, write-log, chunk-store and backends pages" (labels `enhancement`, `documentation`). Each line in it was checked on `develop` at `9f466eb8`. `docs/user/limits.md` has no registry or checkpoint line; the lines of the registry checkpoint are in `docs/design/limits.md`, and the issue names that file.

After the rebase onto `9f466eb8`, rows 259 and 260 moved from `crates/slicefs/src/content.rs:275-276` to `:271-272`. Rows 38, 39, 58 and 196 still hold their tokens.

## Close-out

The local gates ran at `b528a901` (the branch after the first rebase, onto `9f466eb8`; the second rebase onto `4d0d9579` gave new commit ids). Between `b528a901` and `85329ca3` only `docs/` and `.planning/` files differ (`git diff --name-only b528a901 85329ca3`), so the code is the same. The coverage gate ran at `85329ca3`.

| Gate | Command | Result |
|---|---|---|
| QUAL-01 tests | `timeout 3000 cargo test --workspace` | exit 0; 2299 passed, 0 failed, 31 ignored, 145 test binaries |
| QUAL-01 clippy | `timeout 1500 bash scripts/safety/clippy.sh` | exit 0; `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=34 tokens=135 result=ok` |
| QUAL-01 clippy, s3 | `cargo +1.100.0 clippy --locked -p slicefs -p slicefs-cli --all-targets --features s3 -- -D warnings` | exit 0 |
| default daemon | `bash scripts/storage-s3/check-daemon.sh` | exit 0; `DAEMON ok` |
| QUAL-03 coverage | `bash scripts/safety/coverage.sh` (Linux Docker) | exit 0; `COVERAGE tests workspace=95.36`, `COVERAGE floor=95.00 result=ok` |
| QUAL-04 inventory | `bash scripts/storage-inventory.sh --self-test` | exit 0; `INVENTORY self-test ok` |
| QUAL-04 inventory | `bash scripts/storage-inventory.sh --gate` | exit 0; `store-path=0 unclassified=0` |
| QUAL-04 dead code | `test ! -d crates/cas-local && ! grep -rqE 'BlockStore\|DedupIndex' crates benchmarks` | exit 0 |
| QUAL-05 pages | `docs-check.py pages` on the four pages and ADR 0001 | exit 0 |

The coordinator asked for `coverage.sh` locally in place of a dispatch of the safety workflow.

## Self-Check: PASSED

- `docs/design/storage-backends.md`, `docs/design/adr/0001-storage-design-c.md` and this SUMMARY exist.
- The commits `70a3a186`, `8e42e7f9`, `039425c0`, `76b3e0bf` and `85329ca3` are on `docs/43-09-backends`, after `develop` at `4d0d9579`.
