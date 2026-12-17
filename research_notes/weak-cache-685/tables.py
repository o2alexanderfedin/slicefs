#!/usr/bin/env python3
"""tables.py: Markdown tables from the raw lines of ab-linux.sh (ROW) and
ab-macos.sh (MROW) of spike #685.

usage: python3 tables.py <raw file> [<raw file> ...]

Each table cell is the median over the rounds. Fields:
- read: MiB/s; cpu: daemon ms per MiB; hwm: peak RSS (VmHWM, MiB on Linux;
  maximum resident set size on macOS);
- hit%: the hits of the arm's own cache over its lookups (slot: hits /
  (hits + misses), "-" when the slot was never asked; weak: hits / (hits +
  misses + joins));
- dec/MiB: decodes (chunks fetched and checked) per MiB read: the same
  measure for both arms;
- lock: busy acquisitions / all acquisitions and the summed wait in us.
"""
import re
import statistics
import sys
from collections import defaultdict


def fields(line):
    return dict(kv.split("=", 1) for kv in line.split()[1:] if "=" in kv)


def num(s):
    try:
        return float(s)
    except (TypeError, ValueError):
        return None


def med(vals):
    v = [x for x in vals if x is not None]
    return statistics.median(v) if v else None


def fmt(x, nd=1):
    return "-" if x is None else f"{x:.{nd}f}"


def pools(s):
    """The counters of one pools line (spaces were turned into '_')."""
    out = {}
    if not s or s == "-":
        return out
    m = re.search(r"slots_hits=(\d+)_misses=(\d+)", s)
    if m:
        out["slot_hits"], out["slot_misses"] = int(m[1]), int(m[2])
    m = re.search(r"reads_reads=(\d+)_decodes=(\d+)", s)
    if m:
        out["reads"], out["decodes"] = int(m[1]), int(m[2])
    m = re.search(r"slot_lock\[acquired=(\d+)_contended=(\d+)_wait_us=(\d+)\]", s)
    if m:
        out["slot_lock"] = tuple(int(x) for x in m.groups())
    m = re.search(r"chunks_hits=(\d+)_misses=(\d+)_joins=(\d+)", s)
    if m:
        out["w_hits"], out["w_misses"], out["w_joins"] = int(m[1]), int(m[2]), int(m[3])
    m = re.search(r"tail_bytes=(\d+)", s)
    if m:
        out["tail_bytes"] = int(m[1])
    m = re.search(r"shard_lock\[acquired=(\d+)_contended=(\d+)_wait_us=(\d+)\]", s)
    if m:
        out["shard_lock"] = tuple(int(x) for x in m.groups())
    m = re.search(r"tail_lock\[acquired=(\d+)_contended=(\d+)_wait_us=(\d+)\]", s)
    if m:
        out["tail_lock"] = tuple(int(x) for x in m.groups())
    return out


def hit_rate(arm, p):
    if arm == "weak":
        n = p.get("w_hits", 0) + p.get("w_misses", 0) + p.get("w_joins", 0)
        return 100.0 * p.get("w_hits", 0) / n if n else None
    n = p.get("slot_hits", 0) + p.get("slot_misses", 0)
    return 100.0 * p.get("slot_hits", 0) / n if n else None


def lock_cells(arm, p):
    """(busy/all, wait us) of the cache lock(s) of the arm."""
    if arm == "weak":
        a = [p.get("shard_lock", (0, 0, 0)), p.get("tail_lock", (0, 0, 0))]
        acq, busy, wait = (sum(x[i] for x in a) for i in range(3))
    else:
        acq, busy, wait = p.get("slot_lock", (0, 0, 0))
    return acq, busy, wait


def main(paths):
    rows, mrows = [], []
    for path in paths:
        for line in open(path, errors="replace"):
            if line.startswith("ROW ") and "FAIL=" not in line:
                rows.append(fields(line))
            elif line.startswith("MROW ") and "FAIL=" not in line:
                mrows.append(fields(line))
    if rows:
        linux(rows)
    if mrows:
        macos(mrows)


def linux(rows):
    g = defaultdict(list)
    for r in rows:
        g[(r["mode"], r["profile"], int(r["mib"]), r["corpus"], int(r["workers"]), r["arm"])].append(r)
    keys = sorted(g)

    print("### Linux: cold and warm reads (one reader), next to a direct read\n")
    print("| profile | MiB | corpus | workers | arm | direct MiB/s | cold MiB/s | cold cpu | warm MiB/s | warm cpu | hwm MiB | hit% (cold+warm) | dec/MiB | rounds |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for k in keys:
        mode, prof, mib, corpus, w, arm = k
        rs = g[k]
        p1 = [pools(r["m1"]) for r in rs]
        hr = med([hit_rate(arm, p) for p in p1])
        dec = med([p["decodes"] / (2 * mib) if "decodes" in p else None for p in p1])
        if mode == "hit":
            cells = ["-"] * 5
        else:
            cells = [fmt(med([num(r[f]) for r in rs]), 1 if "read" in f else 2) for f in ("d1_read", "cold_read", "cold_cpu", "warm_read", "warm_cpu")]
        hwm = fmt(med([num(r["m1_hwm"]) for r in rs]), 0)
        print(f"| {prof} | {mib} | {corpus} | {w} | {arm} | " + " | ".join(cells) + f" | {hwm} | {fmt(hr)} | {fmt(dec, 2)} | {len(rs)} |")

    print("\n### Linux: four readers at once (cold), lock counters of the cache\n")
    print("| profile | MiB | corpus | workers | arm | read MiB/s | cpu | hwm MiB | lock busy/all | lock wait us | hit% |")
    print("|---|---|---|---|---|---|---|---|---|---|---|")
    for k in keys:
        mode, prof, mib, corpus, w, arm = k
        if mode != "time":
            continue
        rs = g[k]
        p2 = [pools(r["m2"]) for r in rs]
        locks = [lock_cells(arm, p) for p in p2]
        busy = med([float(b) for _, b, _ in locks])
        acq = med([float(a) for a, _, _ in locks])
        wait = med([float(x) for _, _, x in locks])
        hr = med([hit_rate(arm, p) for p in p2])
        cells = [fmt(med([num(r["par_read"]) for r in rs])), fmt(med([num(r["par_cpu"]) for r in rs]), 2), fmt(med([num(r["m2_hwm"]) for r in rs]), 0)]
        print(f"| {prof} | {mib} | {corpus} | {w} | {arm} | " + " | ".join(cells) + f" | {fmt(busy, 0)}/{fmt(acq, 0)} | {fmt(wait, 0)} | {fmt(hr)} |")

    print("\n### Linux: two files that share their first half (read f, then g, cold)\n")
    print("| profile | MiB | corpus | workers | arm | decodes | hit% | rounds |")
    print("|---|---|---|---|---|---|---|---|")
    for k in keys:
        mode, prof, mib, corpus, w, arm = k
        rs = g[k]
        p3 = [pools(r["m3"]) for r in rs]
        dec = med([float(p["decodes"]) if "decodes" in p else None for p in p3])
        hr = med([hit_rate(arm, p) for p in p3])
        print(f"| {prof} | {mib} | {corpus} | {w} | {arm} | {fmt(dec, 0)} | {fmt(hr)} | {len(rs)} |")
    print()


def macos(rows):
    g = defaultdict(list)
    for r in rows:
        g[(r["profile"], int(r["mib"]), r["corpus"], r["arm"])].append(r)
    print("### macOS FSKit: cold read (new mount) and warm read (same mount), next to a direct read\n")
    print("| profile | MiB | corpus | arm | direct MiB/s | cold MiB/s | cold cpu | warm MiB/s | warm cpu | maxrss MiB | footprint MiB | hit% | dec/MiB | shared-file decodes | rounds |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for k in sorted(g):
        prof, mib, corpus, arm = k
        rs = g[k]
        p1 = [pools(r["m1"]) for r in rs]
        p3 = [pools(r.get("m3", "-")) for r in rs]
        hr = med([hit_rate(arm, p) for p in p1])
        # With purge=no the warm read never reaches the daemon (the macOS
        # file cache serves it), so the decodes are those of one read.
        reads = 1 if rs[0].get("purge") == "no" else 2
        dec = med([p["decodes"] / (reads * mib) if "decodes" in p else None for p in p1])
        sdec = med([float(p["decodes"]) if "decodes" in p else None for p in p3])
        timing = rs[0].get("mode", "time") == "time"
        if timing:
            cells = [fmt(med([num(r[f]) for r in rs]), 1 if "read" in f else 2) for f in ("d_read", "cold_read", "cold_cpu", "warm_read", "warm_cpu")]
        else:
            cells = ["-"] * 5
        mem = [fmt(med([num(r[f]) for r in rs]), 0) for f in ("maxrss", "peakfp")]
        print(f"| {prof} | {mib} | {corpus} | {arm} | " + " | ".join(cells + mem) + f" | {fmt(hr)} | {fmt(dec, 2)} | {fmt(sdec, 0)} | {len(rs)} |")
    print()


if __name__ == "__main__":
    main(sys.argv[1:])
