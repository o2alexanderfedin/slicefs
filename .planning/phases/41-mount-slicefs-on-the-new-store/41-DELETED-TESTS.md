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
| 41-28 | crates/metadata/src/gc/mod.rs | scrub_in_ram_gives_the_same_counts_and_makes_no_temp_dir | the choice between spilling and in-RAM sorters (`gc_sort_chunk_ids`) is gone; the counts are checked by scrub_reads_each_object_once |
| 41-28 | crates/metadata/src/gc/mod.rs | scrub_without_a_temp_folder_is_an_err_and_no_find | the option `gc_tmp_dir` is gone: the front puts the sorter files in its own scratch directory (`local/scratch/gc`) |
| 41-28 | crates/metadata/src/rehash/mod.rs | two_old_keys_of_one_content_merge_their_counts | a store with the same content under two hashes cannot exist: one hash for all the life of a store (two old keys of one content exist only in a store of two hashes; the counts of one key are tested by a_root_copies_to_the_same_tree) |
| 41-28 | crates/metadata/tests/commit_crash_tests.rs | a_failed_chunk_store_sync_stops_writes_until_a_remount | renamed to a_failed_pack_write_fails_the_commit_and_a_root_that_follows_is_durable (the old store failed for good after a failed sync; the engine keeps the pack and writes it again at the next sync, so a later commit may return a root, and a root that is returned is durable) |
