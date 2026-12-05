# Phase 41: tests deleted

Phase criterion 1 asks for a list of every test that the phase deletes, with the
removed feature. Each plan adds its rows in the same commit that deletes the tests.
The list is made by comparing the test functions of each changed file with the
same file in the base branch.

| plan | file | test | removed feature |
|------|------|------|-----------------|
| 41-05 | crates/chunk-store/src/file.rs | a_splice_over_zeros_gives_the_key_of_a_full_write_for_each_profile | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/src/file.rs | zero_runs_cut_at_max_for_each_profile | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | a_new_write_hash_keeps_old_objects_readable | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | an_older_pack_format_is_refused | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | an_unknown_hash_tag_is_an_error | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | every_known_hasher_round_trips | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | gc_keeps_live_objects_of_both_hashes | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | an_old_reader_reads_a_store_of_another_profile | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | bad_profiles_are_refused | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | golden_cut_points | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | the_five_profiles_and_the_limits_are_accepted | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | the_max_is_at_most_1_mib | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | two_profiles_in_one_process_read_back_byte_for_byte | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | zero_chunks_of_each_store_need_no_store_read | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/registry.rs | remap_targets_maps_the_parent_too | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/map.rs | a_missing_key_is_none_and_an_inserted_key_is_found | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/map.rs | cache_only_forgets_but_never_lies | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/map.rs | entries_survive_growth | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/map.rs | the_cache_stays_fixed_while_entries_grow | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/map.rs | the_kind_is_part_of_the_key | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_damaged_object_stops_the_run | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_file_byte_equal_to_a_node_gets_both_translations | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_manifest_tree_rehashes_under_the_target_tag | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_root_rehashes_to_the_same_tree | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_stale_refcount_is_dropped_and_counted | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_target_tag_value_is_kept | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | an_unknown_tag_stops_the_run | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | an_xattr_tree_rehashes_with_its_spilled_values | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | dry_run_writes_nothing_and_counts | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | new_objects_survive_a_crash_after_sync | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | progress_is_called_with_running_stats | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | shared_values_are_rewritten_once | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | stop_after_values_stops_the_run | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/metadata/src/rehash/mod.rs | two_old_keys_of_one_content_merge_their_counts | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/object-core/src/hash.rs | sha256_golden_vectors | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/object-core/src/hash.rs | sha256_speed | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/cli.rs | rehash_parses_to_and_dry_run | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/cli.rs | rehash_refuses_an_unknown_hash | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/cli.rs | test_chunk_profile_flag | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/cli.rs | test_hash_flag | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/content.rs | a_refused_profile_is_named_once_in_kib | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/content.rs | parse_chunk_profile_refuses_bad_values | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/content.rs | parse_chunk_profile_takes_whole_kib | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/header.rs | a_bad_chunks_line_is_refused | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/header.rs | a_chunks_line_needs_the_flag_and_the_flag_needs_the_line | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/header.rs | a_profile_header_round_trips | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/header.rs | a_rewrite_keeps_the_boundary_salt_line | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/header.rs | compat_flags_and_unknown_lines_are_kept_on_rewrite | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/header.rs | hash_sha256_needs_the_incompat_flag | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/header.rs | marker_of_sha256_has_the_flag | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/header.rs | the_hash_sha256_flag_must_be_incompat | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/header.rs | the_hash_sha256_flag_without_the_line_is_valid | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/rehash.rs | a_live_commit_keeps_only_its_live_parents | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/rehash.rs | parents_first_ends_on_a_cycle | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/rehash.rs | parents_first_on_a_long_chain_and_wide_commits | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/rehash.rs | parents_first_puts_each_live_parent_before_its_child | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/src/scrub.rs | test_scrub_verifies_objects_of_both_hashes | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/boundary_salt_tests.rs | a_rehash_keeps_salted_trees | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_default_store_keeps_the_header_of_today | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_failed_seed_does_not_fix_the_profile | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_hash_change_keeps_the_chunk_profile | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_read_only_mount_refuses_another_profile | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_store_made_with_a_profile_seeds_with_it | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | another_profile_on_an_existing_store_is_refused | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | mount_checks_the_profile | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | seed_refuses_another_profile_and_changes_nothing | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | seed_with_a_profile_makes_the_store_with_it | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | two_profiles_through_the_file_system | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/cli_error_tests.rs | rehash_of_a_missing_store_is_an_error | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | a_new_write_hash_keeps_old_files_and_lookups | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | seed_hash_is_recorded_and_unknown_names_are_refused | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | seed_hash_on_a_new_store_prints_no_change_line | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_ensure_hash_flag_writes_only_the_flag | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_flag_stays_after_the_hash_goes_back | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_mount_hash_change_writes_the_flag_with_the_hash_line | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_seed_records_the_flag_and_tags_every_object | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/registry_gc_tests.rs | rehash_keeps_every_ref | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_blake3_store_rehashes_to_sha256 | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_chain_after_a_stop_at_each_step_then_rerun | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_moved_parent_gives_a_new_child_commit | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_rehash_moves_a_ref_to_the_new_head_commit | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_second_run_finds_nothing_to_rewrite | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_store_with_a_tag_rehashes_every_ref_to_sha256 | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_store_with_only_target_objects_gets_the_header_line | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_three_level_chain_is_rewritten_parents_first | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_writable_open_removes_a_stale_rehash_tmp | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | crash_after_each_step_then_rerun | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | crash_inside_the_rewrite_then_rerun | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | crash_with_a_stale_seg_tmp_then_rerun | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | crash_with_old_segments_left_after_the_switch | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | dry_run_changes_nothing_and_reports_an_estimate | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | dry_run_counts_equal_the_real_run | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | dry_run_refuses_like_a_real_run | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | progress_lines_come_at_each_step | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_a_path_with_no_store | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_an_unknown_header_hash | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_an_unknown_target | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_while_the_store_lock_is_held_exclusive | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_while_the_store_lock_is_held_shared | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_with_a_mount_lock_file | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_with_write_log_records_after_the_last_root | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | rehash_refuses_a_ref_whose_commit_is_missing | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | report_has_the_counts_and_bytes_freed | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | root_list_shows_the_new_parent_of_a_clone_after_a_rehash | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_blake3_to_sha256_and_back | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_large_profile_keys_equal_fresh_writes | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_mixed_store_ends_with_one_hash | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_sha256_to_blake3_and_back | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | verify_a_damaged_object_stops_before_the_switch | restored by revert of #319 (owner, 2026-12-04) |
| 41-05 | crates/slicefs-cli/tests/store_header_tests.rs | ro_compat_mount_refuses_hash | restored by revert of #319 (owner, 2026-12-04) |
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
