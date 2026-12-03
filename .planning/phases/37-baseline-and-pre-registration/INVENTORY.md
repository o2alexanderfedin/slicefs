# Phase 37 storage inventory
<!-- p37:draft -->

Date: 2026-12-02. This document is the reviewed form of the listing `inventory.generated.tsv`. The script `scripts/storage-inventory.sh` made the listing. The listing was last committed in commit `9cae7d1`. Phase 44 (QUAL-04) runs the same script. `bash scripts/baseline/check-phase37.sh inventory` runs the script again and compares its output with the listing, byte for byte.

## Storage call sites outside PackIo

This section lists each production file that calls the file system directly, with its role, its hit lines and what the lines do.

| File | Role | Prod hits | Lines | What the lines do | D8 |
|------|------|-----------|-------|-------------------|----|
| `crates/metadata/src/wal/mod.rs` | wal | 10 | 272, 275, 310, 348, 409, 411, 418, 422, 452, 454 | 272 (`settle`): sync of the old log segment files. 275 (`settle`): sync of the log directory. 310 (`sync_current`): sync of the current segment file. 348 (`cut_segment`): remove of the new segment file when a cut fails. 409 and 411 (`write_root_segment`): sync of the log directory before and after the removal of old segments. 418 and 422 (`remove_segments_before`): list of the log directory and remove of each segment with a lower id. 452 and 454 (`rotate_segment`): sync of the log directory before and after the removal of old segments. | no |

## Inside PackIo (excluded)

To be filled in task 2.

## Local by contract (D8)

To be filled in task 2.

## MemIo fault switches

Each row is one fault or hold switch of `MemIo` (`crates/chunk-store/src/mem.rs`). The Tests cell names the test functions that reach the switch, directly or through a helper function.

| Switch | Signature (mem.rs line) | Effect | Tests | Via helper |
|--------|-------------------------|--------|-------|------------|
| `hold_syncs` | `hold_syncs(&self, on: bool)` (mem.rs:287) | On: every pack sync waits until the switch is turned off. This is a slow disk with no timing in the test. | `put_and_read_pass_a_held_seal_join`, `put_and_read_pass_a_held_keep_cap_wait`, `put_and_read_pass_a_held_phase_two_sync`, `retrying_put_and_read_pass_a_held_phase_two_sync`, `put_and_read_pass_a_held_index_flush_sync` (crates/chunk-store/src/lock_tail_tests.rs); `a_handle_sync_drops_the_copies_made_before_it` (crates/chunk-store/src/retry.rs); `a_write_does_not_wait_for_a_slow_background_sync`, `a_write_waits_for_the_sync_at_the_cap`, `sync_waits_for_the_background_sync_and_the_rest`, `writes_after_the_start_of_a_background_sync_are_kept_until_synced`, `a_put_that_fills_a_pack_does_not_wait_for_its_seal`, `puts_go_on_while_a_store_sync_waits_for_the_disk`, `puts_go_on_while_a_store_sync_waits_for_a_seal`, `a_put_that_waits_too_long_for_a_sync_gives_a_busy_error_and_the_store_goes_on` (crates/chunk-store/tests/retry_tests.rs); `a_write_waits_for_a_busy_store_and_succeeds`, `an_append_that_meets_a_busy_store_is_in_the_file_once`, `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit`, `a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again` (crates/slicefs-cli/tests/store_busy_tests.rs) | `phase_two_sync`, `with_slow_disk` |

## MemIo model rules

To be filled in task 2.

## Storage with no fault switch

To be filled in task 2.

## Other PackIo implementors

To be filled in task 2.

## How to find the tests of one switch

To be filled in task 2.
