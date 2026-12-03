#!/usr/bin/env python3
"""The no-bench-loss rule of Phase 37 (decision D11), as code.

The rule is committed before the first baseline run. A constant, the spread
formula or the limit formula must not change after the first baseline run
without a dated amendment in PREREG.md.

Words used here:
  run row   one line of a cell CSV; one run of one job in one place.
  cache     warmup (not used), warm or cold. A cold run and a warm run are
            never compared with each other.
  spread N  (max - min) / median over the final runs of one cache class.
  tail      the max of the runs; the min for a metric where lower is worse.
  limit     the base tolerance, or NOISE_FACTOR x N when N is larger than
            the base tolerance (D11 as written: "if the A/A noise floor is
            larger, the limit is 2 x the A/A spread").
  check     one-sided: only a worse value can fail.
  order     counts (syncs, bytes, peak RAM) are reported and judged before
            CPU time and wall time (D11).

usage: tolerance.py --self-test
       tolerance.py host-ok --host-load1 X --vm-load1 Y --foreign N
       tolerance.py spread [--markdown] (--dir D | CSV...)
       tolerance.py compare BASE.csv CAND.csv
       tolerance.py census --dir D --product-code H [--cells c1,c2]

exit codes: 0 ok or pass; 1 loss, loaded host or incomplete census;
            2 missing data, a bad metric name or bad arguments.
"""

import argparse
import calendar
import contextlib
import csv
import datetime
import io
import os
import re
import shutil
import statistics
import sys
import tempfile

MEDIAN_TOL = 0.02
TAIL_TOL = 0.05
NOISE_FACTOR = 2.0
WARM_RUNS = 10
COLD_RUNS = 5
HOST_LOAD1_MAX = 8.0
VM_LOAD1_MAX = 2.0
FOREIGN_MAX = 0
MAX_RERUNS = 2

CELLS = [
    "chunk-macos", "chunk-linux",
    "index1m-macos", "index1m-linux",
    "index10m-macos", "index10m-linux",
    "tests-macos", "tests-linux",
    "coverage-linux", "crash-linux", "boost-linux",
]

FIXED_COLUMNS = [
    "job", "place", "cache", "seq", "attempt", "started_utc", "rev",
    "product_code", "bin_sha256", "host_load1_before", "host_load1_after",
    "vm_load1_before", "vm_load1_after", "foreign_before", "foreign_after",
    "driver_status", "rc", "log",
]

METRIC_RE = re.compile(r"^[a-z][a-z0-9_]*_(count|bytes|mb|pct|per_s|s|ns|info)$")
GROUP_ORDER = ["count", "cpu", "wall"]
CACHE_ORDER = ["warm", "cold"]
TIME_FORMAT = "%Y-%m-%dT%H:%M:%SZ"


class Fatal(Exception):
    """Missing data, a bad metric name or a bad argument (exit code 2)."""


# ---------------------------------------------------------------- metrics

def metric_group(name):
    """count, cpu, wall or info. A bad name is Fatal."""
    if not METRIC_RE.match(name):
        raise Fatal("bad metric name: %s" % name)
    if name.endswith("_info"):
        return "info"
    if "cpu" in name:
        return "cpu"
    if name.endswith(("_count", "_bytes", "_mb", "_pct")):
        return "count"
    return "wall"


def worse_is_higher(name):
    """Lower is worse for _per_s and _pct; higher is worse for the rest."""
    metric_group(name)
    return not name.endswith(("_per_s", "_pct"))


def group_rank(group):
    return GROUP_ORDER.index(group) if group in GROUP_ORDER else len(GROUP_ORDER)


def num(text, what):
    """A load or count column; an empty text means not applicable (0)."""
    text = (text or "").strip()
    if text == "":
        return 0.0
    try:
        return float(text)
    except ValueError:
        raise Fatal("not a number in %s: %r" % (what, text))


# ------------------------------------------------------------------- rows

def read_rows(path):
    """All rows of one cell CSV. Each row is a dict of the fixed columns
    plus 'metrics' (name -> float, empty cells left out) and 'path'."""
    try:
        handle = open(path, newline="")
    except OSError as err:
        raise Fatal("cannot read %s: %s" % (path, err))
    with handle:
        reader = csv.reader(handle)
        try:
            header = next(reader)
        except StopIteration:
            raise Fatal("empty file: %s" % path)
        if header[:len(FIXED_COLUMNS)] != FIXED_COLUMNS:
            raise Fatal("bad header in %s: the first %d columns must be %s"
                        % (path, len(FIXED_COLUMNS), ",".join(FIXED_COLUMNS)))
        names = header[len(FIXED_COLUMNS):]
        for name in names:
            metric_group(name)
        rows = []
        for cells in reader:
            if not cells:
                continue
            if len(cells) != len(header):
                raise Fatal("bad column count in %s" % path)
            row = dict(zip(FIXED_COLUMNS, cells))
            row["metrics"] = {}
            for name, text in zip(names, cells[len(FIXED_COLUMNS):]):
                if text.strip() == "":
                    continue
                try:
                    row["metrics"][name] = float(text)
                except ValueError:
                    raise Fatal("metric %s is not a number in %s: %r"
                                % (name, path, text))
            row["path"] = path
            rows.append(row)
    return rows


def cell_of(row):
    return "%s-%s" % (row["job"], row["place"])


def seq_of(row):
    try:
        return int(row["seq"]), int(row["attempt"])
    except ValueError:
        raise Fatal("seq or attempt is not an integer in %s" % row["path"])


def final_rows(rows):
    """Per (cell, cache, seq) with seq >= 1 keep the row of the highest
    attempt, and drop it when its rc is not 0. The warm-up is never used.
    The result is sorted by cell, cache (warm first) and seq."""
    best = {}
    for row in rows:
        seq, attempt = seq_of(row)
        if row["cache"] not in CACHE_ORDER or seq < 1:
            continue
        key = (cell_of(row), row["cache"], seq)
        if key not in best or attempt > best[key][0]:
            best[key] = (attempt, row)
    kept = [row for _, row in best.values() if row["rc"].strip() == "0"]
    kept.sort(key=lambda r: (cell_of(r), CACHE_ORDER.index(r["cache"]),
                             seq_of(r)[0]))
    return kept


def host_ok(host_load1, vm_load1, foreign):
    return (host_load1 <= HOST_LOAD1_MAX and vm_load1 <= VM_LOAD1_MAX
            and foreign <= FOREIGN_MAX)


def is_loaded(row):
    """Loaded when the before values or the after values break the host
    rule. The raw columns are used, so a later change of a limit
    re-classifies old rows without a new run."""
    for side in ("before", "after"):
        if not host_ok(num(row["host_load1_" + side], "host_load1_" + side),
                       num(row["vm_load1_" + side], "vm_load1_" + side),
                       num(row["foreign_" + side], "foreign_" + side)):
            return True
    return False


# ------------------------------------------------------------- statistics

def denominator(values):
    med = abs(statistics.median(values))
    if med != 0:
        return med
    biggest = max(abs(v) for v in values)
    return biggest if biggest != 0 else 1.0


def spread(values):
    """values: one metric in seq order. Returns (median, den, n_range,
    n_half). The spread N of the rule is n_range."""
    med = statistics.median(values)
    den = denominator(values)
    n_range = (max(values) - min(values)) / den
    if len(values) >= 2:
        n_half = abs(statistics.median(values[0::2])
                     - statistics.median(values[1::2])) / den
    else:
        n_half = 0.0
    return med, den, n_range, n_half


def tail_of(values, name):
    return max(values) if worse_is_higher(name) else min(values)


def limit(base, n):
    return base if n <= base else NOISE_FACTOR * n


def fmt(x):
    """Four significant digits; the same text on every platform."""
    if x == 0:
        x = 0.0
    return "%.4g" % x


# ---------------------------------------------------------------- grouping

def by_cell_cache(rows):
    """{(cell, cache): [final rows in seq order]}"""
    out = {}
    for row in final_rows(rows):
        out.setdefault((cell_of(row), row["cache"]), []).append(row)
    return out


def metric_names(group_rows):
    names = set()
    for row in group_rows:
        names.update(row["metrics"])
    return names


def sorted_metrics(names):
    return sorted(names, key=lambda n: (group_rank(metric_group(n)), n))


def column(group_rows, name, where):
    values = []
    for row in group_rows:
        if name not in row["metrics"]:
            raise Fatal("missing: %s metric %s" % (where, name))
        values.append(row["metrics"][name])
    return values


def sorted_keys(groups):
    return sorted(groups, key=lambda k: (k[0], CACHE_ORDER.index(k[1])))


# ------------------------------------------------------------------ spread

def spread_records(rows):
    """One record per (cell, cache, judged metric), in report order."""
    groups = by_cell_cache(rows)
    records = []
    for key in sorted_keys(groups):
        group_rows = groups[key]
        loaded = sum(1 for r in group_rows if is_loaded(r))
        for name in sorted_metrics(metric_names(group_rows)):
            group = metric_group(name)
            if group == "info":
                continue
            where = "%s %s" % key
            values = column(group_rows, name, where)
            med, den, n_range, n_half = spread(values)
            records.append({
                "cell": key[0], "cache": key[1], "metric": name,
                "group": group, "n": len(values), "median": med,
                "n_range": n_range, "n_half": n_half,
                "tail": tail_of(values, name),
                "limit_median": limit(MEDIAN_TOL, n_range),
                "limit_tail": limit(TAIL_TOL, n_range),
                "loaded": loaded,
            })
    return records


def print_spread(rows, markdown):
    records = spread_records(rows)
    if markdown:
        print("| cell | cache | metric | group | n | median | N range | "
              "N halves | tail | limit median | limit tail | loaded |")
        print("|---|---|---|---|---|---|---|---|---|---|---|---|")
        for r in records:
            print("| %s | %s | %s | %s | %d | %s | %s | %s | %s | %s | %s | %d |"
                  % (r["cell"], r["cache"], r["metric"], r["group"], r["n"],
                     fmt(r["median"]), fmt(r["n_range"]), fmt(r["n_half"]),
                     fmt(r["tail"]), fmt(r["limit_median"]),
                     fmt(r["limit_tail"]), r["loaded"]))
        return
    for r in records:
        print("spread cell=%s cache=%s metric=%s group=%s n=%d median=%s "
              "n_range=%s n_half=%s tail=%s limit_median=%s limit_tail=%s "
              "loaded=%d"
              % (r["cell"], r["cache"], r["metric"], r["group"], r["n"],
                 fmt(r["median"]), fmt(r["n_range"]), fmt(r["n_half"]),
                 fmt(r["tail"]), fmt(r["limit_median"]),
                 fmt(r["limit_tail"]), r["loaded"]))


# ----------------------------------------------------------------- compare

def need_runs(groups, side):
    """Both cache classes must be complete for every cell."""
    cells = sorted(set(k[0] for k in groups))
    if not cells:
        raise Fatal("missing: %s has no final rows" % side)
    for cell in cells:
        for cache, need in (("warm", WARM_RUNS), ("cold", COLD_RUNS)):
            have = len(groups.get((cell, cache), []))
            if have < need:
                raise Fatal("missing: %s %s (%s has %d final rows, needs %d)"
                            % (cell, cache, side, have, need))
    return cells


def compare(base_rows, cand_rows):
    """Returns (lines, verdict). Raises Fatal for missing data."""
    base = by_cell_cache(base_rows)
    cand = by_cell_cache(cand_rows)
    cells = need_runs(base, "baseline")
    need_runs(cand, "candidate")
    lines = []
    lost = False
    for cell in cells:
        if not any(k[0] == cell for k in cand):
            raise Fatal("missing: %s (candidate)" % cell)
        for cache in CACHE_ORDER:
            brows = base[(cell, cache)]
            crows = cand.get((cell, cache))
            if not crows:
                raise Fatal("missing: %s %s (candidate)" % (cell, cache))
            for name in sorted_metrics(metric_names(brows)):
                group = metric_group(name)
                where = "%s %s" % (cell, cache)
                bvals = column(brows, name, where + " (baseline)")
                cvals = column(crows, name, where + " (candidate)")
                bmed, den, n_range, _ = spread(bvals)
                cmed = statistics.median(cvals)
                if group == "info":
                    lines.append("compare cell=%s cache=%s metric=%s "
                                 "group=info base=%s cand=%s d_median=- "
                                 "d_tail=- limit_median=- limit_tail=- "
                                 "result=info"
                                 % (cell, cache, name, fmt(bmed), fmt(cmed)))
                    continue
                sign = 1.0 if worse_is_higher(name) else -1.0
                d_median = sign * (cmed - bmed) / den
                d_tail = sign * (tail_of(cvals, name)
                                 - tail_of(bvals, name)) / den
                lim_med = limit(MEDIAN_TOL, n_range)
                lim_tail = limit(TAIL_TOL, n_range)
                loss = d_median > lim_med or d_tail > lim_tail
                lost = lost or loss
                lines.append("compare cell=%s cache=%s metric=%s group=%s "
                             "base=%s cand=%s d_median=%s d_tail=%s "
                             "limit_median=%s limit_tail=%s result=%s"
                             % (cell, cache, name, group, fmt(bmed), fmt(cmed),
                                fmt(d_median), fmt(d_tail), fmt(lim_med),
                                fmt(lim_tail), "loss" if loss else "pass"))
    return lines, ("loss" if lost else "pass")


# ------------------------------------------------------------------ census

def epoch_of(text):
    try:
        stamp = datetime.datetime.strptime(text, TIME_FORMAT)
    except ValueError:
        raise Fatal("bad started_utc: %r" % text)
    return calendar.timegm(stamp.timetuple())


def census(directory, product_code, cells=None):
    """Returns (lines, ok). first_start is the smallest started_utc of ALL
    rows of the cell CSVs (warm-ups and failed attempts too), so no run of
    any kind can start before the rule is committed without being seen."""
    lines = []
    ok = True
    first = None
    for cell in (cells or CELLS):
        path = os.path.join(directory, cell + ".csv")
        warm = cold = loaded = 0
        code_ok = 0
        if os.path.exists(path):
            rows = read_rows(path)
            final = final_rows(rows)
            warm = sum(1 for r in final if r["cache"] == "warm")
            cold = sum(1 for r in final if r["cache"] == "cold")
            loaded = sum(1 for r in final if is_loaded(r))
            code_ok = int(bool(final) and all(
                r["product_code"] == product_code for r in final))
            for row in rows:
                stamp = epoch_of(row["started_utc"])
                first = stamp if first is None else min(first, stamp)
        if warm != WARM_RUNS or cold != COLD_RUNS or code_ok != 1:
            ok = False
        lines.append("census cell=%s warm=%d cold=%d loaded=%d code_ok=%d"
                     % (cell, warm, cold, loaded, code_ok))
    lines.append("first_start=%s" % ("none" if first is None else first))
    lines.append("census ok" if ok else "census incomplete")
    return lines, ok


# --------------------------------------------------------------------- CLI

def csv_files_of(directory):
    files = []
    for cell in CELLS:
        path = os.path.join(directory, cell + ".csv")
        if os.path.exists(path):
            files.append(path)
    return files


def build_parser():
    parser = argparse.ArgumentParser(prog="tolerance.py", description=__doc__,
                                     formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("--self-test", action="store_true")
    sub = parser.add_subparsers(dest="cmd")
    host = sub.add_parser("host-ok")
    host.add_argument("--host-load1", type=float, required=True)
    host.add_argument("--vm-load1", type=float, required=True)
    host.add_argument("--foreign", type=int, required=True)
    spr = sub.add_parser("spread")
    spr.add_argument("--markdown", action="store_true")
    spr.add_argument("--dir")
    spr.add_argument("csv", nargs="*")
    cmp_ = sub.add_parser("compare")
    cmp_.add_argument("base")
    cmp_.add_argument("cand")
    cen = sub.add_parser("census")
    cen.add_argument("--dir", required=True)
    cen.add_argument("--product-code", required=True)
    cen.add_argument("--cells")
    return parser


def main(argv):
    try:
        args = build_parser().parse_args(argv)
    except SystemExit as err:
        return 2 if err.code else 0
    try:
        return dispatch(args)
    except Fatal as err:
        print("error: %s" % err, file=sys.stderr)
        return 2


def dispatch(args):
    if args.self_test:
        self_test()
        return 0
    if args.cmd == "host-ok":
        ok = host_ok(args.host_load1, args.vm_load1, args.foreign)
        print("host ok" if ok else "host loaded")
        return 0 if ok else 1
    if args.cmd == "spread":
        if bool(args.dir) == bool(args.csv):
            raise Fatal("give either --dir or CSV files")
        files = csv_files_of(args.dir) if args.dir else args.csv
        if not files:
            raise Fatal("missing: no cell CSV found")
        rows = []
        for path in files:
            rows.extend(read_rows(path))
        print_spread(rows, args.markdown)
        return 0
    if args.cmd == "compare":
        lines, verdict = compare(read_rows(args.base), read_rows(args.cand))
        for line in lines:
            print(line)
        print("verdict %s" % verdict)
        return 0 if verdict == "pass" else 1
    if args.cmd == "census":
        cells = args.cells.split(",") if args.cells else None
        for cell in cells or []:
            if cell not in CELLS:
                raise Fatal("unknown cell: %s" % cell)
        lines, ok = census(args.dir, args.product_code, cells)
        for line in lines:
            print(line)
        return 0 if ok else 1
    raise Fatal("no command given (see --help)")


# --------------------------------------------------------------- self-test

CODE = "c" * 40


def fixture_row(job, place, cache, seq, attempt, rc, metrics, started=0,
                host=0.5, vm=0.5, foreign=0, code=CODE):
    stamp = datetime.datetime(2026, 12, 1, 0, 0, 0) + datetime.timedelta(
        seconds=started)
    fixed = [job, place, cache, seq, attempt, stamp.strftime(TIME_FORMAT),
             "r" * 40, code, "b" * 64, host, host, vm, vm, foreign, foreign,
             "ok" if rc == 0 else "fail", rc, "log"]
    return fixed + list(metrics)


def write_csv(path, names, rows):
    with open(path, "w", newline="") as handle:
        writer = csv.writer(handle)
        writer.writerow(FIXED_COLUMNS + names)
        for row in rows:
            writer.writerow(row)


def write_cell(path, job, place, data, warm=WARM_RUNS, cold=COLD_RUNS,
               code=CODE, **kw):
    """data: {metric: (warm values, cold values)}; one warm-up row first."""
    names = sorted(data)
    rows = [fixture_row(job, place, "warmup", 0, 1, 0,
                        [data[n][0][0] for n in names], 0, code=code, **kw)]
    clock = 10
    for cache, count, pos in (("warm", warm, 0), ("cold", cold, 1)):
        for seq in range(1, count + 1):
            vals = [data[n][pos][seq - 1] for n in names]
            rows.append(fixture_row(job, place, cache, seq, 1, 0, vals,
                                    clock, code=code, **kw))
            clock += 10
    write_csv(path, names, rows)


def run_cli(*argv):
    out = io.StringIO()
    err = io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        rc = main(list(argv))
    return rc, out.getvalue(), err.getvalue()


def expect(cond, what):
    if not cond:
        raise AssertionError("self-test failed: %s" % what)


def self_test():
    tmp = tempfile.mkdtemp(prefix="tolerance-self-test.")
    try:
        _self_test(tmp)
    finally:
        shutil.rmtree(tmp)
    print("self-test ok")


def pair_run(tmp, name, base_vals, cand_vals, metric="elapsed_s",
             cold_base=None, cold_cand=None):
    cold_base = cold_base or [100.0] * COLD_RUNS
    cold_cand = cold_cand or [100.0] * COLD_RUNS
    base = os.path.join(tmp, name + "-base.csv")
    cand = os.path.join(tmp, name + "-cand.csv")
    write_cell(base, "chunk", "macos", {metric: (base_vals, cold_base)})
    write_cell(cand, "chunk", "macos", {metric: (cand_vals, cold_cand)})
    return run_cli("compare", base, cand)


def _self_test(tmp):
    flat = [100.0] * WARM_RUNS
    noisy = [95.0, 105.0] * 5          # median 100, range 10 percent

    # 1-2: N = 0, a worse median
    rc, _, _ = pair_run(tmp, "t1", flat, [101.0] * WARM_RUNS)
    expect(rc == 0, "1 percent worse with N=0 passes")
    rc, out, _ = pair_run(tmp, "t2", flat, [103.0] * WARM_RUNS)
    expect(rc == 1 and "verdict loss" in out, "3 percent worse with N=0 loses")

    # 3-4: N = 0.10 widens the limit to 0.20
    rc, _, _ = pair_run(tmp, "t3", noisy, [115.0] * WARM_RUNS)
    expect(rc == 0, "N=0.10, 15 percent worse passes")
    rc, _, _ = pair_run(tmp, "t4", noisy, [125.0] * WARM_RUNS)
    expect(rc == 1, "N=0.10, 25 percent worse loses")

    # 5: literal D11: N below the base tolerance keeps the base
    expect(limit(MEDIAN_TOL, 0.015) == MEDIAN_TOL, "5 limit keeps the base")
    expect(limit(MEDIAN_TOL, 0.10) == NOISE_FACTOR * 0.10, "5 limit widens")
    fifteen = [99.25, 100.75] * 5      # median 100, range 1.5 percent
    path = os.path.join(tmp, "t5.csv")
    write_cell(path, "chunk", "macos",
               {"elapsed_s": (fifteen, [100.0] * COLD_RUNS)})
    rc, out, _ = run_cli("spread", path)
    expect(rc == 0 and "limit_median=0.02 " in out, "5 spread line limit")

    # 6: tail 6 percent worse, medians equal
    tail = [100.0] * 9 + [106.0]
    rc, _, _ = pair_run(tmp, "t6", flat, tail)
    expect(rc == 1, "6 tail 6 percent worse loses")

    # 7: lower is worse for _per_s
    rc, _, _ = pair_run(tmp, "t7a", flat, [97.0] * WARM_RUNS,
                        metric="rate_per_s")
    expect(rc == 1, "7 throughput 3 percent lower loses")
    rc, _, _ = pair_run(tmp, "t7b", flat, [103.0] * WARM_RUNS,
                        metric="rate_per_s")
    expect(rc == 0, "7 throughput 3 percent higher passes")

    # 8: counts
    zero = [0.0] * WARM_RUNS
    rc, _, _ = pair_run(tmp, "t8a", zero, zero, metric="syncs_count",
                        cold_base=[0.0] * COLD_RUNS, cold_cand=[0.0] * COLD_RUNS)
    expect(rc == 0, "8 zero against zero passes")
    rc, _, _ = pair_run(tmp, "t8b", zero, [1.0] * WARM_RUNS,
                        metric="syncs_count",
                        cold_base=[0.0] * COLD_RUNS, cold_cand=[0.0] * COLD_RUNS)
    expect(rc == 1, "8 one against zero loses")

    # 9: host state
    rc, _, _ = run_cli("host-ok", "--host-load1", "9.0", "--vm-load1", "0.5",
                       "--foreign", "0")
    expect(rc == 1, "9 host load 9.0 is loaded")
    rc, _, _ = run_cli("host-ok", "--host-load1", "7.9", "--vm-load1", "1.9",
                       "--foreign", "0")
    expect(rc == 0, "9 host load 7.9 is ok")
    rc, _, _ = run_cli("host-ok", "--host-load1", "1.0", "--vm-load1", "0.5",
                       "--foreign", "1")
    expect(rc == 1, "9 a foreign container is loaded")

    # 10: the last attempt of a seq is used; a failed seq is dropped
    names = ["elapsed_s"]
    rows = [fixture_row("chunk", "macos", "warm", 1, 1, 1, [999.0], 10),
            fixture_row("chunk", "macos", "warm", 1, 2, 0, [100.0], 20),
            fixture_row("chunk", "macos", "warm", 2, 1, 0, [101.0], 30),
            fixture_row("chunk", "macos", "warm", 3, 1, 1, [102.0], 40),
            fixture_row("chunk", "macos", "warmup", 0, 1, 0, [555.0], 0)]
    path = os.path.join(tmp, "t10.csv")
    write_csv(path, names, rows)
    kept = final_rows(read_rows(path))
    got = [(int(r["seq"]), r["metrics"]["elapsed_s"]) for r in kept]
    expect(got == [(1, 100.0), (2, 101.0)], "10 final rows: %r" % got)

    # 11: 9 warm final rows
    base = os.path.join(tmp, "t11-base.csv")
    cand = os.path.join(tmp, "t11-cand.csv")
    write_cell(base, "chunk", "macos",
               {"elapsed_s": (flat, [100.0] * COLD_RUNS)})
    write_cell(cand, "chunk", "macos",
               {"elapsed_s": ([100.0] * 9 + [100.0], [100.0] * COLD_RUNS)},
               warm=9)
    rc, _, err = run_cli("compare", base, cand)
    expect(rc == 2 and "missing:" in err, "11 nine warm rows exit 2")

    # 12: a bad metric name
    path = os.path.join(tmp, "t12.csv")
    write_csv(path, ["speed"],
              [fixture_row("chunk", "macos", "warm", 1, 1, 0, [1.0], 10)])
    rc, _, _ = run_cli("spread", path)
    expect(rc == 2, "12 metric name speed exits 2")
    rc, _, _ = run_cli("compare", path, path)
    expect(rc == 2, "12 metric name speed exits 2 in compare")

    # 13: census
    cdir = os.path.join(tmp, "census")
    os.mkdir(cdir)
    write_cell(os.path.join(cdir, "chunk-macos.csv"), "chunk", "macos",
               {"elapsed_s": (flat, [100.0] * COLD_RUNS)})
    write_cell(os.path.join(cdir, "chunk-linux.csv"), "chunk", "linux",
               {"elapsed_s": (flat, [100.0] * 4)}, cold=4)
    rc, out, _ = run_cli("census", "--dir", cdir, "--product-code", CODE,
                         "--cells", "chunk-macos")
    expect(rc == 0 and out.rstrip().endswith("census ok")
           and "warm=10 cold=5 loaded=0 code_ok=1" in out, "13 one cell ok")
    expect("first_start=1796083200" in out, "13 first_start is the epoch")
    rc, out, _ = run_cli("census", "--dir", cdir, "--product-code", CODE,
                         "--cells", "chunk-macos,chunk-linux")
    expect(rc == 1 and out.rstrip().endswith("census incomplete")
           and "cell=chunk-linux warm=10 cold=4" in out,
           "13 four cold rows is incomplete")
    rc, out, _ = run_cli("census", "--dir", cdir, "--product-code", "d" * 40,
                         "--cells", "chunk-macos")
    expect(rc == 1 and "code_ok=0" in out, "13 other product code")
    rc, out, _ = run_cli("census", "--dir", cdir, "--product-code", CODE)
    expect(rc == 1 and "cell=boost-linux warm=0 cold=0" in out,
           "13 missing CSV counts as zero")

    # Extra: loaded rows, the group order and the markdown output
    cdir2 = os.path.join(tmp, "loaded")
    os.mkdir(cdir2)
    path = os.path.join(cdir2, "chunk-macos.csv")
    data = {"wall_s": (flat, [100.0] * COLD_RUNS),
            "cpu_s": (flat, [100.0] * COLD_RUNS),
            "syncs_count": (flat, [100.0] * COLD_RUNS),
            "note_info": (flat, [100.0] * COLD_RUNS)}
    write_cell(path, "chunk", "macos", data, host=9.0)
    rc, out, _ = run_cli("census", "--dir", cdir2, "--product-code", CODE,
                         "--cells", "chunk-macos")
    expect("loaded=15" in out, "loaded rows are counted from raw columns")
    rc, out, _ = run_cli("spread", path)
    order = [ln.split()[3] for ln in out.splitlines()
             if "cache=warm" in ln]
    expect(order == ["metric=syncs_count", "metric=cpu_s", "metric=wall_s"],
           "counts before cpu before wall, info left out: %r" % order)
    rc, md1, _ = run_cli("spread", "--markdown", "--dir", cdir2)
    rc2, md2, _ = run_cli("spread", "--markdown", "--dir", cdir2)
    expect(rc == 0 and md1 == md2 and md1.startswith("| cell | cache |"),
           "markdown output is stable")
    base = os.path.join(tmp, "info-base.csv")
    rc, out, _ = run_cli("compare", path, path)
    expect(rc == 0 and "result=info" in out and "verdict pass" in out,
           "info metrics are reported, not judged")
    expect(out.index("metric=syncs_count") < out.index("metric=wall_s"),
           "compare judges counts first")
    # A missing judged metric in the candidate exits 2.
    cand = os.path.join(tmp, "nomet.csv")
    write_cell(cand, "chunk", "macos", {"wall_s": (flat, [100.0] * COLD_RUNS)})
    rc, _, err = run_cli("compare", path, cand)
    expect(rc == 2 and "missing:" in err, "missing candidate metric exits 2")


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
