# Prototype B: the rules, and what is local

Design B has three small parts: immutable blobs, one ref with compare and swap,
and a log. `src/contract.rs` has the traits.

## The rules R1 to R10

| Rule | State | What shows it |
|---|---|---|
| R1 batches | met, with one limit | `read_ranges`, `lens`, `delete_many` and `Offload::verify` take lists. `put` of a blob is one pack with many objects. `batch_equivalence` passes. Limit: over the spaces of the world, `read_ranges` and `lens` still send one request per range or blob. |
| R2 whole requests, no handle | met | An upload is a plain value (`Upload`), no open handle. The only callbacks are sinks inside one call. |
| R3 no host-only things in the contract | met for blobs, ref and log | These traits have no path, no mapping, no lock and no file handle. `Scratch` is the local-only side: it is in `contract.rs` too. The path of `DirScratch` stays in `backend.rs`. `some_properties_with_scratch_in_a_directory`. |
| R4 epoch on changing calls | met in the types; checked in four places | Each changing call has an `Epoch`. The world adapter cannot check it inside a blob call. So: the compare and swap checks the writer, the session reads the head first, blob keys hold the epoch, and a removal needs its names in the head. `fencing`, `a_gc_of_an_older_writer_takes_nothing_from_the_new_one`, `a_gc_that_lost_its_epoch_removes_nothing`, `a_late_pack_changes_nothing_and_the_next_gc_removes_it`. |
| R5 barrier | met | `barrier` on blobs, ref and log. `BlobInfo::durable_on_return` says that a store needs none. `root_after_objects`, `torn_writes`, `fsync_promise`. |
| R6 append, the store picks the offset | partly | The log does this. Blobs have no append call: the host fills a pack in RAM and puts it whole, or sends parts. A zone append fits below `put` and `part`. |
| R7 live set as sorted batches | met | `gc_feed` writes a sorted run; the sweep reads it in the order of each pack table. `gc_pin`, `sweep_tolerance`. |
| R8 binary keys, no trust in lists | met, with one limit | `BlobId` has 9 bytes, 13 with a part number. The sweep uses no list. Limit: an open reads the list of packs, so that one list must be whole. A pack that it misses comes back at the next `gc_begin`. |
| R9 host fallback, checked results | met for verify | Only the hash check runs on a device. With no answer or a wrong one, the host does it. The host checks each "bad" answer, and a sample of the "good" ones, at least one (D6). `offload_equivalence`, `offload_refusal`. Not there: `compose` (copy of ranges inside the store). |
| R10 limits from `info` | met | The pack size is cut to half of `max_put_bytes`; a part is between `min_part_bytes` and `max_put_bytes`. `Sizes` are host policy. `tests/tiny.rs` runs the suite with very small ones. |

Highest level on a device: F (bytes). The index and the sweep are on the host.

## What is local (D8)

| Data | Where | After a crash |
|---|---|---|
| Objects (packs), head, epoch, doomed packs | the store (blobs, ref) | durable after a barrier or a commit |
| Root log | there is none: the head ref holds the one root, and the commit objects hold the history | - |
| Control files (format marker, mount lock, ctl) | not in this prototype; they stay local host files. The packs and the head have a format mark inside | - |
| Write log | this host (`LogStore`, D2) | durable after fsync |
| Staging packs | RAM, 4 MiB each | lost; no barrier covered them |
| Index runs, live set of a GC, pins that spill | scratch files on this host | lost; made again from the pack tables |

A later Writer on the host removes the scratch files of Writers with a lower
epoch, and no others. The files of a Reader that crashed stay. The store opens
with no local space: then the scratch files are in the local directory of the
world, or in a temporary directory of the session.

## The other decisions

- **D3 (head rule):** the head record is inside the ref, as today. A commit with
  no new object is one compare and swap, plus a barrier where the store needs
  one.
- **D5:** the head and the packs have formats of their own (`sBh2`, `sBp1`).
- **D6:** see R9.
- **D9:** all traits are sync.

## The other rules of the brief

| Rule | What shows it |
|---|---|
| Bounded memory | One staging pack is 4 MiB, one upload part 8 MiB, a read step 4 MiB. The index and the pins spill to scratch. `bounded_memory` at the small scale; `tests/full.rs` has the full scale (by hand). |
| Streamed uploads | `src/stream.rs` sends parts. `a_stream_is_one_upload_for_each_pack`, `abandoned_uploads`. |
| No mmap | No call of it in `src/`. Runs are read with `Scratch::read`. |

## How a commit and a GC stay safe

- Commit: seal the staging packs, blob barrier, compare and swap of the head,
  ref barrier, drop the log below the last covered record.
- The log has a name, and it is in each record. The head has one position per
  log name, so a host never uses the position of another host.
- A Writer that opens adds a fence to the log of its host. A record of an older
  writer after the fence never counts. It also writes the records that no head
  covers again and syncs them, because an earlier sync can have failed.
- `log_append` reads the head first. When its record is not at the expected
  position, it looks for the fence of a newer writer before it.
- The head says for each epoch exactly which packs are synced. A log record
  says what the last barrier before it saved, until a head says it. Any other
  pack of an earlier session can be read, but a put does not hit it. The next
  barrier, commit or GC writes its objects again.
- A failed sync leaves a note: a ref for blobs and refs, a record for the log.
  Each sync looks for a new note before it counts. An open that finds one starts
  again. A session that finds one gives Io, and the caller opens again.
- A Reader loads until no GC moved packs beside it. It says "does not exist"
  only for the newest head. When a pack of it is gone, it loads all again.
- `replay` gives Transient when the head covered more of the log beside it.
- A shorter or wrong pack that was synced is set aside. While there is one, an
  object that is not found gives Corrupt and not "does not exist". A GC removes
  it when each live object is in a good pack.
- GC: copy the live records, barrier, put the numbers of the old packs into the
  head, ref barrier, remove the blobs. A crash or a new writer at any point
  finds either the old packs or the durable copies.
- A call pins what it uses while a GC runs. `gc_begin` waits for the calls that
  started before it. What a put or a stream used is pinned until a commit that
  started after it gave Ok.
- After a failed sync the session changes nothing more. Each sync, each change
  of the head and each removal looks at that under the lock of the failed call.

## Known costs and limits

- An open reads the table of each pack: its time grows with the number of packs.
- Each changing call reads the ref once, to check the epoch. A commit with
  nothing to seal does not. A `get` or `exists` of a Writer that finds nothing
  reads it too.
- An open of a Writer writes the uncovered log records again. Its time and its
  space grow with them. With no space left, the open gives NoSpace.
- The head has one entry per log name. A log that a crash empties gets a new
  name, and the old entry stays. Nothing removes it.
- The head has the marks of 256 epochs. In a store with a write window, packs
  of older epochs are written again by the next session.
- After a crash, packs with no mark are written again by the first barrier or
  commit. Its time and its space grow with them.
- With a write window, each barrier and each change of the head reads one more
  small ref. On S3 (no window) it does not.
- A Reader that finds nothing reads the head once. After a GC took a pack of it,
  it reads the tables of all packs.
- With a barrier but no commit and no log record after it, a pack that gets
  shorter cannot be told from a torn one. It is dropped.
- A pack file that is gone gives "does not exist".
- While a damaged pack is there, each lookup that finds nothing reads its table
  again.
- A GC empties each pack that has one dead record. There is no minimum share of
  dead bytes, so a GC can copy much.
- The map of the packs is in RAM: one entry per pack, not per object.
- A wrong head or one wrong log record stops every open with Corrupt. A wrong
  pack does not.
- One lock guards the index. Lookups in scratch files run under it.
- A read decodes a whole object, also for a part of it. An object has 4 MiB at
  most.
- A pack with a wrong record is never emptied, so its dead bytes stay.
- An older writer on another host that is inside `log_append` when a newer
  writer opens can still give Ok. The record counts only on that host.
- A dedup hit does not check the stored bytes.
