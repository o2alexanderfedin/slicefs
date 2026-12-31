#!/usr/bin/env bash
# The bounded suite runner of Phase 71 (rule 6 of 71-01-PLAN.md).
#
# Usage: 71-suites.sh LOG CAP_MIN SET...
#
# A SET is one quoted string of `cargo test` arguments, for example
# "-p slicefs --lib". The runner runs each SET in order with one
# `cargo test`, and appends its output and its exit code to LOG.
#
# - It refuses a tree with changes in `crates` that are not committed: the
#   log is then the one line `SUITES dirty`, and the exit code is 1. A suite
#   tests committed code only.
# - Line 1 of LOG is `# HEAD <commit>`, line 2 is `# changed vs base:` and the
#   crate files that changed against the phase base (71-base.txt).
# - The whole run has a cap of CAP_MIN minutes. The work runs in its own
#   process group under a /usr/bin/perl wrapper (macOS has no GNU timeout).
#   At the cap the wrapper sends TERM to the group, waits up to 30 s until no
#   member of the group is left, and then sends KILL to the group. The log then ends with `SUITES capped`, and the
#   exit code is 1.
# - Else the last line of LOG is `SUITES runs=<n> failed=<k>`, and the exit
#   code is 1 when k is above 0.
set -u

if [ "${1:-}" = "__work" ]; then
    # The work part: it runs inside the process group of the wrapper.
    shift
    log=$1
    shift
    runs=0
    failed=0
    for set in "$@"; do
        runs=$((runs + 1))
        echo "# suite: $set" >> "$log"
        # The SET is split on spaces on purpose: it is a list of arguments.
        # shellcheck disable=SC2086
        "$CARGO" test $set >> "$log" 2>&1
        rc=$?
        echo "exit=$rc" >> "$log"
        if [ "$rc" -ne 0 ]; then
            failed=$((failed + 1))
        fi
    done
    echo "SUITES runs=$runs failed=$failed" >> "$log"
    [ "$failed" -eq 0 ]
    exit $?
fi

if [ $# -lt 3 ]; then
    echo "usage: $0 LOG CAP_MIN SET..." >&2
    exit 2
fi
LOG=$1
CAP_MIN=$2
shift 2
case "$CAP_MIN" in
    '' | *[!0-9]*)
        echo "CAP_MIN must be a whole number of minutes: '$CAP_MIN'" >&2
        exit 2
        ;;
esac
if [ "$CAP_MIN" -eq 0 ]; then
    echo "CAP_MIN must be above 0" >&2
    exit 2
fi
case "$LOG" in
    /*) ;;
    *) LOG="$PWD/$LOG" ;;
esac

SELF="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
ROOT=$(git rev-parse --show-toplevel) || exit 2
cd "$ROOT" || exit 2
PD=.planning/phases/71-release-replay-and-commit-on-a-busy-store-422

if [ -n "$(git status --porcelain -- crates)" ]; then
    echo "SUITES dirty" > "$LOG"
    exit 1
fi

BASE=$(cat "$PD/71-base.txt") || exit 2
{
    echo "# HEAD $(git rev-parse HEAD)"
    echo "# changed vs base: $(git diff --name-only "$BASE" -- crates/ | tr '\n' ' ')"
} > "$LOG"

export CARGO="${CARGO:-$HOME/.cargo/bin/cargo}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

/usr/bin/perl -e '
    use strict;
    use warnings;
    use POSIX qw(WNOHANG);
    my ($cap, @cmd) = @ARGV;
    my $pid = fork();
    die "fork: $!" unless defined $pid;
    if ($pid == 0) {
        setpgrp(0, 0);
        exec(@cmd) or die "exec: $!";
    }
    # Also from the parent: the group exists before the first signal.
    setpgrp($pid, $pid);
    # The handler dies, so the wait ends (perl restarts a waitpid after a
    # signal handler that returns).
    my $ended = eval {
        local $SIG{ALRM} = sub { die "cap\n"; };
        alarm($cap);
        waitpid($pid, 0);
        alarm(0);
        1;
    };
    if ($ended) {
        exit($? & 127 ? 128 + ($? & 127) : $? >> 8);
    }
    # The cap: TERM to the whole group. A member can stay after the first
    # child ends, so wait for the group (at most 30 s), then KILL it.
    kill("TERM", -$pid);
    for (1 .. 30) {
        waitpid($pid, WNOHANG);
        last unless kill(0, -$pid);
        sleep(1);
    }
    kill("KILL", -$pid);
    waitpid($pid, 0);
    exit(124);
' "$((CAP_MIN * 60))" bash "$SELF" __work "$LOG" "$@"
rc=$?

case "$rc" in
    0) exit 0 ;;
    1) exit 1 ;;
    124)
        echo "SUITES capped" >> "$LOG"
        exit 1
        ;;
    *)
        echo "SUITES aborted rc=$rc" >> "$LOG"
        exit 1
        ;;
esac
