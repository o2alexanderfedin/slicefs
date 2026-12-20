#!/usr/bin/env python3
"""Table of an upload-slots A/B run (scripts/upload-slots/ab.sh).

usage: python3 -I table.py OUT_DIR > OUT_DIR/table.md

Reads every *.json of OUT_DIR (one first_commit_ab run each). One row for each
(delay, jobs, large slots, background uploads, profile): the median and [min-max] of the time of
the first commit, then the PUTs, the most PUTs in flight at one time and the
threads that made PUTs (an exact count that differs between runs shows both
values and the word "differs"; it is never averaged), the load range and the
run count. Then one row for each (delay, jobs, large slots, background uploads)
with the ratio of
the median of 256/1024/4096 to the median of 4/8/32. Standard library only.
"""
import glob
import json
import os
import statistics
import sys

BASE = "4/8/32"
BIG = "256/1024/4096"


def load1(text):
    """The 1-minute load of a load text, or None."""
    try:
        return float(text.split()[0])
    except (IndexError, ValueError):
        return None


def exact(values):
    """One number, or all values and the word differs."""
    vs = sorted(set(values))
    if len(vs) == 1:
        return str(vs[0])
    return "/".join(str(v) for v in vs) + " differs"


def key_of(r):
    a = r["args"]
    slots = a.get("large_slots")
    bg = a.get("background_uploads")
    bg = "default" if bg is None else ("on" if bg else "off")
    return (a["delay_ms"], a["jobs"], "default" if slots is None else slots, bg, a["profile"])


def order(s):
    return (1, s) if isinstance(s, int) else (0, 0)


def main(out):
    runs = []
    for f in sorted(glob.glob(os.path.join(out, "*.json"))):
        with open(f) as fh:
            runs.append(json.load(fh))
    if not runs:
        print("no runs in", out, file=sys.stderr)
        return 1
    groups = {}
    for r in runs:
        groups.setdefault(key_of(r), []).append(r)

    def sort_key(k):
        d, j, s, b, p = k
        return (d, j, order(s), b, p != BASE, p)

    commits = sorted({r["commit"][:8] for r in runs})
    dirty = sorted({str(r.get("dirty")) for r in runs})
    m = runs[0]["machine"]
    print("# First commit A/B")
    print()
    print(f"- runs: {len(runs)}; commit: {', '.join(commits)} (dirty tree: {', '.join(dirty)})")
    print(f"- machine: {m['os']} {m['arch']}, {m['cores']} cores, {m['model']}, {m['ram_bytes']} bytes RAM")
    print(f"- bytes: {sorted({r['args']['bytes'] for r in runs})}; backend: {sorted({r['args']['backend'] for r in runs})}")
    print()
    print("| delay ms | jobs | large slots | background uploads | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    med = {}
    for k in sorted(groups, key=sort_key):
        rs = groups[k]
        ms = [r["first_commit_ms"] for r in rs]
        med[k] = statistics.median(ms)
        loads = [x for r in rs for x in (load1(r["load"]["before"]), load1(r["load"]["after"])) if x is not None]
        lr = f"{min(loads):.1f}-{max(loads):.1f}" if loads else "NA"
        d, j, s, b, p = k
        print(
            f"| {d} | {j} | {s} | {b} | {p} | {med[k]:.0f} [{min(ms):.0f}-{max(ms):.0f}] "
            f"| {exact([r['puts'] for r in rs])} | {exact([r['max_in_flight'] for r in rs])} "
            f"| {exact([r['put_threads'] for r in rs])} | {exact([r['put_threads_writing'] for r in rs])} "
            f"| {exact([r['objects'] for r in rs])} | {exact([r['packs'] for r in rs])} | {lr} | {len(rs)} |"
        )
    print()
    print(f"Ratio of the median first-commit time of {BIG} to the one of {BASE}, at the same delay, jobs, large slots and background uploads.")
    print()
    print("| delay ms | jobs | large slots | background uploads | median ms 4/8/32 | median ms 256/1024/4096 | ratio |")
    print("|---|---|---|---|---|---|---|")
    seen = sorted({(d, j, s, b) for (d, j, s, b, _) in groups}, key=lambda t: (t[0], t[1], order(t[2]), t[3]))
    for d, j, s, bg in seen:
        b, g = med.get((d, j, s, bg, BASE)), med.get((d, j, s, bg, BIG))
        if b is None or g is None:
            continue
        print(f"| {d} | {j} | {s} | {bg} | {b:.0f} | {g:.0f} | {g / b:.2f} |")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(__doc__, file=sys.stderr)
        sys.exit(2)
    sys.exit(main(sys.argv[1]))
