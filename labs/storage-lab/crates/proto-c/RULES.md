# Design C and the contract rules R1 to R10

The contract is `ObjectEngine` in `src/engine.rs`. The tests named here are in
`tests/engine.rs`, when no other file is named. A property is one of the
conformance suite.

| Rule | State | Where it shows |
|---|---|---|
| R1: every data call takes a batch | Met | Each data call of `ObjectEngine` takes a slice. Test `calls_do_not_grow_with_the_objects`: 1,000 objects in 100 puts are one blob write, and a read of all of them is at most 2 reads. Property `batch_equivalence`. |
| R2: no open handle, no callback during a call | Met | A GC is a number (`GcId`). An open reader is an id, and it asks again at each read. The only callbacks are sinks of results (`Sink`), and they must not call the engine. |
| R3: no host-only thing in the contract | Met | `engine.rs` has no path, no file, no lock and no mmap. Only `TempScratch` in `lower.rs` uses `std::fs`: temporary files with no name, for a world with no local space and for a Reader. A GC begins while a put runs (test `a_put_that_runs_at_gc_begin_is_pinned`). |
| R4: a changing call has an epoch | Met | Each changing call takes an `Epoch`. Properties `fencing`, `old_writer`, `two_openers`, `two_hosts`. A pack is removed only after a swap of `doomed`, which fails after a newer Writer opened. A log frame has the epoch, and a frame that comes after the takeover of a newer Writer does not count and gives CasConflict. A late put leaves a good pack that no head needs. |
| R5: durable after `barrier` | Met | `info().durable_on_return` is false with both crash models, because the open pack is in RAM. Properties `root_after_objects` and `gc_pin`. |
| R6: the backend picks the offset | Met | `OpenPack::append` gives the place. `Packs` has no write at an offset. (`Scratch::write` has one, for index runs and live sets. It is a part of the host engine and not of the contract.) |
| R7: live ids come in ascending batches | Met | `gc_feed`. The sweep is a merge of sorted ids with sorted index runs. Property `gc_pin`. |
| R8: binary keys, no trust in lists | Met, with a limit | `PackId` is two numbers; only `lower.rs` makes a name of it. `gc_begin` takes in the packs that an open did not see. A GC removes only packs that the index knew at `gc_begin`. Property `sweep_tolerance`, test `a_pack_that_the_list_of_an_open_left_out_comes_back`. Limit: between the open and the next `gc_begin` such objects give "does not exist". |
| R9: host path for each operation, results can be checked | Met | Properties `offload_equivalence` and `offload_refusal`. The host checks each id that the device calls dead, each found id, each bad object, all bytes of a get, and a sample of the rest. `Auto` is the host. `Compact` is not offered. |
| R10: limits from `info()` | Met | All sizes are in `Tuning`. The open also applies the limits of the lower layer: the most bytes of a write, the least bytes of a part, and the most parts. Test `sizes_are_not_in_the_store`; the whole suite also runs with very small sizes (`tests/suite.rs`). |

## Owner decisions

| Decision | State | Why |
|---|---|---|
| D3: the head keeps today's shape until the bench decides | Kept | The caller's bytes are inside the head. A commit of a known version with no new objects is one swap (test `a_commit_is_one_request`). The measurement is for Phase 40. |
| D5: a format change only when the design needs it | Not decided here | This design has its own lab format. |
| D6: the host never trusts a device alone | Met | See R9. The host does a sample of the cut chunks again. |
| D8: the local list, the fence and FORMAT | Partly | GC spool, pins and index files are local. The epoch is the writer fence, also for the log. There is no FORMAT value: the first bytes of each stored thing name its format, but a store has no identity. `ctl/`, the rehash files and the punch probe have no use here. |
| D9: sync traits | Met | All traits are sync. No thread is made. |

## What is where (D8)

| Data | Where | Must survive |
|---|---|---|
| packs | blob space | yes |
| head, epoch, covered position of each log, proven packs | ref `head` | yes |
| packs that a GC removes, proven packs | ref `doomed` | yes |
| marks of the syncs of each session | marks of the host (`World::marks`) | a killed process: yes. A power loss: no |
| write log | log space, this host only | yes |
| index runs (`run-*`) | local space or temporary files | no, made again at each open |
| live set of a GC (`live-*`) | local space or temporary files | no, the GC ends with the process |
| pins (`run-*`) | local space or temporary files | no, they end with the process |

No call syncs the local space.

## Device level

Level O in the contract. The engine itself runs on the host; the device does
single steps (check, sweep filter, exists, decompress, cut). Nothing moves
inside the device, because the packs are blobs and not zones.
