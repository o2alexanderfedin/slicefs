# Design C and the contract rules R1 to R10

The contract is `ObjectEngine` in `src/engine.rs`. The tests named here are in
`tests/engine.rs`, when no other file is named. A property is one of the
conformance suite.

| Rule | State | Where it shows |
|---|---|---|
| R1: every data call takes a batch | Met | Each data call of `ObjectEngine` takes a slice. Test `calls_do_not_grow_with_the_objects`: 1,000 objects in 100 puts are one blob write, and a read of all of them is at most 2 reads. Property `batch_equivalence`. |
| R2: no open handle, no callback during a call | Met | A GC is a number (`GcId`). An open reader is an id, and it asks again at each read. The only callbacks are sinks of results (`Sink`), and they must not call the engine. |
| R3: no host-only thing in the contract | Met | `engine.rs` has no path, no file, no lock and no mmap. No file of the crate uses `std::fs`. A GC begins while a put runs (test `a_put_that_runs_at_gc_begin_is_pinned`). |
| R4: a changing call has an epoch | Met, with a limit | Each changing call takes an `Epoch`. Property `fencing`. A GC cannot remove a pack after a newer Writer opened: tests `a_removal_after_a_new_writer_gives_cas_conflict`, `a_new_writer_does_not_use_doomed_packs`, `a_gc_that_a_new_writer_passes_removes_nothing`. Limit: a `put` or a `log_append` that passed its check just before a new Writer opened still writes. The put leaves a pack that no head needs. |
| R5: durable after `barrier` | Met | `info().durable_on_return` is false with both crash models, because the open pack is in RAM. Properties `root_after_objects` and `gc_pin`. |
| R6: the backend picks the offset | Met | `OpenPack::append` gives the place. `Packs` has no write at an offset. (`Scratch::write` has one, for index runs and live sets. It is a part of the host engine and not of the contract.) |
| R7: live ids come in ascending batches | Met | `gc_feed`. The sweep is a merge of sorted ids with sorted index runs. Property `gc_pin`. |
| R8: binary keys, no trust in lists | Met | `PackId` is two numbers; only `lower.rs` makes a name of it. A list may skip and repeat: property `sweep_tolerance`, test `a_pack_that_the_list_of_an_open_left_out_comes_back`. Limit: an open does believe its list until the next GC. |
| R9: host path for each operation, results can be checked | Met | Properties `offload_equivalence` and `offload_refusal`. The host checks each id that the device calls dead, each found id, each bad object, all bytes of a get, and a sample of the rest. `Auto` is the host. `Compact` is not offered. |
| R10: limits from `info()` | Met | All sizes are in `Tuning`. The part size is also at least `Packs::min_part()`. Test `sizes_are_not_in_the_store`; the whole suite also runs with very small sizes (`tests/small.rs`). |

## What is where (D8)

| Data | Where | Must survive |
|---|---|---|
| packs | blob space | yes |
| head, epoch, covered log position | ref `head` | yes |
| packs that a GC removes | ref `doomed` | yes |
| write log | log space, this host only | yes |
| index runs (`run-*`) | local space | no, made again at each open |
| live set of a GC (`live-*`) | local space | no, the GC ends with the process |
| owner of the write log (`owner`) | local space | no, each Writer writes it again |

No call syncs the local space.

## Device level

Level O in the contract. The engine itself runs on the host; the device does
single steps (check, sweep filter, exists, decompress, cut). Nothing moves
inside the device, because the packs are blobs and not zones.
