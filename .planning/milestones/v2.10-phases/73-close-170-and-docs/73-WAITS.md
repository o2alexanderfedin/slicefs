# Waits of the write path (Phase 73, criterion 4)

This file lists each wait of the write path of a mount: what starts it, what
ends it, the error at the end, and the tests that cover it. It is the fact
source of the section "Waits under load" in `docs/user/limits.md`.

- Made: 2027-01-01, on the code of HEAD 4e734c11 (the head of plan 73-01).
  Each file, function and line was read again in the code on that day.
- Source 1: the code of `slicefs`, `storage-engine`, `chunk-store`,
  `storage-s3` (read, not recalled).
- Source 2: `scripts/time-inventory.sh` (no argument, exit 0). Its `clock`
  hits of the class `prod` are in the section "Time inventory
  cross-reference". The script sees only timed waits of the `Clock`; an
  untimed wait (a lock, an event) is in this list from the code only.
- Check 1: each test named in the last column exists as `fn <name>` in
  `crates` (`grep -rn "fn <name>" crates`). Check 2: each `clock` prod hit of
  the inventory has a line in the cross-reference. Both checks are in the
  verify step of plan 73-02 and ran before the commit of this file.

## Legend

- `Stall`: `mount.stall_limit` (config) or `Tuning::slot_stall` (a program that
  embeds SliceFS), both 60 s by default. The wait ends when the store makes
  no progress for this time. Progress is `Store::activity`: the end of a
  pack upload, or the return of a pack write.
- `stop`: the stop flag (the first stop signal or the unmount).
- `event`: the wait ends when a holder lets go. The holder is bounded by the
  row named in the cell.
- "Fixed time" is `no` when the end depends on progress or on an event. The
  other values name an exception, with the reason.

## The waits

| # | Wait | File : function | Ends by | Error at the end | Fixed time | Covering tests |
|---|---|---|---|---|---|---|
| W1 | The reader thread waits for space in the request queue | crates/slicefs/src/pool.rs : `Pool::submit` (wait at :515) | space in the queue, or `SUBMIT_WAIT` (200 s) with no pool progress (`Watch::check_now`) | none to the caller; the daemon ends itself (`std::process::abort`, :509) and the write log replays at the next mount | no: 200 s with no progress of the pool, and each step of progress starts the time again | `watch_no_progress_for_the_limit_aborts` |
| W2 | A writer over the dirty budget | crates/slicefs/src/filesystem.rs : `throttle_wait` (:2817, wait at :2851), const `THROTTLE_WAIT` (:190) | budget free, flusher stop, no room, or `THROTTLE_WAIT` = 200 ms | none: the writer pays (it stores its own part) | exception: the writer pays, no error | `a_throttled_writer_writes_after_the_limit`, `loom_throttle_stop_wakes_two_writers`, `loom_throttle_writer_leaves_after_a_pass_frees` |
| W3 | The commit gate, shared (each request) | crates/slicefs/src/filesystem.rs : `gate_shared_bounded` (:2719), `hold_shared_until` (:2889), `GateWake::wait` (:3036) | gate free, or `Patience`: the request deadline, `Stall` with no progress, or stop | `EIO`; counts `gate_deadline` (a stop counts nothing) | no | `w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last`, `i02_the_gate_wait_waits_while_real_uploads_end`, `s04_a_stop_ends_a_gate_wait_at_once`, `g839_store_progress_wakes_the_gate_wait_with_no_clock_move`, `sc5_a_release_gate_wait_goes_on_while_the_store_makes_progress` |
| W4 | Step wait: another request of the same file holds a step | crates/slicefs/src/filesystem.rs : `CellGuard::wait_step` (:862; wait on the token at :899) | the step ends, or `Patience` on the key (store count and step token) | `EIO`; counts `step_wait` or `request_deadline` | no | `w01_a_step_waiter_gets_no_eio_while_the_holder_upload_takes_40_s`, `w01_a_step_waiter_waits_through_five_rounds_of_store_progress`, `w01_a_step_waiter_gets_eio_at_the_stall_limit_with_no_progress`, `wait_step_ends_at_the_stall_limit_and_counts_step_wait`, `s04_a_stop_ends_a_step_wait_at_once` |
| W5 | Cell lock (a request waits for the holder of the file cell) | crates/slicefs/src/filesystem.rs : `lock_cell` (:2406; plain mutex, gauge `cell_waiters`) | event: the holder lets go. The longest holder is a locked fallback step that does I/O (`stream_step_fallback`, :3566); it is bounded by W6 (`Stall`, or the stop rule at a stop) | none | no (event, bounded by W6) | `step_fallback_spike_a_a_locked_step_with_no_store_progress_ends_at_the_stall_limit`, `in06_a_stop_during_a_wait_behind_a_locked_step_ends_by_the_stall_limit`, `review72_a_stop_ends_the_slot_wait_of_a_locked_step_with_no_move_of_the_clock` |
| W6 | Engine slot wait of a put (stream step, cut of a big chunk, flusher, finish of a commit) | crates/storage-engine/src/writer.rs : `slot_turn` (:2517, wait at :2564); callers `wait_slot_free` (:1736), `wait_slot_event` (:1753) | a free slot (the end event of an upload), `Stall` on `Store::activity`, a lost lease, closing, the stop rule in a scope that has it; for a caller with a park also the hand-back (W12) | `Busy(slot_stall)`, counts `slot_wait`; the caller maps it to `EIO` and a busy mark | no (the hand-back is W12) | `sc1_case1_a_put_gives_busy_at_exactly_the_stall_limit_with_no_progress`, `sc1_case1_a_put_waits_through_ten_rounds_of_store_progress`, `eng01_the_slot_wait_does_not_end_at_the_stop_flag`, `eng01_a_stop_ends_the_slot_wait_in_a_scope_of_the_stop_rule`, `gu01_after_a_give_up_a_new_put_and_a_flush_end_at_once_until_an_upload_ends`, `gu08_a_write_that_returned_before_the_stall_limit_is_progress_before_its_count` |
| W7 | `Writer::flush` waits for slots and for sealed packs | crates/storage-engine/src/writer.rs : `flush_turn` (:2595, wait at :2616) | `Stall` from the first turn of the call; a lost lease | `Busy(slot_stall)`, counts `slot_wait` | no | `eng01_a_flush_waits_while_uploads_end_and_gives_busy_at_the_stall`, `flush_upload_wait_ends_with_busy_at_exactly_the_stall_limit_with_no_progress`, `flush_waits_through_ten_rounds_of_store_progress`, `gu05_a_flush_that_gives_up_is_a_give_up_too` |
| W8 | The request deadline | crates/slicefs/src/request.rs : `Deadline::extend` (:134), `Patience::check` (:365) | it slides: `stall_limit` after the last progress | `EIO`; counts `request_deadline` | no | `a_deadline_never_moves_back`, `patience_deadline_wins_a_tie_with_the_stall`, `w02_store_progress_before_the_first_wait_of_a_request_moves_its_deadline` |
| W9 | The blocking busy retry (S7 writes, a blocking flush or fsync, the retry of a commit, the replay) | crates/slicefs/src/handlers.rs : `retry_busy_with` (:653) | `Patience`: stall, deadline, stop, shutdown. The pauses (50 ms up to 1 s, `pause_watch` in request.rs) are pauses, not ends | the last `EIO`, or `MetaError::Busy`; counts `busy_limit` or `request_deadline` | no | `w03_the_blocking_busy_retry_waits_through_five_rounds_of_store_progress`, `retry_busy_gives_up_at_exactly_the_stall_limit`, `a_commit_on_a_busy_store_waits_in_retry_busy_while_uploads_end`, `s04_a_stop_ends_a_blocking_busy_retry_at_once`, `w03_each_progress_step_of_a_busy_retry_ticks_the_pool_watchdog` |
| W10 | A parked request waits in the retry thread | crates/slicefs/src/retry.rs : `retry_loop` (:736, wait at :832), `Req::attempt` (:897), `give_up` (:912) | per item `Patience`; a stop gives one last attempt | `EIO` from `give_up`; counts `busy_limit` or `request_deadline` | no | `a_parked_item_gives_up_at_exactly_its_stall_limit`, `w02_a_parked_write_waits_through_five_rounds_of_store_progress`, `s04_a_stop_ends_a_parked_item_at_once` |
| W11 | Space in the park queue (8 MiB, `QUEUE_BYTES` of the park) | crates/slicefs/src/retry.rs : `admit` (:351, wait at :393) | `Patience`: stall, deadline or stop | `EIO`; counts `parked_queue_space` | no | `w02_a_write_that_waits_for_park_space_waits_through_five_rounds`, `i02_a_write_that_waits_for_park_space_waits_while_real_uploads_end`, `s04_a_stop_ends_a_wait_for_park_space_at_once` |
| W12 | The hand-back of the first attempt and of each parked attempt (`SLOT_YIELD`, 10 s) | crates/slicefs/src/retry.rs : const `SLOT_YIELD` (:255); entered at retry.rs:900 and :994, fuse_callbacks.rs:214 (`release_attempt`), commit_timer.rs:241 | a fixed 10 s inside `slot_turn` (W6): the put gives the busy result at the end of its hand-back (doc of `slot_turn` in writer.rs) | an internal `Busy(hand-back)`, counts `slot_wait`; the park tries again under `Stall`. It is not an errno to the application | exception: internal Busy, no errno (owner decision 2026-12-23, mount only, see `retry.rs` at the const) | `e2e_eng03_a_write_on_a_mount_hands_back_at_the_park_hand_back_and_reads_back`, `eng03_a_put_in_a_hand_back_scope_gives_busy_at_exactly_the_hand_back`, `gu03_a_hand_back_is_no_give_up`, `the_first_attempt_and_each_parked_attempt_run_in_the_hand_back_of_the_park`, `w02_a_parked_write_waits_through_five_rounds_of_store_progress` |
| W13 | A release on a busy store | crates/slicefs/src/fuse_callbacks.rs : `release_attempt` (:212), `ReleaseItem` (`endless()`) | the file is stored, a stop, or the close of the park. It never ends at the stall limit: each stall period counts `busy_limit` once and prints one line | none: the reply is `Ok` at once; the file is stored later | no | `rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later`, `an_endless_item_survives_the_stall_and_counts_busy_limit_once_per_period`, `rel01_a_parked_release_that_ends_at_a_stop_leaves_its_dirty_cell_for_the_unmount` |
| W14 | The `fsync` durability step (the sync of the write log, a checkpoint) | crates/slicefs/src/fuse_callbacks.rs : `file_fence` (:373), `fsync_request` (:401); crates/slicefs/src/pool.rs : `uninterruptible` (:236) | the kernel sync returns; it counts as pool progress while it runs | `EIO` on an error of the log | no | `a_busy_destroy_syncs_the_write_log_before_the_finalize_waits`, `uninterruptible_counts_while_it_runs_and_ticks_after` |
| W15 | The flusher (background) | crates/slicefs/src/flusher.rs : `flusher_loop` (:107, pass wait at :158); crates/slicefs/src/filesystem.rs : `flush_step` (:5083), `note_failed` (:1355) | the interval, a kick or a stop (a pace, not an end); a busy step is `FlushStep::Busy`, no error; the put inside waits as W6 | none (`flusher_errors` counts a non-busy error only) | no | `a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again` |
| W16 | Commit (the timer, `root commit`) and the store syncs under it | crates/slicefs/src/commit_timer.rs : `commit` (:185), `commit_retrying` (:117); the store syncs under it wait through `Patience` (W9 pauses and W4 step tokens use `SyncWait::wait_on_until`) | `Stall` in each store wait; the timer has no retry, `root commit` retries on W9; the wait of a sync ends by done, cancel or the limit | `MetaError::Busy`, exit code 75 | no | `rel03_root_commit_with_no_progress_gives_meta_error_busy_at_the_stall_limit`, `rel03_root_commit_waits_outside_the_gate_while_the_store_makes_progress_and_succeeds`, `wr01_a_root_commit_whose_cut_meets_full_slots_with_no_progress_gives_busy_at_the_stall_limit`, `a_commit_whose_store_sync_meets_a_stalled_store_gives_meta_error_busy` |
| W17 | Replay of the write log at the mount start | crates/slicefs/src/oplog.rs : `replay_log_typed` (:277; busy reads at :531 and :603); crates/slicefs/src/mount.rs (:342, retry on W9) | `Stall` | the replay fails and the mount exits 75; the log stays | no | `a_busy_record_with_no_progress_fails_the_replay_at_the_stall_limit`, `rel03_the_commit_after_replay_with_no_progress_fails_the_start_with_meta_error_busy_and_keeps_the_log`, `rel03_the_commit_after_replay_waits_on_a_busy_store_and_succeeds` |
| W18 | Unmount: the drain of the park and of the pool, and the final commit | crates/slicefs/src/retry.rs : `close_and_drain` (:497, wait at :510); crates/slicefs/src/pool.rs : `close_and_wait` (:550), `drain_and_join` (:573); the final commit uses `retry_busy_with` (W9) with `heed_stop: false` | the drain: `DRAIN_WAIT` (200 s) with no progress, then the daemon aborts; the final commit: `Stall` | exit 75; the write log stays | no: 200 s with no progress, and each step of progress starts the time again | `rel03_the_final_commit_retries_after_the_stop_flag_while_the_store_makes_progress`, `rel03_the_final_commit_with_no_progress_gives_up_at_the_stall_and_keeps_the_write_log`, `close_and_drain_finishes_every_item` |
| W19 | Write-behind of the write log | none: `grep -rn "BEHIND_WAIT" crates docs scripts` and the same for `WRITE_WAIT` find no hit (plan 73-01 removed the last comment). `log_write_out` writes into the branch journal with no sync and no wait | none | none | none: no such wait exists | none: no wait to cover |
| W20 | Backend call bounds (real errors, not busy) | crates/storage-s3/src/lib.rs : const `CALL_LIMIT` (:61) = 120 s for one S3 call; crates/storage-engine/src/store.rs : const `TRIES` (:651) = 4, sleep 20 ms times the try (:741); crates/storage-engine/src/writer.rs : `write_pack` (:3793) = 4 tries, sleep 20 ms | the time of one call, or a count of tries, on a transient or unclear answer | a real store error, so `EIO` | bound of a real error. Not a busy wait: the stall (60 s with no pack upload end) governs. 32 MiB in 120 s is 280 KiB/s, looser than the stall floor of 550 KiB/s, so the stall floor governs | `a_retry_gets_a_new_key` |
| W21 | Step tries with `write.step_fallback = off` | crates/slicefs/src/step_policy.rs : const `STEP_TRIES` (:20) = 16 | a count of dropped steps in a row, not a time | `EIO`; counts `step_tries` | bound of a real error: a count, not a time, and only with `off` | `policy_off_in_order_drop_16_gives_eio` |
| W22 | Lease renewal and task workers | crates/storage-engine/src/build.rs : `run` (:603); crates/storage-engine/src/tasks.rs : `serve` (:200; an idle worker leaves after 60 s) | timers of the engine | none | not write path | none: not write path |

Notes on the table:

- W12 and W2 are the two rulings of the orchestrator. Both are fixed-time
  internal exits. Neither gives the application an errno while the store makes
  progress. They are not findings against criterion 4, which is about `EIO` or
  `Busy` that reaches the caller. The phase summary lists the W12 ruling as an
  open owner question, because SC4 says "no wait ends in EIO or Busy by a
  fixed time".
- W12: the `Busy(hand-back)` is a value inside the engine. The caller is a
  request with a park: `retry_or_park` returns with no reply, the request is
  parked, and the park tries again under `Stall` (W10). The covering test
  `e2e_eng03_a_write_on_a_mount_hands_back_at_the_park_hand_back_and_reads_back`
  shows it end to end on a mount: the first try hands back after 10 s, the
  request parks, the uploads end, and the write replies `Ok` with all bytes
  read back on a new mount. No errno is seen by the caller.
- W20: `CALL_LIMIT` and the tries end an upload call that does not end. They
  do not wait for progress and they do not give a busy result.
- W1 and W18 end the process only after 200 s with no progress of the pool
  (`SUBMIT_WAIT` and `DRAIN_WAIT` are sums that keep the bound of one job
  below them, `check_stall_limit`).

## Time inventory cross-reference

One line for each `clock` prod hit of `scripts/time-inventory.sh` (15 hits,
`unclassified=0`). The inventory does not see a sleep through a `Clock` value
in other crates, an untimed wait, or a `wait_for` in other crates: the rows
W19 to W21 and the untimed rows (W5) come from the code.

| File | Function | Row |
|---|---|---|
| crates/chunk-store/src/sync.rs | `wait_on` | no production caller: only `wait_timeout` calls it, and the only caller of `wait_timeout` is `wal::wait_for` in metadata/src/wal/mod.rs, which is `#[cfg(test)]` |
| crates/chunk-store/src/sync.rs | `wait_on_until` | W4 (the step token wait, filesystem.rs:899) and W9 (the pause of a busy retry, `pause_watch` in request.rs:477) |
| crates/slicefs/src/filesystem.rs | `throttle_wait` | W2 |
| crates/slicefs/src/filesystem.rs | `wait` | W3 (`GateWake::wait`) |
| crates/slicefs/src/flusher.rs | `tracked_loop` | W15 (the pass interval wait) |
| crates/slicefs/src/pool.rs | `submit` | W1 |
| crates/slicefs/src/pool.rs | `close_and_wait` | W18 |
| crates/slicefs/src/retry.rs | `admit` | W11 |
| crates/slicefs/src/retry.rs | `close_and_drain` | W18 |
| crates/slicefs/src/retry.rs | `retry_loop` | W10 |
| crates/slicefs/src/stop.rs | `wait_on` | not write path: the pause of a timer loop (commit timer, flusher interval, lease renewal) that a stop wakes |
| crates/storage-engine/src/build.rs | `run` | W22 (lease renewal timer of the engine) |
| crates/storage-engine/src/tasks.rs | `serve` | W22 (an idle worker leaves after 60 s; not a write wait) |
| crates/storage-engine/src/writer.rs | `slot_turn` | W6 (and W12, the hand-back, inside it) |
| crates/storage-engine/src/writer.rs | `flush_turn` | W7 |

The `other-process` hits of the inventory (`unmount.rs`, `ctl.rs`,
`header.rs`) are lock retries and process waits. They are not waits of a
write.

## Findings

None.

Checked for a wait that ends by a fixed time while the store makes progress and
gives the caller an errno or a Busy, other than the two rulings:

- The waits that reach a caller with `EIO` (W3, W4, W6 to W11, W17, W18 in the
  final commit) end by `Stall` on `Store::activity` or by a request deadline
  that slides with progress. They have tests with five to ten rounds of
  progress that show no `EIO` while progress goes on.
- W1 and W18 (drain) abort the daemon at 200 s with no progress of the pool. A
  step of progress starts the time again (`Watch::check_now`).
- W20 (`CALL_LIMIT`, tries) and W21 (`STEP_TRIES`) are fixed in time or count,
  but they end a call or a step that failed or did not end. They are errors of
  the store, not waits for progress. The stall governs first (W20 row).
- The unmount limit (`mount.unmount_limit`, 5 s, `UNMOUNT_LIMIT` in
  store_host.rs) is a fixed time, but it bounds the wait of the unmount for
  programs that keep files open. It is not a wait of a write. The final commit
  has no limit of its own and waits under `Stall`.

The two rulings, W2 `THROTTLE_WAIT` and W12 `SLOT_YIELD`, are in the table as
named exceptions.

## What S7 covers

S7 is the stress run that plan 73-05 does on a slow disk: the harness (`run.sh
harness`), with no FUSE mount, no park, no request scope and a gate with no
bound. Rows that an S7 run exercises: W2 (the throttle, the keys `throttled`
and `throttle_timeouts` of the S7 line), W4, W5, W6, W7, W9 (the blocking
retry is the only retry there), W15, W16 and the path of the write log. Rows
that only the virtual-time suites and the end-to-end tests cover, because S7
cannot reach them: W1, W3, W8, W10, W11, W12, W13 (they need a mount or a
park) and W17, W18 (they need a mount start and an unmount).
