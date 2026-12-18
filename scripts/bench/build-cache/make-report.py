#!/usr/bin/env python3
"""Write docs/research/sccache-on-slicefs.md from the raw output of run-macos.sh.

usage: python3 -I scripts/bench/build-cache/make-report.py [RAWDIR] [--out DOC] [--check]

  RAWDIR   the raw dir (default: research_notes/sccache on SliceFS/raw)
  --out    the document to write (default docs/research/sccache-on-slicefs.md)
  --check  write nothing; exit 1 if DOC differs from the output

The static text is report-template.md (next to this file). Each line
<!-- generated:NAME --> of the template is replaced by the block NAME, which
code computes from the raw file macos-raw.txt. The same raw input gives the
same document, byte for byte.

Fixed rules:
  - a cell is "median [smallest-largest]" over the rounds of that kind and
    condition; only runs with rc=0 count;
  - CPU = user + sys; "cargo" is the process tree of cargo (it runs rustc
    itself for the requests that sccache does not cache); "sccache" is the
    sccache server with the rustc processes that it starts; total = both;
  - B/A = the value of B divided by the value of A of the same round and kind.
Python 3 standard library only.
"""
import os
import re
import statistics
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
DEFAULT_RAW = os.path.join(REPO, "research_notes", "sccache on SliceFS", "raw")
DEFAULT_OUT = os.path.join(REPO, "docs", "research", "sccache-on-slicefs.md")
KINDS = (("rebuild", "Rebuild"), ("build", "Build"))
CONDS = (("A", "A: direct disk"), ("B", "B: SliceFS"))


def kv(line):
    return dict(m.groups() for m in re.finditer(r"(\w+)=(\S+)", line))


def num(x):
    try:
        return float(x)
    except (TypeError, ValueError):
        return None


def parse(raw):
    path = os.path.join(raw, "macos-raw.txt")
    lines = open(path, encoding="utf-8").read().splitlines()
    runs, info, fails, loads = [], [], [], []
    for l in lines:
        if l.startswith("RUN "):
            d = kv(l)
            for k in list(d):
                v = num(d[k])
                if v is not None and k not in ("cond", "kind"):
                    d[k] = v
            d["cpu_cargo"] = d["cargo_user"] + d["cargo_sys"]
            d["cpu_sccache"] = d["server_user"] + d["server_sys"]
            d["cpu_total"] = d["cpu_cargo"] + d["cpu_sccache"]
            d["errors"] = sum(d.get(k, 0) for k in ("write_errors", "read_errors", "timeouts", "cache_errors"))
            if d["cond"] == "A":
                d["space_kib"] = d["plain_kib"]
            else:
                d["space_kib"] = d.get("store_kib")
                d["daemon_cpu"] = d["daemon_user"] + d["daemon_sys"]
            runs.append(d)
        elif l.startswith("FAIL "):
            fails.append(l)
        elif l.startswith("LOAD "):
            loads.append(l)
        elif re.match(r"(==|CMD|SLICEFS|SOURCE|TOOLS|HOST|WARMUP|done) ?", l):
            info.append(l)
    return runs, info, fails, loads


def fmt(v, digits):
    if v is None:
        return "-"
    if digits == 0:
        return f"{round(v):,}"
    return f"{v:,.{digits}f}"


def cell(vals, digits):
    vals = [v for v in vals if v is not None]
    if not vals:
        return "-"
    med = statistics.median(vals)
    if min(vals) == max(vals):
        return fmt(med, digits)
    return f"{fmt(med, digits)} [{fmt(min(vals), digits)}-{fmt(max(vals), digits)}]"


def pick(runs, kind, cond, key):
    return [r.get(key) for r in runs if r["kind"] == kind and r["cond"] == cond and r["rc"] == 0]


def ratios(runs, kind, key):
    out = []
    for r in sorted({x["r"] for x in runs}):
        a = [x.get(key) for x in runs if x["r"] == r and x["kind"] == kind and x["cond"] == "A" and x["rc"] == 0]
        b = [x.get(key) for x in runs if x["r"] == r and x["kind"] == kind and x["cond"] == "B" and x["rc"] == 0]
        if a and b and a[0] and b[0] is not None:
            out.append(b[0] / a[0])
    return out


ROWS = [
    # (label, key, digits, conditions, ratio)
    ("Wall time of `cargo build`, s", "wall", 1, "AB", True),
    ("CPU, total (cargo + sccache), s", "cpu_total", 0, "AB", True),
    ("CPU of cargo and its child processes, s", "cpu_cargo", 0, "AB", False),
    ("CPU of the sccache server and its rustc, s", "cpu_sccache", 0, "AB", False),
    ("Cache hits", "hits", 0, "AB", False),
    ("Cache misses", "misses", 0, "AB", False),
    ("Requests that sccache does not cache", "not_cacheable", 0, "AB", False),
    ("Cache read and write errors and timeouts", "errors", 0, "AB", False),
    ("Files in `SCCACHE_DIR` after the run", "entries", 0, "AB", False),
    ("Size of `SCCACHE_DIR`, `du` (on B: through the mount), MiB", "plain_mib", 0, "AB", False),
    ("Disk space used, MiB (A: `du` of `SCCACHE_DIR`; B: `du` of the store after the unmount)", "space_mib", 0, "AB", True),
    ("CPU of the SliceFS daemon over its life, s", "daemon_cpu", 1, "B", False),
    ("Peak memory footprint of the SliceFS daemon, MiB", "daemon_peakfp_mib", 0, "B", False),
    ("CPU of the FUSE-T helpers during the build, s", "fuset_cpu", 1, "B", False),
    ("Unmount time after the run, s", "unmount_sec", 1, "B", False),
    ("Load average of the host (1 min) at the start", "load", 1, "AB", False),
]


def table(runs, kind):
    for r in runs:
        r["plain_mib"] = r["plain_kib"] / 1024 if r.get("plain_kib") is not None else None
        r["space_mib"] = r["space_kib"] / 1024 if r.get("space_kib") is not None else None
    n_a = len(pick(runs, kind, "A", "wall"))
    n_b = len(pick(runs, kind, "B", "wall"))
    out = [f"| Measure | A: direct disk ({n_a} runs) | B: SliceFS ({n_b} runs) | B / A, same round |",
           "|---|---|---|---|"]
    for label, key, digits, conds, ratio in ROWS:
        a = cell(pick(runs, kind, "A", key), digits) if "A" in conds else "-"
        b = cell(pick(runs, kind, "B", key), digits) if "B" in conds else "-"
        rt = cell(ratios(runs, kind, key), 2) if ratio else "-"
        out.append(f"| {label} | {a} | {b} | {rt} |")
    return "\n".join(out)


def per_run(runs):
    out = ["| Round | Kind | Cond. | Wall, s | CPU total, s | Hits | Misses | Space, MiB | Daemon CPU, s | Daemon peak, MiB | Load |",
           "|---|---|---|---|---|---|---|---|---|---|---|"]
    for r in runs:
        out.append("| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |".format(
            int(r["r"]), r["kind"], r["cond"], fmt(r["wall"], 1), fmt(r["cpu_total"], 0),
            fmt(r.get("hits"), 0), fmt(r.get("misses"), 0), fmt(r.get("space_mib"), 0),
            fmt(r.get("daemon_cpu"), 1), fmt(r.get("daemon_peakfp_mib"), 0), fmt(r["load"], 1)))
    return "\n".join(out)


def warm_up(w):
    if not w:
        return "- Warm-up build: none."
    return f"- Warm-up build: {w.get('sec', '?')} s, exit status {w.get('rc', '?')} (without sccache; not a result)."


def build(raw):
    runs, info, fails, loads = parse(raw)
    blocks = {}
    dates = [m.group(1) for l in info for m in [re.search(r"date=(\S+)", l)] if m]
    first = lambda p: next((l for l in info if l.startswith(p)), "")
    s, src, tools, host = kv(first("SLICEFS")), kv(first("SOURCE")), kv(first("TOOLS")), kv(first("HOST os"))
    host2 = first("HOST fuset")
    blocks["header"] = (
        f"SliceFS under test: version {s.get('version', '?')}, commit `{s.get('commit', '?')}`. "
        f"Compiled source: commit `{src.get('commit', '?')}` of this repository. "
        f"Start and end of the series (UTC, from the raw file): "
        f"{dates[0] if dates else '?'} to {dates[-1] if dates else '?'}.")
    fuset = re.search(r"fuset=(.*?) backend=", host2)
    blocks["setup"] = "\n".join([
        f"- Toolchain: `{tools.get('rustc', '?').replace('_', ' ')}`; sccache {tools.get('sccache', '?')}.",
        f"- Host: macOS {host.get('os', '?')}, {host.get('cpus', '?')} CPUs "
        f"({host.get('cpu', '?').replace('_', ' ')}), {int(num(host.get('mem_mib')) or 0) // 1024} GiB RAM.",
        f"- FUSE-T packages: {(fuset.group(1).strip() if fuset else '?')}; SliceFS backend: FSKit.",
        f"- The work dir file system: {kv(host2).get('workfs', '?').replace('_', ' ')}.",
        warm_up(kv(first("WARMUP"))),
    ])
    blocks["rebuild"] = table(runs, "rebuild")
    blocks["build"] = table(runs, "build")
    blocks["runs"] = per_run(runs)
    blocks["fails"] = "\n".join(f"- `{f}`" for f in fails) if fails else "- None. All runs ended with the exit status 0."
    lv = [float(l.split()[3]) for l in loads if len(l.split()) > 3]
    blocks["load"] = (f"- The load average of the host (1 min), one sample each 60 s over the series: median "
                      f"{fmt(statistics.median(lv), 1)}, range {fmt(min(lv), 1)}-{fmt(max(lv), 1)}, "
                      f"{len(lv)} samples." if lv else "No load samples.")
    return blocks


def main(argv):
    if argv and argv[0] in ("-h", "--help"):
        print(__doc__)
        return 0
    args = [a for a in argv]
    out = DEFAULT_OUT
    if "--out" in args:
        i = args.index("--out"); out = args[i + 1]; del args[i:i + 2]
    check = "--check" in args
    args = [a for a in args if a != "--check"]
    raw = args[0] if args else DEFAULT_RAW
    blocks = build(raw)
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
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
