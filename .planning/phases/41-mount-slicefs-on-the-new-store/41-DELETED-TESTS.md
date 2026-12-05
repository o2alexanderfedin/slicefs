# Phase 41: tests deleted

Phase criterion 1 asks for a list of every test that the phase deletes, with the
removed feature. Each plan adds its rows in the same commit that deletes the tests.
The list is made by comparing the test functions of each changed file with the
same file in the base branch.

| plan | file | test | removed feature |
|------|------|------|-----------------|
| 41-07 | crates/slicefs-cli/src/gc.rs | a_sorter_io_error_in_the_mark_fails_the_gc_and_deletes_nothing | old GC mark and sweep of `slicefs gc` |
| 41-07 | crates/slicefs-cli/tests/pin_expiry_tests.rs | pin_add_refuses_a_commit_that_is_not_whole | old GC sweep (space freed by `slicefs gc`) |
| 41-07 | crates/metadata/src/gc/mod.rs | a_mark_that_fits_in_ram_makes_no_temp_file | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | a_mark_without_space_for_its_temp_files_does_not_start | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | a_partitioned_gc_frees_the_dead_objects_and_keeps_the_live_ones | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | a_partitioned_mark_gives_the_live_set_in_parts_and_makes_no_temp_file | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | a_stop_in_the_key_merge_ends_the_mark_and_deletes_nothing | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | an_error_or_a_stop_removes_the_temp_files | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | temp_keys_counts_the_leaf_quota_that_all_roots_share | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | temp_keys_is_never_more_than_the_sum | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | temp_keys_of_many_roots_is_the_largest_and_a_fixed_amount_for_each_other | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | temp_keys_of_one_root_is_the_file_roots_and_its_estimate | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | temp_keys_past_the_leaf_quota_counts_a_level_1_subtree_for_each_extra_root | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | temp_keys_saturates | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | the_part_count_comes_from_the_vector_size_and_has_a_cap | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | the_streamed_mark_gives_the_live_set_of_the_key_lists | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/src/gc/mod.rs | the_visited_set_marks_the_same_objects_at_every_cap | old GC mark (exact and partitioned mark, temp space estimate) |
| 41-07 | crates/metadata/tests/gc_prolly_memory_tests.rs | gc_mark_heap_does_not_grow_with_the_map | old GC mark |
| 41-07 | crates/metadata/tests/gc_prolly_tests.rs | a_node_shared_with_a_tag_survives_gc | old GC mark and sweep |
| 41-07 | crates/metadata/tests/gc_prolly_tests.rs | a_spilled_xattr_value_lives_while_referenced | old GC mark and sweep |
| 41-07 | crates/metadata/tests/gc_prolly_tests.rs | an_empty_store_keeps_its_trees | old GC mark and sweep |
| 41-07 | crates/metadata/tests/gc_prolly_tests.rs | commit_chain_gc_keeps_only_ref_commits | old GC mark and sweep |
| 41-07 | crates/metadata/tests/gc_prolly_tests.rs | manifest_tree_end_to_end | old GC mark and sweep |
| 41-07 | crates/metadata/tests/gc_prolly_tests.rs | nodes_of_a_flush_after_gc_begin_survive_the_sweep | old GC mark and sweep |
| 41-07 | crates/metadata/tests/gc_prolly_tests.rs | online_gc_frees_unreached_tree_nodes | old GC mark and sweep |
| 41-07 | crates/metadata/tests/gc_prolly_tests.rs | tag_roots_share_walked_subtrees | old GC mark and sweep |
| 41-07 | crates/metadata/tests/gc_tests.rs | live_objects_exact_fails_on_a_missing_root | old GC mark and sweep |
| 41-07 | crates/metadata/tests/gc_tests.rs | test_gc_preserves_tag_blocks | old GC mark and sweep |
| 41-07 | crates/metadata/tests/ref_race_tests.rs | a_fresh_target_during_a_gc | old GC mark and sweep (ref races against a whole GC) |
| 41-07 | crates/metadata/tests/ref_race_tests.rs | a_gc_between_the_fresh_puts_and_the_publish_refuses_the_ref | old GC mark and sweep (ref races against a whole GC) |
| 41-07 | crates/metadata/tests/ref_race_tests.rs | a_gc_that_begins_between_the_fresh_puts_and_the_publish_gives_gc_running | old GC mark and sweep (ref races against a whole GC) |
| 41-07 | crates/metadata/tests/ref_race_tests.rs | a_raw_hash_ref_to_a_commit_freed_in_part_is_refused | old GC mark and sweep (ref races against a whole GC) |
| 41-07 | crates/metadata/tests/ref_race_tests.rs | a_raw_hash_ref_to_a_partly_swept_state_is_refused | old GC mark and sweep (ref races against a whole GC) |
| 41-07 | crates/metadata/tests/ref_race_tests.rs | a_raw_hash_ref_to_a_whole_state_is_verified_and_kept | old GC mark and sweep (ref races against a whole GC) |
| 41-07 | crates/metadata/tests/ref_race_tests.rs | a_ref_to_the_head_or_a_named_target_during_a_gc_is_made_and_kept | old GC mark and sweep (ref races against a whole GC) |
| 41-07 | crates/metadata/tests/ref_race_tests.rs | a_state_whose_content_chunks_alone_are_gone_is_refused | old GC mark and sweep (ref races against a whole GC) |
| 41-07 | crates/metadata/tests/ref_race_tests.rs | a_whole_gc_between_verify_and_publish_refuses_the_ref | old GC mark and sweep (ref races against a whole GC) |
| 41-07 | crates/slicefs-cli/src/gc_pacing.rs | a_stop_ends_the_wait | online GC pacing |
| 41-07 | crates/slicefs-cli/src/gc_pacing.rs | the_free_ratio_of_a_real_path_is_a_ratio_and_an_error_is_plenty | online GC pacing |
| 41-07 | crates/slicefs-cli/src/gc_pacing.rs | the_mode_follows_the_free_ratio | online GC pacing |
| 41-07 | crates/slicefs-cli/src/gc_pacing.rs | with_low_space_it_never_waits | online GC pacing |
| 41-07 | crates/slicefs-cli/src/gc_pacing.rs | with_medium_space_it_sleeps_briefly_by_the_write_rate | online GC pacing |
| 41-07 | crates/slicefs-cli/src/gc_pacing.rs | with_plenty_of_space_it_waits_until_the_writes_stop | online GC pacing |
| 41-07 | crates/slicefs-cli/src/gc_pacing.rs | with_plenty_of_space_it_waits_while_writes_come_and_stops_at_the_cap | online GC pacing |
| 41-07 | crates/slicefs-cli/src/online_gc.rs | a_ref_change_alone_ends_the_skip | online GC thread and its spool |
| 41-07 | crates/slicefs-cli/src/online_gc.rs | a_request_waits_while_a_gc_runs_and_is_taken_after_it | online GC thread and its spool |
| 41-07 | crates/slicefs-cli/src/online_gc.rs | a_request_without_a_mount_times_out_and_is_removed | online GC thread and its spool |
| 41-07 | crates/slicefs-cli/src/online_gc.rs | an_old_heartbeat_does_not_keep_the_request_waiting | online GC thread and its spool |
| 41-07 | crates/slicefs-cli/src/online_gc.rs | an_unchanged_tree_gets_one_more_gc_then_none | online GC thread and its spool |
| 41-07 | crates/slicefs-cli/src/online_gc.rs | failed_gcs_back_off_up_to_a_cap_and_a_success_resets | online GC thread and its spool |
| 41-07 | crates/slicefs-cli/src/online_gc.rs | low_space_makes_a_gc_due_without_the_interval_or_the_duty_gap | online GC thread and its spool |
| 41-07 | crates/slicefs-cli/src/online_gc.rs | with_low_space_a_gc_that_freed_little_makes_the_next_wait_the_duty_gap | online GC thread and its spool |
| 41-07 | crates/slicefs-cli/src/roots.rs | a_parent_that_a_gc_freed_in_part_is_pruned | online GC (`root delete --gc`, GC freeing a parent commit) |
| 41-07 | crates/slicefs-cli/src/roots.rs | online_gc_line_maps_the_answer_of_the_mount | online GC (`root delete --gc`, GC freeing a parent commit) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | clone_of_the_mounted_ref_with_a_gc_start_in_the_gap | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | create_between_two_parts_of_a_partitioned_gc | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | create_during_a_gc_parked_in_the_mark | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | create_during_a_gc_parked_in_the_sweep | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | create_retries_when_a_gc_runs_between_its_puts_and_its_publish | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | delete_with_gc_on_a_mounted_store_asks_the_mount | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | every_command_returns_while_a_gc_is_parked_in_the_mark | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | every_command_returns_while_a_gc_is_parked_in_the_sweep | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | head_requests_return_during_a_gc_parked_in_the_mark | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | pin_add_of_a_hash_that_no_ref_names_during_a_gc_is_refused | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/ctl_spool_tests.rs | snapshot_tags_its_commit_with_a_gc_start_in_the_gap | online GC (requests during a GC, `root delete --gc`) |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | a_full_gc_request_runs_on_the_gc_thread | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | a_full_online_gc_frees_all_garbage_and_keeps_live_files | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | a_gc_with_no_room_for_temp_files_runs_partitioned_and_frees_the_garbage | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | a_paced_gc_with_endless_writes_finishes_after_the_yield_caps | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | a_stop_request_ends_the_gc_without_more_deletes | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | a_write_that_dedups_against_garbage_during_a_full_gc_keeps_its_objects | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | a_write_that_dedups_against_garbage_during_gc_keeps_its_objects | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | an_open_overlay_keeps_its_base_through_online_gc | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | an_open_streaming_handle_keeps_its_partial_tree | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | gc_start_waits_for_a_rebase_in_a_callback | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | low_space_starts_a_gc_without_the_interval | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | online_gc_during_a_rebase_keeps_every_chunk | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | online_gc_frees_garbage_and_keeps_live_files | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | online_gc_inside_a_rebase_step_keeps_every_chunk | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | reads_during_rewrite_and_gc_never_fail | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | the_nodes_of_deleted_files_are_freed | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_online_tests.rs | uncommitted_files_survive_online_gc | online GC |
| 41-07 | crates/slicefs-cli/tests/gc_sweep_tests.rs | gc_after_deleting_every_file_leaves_an_almost_empty_store | old GC sweep |
| 41-07 | crates/slicefs-cli/tests/gc_sweep_tests.rs | gc_frees_deleted_files_and_keeps_live_data | old GC sweep |
| 41-07 | crates/slicefs-cli/tests/registry_gc_tests.rs | a_pruned_parent_mounts_and_scrubs_clean | old GC mark and sweep (roots of every GC path) |
| 41-07 | crates/slicefs-cli/tests/registry_gc_tests.rs | a_ref_change_between_two_root_takes_of_one_run_is_not_hidden | old GC mark and sweep (roots of every GC path) |
| 41-07 | crates/slicefs-cli/tests/registry_gc_tests.rs | a_ref_change_during_a_gc_is_not_hidden_by_the_skip | old GC mark and sweep (roots of every GC path) |
| 41-07 | crates/slicefs-cli/tests/registry_gc_tests.rs | a_ref_change_is_not_hidden_by_the_skip | old GC mark and sweep (roots of every GC path) |
| 41-07 | crates/slicefs-cli/tests/registry_gc_tests.rs | deleting_a_ref_frees_its_unique_objects | old GC mark and sweep (roots of every GC path) |
| 41-07 | crates/slicefs-cli/tests/registry_gc_tests.rs | every_gc_path_keeps_every_ref | old GC mark and sweep (roots of every GC path) |
| 41-07 | crates/slicefs-cli/tests/registry_gc_tests.rs | gc_marks_commits_not_parents | old GC mark and sweep (roots of every GC path) |
| 41-07 | crates/slicefs-cli/tests/registry_gc_tests.rs | refs_made_moved_and_deleted_between_parts_lose_nothing | old GC mark and sweep (roots of every GC path) |
| 41-07 | crates/slicefs-cli/tests/registry_gc_tests.rs | refs_made_moved_and_deleted_during_an_online_gc_lose_nothing | old GC mark and sweep (roots of every GC path) |
| 41-07 | crates/slicefs-cli/tests/root_commands_tests.rs | a_clone_keeps_its_data_after_the_source_is_deleted_and_gc_runs | old GC sweep (`root delete --gc`, a GC freeing a parent commit) |
| 41-07 | crates/slicefs-cli/tests/root_commands_tests.rs | log_stops_at_a_pruned_parent | old GC sweep (`root delete --gc`, a GC freeing a parent commit) |
| 41-07 | crates/slicefs-cli/tests/scrub_report_tests.rs | a_pruned_parent_gives_no_scrub_finding | old GC sweep (a GC freeing a parent commit) |
| 41-07 | crates/slicefs-cli/tests/scrub_report_tests.rs | root_log_fails_on_a_parent_that_a_ref_names_and_that_is_gone | old GC sweep (a GC freeing a parent commit) |
| 41-33 | crates/metadata/src/rehash/mod.rs | a_manifest_tree_rehashes_under_the_target_tag | renamed to a_manifest_tree_copies_under_the_target_tag (rehash writes a copy) |
| 41-33 | crates/metadata/src/rehash/mod.rs | a_root_rehashes_to_the_same_tree | renamed to a_root_copies_to_the_same_tree (rehash writes a copy) |
| 41-33 | crates/metadata/src/rehash/mod.rs | a_target_tag_value_is_kept | in-place rule "a value with the target tag is kept as it is"; replaced by a_value_with_the_target_tag_is_written_to_the_copy |
| 41-33 | crates/metadata/src/rehash/mod.rs | an_xattr_tree_rehashes_with_its_spilled_values | renamed to an_xattr_tree_copies_with_its_spilled_values (rehash writes a copy) |
| 41-33 | crates/metadata/src/rehash/mod.rs | shared_values_are_rewritten_once | renamed to shared_values_are_copied_once (rehash writes a copy) |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | a_blake3_store_rehashes_to_sha256 | renamed to a_blake3_store_copies_to_sha256 (rehash writes a copy) |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | a_moved_parent_gives_a_new_child_commit | in-place rewrite that keeps a tree of the target hash; a copy writes every commit (the parent links are tested by a_three_level_chain_is_copied_parents_first) |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | a_second_run_finds_nothing_to_rewrite | in-place second run; replaced by a_second_run_on_a_done_copy_changes_nothing |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | a_store_with_a_tag_rehashes_every_ref_to_sha256 | renamed to a_store_with_a_tag_copies_every_ref_to_sha256 (rehash writes a copy) |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | a_store_with_only_target_objects_gets_the_header_line | in-place rehash that only sets the header hash line; a copy writes a new store |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | a_three_level_chain_is_rewritten_parents_first | renamed to a_three_level_chain_is_copied_parents_first (rehash writes a copy) |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | crash_inside_the_rewrite_then_rerun | renamed to crash_inside_the_copy_then_rerun (rehash writes a copy) |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | crash_with_old_segments_left_after_the_switch | in-place switch that leaves the old segments; replaced by crash_after_the_switch_then_rerun_leaves_one_segment |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_while_the_store_lock_is_held_shared | a copy only reads the source, so a shared lock does not stop it; replaced by a_read_only_mount_does_not_stop_a_copy |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | root_list_shows_the_new_parent_of_a_clone_after_a_rehash | renamed to root_list_shows_the_new_parent_of_a_clone_in_the_copy (rehash writes a copy) |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_mixed_store_ends_with_one_hash | renamed to round_trip_mixed_store_copies_to_one_hash (rehash writes a copy) |
| 41-33 | crates/slicefs-cli/tests/rehash_tests.rs | verify_a_damaged_object_stops_before_the_switch | renamed to a_read_error_in_the_source_fails_and_leaves_dst_not_done (rehash writes a copy) |
| 41-12 | crates/metadata/tests/ref_race_tests.rs | a_raw_hash_ref_during_a_gc_is_refused_and_names_the_ref | old GC state (`gc_begin_full`): the front has no GC that runs, so `put_ref` never gives `GcRunning` |
| 41-12 | crates/metadata/tests/ref_race_tests.rs | a_raw_hash_ref_after_the_gc_is_made | old GC state (`gc_begin_full`, `gc_abort`): the front has no GC that runs |
| 41-12 | crates/metadata/tests/ref_race_tests.rs | a_gc_that_begins_between_verify_and_publish_refuses_the_ref | old GC start between verify and publish: the front has no GC that begins |
| 41-12 | crates/metadata/tests/ref_race_tests.rs | a_gc_that_began_and_ended_during_the_verify_makes_put_ref_verify_again | old GC start and end during the verify: the front has no GC that begins |
| 41-12 | crates/metadata/tests/ref_race_tests.rs | a_gc_during_each_verify_refuses_the_ref_with_a_changed_state_error | old GC start during each verify: the front has no GC that begins |
| 41-12 | crates/metadata/tests/ref_race_tests.rs | a_gc_still_running_at_the_retry_limit_is_gc_running | old GC that still runs at the retry limit: the front has no GC that runs |
| 41-12 | crates/slicefs-cli/tests/hash_change_tests.rs | a_new_write_hash_keeps_old_files_and_lookups | a change of the write hash of an existing store: one hash for all the life of a store; --hash with another hash is refused (a_hash_option_that_differs_from_the_store_is_refused_and_names_rehash) |
| 41-12 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_mount_hash_change_writes_the_flag_with_the_hash_line | a change of the write hash of an existing store (see above); the flag of a new SHA-256 store is tested by sha256_seed_records_the_flag_and_tags_every_object |
| 41-12 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_flag_stays_after_the_hash_goes_back | a change of the write hash of an existing store (see above) |
| 41-12 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_mixed_store_copies_to_one_hash | a store with objects of three hashes cannot exist: one hash for all the life of a store |
| 41-12 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_hash_change_keeps_the_chunk_profile | renamed to a_store_of_another_hash_keeps_its_chunk_profile (no change of the hash of an existing store) |
| 41-12 | crates/slicefs-cli/src/scrub.rs | test_scrub_verifies_objects_of_both_hashes | renamed to test_scrub_verifies_a_store_of_another_hash (a store has one hash) |
| 41-12 | crates/slicefs-cli/src/stats.rs | stats_of_a_normal_store_shows_only_the_refs_flag | renamed to stats_of_a_normal_store_shows_only_the_refs_and_engine_flags (FORMAT 10 has the engine flag) |
| 41-28 | crates/chunk-store/src/hash_tests.rs | a_new_write_hash_keeps_old_objects_readable | a change of the write hash of an existing store, and the open scan of packs without `.idx` files: one hash for all the life of a store; replaced by a_reopened_front_reads_the_file_of_the_first_for_each_hash |
| 41-28 | crates/chunk-store/src/hash_tests.rs | gc_keeps_live_objects_of_both_hashes | old GC (`gc_begin`, `gc_finish`) of a store with objects of two hashes: no such store, and the old GC is gone |
| 41-28 | crates/chunk-store/src/hash_tests.rs | an_older_pack_format_is_refused | the old pack file format (`SFPK` version 1) is not read by the engine store; an older store is refused by its FORMAT number (a_format_9_store_is_refused_by_number) |
| 41-28 | crates/metadata/src/gc/mod.rs | scrub_with_spilling_sorters_reads_each_object_once | renamed to scrub_reads_each_object_once (the sorters of the front have fixed sizes: the option `gc_sort_chunk_ids` that made them spill is gone, so the spill assert is dropped) |
| 41-28 | crates/metadata/src/gc/mod.rs | scrub_without_a_temp_folder_is_an_err_and_no_find | the option `gc_tmp_dir` is gone: the front puts the sorter files in its own scratch directory (`local/scratch/gc`) |
| 41-28 | crates/metadata/src/rehash/mod.rs | two_old_keys_of_one_content_merge_their_counts | a store with the same content under two hashes cannot exist: one hash for all the life of a store (two old keys of one content exist only in a store of two hashes; the counts of one key are tested by a_root_copies_to_the_same_tree) |
| 41-28 | crates/metadata/tests/commit_crash_tests.rs | a_failed_chunk_store_sync_stops_writes_until_a_remount | renamed to a_failed_pack_write_fails_the_commit_and_a_root_that_follows_is_durable (the old store failed for good after a failed sync; the engine keeps the pack and writes it again at the next sync, so a later commit may return a root, and a root that is returned is durable) |
| 41-13 | crates/chunk-store/src/bloom.rs | bytes_round_trip | Bloom filter of the index runs of the old store |
| 41-13 | crates/chunk-store/src/bloom.rs | no_false_negatives | Bloom filter of the index runs of the old store |
| 41-13 | crates/chunk-store/src/bloom.rs | the_false_positive_rate_is_about_one_percent | Bloom filter of the index runs of the old store |
| 41-13 | crates/chunk-store/src/bloom.rs | the_size_is_ten_bits_per_key_in_whole_blocks | Bloom filter of the index runs of the old store |
| 41-13 | crates/chunk-store/src/index.rs | a_failed_flush_keeps_the_memtable_and_the_old_manifest | LSM index of the old store (memtable, run files, MANIFEST, merge); the engine has its own pack tables and no index |
| 41-13 | crates/chunk-store/src/index.rs | a_manifest_round_trips_and_damage_is_refused | LSM index of the old store (memtable, run files, MANIFEST, merge); the engine has its own pack tables and no index |
| 41-13 | crates/chunk-store/src/index.rs | a_read_error_ends_get_and_iter_all_with_the_error | LSM index of the old store (memtable, run files, MANIFEST, merge); the engine has its own pack tables and no index |
| 41-13 | crates/chunk-store/src/index.rs | a_stopped_merge_leaves_no_output | LSM index of the old store (memtable, run files, MANIFEST, merge); the engine has its own pack tables and no index |
| 41-13 | crates/chunk-store/src/index.rs | the_idle_window_rewrites_a_run_only_for_enough_new_data | LSM index of the old store (memtable, run files, MANIFEST, merge); the engine has its own pack tables and no index |
| 41-13 | crates/chunk-store/src/index.rs | the_newest_entry_wins_in_get_and_iter_all | LSM index of the old store (memtable, run files, MANIFEST, merge); the engine has its own pack tables and no index |
| 41-13 | crates/chunk-store/src/index.rs | the_obsolete_runs_of_the_manifest_are_removed_at_open | LSM index of the old store (memtable, run files, MANIFEST, merge); the engine has its own pack tables and no index |
| 41-13 | crates/chunk-store/src/locality.rs | a_fill_with_entries_of_another_pack_is_dropped | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality.rs | a_floor_during_a_fill_drops_it_and_empties_the_cache | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality.rs | a_gc_during_a_fill_drops_it_and_the_cached_pack | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality.rs | a_refused_untrusted_or_low_pack_is_never_filled | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality.rs | a_streak_of_hits_fills_the_pack | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality.rs | the_ram_stays_within_the_bounds | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_cache_hit_during_a_gc_keeps_the_object | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_cache_hit_that_gc_removed_before_the_lock_writes_again | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_crash_at_each_step_of_a_gc_never_leaves_a_stale_exact_idx | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_failed_clear_ends_the_gc_before_any_change | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_failed_install_after_the_copies_leaves_the_source_pack_untrusted | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_failed_lookup_ends_the_trust_in_the_packs_so_far | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_gc_drops_the_cached_pack_of_a_removed_object | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_gc_that_cannot_change_its_packs_leaves_no_exact_idx_of_them | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_pack_that_a_gc_changed_is_never_filled_from_its_stale_idx | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_put_whose_trust_floor_fails_writes_nothing | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_rewrite_in_pack_order_hits_the_cache_with_the_places_of_the_index | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | a_rewrite_in_the_active_pack_tries_no_fill | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | an_unreadable_trust_floor_is_written_again_at_the_next_failed_lookup | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | hits_in_random_order_never_fill | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | packs_of_an_earlier_process_are_cached_from_their_exact_idx | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/locality_tests.rs | the_trust_floor_of_a_failed_lookup_outlives_a_crash | locality cache and TRUST file of the old store (dedup check from the .idx of a sealed pack) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | a_record_in_flight_is_invisible_and_below_no_hwm | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | gc_begin_waits_for_a_record_write_with_no_lock | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | put_and_read_pass_a_held_index_flush_sync | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | put_and_read_pass_a_held_keep_cap_wait | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | put_and_read_pass_a_held_pack_create | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | put_and_read_pass_a_held_phase_two_sync | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | put_and_read_pass_a_held_record_write | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | put_and_read_pass_a_held_run_write | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | put_and_read_pass_a_held_seal_join | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | put_passes_a_held_pack_open | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | put_passes_a_held_trust_floor_write | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/lock_tail_tests.rs | retrying_put_and_read_pass_a_held_phase_two_sync | lock tail tests of the old store (waits for a seal, a pack create, KEEP_CAP, a background sync) |
| 41-13 | crates/chunk-store/src/mark.rs | a_live_filter_has_no_false_negatives | old GC mark (LiveFilter, LiveSet, touched set of gc_begin and gc_finish) |
| 41-13 | crates/chunk-store/src/mark.rs | a_spilled_touched_set_has_no_false_negatives | old GC mark (LiveFilter, LiveSet, touched set of gc_begin and gc_finish) |
| 41-13 | crates/chunk-store/src/mark.rs | an_exact_touched_set_never_spills | old GC mark (LiveFilter, LiveSet, touched set of gc_begin and gc_finish) |
| 41-13 | crates/chunk-store/src/mark.rs | another_salt_gives_other_false_positives | old GC mark (LiveFilter, LiveSet, touched set of gc_begin and gc_finish) |
| 41-13 | crates/chunk-store/src/pack_io.rs | a_run_map_reads_back_moves_across_threads_and_unmaps | PackIo file layer of the old store (FileIo, run mapping); the engine writes through the SharedPacks backend |
| 41-13 | crates/chunk-store/src/phv.rs | a_count_that_is_too_low_is_an_error | perfect hash vector of the old GC mark (LiveSet); the engine collector marks by its own rules |
| 41-13 | crates/chunk-store/src/phv.rs | a_repeated_id_is_an_error | perfect hash vector of the old GC mark (LiveSet); the engine collector marks by its own rules |
| 41-13 | crates/chunk-store/src/phv.rs | a_scan_error_ends_the_build | perfect hash vector of the old GC mark (LiveSet); the engine collector marks by its own rules |
| 41-13 | crates/chunk-store/src/phv.rs | each_id_gets_its_own_number | perfect hash vector of the old GC mark (LiveSet); the engine collector marks by its own rules |
| 41-13 | crates/chunk-store/src/phv.rs | few_keys_left_are_read_from_ram_not_scanned_again | perfect hash vector of the old GC mark (LiveSet); the engine collector marks by its own rules |
| 41-13 | crates/chunk-store/src/phv.rs | len_is_empty_and_ram_follow_the_ids | perfect hash vector of the old GC mark (LiveSet); the engine collector marks by its own rules |
| 41-13 | crates/chunk-store/src/phv.rs | the_vector_is_exact_for_its_ids_and_keeps_the_others | perfect hash vector of the old GC mark (LiveSet); the engine collector marks by its own rules |
| 41-13 | crates/chunk-store/src/phv.rs | with_many_keys_left_each_level_scans_again_until_few_are_left | perfect hash vector of the old GC mark (LiveSet); the engine collector marks by its own rules |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_flush_during_a_merge_keeps_the_new_runs | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_gc_during_a_merge_stays_newer_than_the_merged_run | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_listed_but_missing_run_requests_a_rebuild | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_put_hit_that_gc_removed_before_the_lock_writes_again | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_put_hit_without_a_gc_writes_nothing | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_read_error_after_pending_runs_changes_nothing | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_read_error_in_a_later_group_leaves_the_earlier_groups_done | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_read_error_in_the_per_pack_pass_changes_nothing | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_read_error_in_the_totals_pass_changes_nothing | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_read_whose_loc_gc_moved_returns_the_bytes_from_the_new_pack | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | a_transient_read_error_in_a_gc_pass_changes_nothing | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | an_object_put_in_a_later_group_keeps_its_pack | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | an_object_put_in_an_early_group_keeps_its_pack_in_a_later_group | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/race_tests.rs | the_store_lock_is_free_during_the_gc_passes | race tests of the locks of the old store (store lock, seal, sync, index merge) |
| 41-13 | crates/chunk-store/src/retry.rs | a_handle_sync_drops_the_copies_made_before_it | RetryingIo, the repair of a failed pack sync in the old store; the engine front has no PackIo layer (its write faults are in front_faults.rs and in storage-engine) |
| 41-13 | crates/chunk-store/src/retry.rs | a_handle_sync_repairs_a_short_error | RetryingIo, the repair of a failed pack sync in the old store; the engine front has no PackIo layer (its write faults are in front_faults.rs and in storage-engine) |
| 41-13 | crates/chunk-store/src/retry.rs | a_write_that_overlaps_a_failed_sync_is_written_again | RetryingIo, the repair of a failed pack sync in the old store; the engine front has no PackIo layer (its write faults are in front_faults.rs and in storage-engine) |
| 41-13 | crates/chunk-store/src/run.rs | a_damaged_footer_or_table_is_refused | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | a_damaged_page_gives_no_false_miss_and_the_verified_reads_are_corrupt | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | a_damaged_tombstone_never_reads_as_a_miss_or_a_put | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | a_run_of_real_places_needs_about_42_bytes_for_each_entry | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | a_run_round_trips_through_each_io | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | a_run_with_a_filter_answers_misses_without_a_page_read | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | a_run_without_a_filter_round_trips | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | an_id_that_differs_only_in_the_shared_bytes_is_a_miss | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | each_tag_starts_a_new_page | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | ids_that_share_most_of_their_bytes_are_kept_apart | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | keys_with_the_prefix_of_a_page_fence_are_found | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | place_fields_of_each_width_round_trip | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | runs_of_each_size_round_trip | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | the_interpolation_search_finds_what_a_binary_search_finds | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | the_writer_refuses_keys_out_of_order | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | tombstones_are_in_the_filter | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/src/run.rs | tombstones_round_trip_and_are_counted | index run files of the old store (sorted runs, fences, tombstones) |
| 41-13 | crates/chunk-store/tests/gc_fault_tests.rs | a_crash_in_the_middle_of_gc_finish_loses_nothing | old GC sweep and compaction (gc_begin, gc_finish) with faults on the old PackIo |
| 41-13 | crates/chunk-store/tests/gc_fault_tests.rs | a_damaged_page_in_the_gc_passes_requests_a_rebuild | old GC sweep and compaction (gc_begin, gc_finish) with faults on the old PackIo |
| 41-13 | crates/chunk-store/tests/gc_fault_tests.rs | a_failed_gc_finish_ends_the_gc_state | old GC sweep and compaction (gc_begin, gc_finish) with faults on the old PackIo |
| 41-13 | crates/chunk-store/tests/gc_fault_tests.rs | a_failed_install_changes_no_pack | old GC sweep and compaction (gc_begin, gc_finish) with faults on the old PackIo |
| 41-13 | crates/chunk-store/tests/gc_fault_tests.rs | a_failed_pack_removal_after_the_install | old GC sweep and compaction (gc_begin, gc_finish) with faults on the old PackIo |
| 41-13 | crates/chunk-store/tests/gc_fault_tests.rs | a_gc_that_fails_in_the_middle_of_compaction_loses_nothing | old GC sweep and compaction (gc_begin, gc_finish) with faults on the old PackIo |
| 41-13 | crates/chunk-store/tests/gc_fault_tests.rs | a_gc_that_fails_on_a_read_loses_nothing | old GC sweep and compaction (gc_begin, gc_finish) with faults on the old PackIo |
| 41-13 | crates/chunk-store/tests/gc_fault_tests.rs | a_gc_that_fails_on_a_sync_loses_nothing | old GC sweep and compaction (gc_begin, gc_finish) with faults on the old PackIo |
| 41-13 | crates/chunk-store/tests/gc_full_memory_tests.rs | full_gc_ram_does_not_grow_with_the_object_count | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_full_tests.rs | a_full_gc_compacts_punched_packs_with_no_dead_entry_left | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_full_tests.rs | a_full_gc_frees_what_a_filter_gc_and_punching_left | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_full_tests.rs | a_full_gc_that_fails_loses_nothing_and_leaves_no_temp_files | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_full_tests.rs | a_full_gc_without_a_temp_dir_fails_before_it_changes_anything | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_full_tests.rs | a_writable_open_removes_the_temp_files_of_a_crash | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_full_tests.rs | an_exact_normal_gc_punches_and_keeps_no_false_positive | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_full_tests.rs | objects_put_or_read_during_a_full_gc_survive | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_full_tests.rs | objects_put_or_read_during_an_exact_normal_gc_survive | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_full_tests.rs | tiny_sort_chunks_force_several_merge_passes | old full GC (exact mark on temp files, gc_finish_full) |
| 41-13 | crates/chunk-store/tests/gc_mark_tests.rs | a_false_positive_of_one_gc_is_removed_by_a_later_gc_with_another_salt | old GC mark (LiveFilter, LiveSet, perfect hash vector) |
| 41-13 | crates/chunk-store/tests/gc_mark_tests.rs | a_filter_mark_keeps_every_live_object_and_removes_most_dead_ones | old GC mark (LiveFilter, LiveSet, perfect hash vector) |
| 41-13 | crates/chunk-store/tests/gc_mark_tests.rs | a_filter_mark_removes_a_subset_of_what_an_exact_mark_removes | old GC mark (LiveFilter, LiveSet, perfect hash vector) |
| 41-13 | crates/chunk-store/tests/gc_mark_tests.rs | a_saturated_filter_keeps_every_live_object | old GC mark (LiveFilter, LiveSet, perfect hash vector) |
| 41-13 | crates/chunk-store/tests/gc_mark_tests.rs | an_empty_filter_removes_everything | old GC mark (LiveFilter, LiveSet, perfect hash vector) |
| 41-13 | crates/chunk-store/tests/gc_mark_tests.rs | objects_read_before_gc_finish_survive_when_the_touched_set_spills_to_a_filter | old GC mark (LiveFilter, LiveSet, perfect hash vector) |
| 41-13 | crates/chunk-store/tests/gc_no_idx_tests.rs | gc_scans_packs_with_no_idx | old GC over packs without a .idx file |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | a_gc_over_many_packs_keeps_a_bounded_number_of_handles_open | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | a_gc_that_keeps_everything_changes_nothing | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | a_gc_with_an_empty_memtable_moves_the_hwm_past_the_changed_packs | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | a_gc_with_nothing_live_deletes_every_pack | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | a_merge_after_gc_drops_the_tombstones_and_removed_objects_stay_missing | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | a_merge_between_gc_begin_and_gc_finish | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | an_object_put_during_the_gc_is_kept_even_if_the_mark_missed_it | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | compaction_into_an_empty_active_pack_from_open_keeps_every_live_object | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | every_gc_finish_refuses_a_gc_that_never_began | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | gc_state_follows_every_gc_from_begin_to_end | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | live_objects_stay_readable_and_mostly_dead_packs_are_compacted | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | many_packs_gc_with_a_small_memtable | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | removed_objects_stay_missing_for_each_kind_of_pack | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | the_put_dedup_check_of_a_removed_object_writes_it | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/gc_tests.rs | the_sweep_calls_the_pacer_between_pack_groups | old GC sweep, compaction and tombstones of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_crash_after_the_manifest | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_crash_after_the_merge_manifest_before_the_inputs_are_removed | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_crash_after_the_merge_output_before_the_manifest | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_crash_after_the_run_file_before_the_manifest | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_crash_during_the_replay_of_a_rebuild | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_damaged_page_found_by_the_merge_thread_leads_to_a_rebuild | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_drop_during_background_merges_returns | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_failed_active_pack_sync_before_a_flush | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_failed_merge_on_the_thread_is_tried_again_after_the_next_flush | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_failed_run_sync | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_power_loss_with_unsynced_puts_after_a_flush | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | a_read_error_during_a_merge_keeps_the_store_working | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | background_merges_keep_the_run_count_small | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | gc_copies_are_not_counted_twice_after_a_failed_tombstone_flush | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | the_idle_merge_leaves_at_most_two_runs_with_the_same_answers | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_crash_tests.rs | the_idle_merge_waits_for_the_idle_delay | crash and damage of the LSM index files (MANIFEST, runs, .idx) of the old store |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_cold_open_reads_no_entry_page | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_damaged_manifest_is_rebuilt_from_the_packs | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_damaged_newer_page_never_shows_an_older_entry | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_damaged_page_found_by_a_merge_leads_to_a_rebuild | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_damaged_record_below_the_hwm_costs_only_itself | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_damaged_run_entry_place_is_never_read_and_asks_for_a_rebuild | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_damaged_run_footer_is_rebuilt | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_damaged_run_page_gives_no_wrong_data | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_damaged_tombstone_never_shows_the_older_entry | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_failed_compaction_is_counted_once_after_a_reopen | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_flush_inside_the_active_pack_is_replayed_from_its_offset | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_gc_removal_is_a_durable_tombstone | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_gc_that_cannot_read_the_index_changes_nothing | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_hit_on_files_reads_the_run_page_in_place | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_manifest_of_another_version_is_rebuilt_from_the_packs | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_manifest_that_names_a_missing_run_is_rebuilt | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_merge_of_newer_runs_keeps_the_tombstones | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_merge_with_nothing_left_writes_no_run | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_read_error_at_open_is_not_damage | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_read_only_open_keeps_an_orphan_run | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_read_only_open_writes_nothing | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_read_only_store_keeps_reading_after_a_merge_removed_its_runs | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_read_only_store_refuses_a_merge | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_rebuild_request_rebuilds_the_index_at_the_next_writable_open | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_repair_that_stops_after_the_idx_is_done_again_at_the_next_open | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_store_without_a_manifest_is_indexed_at_its_first_writable_open | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | a_tombstone_hides_a_put_in_an_older_run_after_a_crash | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | an_active_pack_cut_below_the_hwm_is_rebuilt_from_the_packs | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | an_orphan_run_is_removed_at_a_writable_open | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | hits_read_one_page_and_misses_read_almost_none | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | lookups_never_miss_a_stored_object_during_background_merges | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | lookups_outside_the_lock_never_miss_a_stored_object | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | merge_index_all_drops_the_tombstones | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | merges_keep_the_run_count_small | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | objects_are_found_through_runs_after_a_reopen | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | stats_are_the_same_after_a_reopen | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | the_index_ram_is_about_two_bytes_per_object | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/index_tests.rs | the_same_flow_works_through_retrying_io | LSM index of the old store (runs, merges, tombstones, Bloom filters, RAM per object) |
| 41-13 | crates/chunk-store/tests/io_tests.rs | a_crash_keeps_every_synced_object_and_no_wrong_data | ported to tests/front_faults.rs under the same name (on the engine front); the copy on the old store is deleted |
| 41-13 | crates/chunk-store/tests/io_tests.rs | a_damaged_record_at_the_tail_is_cut_and_the_rest_stays | the old store on MemIo (open scan, GC, faults); the live front behavior is tested by front_faults.rs, front_parity.rs and file_tests.rs |
| 41-13 | crates/chunk-store/tests/io_tests.rs | a_full_disk_fails_the_put_and_the_store_works_again_after | ported to tests/front_faults.rs under the same name (on the engine front); the copy on the old store is deleted |
| 41-13 | crates/chunk-store/tests/io_tests.rs | a_gc_that_fails_before_its_copies_are_durable_loses_nothing | the old store on MemIo (open scan, GC, faults); the live front behavior is tested by front_faults.rs, front_parity.rs and file_tests.rs |
| 41-13 | crates/chunk-store/tests/io_tests.rs | a_read_error_gives_no_data_not_wrong_data | ported to tests/front_faults.rs under the same name (on the engine front); the copy on the old store is deleted |
| 41-13 | crates/chunk-store/tests/io_tests.rs | after_a_failed_sync_no_later_sync_reports_success | the old store on MemIo (open scan, GC, faults); the live front behavior is tested by front_faults.rs, front_parity.rs and file_tests.rs |
| 41-13 | crates/chunk-store/tests/io_tests.rs | gc_keeps_the_live_set_and_frees_the_rest | the old store on MemIo (open scan, GC, faults); the live front behavior is tested by front_faults.rs, front_parity.rs and file_tests.rs |
| 41-13 | crates/chunk-store/tests/io_tests.rs | objects_survive_close_and_reopen | covered by a_reopen_after_sync_keeps_every_object and close_makes_the_objects_durable_without_a_sync (front_parity.rs) |
| 41-13 | crates/chunk-store/tests/io_tests.rs | objects_synced_without_close_survive_reopen | the old store on MemIo (open scan, GC, faults); the live front behavior is tested by front_faults.rs, front_parity.rs and file_tests.rs |
| 41-13 | crates/chunk-store/tests/io_tests.rs | reads_from_many_packs_keep_few_files_open | the old store on MemIo (open scan, GC, faults); the live front behavior is tested by front_faults.rs, front_parity.rs and file_tests.rs |
| 41-13 | crates/chunk-store/tests/mapped_run_tests.rs | a_run_file_cut_before_the_open_is_rebuilt_not_mapped_past_its_end | memory-mapped index run files of the old store |
| 41-13 | crates/chunk-store/tests/mapped_run_tests.rs | lookups_on_files_stay_right_while_merges_and_gc_replace_the_runs | memory-mapped index run files of the old store |
| 41-13 | crates/chunk-store/tests/mapped_run_tests.rs | the_guard_sees_a_write_to_a_mapped_run | memory-mapped index run files of the old store |
| 41-13 | crates/chunk-store/tests/punch_tests.rs | a_crash_after_the_punch_loses_no_live_object | GC punch of dead records in a pack (the 2 retired punch fault switches) |
| 41-13 | crates/chunk-store/tests/punch_tests.rs | a_dead_object_put_again_after_the_punch_is_stored_again | GC punch of dead records in a pack (the 2 retired punch fault switches) |
| 41-13 | crates/chunk-store/tests/punch_tests.rs | a_failed_index_write_before_the_punch_punches_nothing | GC punch of dead records in a pack (the 2 retired punch fault switches) |
| 41-13 | crates/chunk-store/tests/punch_tests.rs | a_failed_punch_loses_no_live_object | GC punch of dead records in a pack (the 2 retired punch fault switches) |
| 41-13 | crates/chunk-store/tests/punch_tests.rs | a_mostly_live_pack_is_punched_and_the_live_objects_stay | GC punch of dead records in a pack (the 2 retired punch fault switches) |
| 41-13 | crates/chunk-store/tests/punch_tests.rs | a_punched_pack_without_its_index_is_resynced_not_cut | GC punch of dead records in a pack (the 2 retired punch fault switches) |
| 41-13 | crates/chunk-store/tests/punch_tests.rs | on_apfs_the_punch_frees_disk_blocks | GC punch of dead records in a pack (the 2 retired punch fault switches) |
| 41-13 | crates/chunk-store/tests/punch_tests.rs | punch_twice_is_safe | GC punch of dead records in a pack (the 2 retired punch fault switches) |
| 41-13 | crates/chunk-store/tests/punch_tests.rs | without_hole_support_gc_keeps_dead_records_and_compacts_later | GC punch of dead records in a pack (the 2 retired punch fault switches) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_cut_before_the_retry_is_kept | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_failed_background_sync_is_written_again_and_nothing_is_lost | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_failed_handle_sync_fails_the_store | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_lasting_sync_error_still_stops_the_store | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_plain_retry_of_a_failed_sync_loses_the_data | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_put_that_fills_a_pack_does_not_wait_for_its_seal | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_put_that_waits_too_long_for_a_sync_gives_a_busy_error_and_the_store_goes_on | covered by the four tests of store_busy_tests (slicefs-cli) and a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy (storage-engine) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_short_error_of_a_durable_idx_write_is_written_again | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_short_error_of_an_index_write_is_retried | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_short_sync_error_is_repaired_and_the_data_is_durable | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_single_sync_error_is_repaired_and_the_data_is_durable | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_write_does_not_wait_for_a_slow_background_sync | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | a_write_waits_for_the_sync_at_the_cap | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | puts_go_on_while_a_store_sync_waits_for_a_seal | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | puts_go_on_while_a_store_sync_waits_for_the_disk | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | sync_waits_for_the_background_sync_and_the_rest | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | the_copy_of_unsynced_writes_stays_below_the_keep_limit | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/retry_tests.rs | writes_after_the_start_of_a_background_sync_are_kept_until_synced | RetryingIo and the background pack sync of the old store (KEEP_LIMIT, KEEP_CAP, seal waits) |
| 41-13 | crates/chunk-store/tests/store_tests.rs | a_corrupt_index_is_ignored_and_rebuilt | the old store on real files (open scan of packs, .idx rebuild, torn tail); the live front behavior is tested by front_parity.rs |
| 41-13 | crates/chunk-store/tests/store_tests.rs | a_flipped_byte_in_a_record_is_detected | covered by a_changed_byte_is_corrupt (front_parity.rs) |
| 41-13 | crates/chunk-store/tests/store_tests.rs | a_sealed_pack_without_its_index_is_scanned_and_indexed | the old store on real files (open scan of packs, .idx rebuild, torn tail); the live front behavior is tested by front_parity.rs |
| 41-13 | crates/chunk-store/tests/store_tests.rs | a_torn_tail_of_the_active_pack_is_cut_and_the_rest_kept | the old store on real files (open scan of packs, .idx rebuild, torn tail); the live front behavior is tested by front_parity.rs |
| 41-13 | crates/chunk-store/tests/store_tests.rs | chunks_cover_the_input_and_have_the_configured_sizes | moved to tests/profile_tests.rs (it tests chunk_ranges, not the store) |
| 41-13 | crates/chunk-store/tests/store_tests.rs | compressible_data_is_compressed_and_random_data_is_not | reads `stats().stored_bytes` and `stored_len` of the old store; the engine front does not report the stored size. Compression on and off is covered by set_zstd_level_applies_to_the_next_objects_and_a_bad_level_is_ignored (front_parity.rs) |
| 41-13 | crates/chunk-store/tests/store_tests.rs | objects_survive_a_reopen_after_sync | covered by a_reopen_after_sync_keeps_every_object (front_parity.rs) |
| 41-13 | crates/chunk-store/tests/store_tests.rs | one_inserted_byte_changes_only_the_chunks_near_it | moved to tests/profile_tests.rs (it tests chunk_ranges, not the store) |
| 41-13 | crates/chunk-store/tests/store_tests.rs | put_then_get_returns_the_bytes | covered by engine_store_round_trip_on_a_directory (front_parity.rs) |
| 41-13 | crates/chunk-store/tests/store_tests.rs | the_compression_level_can_change_and_old_objects_stay_readable | reads `stats().stored_bytes` of the old store; covered on the front by set_zstd_level_applies_to_the_next_objects_and_a_bad_level_is_ignored (front_parity.rs) |
| 41-13 | crates/chunk-store/tests/store_tests.rs | the_same_bytes_are_stored_once | covered by a_second_put_of_the_same_bytes_is_a_dedup_hit (front_parity.rs, one module for each hash and profile) |
| 41-13 | crates/chunk-store/src/lib.rs | a_idx_read_in_windows_matches_the_whole_read | windowed read of the .idx file of the old store |
| 41-13 | crates/chunk-store/src/lib.rs | a_spilled_idx_is_the_same_as_one_from_ram | .idx file of the old store (sorted spill of the entries of the active pack) |
| 41-13 | crates/chunk-store/src/lib.rs | covers_spans_needs_records_from_the_header_to_the_hwm | index high-water mark of the old store |
| 41-13 | crates/chunk-store/src/lib.rs | the_resync_scan_treats_an_unknown_tag_by_position | resync scan of the pack records of the old store |
| 41-13 | crates/chunk-store/src/lib.rs | an_index_with_an_overflowing_count_is_refused | .idx file of the old store |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old::same_bytes_give_the_same_id_on_both_stores | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old::a_second_put_of_the_same_bytes_is_a_dedup_hit | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old::the_zero_chunk_needs_no_store_read | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old::contains_try_contains_get_and_stored_len_agree | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old::read_your_writes_before_sync | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old::an_object_larger_than_the_limit_is_refused_the_same_way | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old::a_reopen_after_sync_keeps_every_object | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old_sha256::same_bytes_give_the_same_id_on_both_stores | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old_sha256::a_second_put_of_the_same_bytes_is_a_dedup_hit | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old_sha256::the_zero_chunk_needs_no_store_read | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old_sha256::contains_try_contains_get_and_stored_len_agree | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old_sha256::read_your_writes_before_sync | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old_sha256::an_object_larger_than_the_limit_is_refused_the_same_way | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | old_sha256::a_reopen_after_sync_keeps_every_object | the copy of the parity test on the old store (`LegacyStore`); the same body runs on the front in the modules engine, engine_sha256 and engine_16mib_chunks |
| 41-13 | crates/chunk-store/tests/front_parity.rs | both_stores_give_the_same_ids_for_the_same_bytes | renamed to the_front_gives_the_id_of_its_hasher_for_each_hash_and_profile (no old store to compare with) |
| 41-13 | crates/chunk-store/tests/front_parity.rs | engine::same_bytes_give_the_same_id_on_both_stores | renamed to same_bytes_give_the_same_id (one store; also in engine_sha256 and engine_16mib_chunks) |
| 41-13 | crates/chunk-store/tests/front_parity.rs | engine::an_object_larger_than_the_limit_is_refused_the_same_way | renamed to an_object_larger_than_the_limit_is_refused (one store; also in engine_sha256 and engine_16mib_chunks) |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | run_creates_and_opens_a_small_store | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | open_reports_rss_per_object | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | lookup_finds_hits_not_misses_and_does_not_change_the_store | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | lookup_only_times_one_phase_and_counts_its_faults | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | drop_caches_fails_clearly_or_measures_cold | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | settle_merges_the_runs_of_an_idle_store | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | lookup_refuses_a_dir_without_the_marker | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | recover_on_a_multi_pack_store_restores_every_idx | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | recover_on_a_one_pack_store_takes_the_active_pack_path | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | recover_refuses_a_dir_without_the_marker | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | recover_refuses_a_store_with_saved_files_left | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | create_refuses_a_non_empty_dir | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | open_refuses_a_dir_without_the_marker | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | create_counts_the_whole_store | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | open_prints_the_index_keys | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | recover_counts_only_the_scanned_packs | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | gc_reports_the_lock_hold | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-13 | benchmarks/index-bench/tests/cli_tests.rs | bad_arguments_exit_with_code_2 | the index-bench tool, which measured the LSM index of the old store (the CLI of `create`, `run`, `lookup`, `gc`, `rewrite`); `storage-engine/tests/put_bench.rs` measures the engine put path |
| 41-16 | crates/slicefs-cli/src/header.rs | a_rewrite_keeps_the_boundary_salt_line | rewrite of the header (`ensure_hash_flag` added a flag line); the header is a create-once tag and is never rewritten. Replaced, same contract on the create path: `a_sha256_header_keeps_the_boundary_salt_line_and_has_the_flag` |
| 41-16 | crates/slicefs-cli/src/header.rs | compat_flags_and_unknown_lines_are_kept_on_rewrite | rewrite of the header. Replaced: `compat_flags_and_unknown_lines_are_kept_through_the_tag` (every flag and unknown line comes back byte for byte) |
| 41-16 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_ensure_hash_flag_writes_only_the_flag | rewrite of the header to add the SHA-256 flag. Replaced: `sha256_ensure_hash_flag_writes_nothing_and_the_flag_is_there_from_the_start` (a SHA-256 store has the flag from its first header; `ensure_hash_flag` refuses a header that lacks it and writes nothing) |
| 41-17 | crates/metadata/src/wal/mod.rs | cut_keeps_unwritten_appends_in_lsn_order | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Same contract on the journal: `a_commit_covers_the_log_up_to_the_cut` (records before the cut are covered, in order; one after it replays) |
| 41-17 | crates/metadata/src/wal/mod.rs | rotate_after_unwritten_appends_starts_with_the_seed_only | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`); `rotate` and the seed of a new segment are gone, the head is a commit of the branch |
| 41-17 | crates/metadata/src/wal/mod.rs | no_deadlock_between_append_cut_and_sync | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name kept, in `crates/metadata/tests/branch_wal_tests.rs` (append, fsync and cut at once; `install_root` and `rotate` are gone) |
| 41-17 | crates/metadata/src/wal/mod.rs | create_wal_no_wal_writes_roots | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). `create_wal(NoWal)` writes no root now. Ref records of no-wal: `without_ops_drops_ops_and_keeps_ref_records` (branch_wal_tests.rs) |
| 41-17 | crates/metadata/src/wal/per_op.rs | op_record_reaches_the_file_without_a_sync | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name changed: `an_op_record_reaches_the_journal_without_a_sync` (branch_wal_tests.rs) |
| 41-17 | crates/metadata/src/wal/per_op.rs | append_returns_while_the_writer_is_held | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (test hook `Parker` in the record write). LOCK-04 holds by construction: `append` takes only the `pending` lock. Ported in part: `append_writes_nothing_and_write_out_writes_in_order` |
| 41-17 | crates/metadata/src/wal/per_op.rs | the_writer_lock_is_free_during_a_record_write | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (the one-write rule, G2: no lock across a record write; the journal write now runs under the `writer` lock, Rank::Short). Open for plan 41-27 to measure |
| 41-17 | crates/metadata/src/wal/per_op.rs | flush_and_sync_waits_for_a_parked_record_write | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (the one-write rule) |
| 41-17 | crates/metadata/src/wal/per_op.rs | a_failed_record_write_fails_until_a_cut | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name changed: `a_failed_record_write_fails_the_fsync_until_a_commit` (branch_wal_tests.rs) |
| 41-17 | crates/metadata/src/wal/per_op.rs | cut_opens_the_new_segment_before_the_writer | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (the new segment file of a cut) |
| 41-17 | crates/metadata/src/wal/per_op.rs | a_failed_cut_record_write_fails_until_the_next_cut | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (the Cut record of a segment) |
| 41-17 | crates/metadata/src/wal/per_op.rs | records_reach_the_segment_in_lsn_order | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name changed: `threads_that_log_at_once_write_every_record_once` (branch_wal_tests.rs) |
| 41-17 | crates/metadata/src/wal/per_op.rs | write_out_twice_writes_each_record_once | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name changed: `append_writes_nothing_and_write_out_writes_in_order` (branch_wal_tests.rs) |
| 41-17 | crates/metadata/src/wal/per_op.rs | append_and_write_out_pass_a_parked_fsync | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (an fsync with no lock across the disk sync: the journal syncs under its own lock, so an append waits for a running sync; open for plan 41-27) |
| 41-17 | crates/metadata/src/wal/per_op.rs | settle_syncs_the_old_segments_with_the_behind_lock_released | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (`Behind`: the old segments of a cut that were not synced) |
| 41-17 | crates/metadata/src/wal/per_op.rs | store_log_op_writes_one_record_and_a_failed_write_out_fails_fsync | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Same contract: `a_failed_record_write_fails_the_fsync_until_a_commit` and `a_synced_mutation_replays_after_a_crash` (branch_wal_tests.rs) |
| 41-17 | crates/metadata/src/wal/per_op.rs | a_commit_after_a_failed_write_with_queued_records_succeeds | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Same contract: `a_failed_record_write_fails_the_fsync_until_a_commit` (the commit after a failed write works, and fsync works after it) |
| 41-17 | crates/metadata/src/wal/per_op.rs | log_durable_syncs_a_ref_put | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name kept, for the three strategies: branch_wal_tests.rs |
| 41-17 | crates/metadata/src/wal/per_op.rs | without_ops_drops_ops_and_keeps_ref_records_and_roots | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name changed: `without_ops_drops_ops_and_keeps_ref_records` (branch_wal_tests.rs); the root segment is gone |
| 41-17 | crates/metadata/src/wal/buffered.rs | buffered_write_out_passes_a_parked_record_write | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (the one-write rule) |
| 41-17 | crates/metadata/src/wal/buffered.rs | buffered_cut_opens_the_new_segment_before_the_writer | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (the new segment file of a cut) |
| 41-17 | crates/metadata/src/wal/flush_on_fsync.rs | ram_stays_at_most_the_cap_with_no_fsync | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name kept: branch_wal_tests.rs |
| 41-17 | crates/metadata/src/wal/flush_on_fsync.rs | append_holds_records_until_a_write_out_past_the_cap | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported in part (the RAM bound and the order after the cap): `ram_stays_at_most_the_cap_with_no_fsync`; `append_writes_nothing_and_write_out_writes_in_order` for the memory-only append |
| 41-17 | crates/metadata/src/wal/flush_on_fsync.rs | failed_cap_write_out_fails_fsync_until_rotate | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (`rotate`). The failure rule at a cut: `a_failed_record_write_fails_the_fsync_until_a_commit` (PerOp); the buffered path shares the same core (`journal.rs`) |
| 41-17 | crates/metadata/src/wal/flush_on_fsync.rs | a_failed_write_out_fails_fsync_until_a_commit_and_the_commit_works | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Same contract: `a_failed_record_write_fails_the_fsync_until_a_commit` |
| 41-17 | crates/metadata/src/wal/flush_on_fsync.rs | a_buffered_commit_after_a_failed_write_with_queued_records_succeeds | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Same contract: `a_failed_record_write_fails_the_fsync_until_a_commit` |
| 41-17 | crates/metadata/src/wal/flush_on_fsync.rs | log_durable_syncs_a_ref_put | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name kept, for the three strategies: branch_wal_tests.rs |
| 41-17 | crates/metadata/src/wal/periodic.rs | ram_stays_at_most_the_cap_with_no_fsync | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name kept (for FlushOnFsync, which shares the buffer with Periodic): branch_wal_tests.rs |
| 41-17 | crates/metadata/src/wal/periodic.rs | timer_syncs_and_drop_stops_it | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (it counted the disk syncs of the segment writer). Ported, name kept: branch_wal_tests.rs (it checks the record is durable after a torn crash, not a sync count) |
| 41-17 | crates/metadata/src/wal/periodic.rs | failed_timer_sync_fails_fsync_until_rotate | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`) (`rotate`). Not ported for the timer; the flag is shared with the other strategies |
| 41-17 | crates/metadata/src/wal/periodic.rs | log_durable_syncs_a_ref_put | the segment file layer of the write log (`SegmentWriter`, the one-write rule, cut and root segments, write-behind): the strategies write the journal of the branch (`BranchLog`). Ported, name kept, for the three strategies: branch_wal_tests.rs |
| 41-17 | crates/slicefs-cli/src/seed.rs | test_seed_creates_segment_with_root | the first segment file of a seed (`segments/segment-000001.seg`). Replaced: `test_seed_commits_a_head_record_to_the_branch` (the head record is the root of the first commit of the branch) |
