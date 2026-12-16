#!/usr/bin/env python3
"""Write the whole report docs/research/slicefs-vs-direct-disk.md from the raw output.

usage: python3 -I scripts/bench/vs-direct/make-report.py RAWDIR [--out DOC] [--check]

  RAWDIR   the raw dir of run-all.sh (research_notes/SliceFS vs direct disk/raw)
  --out    the document to write (default docs/research/slicefs-vs-direct-disk.md)
  --check  write nothing; exit 1 if DOC differs from the output

The static text is report-template.md (next to this file). Each line
<!-- generated:NAME --> of the template is replaced by the block NAME, which
code computes from the raw files with fixed rules. The tables come from
make-tables.py, the step map from steps.tsv. The output has no time of its
own: the only dates in it are the dates in the raw files. The same raw input
gives the same document, byte for byte.

Fixed rules:
  - time ratio = SliceFS time / direct time of the same round; the median over
    the rounds. Worse: median > 1.10. Better: median < 0.90. Else: about equal
    (within noise).
  - space: better when the store uses fewer bytes than the direct files, worse
    when it uses more.
  - noise: a row (one side of one operation) whose largest round time is more
    than 1.5 times its smallest round time is listed as spread.
Python 3 standard library only.
"""
import importlib.util
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
_spec = importlib.util.spec_from_file_location("make_tables", os.path.join(HERE, "make-tables.py"))
mt = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mt)

WORSE, BETTER, SPREAD = 1.10, 0.90, 1.5


def verdict(r):
    if r is None:
        return None
    if r > WORSE:
        return "worse"
    if r < BETTER:
        return "better"
    return "equal"


def op_rows(plats):
    for op, label in mt.OPS + mt.TREE_OPS:
        sets = [("tree", "tree")] if op.startswith("tree") else mt.SETS
        for s, sname in sets:
            yield op, label, s, sname


def lists(plats, lprof, mprof):
    out = {"worse": [], "better": [], "equal": []}
    for op, label, s, sname in op_rows(plats):
        for p, pname in mt.PLATS:
            pl = plats.get(p)
            if not pl or not pl.get(s, op, "slicefs") or not pl.get(s, op, "direct"):
                continue
            rs = pl.ratio(s, op)
            v = verdict(mt.med(rs))
            if not v:
                continue
            u = "ms per file" if s == "tree" else "ms per MiB"
            if op == "snapshot":
                thr = f"{mt.fmt(mt.med(pl.wall(s, op, 'direct')), 2)} s direct, {mt.fmt(mt.med(pl.wall(s, op, 'slicefs')), 2)} s SliceFS"
            else:
                thr = f"{mt.fmt(mt.med(pl.rate(s, op, 'direct')))} {mt.unit(op)} direct, {mt.fmt(mt.med(pl.rate(s, op, 'slicefs')))} {mt.unit(op)} SliceFS"
            line = (f"- **{pname}, {label}, {sname}:** SliceFS needs {mt.med(rs):.2f}x the time of direct access "
                    f"(range {min(rs):.2f}-{max(rs):.2f}; {thr}). CPU: "
                    f"{mt.fmt(mt.med(pl.cpu_per(s, op, 'slicefs', 'total')), 2)} {u} SliceFS (daemon + client"
                    f"{' + FUSE-T' if p == 'macos' else ''}), {mt.fmt(mt.med(pl.cpu_per(s, op, 'direct', 'total')), 2)} {u} direct (client).")
            if v == "worse":
                ts = mt.top_steps(lprof if p == "linux" else mprof, p == "macos", op, s)
                if ts:
                    line += (f" Largest steps of the daemon CPU (perf): {ts}." if p == "linux"
                             else f" Largest steps of the busy daemon samples (`sample`): {ts}.")
            out[v].append(line)
    # space: fixed states, better when the store is smaller
    states = [("after_fsync", "after_fsync", "2 files, right after the fsync (SliceFS: with the write log)"),
              ("after_snapshot", "after_snapshot_unmount", "2 files with the same content and a snapshot of both, after the unmount")]
    for p, pname in mt.PLATS:
        pl = plats.get(p)
        if not pl:
            continue
        for s, sname in mt.SETS:
            for dst, sst, what in states:
                d, sl = pl.space_kib(s, "direct", dst), pl.space_kib(s, "slicefs", sst)
                if d and sl:
                    r = mt.med(sl) / mt.med(d)
                    v = "better" if r < 1 else ("worse" if r > 1 else "equal")
                    out[v].append(f"- **{pname}, space, {sname} data, {what}:** SliceFS {mt.fmt(mt.med(sl) / 1024)} MiB, "
                                  f"direct {mt.fmt(mt.med(d) / 1024)} MiB (SliceFS / direct = {r:.2f}).")
        d = pl.space_kib("tree", "direct", "after_sync")
        for st, what in [("after_sync", "right after the sync (SliceFS: with the write log)"), ("after_unmount", "after the unmount")]:
            sl = pl.space_kib("tree", "slicefs", st)
            if d and sl:
                r = mt.med(sl) / mt.med(d)
                v = "better" if r < 1 else ("worse" if r > 1 else "equal")
                out[v].append(f"- **{pname}, space, small files, {what}:** SliceFS {mt.fmt(mt.med(sl) / 1024, 1)} MiB, "
                              f"direct {mt.fmt(mt.med(d) / 1024, 1)} MiB (SliceFS / direct = {r:.2f}).")
    # memory: direct access has no daemon, so any daemon memory is more
    pl = plats.get("linux")
    if pl:
        w = [h for s, _ in mt.SETS for op in ("cold_write", "warm_write", "overwrite") for h in pl.hwm(s, op)]
        r = [h for s, _ in mt.SETS for op in ("cold_read", "warm_read") for h in pl.hwm(s, op)]
        if w or r:
            out["worse"].append(f"- **Linux, memory:** direct access has no daemon. The peak RSS of the SliceFS daemon is "
                                f"{mt.rng(w)} MiB in the write steps and {mt.rng(r)} MiB in the read steps (median [range]).")
    pl = plats.get("macos")
    if pl and pl.mem:
        for life in ("write", "read"):
            v = [float(m["maxrss_mib"]) for m in pl.mem if m["life"] == life and m["set"] in ("rand", "text")]
            f = [float(m["peakfp_mib"]) for m in pl.mem if m["life"] == life and m["set"] in ("rand", "text") and m.get("peakfp_mib")]
            if v:
                out["worse"].append(f"- **macOS, memory, {life} mount:** direct access has no daemon. Over the life of the "
                                    f"mount, the SliceFS daemon has a maximum resident set size of {mt.rng(v)} MiB and a peak "
                                    f"memory footprint of {mt.rng(f)} MiB (median [range]).")
    return {k: "\n".join(v) if v else "- (none)" for k, v in out.items()}


def noise(plats):
    lines = []
    for op, label, s, sname in op_rows(plats):
        for p, pname in mt.PLATS:
            pl = plats.get(p)
            if not pl:
                continue
            for side in ("direct", "slicefs"):
                w = mt.Plat.wall(pl, s, op, side)
                if len(w) > 1 and min(w) > 0 and max(w) / min(w) > SPREAD:
                    lines.append(f"- {pname}, {label}, {sname}, {'SliceFS' if side == 'slicefs' else 'direct'}: "
                                 f"the slowest round took {max(w) / min(w):.2f}x the time of the fastest round.")
    return "\n".join(lines) if lines else "- (none)"


def header(infos, host):
    def first(prefix, src):
        return next((l for l in src if l.startswith(prefix)), None)
    commit = first("COMMIT", host) or first("COMMIT", infos.get("macos", []))
    m = re.match(r"COMMIT (\S+)", commit or "")
    code = m.group(1) if m else "unknown"
    dates = []
    for src in (host, infos.get("linux", []), infos.get("macos", [])):
        for l in src:
            d = re.search(r"date=(\d{4}-\d\d-\d\dT[\d:]+Z)", l)
            if d and l.startswith("=="):
                dates.append(d.group(1))
    span = f"{min(dates)} to {max(dates)}" if dates else "unknown"
    return (f"Code under test: commit `{code}`. Start times of the runs (UTC, from the raw files): {span}.")


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__)
        return 0 if argv else 2
    raw = argv[0]
    out = os.path.join(REPO, "docs", "research", "slicefs-vs-direct-disk.md")
    if "--out" in argv:
        out = argv[argv.index("--out") + 1]
    check = "--check" in argv
    blocks, plats, infos, host, lprof, mprof = mt.build(raw)
    # Both platforms must use the same data sets (the DATA sha256 lines).
    sha = {p: sorted(l.split()[1] + " " + l.split()[2] for l in infos.get(p, []) if re.match(r"DATA [0-9a-f]{64} ", l))
           for p, _ in mt.PLATS}
    if sha.get("linux") and sha.get("macos") and sha["linux"] != sha["macos"]:
        print("the data sets of the two platforms differ (DATA sha256 lines)")
        return 1
    ls = lists(plats, lprof, mprof)
    blocks["header"] = header(infos, host)
    blocks["worse"], blocks["better"], blocks["equal"] = ls["worse"], ls["better"], ls["equal"]
    blocks["noise"] = noise(plats)
    tpl = open(os.path.join(HERE, "report-template.md"), encoding="utf-8").read()
    missing = []

    def sub(m):
        k = m.group(1)
        if k not in blocks:
            missing.append(k)
            return f"(no data for {k})"
        return blocks[k]
    doc = re.sub(r"^<!-- generated:(\S+) -->$", sub, tpl, flags=re.M)
    if check:
        cur = open(out, encoding="utf-8").read() if os.path.exists(out) else ""
        if cur != doc:
            print(f"not up to date: {out}")
            return 1
        return 0
    open(out, "w", encoding="utf-8").write(doc)
    if missing:
        print("no data for:", " ".join(missing))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
