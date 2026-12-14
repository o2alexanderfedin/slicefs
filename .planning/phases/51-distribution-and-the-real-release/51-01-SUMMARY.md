---
phase: 51-distribution-and-the-real-release
plan: 01
subsystem: release
tags: [owner-answers, ruleset, baseline, release]
status: complete
requires: []
provides:
  - "owner answers Q-1 to Q-6 as fixed lines for grep by plans 51-02 to 51-11"
  - "read-only baseline of ruleset 29175082 and of the workflow write permissions"
affects: [51-02, 51-03, 51-04, 51-06, 51-07, 51-09, 51-10, 51-11]
tech-stack:
  added: []
  patterns: []
key-files:
  created:
    - .planning/phases/51-distribution-and-the-real-release/51-01-SUMMARY.md
  modified: []
decisions:
  - "Owner answers of 2026-12-13 copied without change from 51-CONTEXT.md; no plan needs a planner revision"
metrics:
  completed: 2026-12-14
actuals:
  tokens: 1500
  tasks: 2
  commits: 2
plan_head_before: 3a191b4538a8c339c3a53e50366f58d08c3fad18
plan_head_after: the head of the PR branch planning/51-01 (this file is in its last commit)
requirements: [REL-06, REL-07]
---

# Phase 51 Plan 01: Owner answers and read-only baseline Summary

The owner answers of 2026-12-13 are fixed lines that the later plans read with `grep`. A read-only check shows that the facts under the answers still hold.

## Owner answers

The 17 lines below are a copy of the fenced block in `51-CONTEXT.md` (section "Owner answers"), without change and in the same order.

```text
Q-1: closed by #593 (all crates 2.6.0 on origin/develop)
Q-2: a
Q-2-fallback: stop
Q-2-after: keep
Q-3: public
Q-4: follow-up
Q-5: yes
Q-6: owner
Q-6-maintainer: o2alexanderfedin
Q-6-homepage: https://github.com/o2alexanderfedin/slicefs
Q-6-description: cargo
Q-6-rpm-field: cargo
Q-6-email: none
NFPM-PIN: approved
D-09: stands
D-10: stands
D-11: stands
```

Given by the owner on 2026-12-13: Q-1 (closed by PR #593), Q-2 (option a, D-02), Q-3 (public image), Q-4 and Q-5 (the formula follows through a second `develop` to `main` merge, D-03 and D-06), and Q-6 with its lines Q-6-maintainer, Q-6-homepage, Q-6-description, Q-6-rpm-field and Q-6-email (D-10). The values of Q-6-description and Q-6-rpm-field come from the `[package]` section of `crates/slicefs-cli/Cargo.toml`, because the owner gave no value for them.

Not answered by the owner: Q-2-fallback, Q-2-after, NFPM-PIN, D-09, D-10 and D-11 were decided in 51-CONTEXT.md and reported to the owner in PR #594. Each one can change in a later PR or checkpoint.

Q-1 is closed. PR #593 merged into `develop` as 2b04c5d6. Every member of the root workspace (the 11 crates under `crates/` and the 3 crates under `benchmarks/`) and `Cargo.lock` say 2.6.0 on `origin/develop` (checked 2026-12-14 at 3a191b45). The version gate `bash scripts/release/check-version.sh tag v2.6.0` stays in plans 51-09 and 51-10. No plan for a version bump is necessary.

Plans that need a planner revision: none. Every answer agrees with the plans as written.

## Baseline

Read-only checks at 2026-12-14T06:17:38Z (UTC), `origin/develop` at 3a191b45. No write to GitHub settings, rulesets, tags or releases.

Ruleset 29175082, from `gh api repos/o2alexanderfedin/slicefs/rulesets/29175082 --jq '{name,target,enforcement,conditions,rules,bypass_actors,current_user_can_bypass}'`:

```json
{"bypass_actors":[],"conditions":{"ref_name":{"exclude":[],"include":["refs/tags/v*"]}},"current_user_can_bypass":"never","enforcement":"active","name":"No v* release tags until the v2.6 close","rules":[{"type":"creation"},{"type":"update"},{"type":"deletion"}],"target":"tag"}
```

- The verify command `--jq '[.enforcement, (.bypass_actors | length)] | map(tostring) | join(" ")'` prints `active 0`.
- `gh api repos/o2alexanderfedin/slicefs/rulesets` lists one ruleset only: 29175082, target `tag`, enforcement `active`.

Workflow files on `origin/develop` with a `write` value or `write-all` (comment lines removed):

```text
.github/workflows/release.yml
```

In `release.yml`, the write permissions are in these jobs only:

| Job | Permissions with `write` |
|-----|--------------------------|
| `attest` | `id-token: write`, `attestations: write` |
| `draft` | `contents: write` |
| `tag` | `contents: write` |
| `publish` | `contents: write` |

Result: the facts are the same as at planning time. The ruleset is active, it has no bypass actor, and only `release.yml` has a write permission. The phase can continue.

## Deviations from Plan

1. The plan says "no commit, no PR, no GitHub write". The orchestrator ordered a commit, a push of the branch `planning/51-01` and a PR into `develop`. The orchestrator order applies. The only GitHub writes are the branch push and the PR. No ruleset, tag, release or setting changed.
2. The PR has only this file. STATE.md and ROADMAP.md stay as they are, because plan 51-05 is also in wave 1 and both PRs would change the same lines. REL-06 and REL-07 are not marked complete, because this plan builds nothing.
3. The plan Facts say "11 workspace crates". The root workspace has 14 members (11 under `crates/`, 3 under `benchmarks/`). All 14 say 2.6.0, so Q-1 stays closed.

## Self-Check: PASSED

- Task 1 verify: the `diff` of the fixed lines prints `SAME`; the email and home-path grep prints 0; `^Q-2: a$` counts 1; the 17 answer keys count 17.
- Task 2 verify: the ruleset prints `active 0`; the write-permission loop prints only `.github/workflows/release.yml`; `^## Baseline` counts 1.
