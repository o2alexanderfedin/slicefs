#!/usr/bin/env python3
"""Read the output of one baseline job and make metric lines (Phase 37, BASE-01).

run-all.sh calls this script. Python 3.9, standard library only.

usage: parsejob.py wrapper FILE
       parsejob.py chunk FILE
       parsejob.py last CSV CACHE SEQ
       parsejob.py row --csv CSV --extra EXTRA --cache C --seq N --attempt N
                       --fixed V1,V2,... --metrics FILE

Each parser prints `name=value` lines. A name follows the metric grammar of
tolerance.py (a unit suffix: count bytes mb pct per_s s ns info). A key that
does not follow it gets the suffix _info. A value that is not a number is not
a metric and is left out.

`last` prints `<attempt> <status>` of the last row of one (cache, seq), or
nothing. `row` adds one run row to a cell CSV. The header of a new CSV is the
18 fixed columns and the sorted metric names of the first run. A later run
with a name that is not in the header does not change the CSV: the name goes
to the EXTRA file as `<cache> <seq> <attempt> name=value`.
"""

import csv
import os
import re
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tolerance  # noqa: E402  (the grammar and the fixed columns come from there)

NUMBER = re.compile(r"^-?[0-9]+(\.[0-9]+)?([eE][-+]?[0-9]+)?$")


def norm(name):
    """A metric name that follows the grammar of tolerance.py."""
    text = re.sub(r"[^a-z0-9_]", "_", name.lower())
    if not re.match(r"^[a-z]", text):
        text = "m_" + text
    if not tolerance.METRIC_RE.match(text):
        text = text + "_info"
    return text


def is_number(text):
    return bool(NUMBER.match(text.strip()))


def read_text(path):
    with open(path, errors="replace") as handle:
        return handle.read()


def emit(pairs):
    for name, value in pairs:
        if is_number(str(value)):
            print("%s=%s" % (norm(name), str(value).strip()))


# ---------------------------------------------------------------- wrapper

def parse_wrapper(path):
    """The last MAXRSS line of maxrss.py. The rc stays out of the metrics."""
    last = None
    for line in read_text(path).splitlines():
        if line.startswith("MAXRSS "):
            last = line
    if last is None:
        return
    pairs = []
    for field in last.split()[1:]:
        key, _, value = field.partition("=")
        if key != "rc":
            pairs.append((key, value))
    emit(pairs)


# ------------------------------------------------------------------ chunk

def parse_chunk(path):
    """One row per input of the series: | engine | input | files | logical MB
    | new units | new stored MB | new / logical | CPU s | MB/s (CPU) | sizes |
    The label before the first dash (tar, tree) makes the metric prefix."""
    pairs = []
    for line in read_text(path).splitlines():
        if not line.startswith("| fastcdc"):
            m = re.match(r"^chunk references .*: ([0-9]+)\s*$", line)
            if m:
                pairs.append(("chunk_refs_count", m.group(1)))
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) < 9:
            continue
        label = re.sub(r"[^a-z0-9]", "_", cells[1].split("-")[0].lower())
        pairs.extend([
            (label + "_files_info", cells[2]),
            (label + "_logical_mb_info", cells[3]),
            (label + "_new_units_count", cells[4]),
            (label + "_new_stored_mb", cells[5]),
            (label + "_cpu_s", cells[7]),
            (label + "_cpu_mb_per_s", cells[8]),
        ])
    emit(pairs)


# -------------------------------------------------------------- run rows

def read_rows_raw(path):
    try:
        with open(path, newline="") as handle:
            return list(csv.reader(handle))
    except OSError:
        return []


def cmd_last(csv_path, cache, seq):
    best = None
    for cells in read_rows_raw(csv_path)[1:]:
        if len(cells) < len(tolerance.FIXED_COLUMNS):
            continue
        row = dict(zip(tolerance.FIXED_COLUMNS, cells))
        if row["cache"] == cache and row["seq"] == str(seq):
            attempt = int(row["attempt"])
            if best is None or attempt > best[0]:
                best = (attempt, row["driver_status"])
    if best:
        print("%d %s" % best)


def cmd_row(args):
    opts = {}
    key = None
    for item in args:
        if item.startswith("--"):
            key = item[2:]
            opts[key] = ""
        elif key:
            opts[key] = item
    fixed = opts["fixed"].split(",")
    if len(fixed) != len(tolerance.FIXED_COLUMNS):
        raise SystemExit("parsejob.py row: need %d fixed values, got %d"
                         % (len(tolerance.FIXED_COLUMNS), len(fixed)))
    metrics = {}
    for line in read_text(opts["metrics"]).splitlines():
        name, _, value = line.partition("=")
        if name and is_number(value):
            metrics[norm(name)] = value.strip()
    rows = read_rows_raw(opts["csv"])
    if rows:
        header = rows[0]
        if header[:len(fixed)] != tolerance.FIXED_COLUMNS:
            raise SystemExit("parsejob.py row: bad header in the CSV")
        names = header[len(fixed):]
    else:
        names = sorted(metrics)
        header = tolerance.FIXED_COLUMNS + names
    with open(opts["csv"], "a" if rows else "w", newline="") as handle:
        writer = csv.writer(handle, lineterminator="\n")
        if not rows:
            writer.writerow(header)
        writer.writerow(fixed + [metrics.get(n, "") for n in names])
    extra = sorted(n for n in metrics if n not in names)
    if extra:
        with open(opts["extra"], "a") as handle:
            for name in extra:
                handle.write("%s %s %s %s=%s\n" % (opts["cache"], opts["seq"],
                                                   opts["attempt"], name,
                                                   metrics[name]))


def main(argv):
    if len(argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    cmd, rest = argv[0], argv[1:]
    if cmd == "wrapper":
        parse_wrapper(rest[0])
    elif cmd == "chunk":
        parse_chunk(rest[0])
    elif cmd == "last":
        cmd_last(rest[0], rest[1], rest[2])
    elif cmd == "row":
        cmd_row(rest)
    else:
        print("parsejob.py: unknown command %s" % cmd, file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
