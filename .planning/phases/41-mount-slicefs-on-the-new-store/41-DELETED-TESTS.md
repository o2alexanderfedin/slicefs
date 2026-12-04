# Phase 41: tests deleted

Phase criterion 1 asks for a list of every test that the phase deletes, with the
removed feature. Each plan adds its rows in the same commit that deletes the tests.
The list is made by comparing the test functions of each changed file with the
same file in the base branch.

| plan | file | test | removed feature |
|------|------|------|-----------------|
| 41-05 | crates/chunk-store/src/file.rs | a_splice_over_zeros_gives_the_key_of_a_full_write_for_each_profile | non-default chunk profiles (kept as a_splice_over_zeros_gives_the_key_of_a_full_write for the default profile) |
| 41-05 | crates/chunk-store/src/file.rs | zero_runs_cut_at_max_for_each_profile | non-default chunk profiles (kept as zero_runs_cut_at_max for the default profile) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | a_new_write_hash_keeps_old_objects_readable | hash change (--hash, second hasher) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | an_older_pack_format_is_refused | hash change (--hash, second hasher) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | an_unknown_hash_tag_is_an_error | hash change (--hash, second hasher) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | every_known_hasher_round_trips | hash change (--hash, second hasher) |
| 41-05 | crates/chunk-store/src/hash_tests.rs | gc_keeps_live_objects_of_both_hashes | hash change (--hash, second hasher) |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | an_old_reader_reads_a_store_of_another_profile | non-default chunk profile |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | bad_profiles_are_refused | non-default chunk profile |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | golden_cut_points | non-default chunk profile |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | the_five_profiles_and_the_limits_are_accepted | non-default chunk profile |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | the_max_is_at_most_1_mib | non-default chunk profile |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | two_profiles_in_one_process_read_back_byte_for_byte | non-default chunk profile |
| 41-05 | crates/chunk-store/tests/profile_tests.rs | zero_chunks_of_each_store_need_no_store_read | non-default chunk profile |
| 41-05 | crates/metadata/src/registry.rs | remap_targets_maps_the_parent_too | hash change (--hash) |
| 41-05 | crates/metadata/src/rehash/map.rs | a_missing_key_is_none_and_an_inserted_key_is_found | rehash |
| 41-05 | crates/metadata/src/rehash/map.rs | cache_only_forgets_but_never_lies | rehash |
| 41-05 | crates/metadata/src/rehash/map.rs | entries_survive_growth | rehash |
| 41-05 | crates/metadata/src/rehash/map.rs | the_cache_stays_fixed_while_entries_grow | rehash |
| 41-05 | crates/metadata/src/rehash/map.rs | the_kind_is_part_of_the_key | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_damaged_object_stops_the_run | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_file_byte_equal_to_a_node_gets_both_translations | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_manifest_tree_rehashes_under_the_target_tag | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_root_rehashes_to_the_same_tree | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_stale_refcount_is_dropped_and_counted | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | a_target_tag_value_is_kept | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | an_unknown_tag_stops_the_run | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | an_xattr_tree_rehashes_with_its_spilled_values | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | dry_run_writes_nothing_and_counts | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | new_objects_survive_a_crash_after_sync | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | progress_is_called_with_running_stats | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | shared_values_are_rewritten_once | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | stop_after_values_stops_the_run | rehash |
| 41-05 | crates/metadata/src/rehash/mod.rs | two_old_keys_of_one_content_merge_their_counts | rehash |
| 41-05 | crates/object-core/src/hash.rs | sha256_golden_vectors | SHA-256 hash |
| 41-05 | crates/object-core/src/hash.rs | sha256_speed | SHA-256 hash |
| 41-05 | crates/slicefs-cli/src/cli.rs | rehash_parses_to_and_dry_run | rehash |
| 41-05 | crates/slicefs-cli/src/cli.rs | rehash_refuses_an_unknown_hash | rehash |
| 41-05 | crates/slicefs-cli/src/cli.rs | test_chunk_profile_flag | non-default chunk profile |
| 41-05 | crates/slicefs-cli/src/cli.rs | test_hash_flag | hash change (--hash, second hasher) |
| 41-05 | crates/slicefs-cli/src/content.rs | a_refused_profile_is_named_once_in_kib | non-default chunk profile |
| 41-05 | crates/slicefs-cli/src/content.rs | parse_chunk_profile_refuses_bad_values | non-default chunk profile |
| 41-05 | crates/slicefs-cli/src/content.rs | parse_chunk_profile_takes_whole_kib | non-default chunk profile |
| 41-05 | crates/slicefs-cli/src/header.rs | a_bad_chunks_line_is_refused | non-default chunk profile |
| 41-05 | crates/slicefs-cli/src/header.rs | a_chunks_line_needs_the_flag_and_the_flag_needs_the_line | non-default chunk profile |
| 41-05 | crates/slicefs-cli/src/header.rs | a_profile_header_round_trips | non-default chunk profile |
| 41-05 | crates/slicefs-cli/src/header.rs | a_rewrite_keeps_the_boundary_salt_line | hash change (--hash) |
| 41-05 | crates/slicefs-cli/src/header.rs | compat_flags_and_unknown_lines_are_kept_on_rewrite | hash change (--hash) |
| 41-05 | crates/slicefs-cli/src/header.rs | hash_sha256_needs_the_incompat_flag | SHA-256 hash |
| 41-05 | crates/slicefs-cli/src/header.rs | marker_of_sha256_has_the_flag | SHA-256 hash |
| 41-05 | crates/slicefs-cli/src/header.rs | the_hash_sha256_flag_must_be_incompat | SHA-256 hash |
| 41-05 | crates/slicefs-cli/src/header.rs | the_hash_sha256_flag_without_the_line_is_valid | SHA-256 hash |
| 41-05 | crates/slicefs-cli/src/rehash.rs | a_live_commit_keeps_only_its_live_parents | rehash |
| 41-05 | crates/slicefs-cli/src/rehash.rs | parents_first_ends_on_a_cycle | rehash |
| 41-05 | crates/slicefs-cli/src/rehash.rs | parents_first_on_a_long_chain_and_wide_commits | rehash |
| 41-05 | crates/slicefs-cli/src/rehash.rs | parents_first_puts_each_live_parent_before_its_child | rehash |
| 41-05 | crates/slicefs-cli/src/scrub.rs | test_scrub_verifies_objects_of_both_hashes | hash change (--hash, second hasher) |
| 41-05 | crates/slicefs-cli/tests/boundary_salt_tests.rs | a_rehash_keeps_salted_trees | rehash |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_default_store_keeps_the_header_of_today | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_failed_seed_does_not_fix_the_profile | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_hash_change_keeps_the_chunk_profile | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_read_only_mount_refuses_another_profile | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | a_store_made_with_a_profile_seeds_with_it | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | another_profile_on_an_existing_store_is_refused | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | mount_checks_the_profile | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | seed_refuses_another_profile_and_changes_nothing | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | seed_with_a_profile_makes_the_store_with_it | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/chunk_profile_tests.rs | two_profiles_through_the_file_system | non-default chunk profile |
| 41-05 | crates/slicefs-cli/tests/cli_error_tests.rs | rehash_of_a_missing_store_is_an_error | rehash |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | a_new_write_hash_keeps_old_files_and_lookups | hash change (--hash, second hasher) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | seed_hash_is_recorded_and_unknown_names_are_refused | hash change (--hash, second hasher) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | seed_hash_on_a_new_store_prints_no_change_line | hash change (--hash, second hasher) |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_ensure_hash_flag_writes_only_the_flag | SHA-256 hash |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_flag_stays_after_the_hash_goes_back | SHA-256 hash |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_mount_hash_change_writes_the_flag_with_the_hash_line | SHA-256 hash |
| 41-05 | crates/slicefs-cli/tests/hash_change_tests.rs | sha256_seed_records_the_flag_and_tags_every_object | SHA-256 hash |
| 41-05 | crates/slicefs-cli/tests/registry_gc_tests.rs | rehash_keeps_every_ref | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_blake3_store_rehashes_to_sha256 | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_chain_after_a_stop_at_each_step_then_rerun | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_moved_parent_gives_a_new_child_commit | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_rehash_moves_a_ref_to_the_new_head_commit | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_second_run_finds_nothing_to_rewrite | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_store_with_a_tag_rehashes_every_ref_to_sha256 | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_store_with_only_target_objects_gets_the_header_line | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_three_level_chain_is_rewritten_parents_first | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | a_writable_open_removes_a_stale_rehash_tmp | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | crash_after_each_step_then_rerun | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | crash_inside_the_rewrite_then_rerun | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | crash_with_a_stale_seg_tmp_then_rerun | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | crash_with_old_segments_left_after_the_switch | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | dry_run_changes_nothing_and_reports_an_estimate | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | dry_run_counts_equal_the_real_run | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | dry_run_refuses_like_a_real_run | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | progress_lines_come_at_each_step | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_a_path_with_no_store | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_an_unknown_header_hash | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_an_unknown_target | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_while_the_store_lock_is_held_exclusive | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_while_the_store_lock_is_held_shared | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_with_a_mount_lock_file | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | refuse_with_write_log_records_after_the_last_root | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | rehash_refuses_a_ref_whose_commit_is_missing | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | report_has_the_counts_and_bytes_freed | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | root_list_shows_the_new_parent_of_a_clone_after_a_rehash | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_blake3_to_sha256_and_back | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_large_profile_keys_equal_fresh_writes | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_mixed_store_ends_with_one_hash | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | round_trip_sha256_to_blake3_and_back | rehash |
| 41-05 | crates/slicefs-cli/tests/rehash_tests.rs | verify_a_damaged_object_stops_before_the_switch | rehash |
| 41-05 | crates/slicefs-cli/tests/store_header_tests.rs | ro_compat_mount_refuses_hash | hash change (--hash, second hasher) |
| 41-07 | crates/slicefs-cli/src/gc.rs | a_sorter_io_error_in_the_mark_fails_the_gc_and_deletes_nothing | old GC mark and sweep of `slicefs gc` |
| 41-07 | crates/slicefs-cli/tests/pin_expiry_tests.rs | pin_add_refuses_a_commit_that_is_not_whole | old GC sweep (space freed by `slicefs gc`) |
