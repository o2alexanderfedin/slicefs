# Phase 43: Deferred items

## Found in 43-05

- **A truncated profile file can stop the coverage run.** The first run of `scripts/safety/coverage.sh` on the 43-05 branch failed at the merge step: `llvm-profdata merge` read `src-32737-12790968806044055911_1.profraw` (75064 bytes; the 904 other profiles of that binary have 94504 bytes) and stopped with "file header is corrupt". Probable cause: the test `a_directory` of `crates/storage-cli/tests/processes.rs` kills the child processes it starts after a random time (`maybe_killed`, line 52). A kill that comes while a child writes its profile at exit leaves a short file. The test passed. The cause is not in the 43-05 change (no 43-05 code is in that test or in `storage-cli`). The second run of the gate is in the 43-05 SUMMARY. A cure can be: the coverage script gives the children of that test their own profile directory, or the test stops a child with a signal that lets the profile write end. Not done here (out of the scope of 43-05).
  status: acknowledged
