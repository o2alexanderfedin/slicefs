# Phase 73: Close #170 and docs - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2027-01-01
**Phase:** 73-close-170-and-docs
**Areas discussed:** S7 run, slow-disk method, COND-01 rule, limits.md shape, STORE_WAIT hits, busy-to-EIO test, waits list (all auto-selected, --auto)

---

## Slow-disk method

| Option | Description | Selected |
|--------|-------------|----------|
| cgroup write limit of the Docker VM disk (E2/E4 method), store on a volume, 4 x 512 MiB | proven in the #170 record; fits the time budget | ✓ |
| 4 x 2 GiB under the limit | about 16 GiB of disk writes at 40 MB/s, more than 400 s | |
| dm-delay or a FUSE slow layer | new tooling, not needed | |

**User's choice:** [auto] first option (recommended). Build before the limit (E8 lesson).

## COND-01 rule

| Option | Description | Selected |
|--------|-------------|----------|
| Decide from peak RSS vs cap and max dirty vs budget in the three runs | evidence already printed by S7 | ✓ |
| Build CreditGate anyway | against the conditional rule | |

**User's choice:** [auto] first option.

## STORE_WAIT hits

| Option | Description | Selected |
|--------|-------------|----------|
| Rename the test constants, remove the dead S7_STORE_WAIT_MS variable | grep becomes empty | ✓ |
| Keep them, only fix comments | grep still hits the name | |

**User's choice:** [auto] first option.

## Busy-to-EIO test

| Option | Description | Selected |
|--------|-------------|----------|
| Reuse an existing test if one exists and prove it with a mutation; else add one | no duplicate tests | ✓ |
| Always add a new test | may duplicate | |

**User's choice:** [auto] first option.

## Claude's Discretion

Names of the run.sh throttle variables and volume, section title of limits.md, new name of the test constants, optional script check for the waits list.

## Deferred Ideas

FUT-01..03; slow-disk check in CI.
