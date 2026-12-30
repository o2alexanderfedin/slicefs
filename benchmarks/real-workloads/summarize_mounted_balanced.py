#!/usr/bin/env python3
"""Recompute six-round matched medians from sanitized mounted SDK evidence."""
import argparse
import collections
import itertools
import json
import statistics

p = argparse.ArgumentParser()
p.add_argument("operations")
p.add_argument("allocation")
a = p.parse_args()

def read(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]

ops, allocations = read(a.operations), read(a.allocation)
arms = ("slice-2.8.0", "slice-2.9.2", "juicefs-1.4.2")
versions = ["1.23.5", "1.23.6", "1.23.7"]
by_trial = collections.defaultdict(list)
for x in ops:
    by_trial[x["round"], x["arm"]].append(x)
by_allocation = collections.defaultdict(list)
for x in allocations:
    by_allocation[x["round"], x["arm"], x["stage"], x["kind"]].append(x)
assert set(by_trial) == set(itertools.product(range(6), arms))
assert len(ops) == 648 and len(allocations) == 288
rows, orders = {}, []
for r in range(6):
    order = []
    for arm in arms:
        trial = by_trial[r, arm]
        pos = {x["position"] for x in trial}
        assert len(pos) == 1
        order.append((pos.pop(), arm))
        assert sum(x["phase"] == "mount_identity" and x["filesystem"].startswith("fuse")
                   and not x["direct_reference"] for x in trial) == 2
        manifest = [x for x in trial if x["phase"] == "verified_manifest"]
        assert {x["version"]:x["verified_paths"] for x in manifest} == dict(zip(versions,[14738,14738,14740]))
        row = {}
        for phase in ("posix_copy", "file_directory_fsync", "mounted_tool_first_use",
                      "metadata_walk_first", "metadata_walk_repeat", "binary_read_after_execution",
                      "binary_read_repeat", "compile_run_first", "compile_run_warm_local_build_cache"):
            subset = [x for x in trial if x["phase"] == phase]
            assert sorted(x["version"] for x in subset) == versions
            vals = [x["seconds"] for x in subset]
            row[phase] = sum(vals) if phase in ("posix_copy", "file_directory_fsync") else statistics.median(vals)
        row["copy+fsync"] = row["posix_copy"] + row["file_directory_fsync"]
        for stage in ("populate", "read"):
            for kind in ("allocated", "apparent"):
                records = by_allocation[r, arm, stage, kind]
                assert records and len({x["component"] for x in records}) == len(records)
                row[f"{kind}_{stage}"] = sum(x["bytes"] for x in records)/1048576
            for key, phase in (("mount", "mount_to_stat"), ("unmount", "clean_unmount")):
                values = [x["elapsed_ns"]/1e9 for x in trial if x["phase"] == phase and x["stage"] == stage]
                assert len(values) == 1
                row[f"{key}_{stage}"] = values[0]
        rows[r, arm] = row
    orders.append(tuple(arm for _, arm in sorted(order)))
assert set(orders) == set(itertools.permutations(arms))
def summary(v):
    return dict(median=statistics.median(v), min=min(v), max=max(v))
for metric in rows[0, arms[0]]:
    print(json.dumps(dict(metric=metric, units="MiB" if metric.startswith(("allocated", "apparent")) else "seconds",
        values={arm:summary([rows[r,arm][metric] for r in range(6)]) for arm in arms},
        paired_ratio_to_current={arm:summary([rows[r,arm][metric]/rows[r,"slice-2.9.2"][metric] for r in range(6)])
                                 for arm in (arms[0], arms[2])}),sort_keys=True))
