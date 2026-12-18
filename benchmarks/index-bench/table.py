#!/usr/bin/env python3
"""Write the Markdown tables of the chunk-index layout runs (Phase 62).

    python3 -I table.py OUT > OUT/tables.md

Reads every OUT/*.json whose "mode" is "layouts". Python 3.9, standard
library only.

IDX-01 has one row for each system (machine.os), number of ids, memory
condition and layout. A macOS host run and a Linux run never share a row.
The condition is "free" when the cgroup memory limit is missing, null or
"max", and the limit in MiB otherwise.

Cells: a measured value (ns, reads, runs checked, resident bytes) is the
median of all measured passes of all runs of the row, with [min-max] when
they differ. An exact number (heap and mapped bytes per id, runs of the
build) that differs between runs of one row is shown with all its values and
the word "differs", never as a mean.
"""
import glob
import json
import os
import re
import statistics
import sys

# The order of the layouts in a table; others come after, by name.
ORDER = ["current", "mapped", "mapped-checked"]


def num_text(x):
    """A number as short text."""
    if x is None:
        return "-"
    if isinstance(x, float) and not x.is_integer():
        return "%.3f" % x if abs(x) < 100 else "%.1f" % x
    return str(int(x))


def stat(values):
    """Median with [min-max]; the value alone when all are equal."""
    values = [v for v in values if v is not None]
    if not values:
        return "-"
    lo, hi = min(values), max(values)
    if lo == hi:
        return num_text(lo)
    return "%s [%s-%s]" % (num_text(statistics.median(values)), num_text(lo), num_text(hi))


def exact(values):
    """An exact number: one value, or all values and "differs"."""
    values = [v for v in values if v is not None]
    if not values:
        return "-"
    seen = []
    for v in values:
        if v not in seen:
            seen.append(v)
    if len(seen) == 1:
        return num_text(seen[0])
    return " / ".join(num_text(v) for v in seen) + " differs"


def condition(v):
    """free, or the limit of the cgroup memory in MiB."""
    cg = v.get("cgroup") or {}
    limit = cg.get("memory_max")
    if limit is None:
        return "free"
    limit = str(limit).strip()
    if limit == "max" or not limit.isdigit():
        return "free"
    return "%d MiB" % (int(limit) // (1 << 20))


def cond_key(c):
    return (0, 0) if c == "free" else (1, int(c.split()[0]))


def first_float(text):
    """The first number of a load average text, or None."""
    m = re.search(r"[0-9]+(?:\.[0-9]+)?", text or "")
    return float(m.group(0)) if m else None


def resident_total(r):
    """The resident bytes of a layout: side and data together."""
    if not isinstance(r, dict):
        return None
    parts = [r.get("side"), r.get("data")]
    parts = [p for p in parts if p is not None]
    return sum(parts) if parts else None


def per_kind(passes, kind, key):
    return [p.get(key) for p in passes if p.get("kind") == kind]


def rows_of(runs):
    rows = {}
    for v in runs:
        key_base = (v["machine"]["os"], v["args"]["ids"], condition(v))
        loads = [first_float(v.get("load", {}).get("before")), first_float(v.get("load", {}).get("after"))]
        for l in v["layouts"]:
            r = rows.setdefault(key_base + (l["name"],), {
                "heap": [], "mapped": [], "resident": [], "hit_ns": [], "miss_ns": [], "hit_reads": [],
                "miss_reads": [], "hit_runs": [], "miss_runs": [], "build_runs": [], "load": [], "runs": 0})
            p = l["passes"]
            r["heap"].append(l.get("heap_per_id"))
            r["mapped"].append(l.get("mapped_per_id"))
            r["resident"].append(resident_total(l.get("resident")))
            r["hit_ns"] += per_kind(p, "hit", "ns")
            r["miss_ns"] += per_kind(p, "miss", "ns")
            r["hit_reads"] += per_kind(p, "hit", "reads")
            r["miss_reads"] += per_kind(p, "miss", "reads")
            r["hit_runs"] += per_kind(p, "hit", "runs_checked")
            r["miss_runs"] += per_kind(p, "miss", "runs_checked")
            r["build_runs"].append(v["build"]["runs"])
            r["load"] += [x for x in loads if x is not None]
            r["runs"] += 1
    return rows


def sort_key(k):
    os_name, ids, cond, layout = k
    rank = ORDER.index(layout) if layout in ORDER else len(ORDER)
    return (os_name, ids, cond_key(cond), rank, layout)


HEAD = ["system", "ids", "condition", "layout", "heap B/id", "mapped B/id", "resident B", "hit ns", "miss ns",
        "reads/hit", "reads/miss", "runs checked/hit", "runs checked/miss", "build runs", "load", "runs"]


def main(out):
    runs = []
    for path in sorted(glob.glob(os.path.join(out, "*.json"))):
        try:
            with open(path) as f:
                v = json.load(f)
        except (OSError, ValueError):
            continue
        if isinstance(v, dict) and v.get("mode") == "layouts":
            runs.append(v)
    print("### IDX-01")
    print()
    print("Chunk-index layouts on the same run files. ns values depend on the load of the machine; byte")
    print("counts and run counts are exact.")
    print()
    print("| " + " | ".join(HEAD) + " |")
    print("|" + "|".join(["---"] * len(HEAD)) + "|")
    rows = rows_of(runs)
    for k in sorted(rows, key=sort_key):
        r = rows[k]
        load = [x for x in r["load"]]
        load_text = "-" if not load else (num_text(min(load)) if min(load) == max(load) else "%s-%s" % (num_text(min(load)), num_text(max(load))))
        cells = [k[0], str(k[1]), k[2], k[3], exact(r["heap"]), exact(r["mapped"]), stat(r["resident"]), stat(r["hit_ns"]),
                 stat(r["miss_ns"]), stat(r["hit_reads"]), stat(r["miss_reads"]), stat(r["hit_runs"]), stat(r["miss_runs"]),
                 exact(r["build_runs"]), load_text, str(r["runs"])]
        print("| " + " | ".join(cells) + " |")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.stderr.write("usage: table.py OUT\n")
        sys.exit(2)
    main(sys.argv[1])
