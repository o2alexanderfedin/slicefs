# Prototype A and the rules R1 to R10

The contract of design A is the trait `FileStore` in `src/files.rs`.
"Met" means that a test or the code shows it. "Part" and "Not met" say what
is missing.

| Rule | State | What shows it |
|---|---|---|
| R1 batch calls | Part | `read_ranges`, `remove` and `punch` take a batch. `r1_a_batch_is_not_one_request_per_item` shows that neighbours are one read. `append` takes one run of bytes for one file (a `put` of many objects is one append). `len` and `put_durable` take one file. The index looks up one id at a time: `exists` of 1000 ids is at least 1000 small reads when no id is in RAM. |
| R2 no handle between calls, no callback | Part | Each call names its file by `FileKey`, and no handle comes out of the trait. But `append` has a state between calls in both backends: the length of the open file, and on S3 the staging file and the upload. The sink of `read_ranges` runs in the call. |
| R3 no host-only things | Part | The trait has no path, no mmap, no lock and no `&mut self`. Temporary names are in `src/local.rs` and `src/dir.rs` only. Keys, parts and uploads are in `src/blob.rs` only. But `rename` of a local-only file is on the trait now: a new epoch takes files away from an older one with it. |
| R4 epoch on changing calls | Part | The head is one value that changes by compare and swap, and it holds the epoch. So a publish and its epoch check are one step (`old_writer`, `two_openers`). A GC removes nothing before the head names the dead places, so a late removal of an older session does no harm. Local files of an older session are renamed at an open, so its late write fails. But the calls of `FileStore` still carry no epoch. |
| R5 barrier | Met | `FileStore::barrier(ns)` and `Session::barrier`; properties `root_after_objects`, `fsync_promise`. `info().durable_on_return` is false on both backends. On S3 a barrier must seal the pack (`NsInfo::barrier_seals`), so each barrier makes one small pack. |
| R6 the backend picks the offset | Met | `append` gives the offset. No write call has an offset. A pack is never opened again for writes after a restart, so the trait has no `open_rw` and no `set_len`. |
| R7 live set as ascending batches | Met | `gc_feed` writes the batches to a sorted file. `Store::sweep` is one merge join with the sorted runs, with no lookup per object. `r7_the_live_set_ascends`. |
| R8 binary keys, no list order | Part | `FileKey { ns, num }`; names are made in the backends. `list_all` sorts by itself. Property `sweep_tolerance`: a wrong list only leaves packs for later, because `gc_begin` lists again. But after an open with a wrong list, `get` can say "does not exist" until the next `gc_begin`. |
| R9 host fallback, checkable results | Met, with no device path | `info().ops` is empty: a file layer has no place for a program. Every operation runs on the host. `Exec::Device` gives Unsupported (`offload_equivalence`, `offload_refusal`). The host checks the hash of each object that it reads. |
| R10 limits from info | Part | `NsInfo` gives the append, put and seal sizes, the punch size, and what a barrier does; the store has no code for one backend (`r10_the_limits_hold`). But the batch limits, the most entries of a pack (32768) and the merge limits are constants of the store. |

## The local-only list (D8)

It is in the code: `Ns::local_only` in `src/files.rs`. Two tests show it:
`local_only_files_never_reach_the_remote_store` and
`the_store_comes_back_when_the_host_disk_is_lost`.

| Role | Files | Place with S3 |
|---|---|---|
| Objects | Pack, Idx, Dead | remote |
| Head (D3) and epoch | one ref (or one file under a file lock) | remote |
| Write log | Segment | host disk |
| Index | Run, Manifest | host disk, made again from Idx |
| Temporary and control files | Spool, Stage, temporary names, the note about a failed sync | host disk |

The daemon files of the product (locks, sockets, gc spool of the CLI) are not
in the contract.

## The other decisions

- D3, head rule: the head is one value. A commit changes it only after a
  barrier, by compare and swap. It also has the epoch, the covered position of
  each log, the number of the Dead file, and how many bytes of the open pack are
  durable (local files only). Fewer good bytes than that are damage.
- D5, fence and epoch: see R4.
- D6, the host checks device results: there are none.
- D9, sync traits: all traits are sync.
- Bounded memory: one batch (4 MiB), one part (8 MiB), one pack of index
  entries (32768), one page per open sorted file, at most 64 files in one merge (16 in a GC),
  32768 ids of objects with no commit yet (the rest is in files). Not bounded by
  a constant: the numbers of all packs that exist (about 16 bytes each). With
  S3 each commit makes a pack, so they grow with the commits too. A Reader also
  holds the entries of packs with no Idx file.
- Streamed uploads: a pack goes out in parts of 8 MiB. No mmap.
