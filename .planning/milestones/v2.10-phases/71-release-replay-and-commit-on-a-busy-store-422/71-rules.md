# Phase 71 executor rules (the owner's rules; follow exactly)

- Worktree: the slicefs-wt-71 worktree, branch gsd/phase-71-busy-store. Touch no other worktree and not the main tree. Do NOT push, do not open a PR, do not merge.
- Every cargo command: `export PATH=$HOME/.cargo/bin:$PATH CARGO_TARGET_DIR=<repo>/target`, where `<repo>` is the absolute path of this worktree. Run one cargo process at a time. Run each foreground command under `timeout 590`. Split big crates by test target. Bound every background loop.
- No `cargo fmt`, no bare `git stash`, no `pkill -f`, `pgrep -f` or `killall`, no docker prune. Do not touch the docker container slicefs-lab-versitygw, its volume, or the lpm-* containers.
- Cure causes. Never raise a timeout or add retries to make a test pass. Tests use virtual time (an injected Clock or a ManualClock), with no real sleeps. Watch for this race: a test script moves the ManualClock before the engine-side effect that it waits for is visible. Every new stall wait reads the progress count and the clock through `storage_engine::stall::progress_at` (#853).
- A flake seen once gets a fix or a GitHub issue the same day. A rerun that passes is no closure. Report each flake.
- Coverage floor is 95.00: keep new code covered. Store format 11 is frozen. Per-file daemon memory stays bounded. Use DI, with no globals.
- Write red tests first. Test at every level: unit, integration, regression and end-to-end. Run a mutation check before a plan is done: apply the mutation, see the killing test fail, then revert. Leave no mutation in the tree.
- Make atomic commits per task, and write a SUMMARY.md for each plan. End each commit message with the line `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never commit home paths (/Users/...), /private/tmp or /var/folders paths, or e-mail addresses. This also applies to logs in the phase dir. Write `<repo>`, `<target>` or `<tmp>` instead. No license talk. Never name the company of the build-delivery product; say "a program that embeds SliceFS".
- Docs that you write or change use plain ASD-STE100 English: no -ing verb forms, no perfect tenses, short sentences (the af:plain / writing-plainly rules). Run `python3 -I scripts/docs-check.py` for the changed docs.
- Run the Linux suite only through `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh ...`. Touch all tracked files first (`git ls-files -z | xargs -0 touch`), because the volume is shared. A first run after a volume removal builds from scratch: it is slow, but it is not a hang.
- Line numbers in the plans are stale: find code by symbol.
- A one-way door is not yours: stop and report it as a question. This means a public API removal beyond the owner answers Q1-Q3, a store format change, a published contract, or a shape change of released public items such as StopReport.
- Known open flake issues: #864, #865, #866, #867. If one of them shows, add a comment with the facts.
