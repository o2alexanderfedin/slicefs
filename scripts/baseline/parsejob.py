#!/usr/bin/env python3
"""Read the output of one baseline job and make metric lines (Phase 37, BASE-01).

The baseline driver run-all.sh called this script. That driver is deleted
(v2.5 audit); git keeps it at commit d2eef508. Python 3.9, standard library
only.

usage: parsejob.py wrapper FILE [KEY...]
       parsejob.py chunk FILE
       parsejob.py index FILE
       parsejob.py syncs FILE [FILE...]
       parsejob.py tests FILE
       parsejob.py coverage FILE
       parsejob.py crash FILE
       parsejob.py last CSV CACHE SEQ
       parsejob.py row --csv CSV --extra EXTRA --cache C --seq N --attempt N
                       --fixed V1,V2,... --metrics FILE

Each parser prints `name=value` lines. A name follows the metric grammar of
tolerance.py (a unit suffix: count bytes mb pct per_s s ns info). A key that
does not follow it gets the suffix _info. A value that is not a number is not
a metric and is left out.

`index` reads the key=value blocks of index-bench. `syncs` reads the output
of syncshim.c (lines `SYNC <op> <role> <count>` or raw lines `<op> <role>`).
It always prints the same names, with 0 for a call that did not happen.

`last` prints `<attempt> <status>` of the last row of one (cache, seq), or
nothing. `row` adds one run row to a cell CSV. The header of a new CSV is the
18 fixed columns and the sorted metric names of the first run. A later run
with a name that is not in the header makes the header longer: the CSV is
written again with empty cells in the older rows. A key whose value is not a
number goes to the EXTRA file as `<cache> <seq> <attempt> name=value`.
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

def parse_wrapper(path, only=()):
    """The last MAXRSS line of maxrss.py. The rc stays out of the metrics.
    With ONLY, just these keys are kept."""
    last = None
    for line in read_text(path).splitlines():
        if line.startswith("MAXRSS "):
            last = line
    if last is None:
        return
    pairs = []
    for field in last.split()[1:]:
        key, _, value = field.partition("=")
        if key != "rc" and (not only or key in only):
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



# ------------------------------------------------------------------ index

STEP_SKIP = {"step", "backend", "cache", "scope", "mode", "only"}
# Keys that count things: they are judged as counts, not as information.
INDEX_COUNT_KEYS = {"packs", "index_runs", "index_runs_before", "index_runs_after",
                    "major_faults", "hit_major_faults", "miss_major_faults",
                    "put_major_faults", "packs_punched", "packs_compacted",
                    "packs_deleted"}


def index_name(prefix, key):
    if key in INDEX_COUNT_KEYS:
        key = key + "_count"
    return norm(prefix + "_" + key)


def parse_index(path):
    """The key=value blocks of index-bench `run`. A block starts at `step=`
    and ends at the next `#` line or `step=` line. The prefix is the step,
    then the scope and the mode when the block has them. The cache label is
    not part of the name: the cache class is a column of the CSV. A block
    that follows a comment with `not in the summary` (the warm-up open and
    the last check open) is left out, like in the tables of the tool. A name
    that comes from several blocks (the R opens) gets the median."""
    blocks = []
    current = None
    skip_next = False
    for line in read_text(path).splitlines():
        if line.startswith("#"):
            current = None
            skip_next = "not in the summary" in line
            continue
        key, sep, value = line.partition("=")
        if not sep or " " in key:
            current = None
            continue
        if key == "step":
            current = {"step": value.strip(), "skip": skip_next, "kv": []}
            skip_next = False
            blocks.append(current)
        elif current is not None:
            current["kv"].append((key, value.strip()))
    values = {}
    for block in blocks:
        if block["skip"]:
            continue
        labels = dict(block["kv"])
        prefix = block["step"]
        for extra in ("scope", "mode"):
            if extra in labels:
                prefix += "_" + labels[extra]
        for key, value in block["kv"]:
            if key in STEP_SKIP or not is_number(value):
                continue
            values.setdefault(index_name(prefix, key), []).append(float(value))
    for name in sorted(values):
        print("%s=%s" % (name, format_number(median(values[name]))))


def median(items):
    ordered = sorted(items)
    mid = len(ordered) // 2
    if len(ordered) % 2:
        return ordered[mid]
    return (ordered[mid - 1] + ordered[mid]) / 2.0


def format_number(x):
    if x == int(x) and abs(x) < 1e15:
        return str(int(x))
    return "%.10g" % x


# ------------------------------------------------------------------ syncs

SYNC_OPS = {"fsync", "fdatasync", "sync_file_range", "syncfs", "sync"}
RENAME_OPS = {"rename", "renameat", "renameat2"}
FALLOCATE_OPS = {"fallocate", "fallocate64"}
TRUNCATE_OPS = {"ftruncate", "ftruncate64"}
ROLES = ["pack", "index", "wal", "segment", "head", "format", "ctl", "roots",
         "lock", "other"]


def parse_syncs(paths):
    syncs = dict((role, 0) for role in ROLES)
    renames = fallocates = truncates = 0
    for path in paths:
        try:
            text = read_text(path)
        except OSError:
            continue
        for line in text.splitlines():
            fields = line.split()
            if fields and fields[0] == "SYNC":
                fields = fields[1:]
                count = int(fields[2]) if len(fields) > 2 and fields[2].isdigit() else 1
            else:
                count = 1
            if len(fields) < 2:
                continue
            op, role = fields[0], fields[1]
            if role not in syncs:
                role = "other"
            if op in SYNC_OPS:
                syncs[role] += count
            elif op in RENAME_OPS:
                renames += count
            elif op in FALLOCATE_OPS:
                fallocates += count
            elif op in TRUNCATE_OPS:
                truncates += count
    print("syncs_count=%d" % sum(syncs.values()))
    for role in ROLES:
        print("syncs_%s_count=%d" % (role, syncs[role]))
    print("renames_count=%d" % renames)
    print("fallocates_count=%d" % fallocates)
    print("truncates_count=%d" % truncates)


# ------------------------------------------------------------------ tests

RESULT_RE = re.compile(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored;"
                       r".*?finished in ([0-9.]+)s")


def parse_tests(path):
    passed = failed = ignored = binaries = 0
    finished = 0.0
    for line in read_text(path).splitlines():
        m = RESULT_RE.search(line)
        if m:
            binaries += 1
            passed += int(m.group(1))
            failed += int(m.group(2))
            ignored += int(m.group(3))
            finished += float(m.group(4))
    print("finished_sum_s=%.2f" % finished)
    print("tests_passed_info=%d" % passed)
    print("tests_failed_count=%d" % failed)
    print("tests_ignored_info=%d" % ignored)
    print("test_binaries_info=%d" % binaries)


# --------------------------------------------------------------- coverage

def parse_coverage(path):
    """`COVERAGE tests workspace=<x> <crate>=<y> ...` and the floor line."""
    pairs = []
    floor_ok = 0
    for line in read_text(path).splitlines():
        fields = line.split()
        if len(fields) >= 2 and fields[0] == "COVERAGE" and fields[1] == "tests":
            for field in fields[2:]:
                name, _, value = field.partition("=")
                pairs.append(("coverage_%s_pct" % name, value.rstrip("%")))
        elif len(fields) >= 3 and fields[0] == "COVERAGE" and fields[1].startswith("floor="):
            floor_ok = 1 if fields[2] == "result=ok" else 0
    pairs.append(("coverage_floor_ok_info", str(floor_ok)))
    emit(pairs)


# ------------------------------------------------------------------ crash

def parse_crash(path):
    text = read_text(path)
    pairs = []
    m = None
    for m in re.finditer(r"RESULT crash-kill: PASS rounds=(\d+) time=(\d+)s", text):
        pass
    if m:
        pairs.append(("crash_rounds_info", m.group(1)))
        pairs.append(("crash_time_s", m.group(2)))
    live = None
    for live in re.finditer(r"live rounds=(\d+) of (\d+)", text):
        pass
    pairs.append(("crash_live_rounds_info", live.group(1) if live else "0"))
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
    skipped = []
    for line in read_text(opts["metrics"]).splitlines():
        name, _, value = line.partition("=")
        if not name:
            continue
        if is_number(value):
            metrics[norm(name)] = value.strip()
        else:
            skipped.append((norm(name), value.strip()))
    rows = read_rows_raw(opts["csv"])
    nfixed = len(fixed)
    if rows:
        header = rows[0]
        if header[:nfixed] != tolerance.FIXED_COLUMNS:
            raise SystemExit("parsejob.py row: bad header in the CSV")
        names = header[nfixed:]
    else:
        names = []
    added = sorted(n for n in metrics if n not in names)
    if rows and added:
        # Make the header longer: write the whole CSV again, with empty
        # cells in the older rows, and replace the file in one step.
        names = names + added
        grown = [tolerance.FIXED_COLUMNS + names]
        for cells in rows[1:]:
            grown.append(cells + [""] * (len(names) - (len(cells) - nfixed)))
        temp = opts["csv"] + ".tmp"
        with open(temp, "w", newline="") as handle:
            csv.writer(handle, lineterminator="\n").writerows(grown)
        os.replace(temp, opts["csv"])
        rows = grown
    elif not rows:
        names = added
        rows = [tolerance.FIXED_COLUMNS + names]
        with open(opts["csv"], "w", newline="") as handle:
            csv.writer(handle, lineterminator="\n").writerow(rows[0])
    with open(opts["csv"], "a", newline="") as handle:
        csv.writer(handle, lineterminator="\n").writerow(
            fixed + [metrics.get(n, "") for n in names])
    if skipped:
        with open(opts["extra"], "a") as handle:
            for name, value in skipped:
                handle.write("%s %s %s %s=%s\n" % (opts["cache"], opts["seq"],
                                                   opts["attempt"], name, value))


def main(argv):
    if len(argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    cmd, rest = argv[0], argv[1:]
    if cmd == "wrapper":
        parse_wrapper(rest[0], tuple(rest[1:]))
    elif cmd == "chunk":
        parse_chunk(rest[0])
    elif cmd == "index":
        parse_index(rest[0])
    elif cmd == "syncs":
        parse_syncs(rest)
    elif cmd == "tests":
        parse_tests(rest[0])
    elif cmd == "coverage":
        parse_coverage(rest[0])
    elif cmd == "crash":
        parse_crash(rest[0])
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
