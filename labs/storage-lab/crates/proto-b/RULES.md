# Prototype B: the rules, and what is local

Design B has three small parts: immutable blobs, one ref with compare and swap,
and a log. `src/contract.rs` has the traits.

## The rules R1 to R10

| Rule | State | What shows it |
|---|---|---|
| R1 batches | met, with one limit | `read_ranges`, `lens`, `delete_many` and `Offload::verify` take lists. `put` of a blob is one pack with many objects. `batch_equivalence` passes. Limit: over the spaces of the world, `read_ranges` and `lens` still send one request per range or blob. |
| R2 whole requests, no handle | met | An upload is a plain value (`Upload`), no open handle. The only callbacks are sinks inside one call. |
| R3 no host-only things in the contract | met | `contract.rs` has no path, no mapping, no lock and no file handle. The path of `DirScratch` stays in `backend.rs`. `whole_suite_with_scratch_in_a_directory`. |
| R4 epoch on changing calls | met in the types; checked in four places | Each changing call has an `Epoch`. The world adapter cannot check it inside a blob call. So: the compare and swap checks the writer, the session reads the head first, blob keys hold the epoch, and a removal needs its names in the head. `fencing`, `a_gc_of_an_older_writer_takes_nothing_from_the_new_one`, `a_gc_that_lost_its_epoch_removes_nothing`, `a_late_pack_changes_nothing_and_the_next_gc_removes_it`. |
| R5 barrier | met | `barrier` on blobs, ref and log. `BlobInfo::durable_on_return` says that a store needs none. `root_after_objects`, `torn_writes`, `fsync_promise`. |
| R6 append, the store picks the offset | partly | The log does this. Blobs have no append call: the host fills a pack in RAM and puts it whole, or sends parts. A zone append fits below `put` and `part`. |
| R7 live set as sorted batches | met | `gc_feed` writes a sorted run; the sweep reads it in the order of each pack table. `gc_pin`, `sweep_tolerance`. |
| R8 binary keys, no trust in lists | met, with one limit | `BlobId` has 9 bytes, 13 with a part number. The sweep uses no list. Limit: an open reads the list of packs, so that one list must be whole. A pack that it misses comes back at the next GC. |
| R9 host fallback, checked results | met for verify | Only the hash check runs on a device. With no answer or a wrong one, the host does it. The host checks each "bad" answer, and a sample of the "good" ones, at least one (D6). `offload_equivalence`, `offload_refusal`. Not there: `compose` (copy of ranges inside the store). |
| R10 limits from `info` | met | The pack size is cut to half of `max_put_bytes`; a part is between `min_part_bytes` and `max_put_bytes`. `Sizes` are host policy. `tests/tiny.rs` runs the suite with very small ones. |

Highest level on a device: F (bytes). The index and the sweep are on the host.

## What is local (D8)

| Data | Where | After a crash |
|---|---|---|
| Objects (packs), head, epoch, doomed packs | the store (blobs, ref) | durable after a barrier or a commit |
| Write log | this host (`LogStore`, D2) | durable after fsync |
| Staging packs | RAM, 4 MiB each | lost; no barrier covered them |
| Index runs, live set of a GC, pins that spill | scratch files on this host | lost; made again from the pack tables |
| Claim on the log | an empty scratch file | lost; the next writer makes its own |

A later Writer on the host removes the scratch files of earlier Writers. The
files of a Reader that crashed stay.

## The other decisions

- **D3 (head rule):** the head record is inside the ref, as today. A commit with
  no new object is one compare and swap, plus a barrier where the store needs
  one.
- **D5:** the head and the packs have formats of their own (`sBh1`, `sBp1`).
- **D6:** see R9.
- **D9:** all traits are sync.

## How a commit and a GC stay safe

- Commit: seal the staging packs, blob barrier, compare and swap of the head,
  ref barrier, drop the log below the covered position.
- The head holds the first log position that it does not cover. An open drops
  the log below it. So a position that a crash took is never given again.
- GC: copy the live records, barrier, put the numbers of the old packs into the
  head, ref barrier, remove the blobs. A crash or a new writer at any point
  finds either the old packs or the durable copies.
- A call pins what it uses while a GC runs. `gc_begin` waits for the calls that
  started before it.

## Known costs and limits

- An open reads the table of each pack: its time grows with the number of packs.
- Each `put` call reads the ref once, to check the epoch. `log_append` does not:
  it checks the claim on this host. A stale writer on another host can so add to
  its own journal, but it cannot commit.
- A GC empties each pack that has one dead record. There is no minimum share of
  dead bytes, so a GC can copy much.
- One lock guards the index. Lookups in scratch files run under it.
- A read decodes a whole object, also for a part of it. An object has 4 MiB at
  most.
- A pack with a wrong record is never emptied, so its dead bytes stay.
- After a failed sync the session changes nothing more. A new session with no
  crash between cannot know what was lost.
