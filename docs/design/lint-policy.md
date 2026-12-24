# Lint policy

Fix Rust diagnostics at the source. Keep platform-specific code behind the corresponding target configuration. Use test-only modules for test helpers. Give related parameters and return types meaningful names.

Run `python3 -I scripts/safety/no-suppressions.py` from the repository root with Python 3.11 or newer. It scans tracked files, including local edits. Stage new files before running it. Run `scripts/safety/clippy.sh` for the full release check.

The scanner rejects Rust `allow` and `expect` attributes, including conditional attributes and documented exceptions. It checks Cargo lint tables and common rustflags overrides. It scans the lab and benchmarks as well as the product, even for targets that are inactive on the CI runner. Third-party sources under `vendor/` are separate. A vendor update needs its own review.

The scanner is a source check. Code generated at build time and options set outside the tree can differ. Keep the compiler checks enabled. The Linux CI job runs this check before restoring the build cache. The dedicated PR check is named **No lint suppressions / inventory**. Repository rules determine whether GitHub allows a merge if a check fails.
