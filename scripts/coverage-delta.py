#!/usr/bin/env python3
"""Predicted workspace line coverage after the removal of files.

Usage: python3 -I scripts/coverage-delta.py <cov-tests.json> <prefix>...
       python3 -I scripts/coverage-delta.py --self-test

<cov-tests.json> is the summary that scripts/docker-linux-test/coverage.sh writes
(cargo llvm-cov report --json --summary-only). A prefix is a path from the
repository root, for example crates/metadata/src/rehash/ or
crates/slicefs-cli/src/rehash.rs. Files under /tests/, /benches/, /benchmarks/,
/vendor/ and /examples/ do not count (the ignore rule of coverage.sh).

Prints: DELTA workspace_now=<x> workspace_after=<y> removed_lines=<n>
(percent with two decimals; removed_lines is the number of lines of the files
that match a prefix).
"""
import json
import re
import sys

IGNORE = re.compile(r"/(tests|benches|benchmarks|vendor|examples)/")


def relative(name):
    """The path from the repository root: from the last '/crates/' on, else as is."""
    i = name.rfind("/crates/")
    return name[i + 1:] if i >= 0 else name.lstrip("/")


def percent(covered, count):
    return "%.2f" % (100.0 * covered / count) if count else "0.00"


def delta(data, prefixes):
    covered = count = gone_covered = gone_count = 0
    for f in data["data"][0]["files"]:
        if IGNORE.search(f["filename"]):
            continue
        lines = f["summary"]["lines"]
        covered += lines["covered"]
        count += lines["count"]
        if any(relative(f["filename"]).startswith(p) for p in prefixes):
            gone_covered += lines["covered"]
            gone_count += lines["count"]
    return "DELTA workspace_now=%s workspace_after=%s removed_lines=%d" % (
        percent(covered, count),
        percent(covered - gone_covered, count - gone_count),
        gone_count,
    )


def entry(name, covered, count):
    return {"filename": name, "summary": {"lines": {"covered": covered, "count": count}}}


def self_test():
    data = {"data": [{"files": [
        entry("/src/crates/a/src/lib.rs", 90, 100),
        entry("/src/crates/a/src/old/x.rs", 10, 100),
        entry("/src/crates/a/src/old.rs", 100, 100),
        entry("/src/crates/a/tests/t.rs", 0, 1000),
        entry("/src/vendor/v/src/lib.rs", 0, 1000),
    ]}]}
    # now: 200 of 300 lines = 66.67; without old/: 190 of 200 = 95.00 (old.rs stays: not under old/)
    want = "DELTA workspace_now=66.67 workspace_after=95.00 removed_lines=100"
    got = delta(data, ["crates/a/src/old/"])
    assert got == want, (got, want)
    # a file as prefix, and no prefix at all
    assert delta(data, ["crates/a/src/old.rs"]).endswith("removed_lines=100")
    assert delta(data, []) == "DELTA workspace_now=66.67 workspace_after=66.67 removed_lines=0"
    # everything removed
    assert delta(data, ["crates/"]) == "DELTA workspace_now=66.67 workspace_after=0.00 removed_lines=300"
    print("DELTA self-test ok")


def main(argv):
    if argv[1:] == ["--self-test"]:
        self_test()
        return 0
    if len(argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    with open(argv[1]) as f:
        print(delta(json.load(f), argv[2:]))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
