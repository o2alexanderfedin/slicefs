#!/usr/bin/env python3
"""Write the Markdown tables of the chunk-index layout runs (Phase 62).

    python3 -I table.py OUT > OUT/tables.md

Reads every OUT/*.json whose "mode" is "layouts". Python 3.9, standard
library only.

IDX-01 has one row for each system (machine.os), number of ids, memory
condition and layout. A macOS host run and a Linux run never share a row.
The condition is "free" when the cgroup memory limit is missing, null or
"max", and the limit in MiB otherwise.

IDX-02 has one row for each system (machine.os), number of ids and shard
count S (option 1 of #110). It shows the runs per shard, the runs a lookup
checks, the bytes that all flushes and merges wrote, the largest file, the
lookup ns of the current layout through the shards, and the full merge of
shard 0 (the merge size of one shard).

IDX-03 has the runs and shards as objects of a store (the `store` list of the
JSON): one row for each system, number of ids, shard count S, backend, batch
size and kind (hit or miss). GETs and bytes are exact counts. Model ms is the
local ms plus the requests times an added latency of one request (serial).

Outcomes: one row for each OUT/*.outcome (a Linux case in Docker) and for each
emulator run (OUT/emu-*.json, run on the host). Method facts: the commit, the
load, MemAvailable and the cgroup peak of each JSON, and the machine and knob
lines of OUT/HOST.txt.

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
    if isinstance(x, str):
        return x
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


def side_share(r, build):
    """The resident bytes of the filter and fence pages as a share of build.side_bytes; None when not measured."""
    if not isinstance(r, dict) or not isinstance(build, dict):
        return None
    side, total = r.get("side"), build.get("side_bytes")
    if side is None or not total:
        return None
    return side / total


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
                "miss_reads": [], "hit_runs": [], "miss_runs": [], "build_runs": [], "load": [], "side_share": [],
                "hit_rbytes": [], "miss_rbytes": [], "hit_mf": [], "miss_mf": [], "runs": 0})
            p = l["passes"]
            r["heap"].append(l.get("heap_per_id"))
            r["mapped"].append(l.get("mapped_per_id"))
            r["resident"].append(resident_total(l.get("resident")))
            r["side_share"].append(side_share(l.get("resident"), v.get("build")))
            r["hit_rbytes"] += per_kind(p, "hit", "read_bytes")
            r["miss_rbytes"] += per_kind(p, "miss", "read_bytes")
            r["hit_mf"] += per_kind(p, "hit", "major_faults")
            r["miss_mf"] += per_kind(p, "miss", "major_faults")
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


HEAD = ["system", "ids", "condition", "layout", "heap B/id", "mapped B/id", "resident B", "resident side / side bytes", "hit ns", "miss ns",
        "reads/hit", "reads/miss", "storage read B/hit", "storage read B/miss", "major faults/hit", "major faults/miss",
        "runs checked/hit", "runs checked/miss", "build runs", "load", "runs"]


def spread_text(d):
    """min-max (mean) of a {min, max, mean} dict."""
    if not isinstance(d, dict):
        return "-"
    lo, hi, mean = d.get("min"), d.get("max"), d.get("mean")
    return "%s-%s (%s)" % (num_text(lo), num_text(hi), num_text(mean))


def shard_rows(runs):
    """One row for each (os, ids, memory condition, S): the lists of all runs of the row."""
    rows = {}
    for v in runs:
        for e in v.get("shards") or []:
            r = rows.setdefault((v["machine"]["os"], v["args"]["ids"], condition(v), e["shards"]), {
                "runs": [], "flushes": [], "hit_runs": [], "miss_runs": [], "written": [], "largest": [], "files": [],
                "hit_ns": [], "miss_ns": [], "build_ms": [], "merge": {}, "n": 0})
            r["runs"].append(spread_text(e.get("runs")))
            r["flushes"].append(spread_text(e.get("flushes")))
            lk = e.get("lookup") or {}
            r["hit_runs"].append((lk.get("hit") or {}).get("runs_checked"))
            r["miss_runs"].append((lk.get("miss") or {}).get("runs_checked"))
            r["hit_ns"] += (lk.get("hit") or {}).get("ns") or []
            r["miss_ns"] += (lk.get("miss") or {}).get("ns") or []
            r["written"].append(e.get("bytes_written"))
            r["largest"].append(e.get("largest_file"))
            r["files"].append(e.get("files"))
            r["build_ms"].append(e.get("build_ms"))
            fm = e.get("full_merge") or {}
            for key in ("runs_in", "entries", "bytes_read", "bytes_written", "ms"):
                r["merge"].setdefault(key, []).append(fm.get(key))
            for when in ("before", "after"):
                for kind in ("hit", "miss"):
                    r["merge"].setdefault(when + "_" + kind, []).append(((fm.get(when) or {}).get(kind)))
            r["n"] += 1
    return rows


SHARD_HEAD = ["system", "ids", "condition", "S", "runs per shard min-max (mean)", "flushes per shard", "runs checked/hit", "runs checked/miss",
              "bytes written (build)", "largest merge output B", "files", "hit ns", "miss ns", "build ms",
              "full merge of shard 0: runs in", "entries", "bytes read", "bytes written", "ms",
              "runs/hit before", "runs/hit after", "runs/miss before", "runs/miss after", "runs"]


def print_shards(runs):
    print()
    print("### IDX-02")
    print()
    print("Option 1 of #110: the index in S shards by id range, one map in RAM of in_ram / S entries for each shard,")
    print("one shared page cache. Run counts and bytes are exact; ns values depend on the load of the machine.")
    print("Runs checked are counted by the mapped reader. The full merge is the merge of all runs of shard 0.")
    print()
    print("| " + " | ".join(SHARD_HEAD) + " |")
    print("|" + "|".join(["---"] * len(SHARD_HEAD)) + "|")
    rows = shard_rows(runs)
    for k in sorted(rows, key=lambda k: (k[0], k[1], cond_key(k[2]), k[3])):
        r = rows[k]
        m = r["merge"]
        cells = [k[0], str(k[1]), k[2], str(k[3]), exact(r["runs"]), exact(r["flushes"]), exact(r["hit_runs"]), exact(r["miss_runs"]),
                 exact(r["written"]), exact(r["largest"]), exact(r["files"]), stat(r["hit_ns"]), stat(r["miss_ns"]),
                 stat(r["build_ms"]), exact(m.get("runs_in", [])), exact(m.get("entries", [])), exact(m.get("bytes_read", [])),
                 exact(m.get("bytes_written", [])), stat(m.get("ms", [])), exact(m.get("before_hit", [])),
                 exact(m.get("after_hit", [])), exact(m.get("before_miss", [])), exact(m.get("after_miss", [])), str(r["n"])]
        print("| " + " | ".join(cells) + " |")


def latency_keys(runs):
    """The latencies (as the text of the flag) of all runs, ascending."""
    keys = set()
    for v in runs:
        for e in v.get("store") or []:
            for b in e.get("batches") or []:
                keys.update((b.get("model_ms") or {}).keys())
            keys.update(((e.get("merge") or {}).get("model_ms") or {}).keys())
    return sorted(keys, key=float)


def store_rows(runs):
    """The batch rows, the publish rows and the merge rows, each with the lists of all runs of the row."""
    batches, publish, merges = {}, {}, {}
    for v in runs:
        for e in v.get("store") or []:
            base = (v["machine"]["os"], v["args"]["ids"], e["shards"], e["backend"])
            pub = publish.setdefault(base, {"objects": [], "bytes": [], "requests": [], "n": 0})
            for key in ("objects", "bytes", "requests"):
                pub[key].append((e.get("publish") or {}).get(key))
            pub["n"] += 1
            m = e.get("merge")
            if m:
                r = merges.setdefault(base, {"gets": [], "get_bytes": [], "puts": [], "put_bytes": [], "deletes": [], "local": [], "model": {}, "n": 0})
                for key in ("gets", "get_bytes", "puts", "put_bytes", "deletes"):
                    r[key].append(m.get(key))
                r["local"].append(m.get("local_ms"))
                for k, x in (m.get("model_ms") or {}).items():
                    r["model"].setdefault(k, []).append(x)
                r["n"] += 1
            s0 = e.get("shard0_batches") or {}
            scoped = [("all", e.get("batches") or []), ("shard 0 before merge", s0.get("before") or []),
                      ("shard 0 after merge", s0.get("after") or [])]
            for scope, items in scoped:
                for b in items:
                    r = batches.setdefault(base + (scope, b["size"], b["kind"]), {"gets": [], "bytes": [], "local": [], "model": {}, "n": 0})
                    r["gets"].append(b.get("gets"))
                    r["bytes"].append(b.get("get_bytes"))
                    r["local"].append(b.get("local_ms"))
                    for k, x in (b.get("model_ms") or {}).items():
                        r["model"].setdefault(k, []).append(x)
                    r["n"] += 1
    return batches, publish, merges


def print_store(runs):
    batches, publish, merges = store_rows(runs)
    if not batches:
        return
    lat = latency_keys(runs)
    print()
    print("### IDX-03")
    print()
    print("The runs of each shard as objects of a store. A lookup batch is B sorted ids, all hits or all misses, read cold:")
    print("the map in RAM first, then the runs newest first, one GET for each distinct filter part, fence page or block.")
    print("GETs, bytes and requests are exact. Model ms = local ms + requests x added latency of one request, requests serial")
    print("(an upper bound). The time of the backend is in local ms.")
    print()
    print("| " + " | ".join(["system", "ids", "S", "backend", "objects", "bytes", "put requests", "runs"]) + " |")
    print("|" + "|".join(["---"] * 8) + "|")
    for k in sorted(publish):
        r = publish[k]
        cells = [k[0], str(k[1]), str(k[2]), k[3], exact(r["objects"]), exact(r["bytes"]), exact(r["requests"]), str(r["n"])]
        print("| " + " | ".join(cells) + " |")
    head = ["system", "ids", "S", "backend", "scope", "batch", "kind", "GETs", "GET bytes", "local ms"] + ["model ms at %s ms" % x for x in lat] + ["runs"]
    print()
    print("| " + " | ".join(head) + " |")
    print("|" + "|".join(["---"] * len(head)) + "|")
    scopes = ["all", "shard 0 before merge", "shard 0 after merge"]
    for k in sorted(batches, key=lambda k: k[:4] + (scopes.index(k[4]),) + k[5:]):
        r = batches[k]
        cells = [k[0], str(k[1]), str(k[2]), k[3], k[4], str(k[5]), k[6], exact(r["gets"]), exact(r["bytes"]), stat(r["local"])]
        cells += [stat(r["model"].get(x, [])) for x in lat] + [str(r["n"])]
        print("| " + " | ".join(cells) + " |")
    print()
    print("One merge: the full merge of shard 0. Each input object is got whole (1 GET each), the merge reads the local copies,")
    print("the output is put as one object (put requests in the form of S3) and the inputs are removed with one call.")
    print()
    head = ["system", "ids", "S", "backend", "GETs", "bytes in", "put requests", "bytes out", "removal requests", "local ms"]
    head += ["model ms at %s ms" % x for x in lat] + ["runs"]
    print("| " + " | ".join(head) + " |")
    print("|" + "|".join(["---"] * len(head)) + "|")
    for k in sorted(merges):
        r = merges[k]
        cells = [k[0], str(k[1]), str(k[2]), k[3], exact(r["gets"]), exact(r["get_bytes"]), exact(r["puts"]), exact(r["put_bytes"]),
                 exact(r["deletes"]), stat(r["local"])]
        cells += [stat(r["model"].get(x, [])) for x in lat] + [str(r["n"])]
        print("| " + " | ".join(cells) + " |")


def kv(line):
    """The key=value words of an outcome line, as a dict."""
    d = {}
    for w in line.split():
        if "=" in w:
            k, _, x = w.partition("=")
            d[k] = x
    return d


def mib_text(b):
    return "-" if b in (None, "", "0") else "%d MiB" % (int(b) // (1 << 20))


def print_outcomes(out, runs):
    """One row for each outcome file and each emulator JSON."""
    print()
    print("### Outcomes")
    print()
    print("One row for each case run in Docker (the .outcome files of the helper) and for each emulator run on the host.")
    print("A case that ended by a timeout (exit 124) or an OOM kill is a row here and has no result file.")
    print()
    head = ["case", "cap", "exit", "OOM killed", "seconds", "host load before", "host load after"]
    print("| " + " | ".join(head) + " |")
    print("|" + "|".join(["---"] * len(head)) + "|")
    for path in sorted(glob.glob(os.path.join(out, "*.outcome"))):
        try:
            with open(path) as f:
                d = kv(f.read())
        except OSError:
            continue
        cap = "free" if d.get("cap") == "free" else mib_text(d.get("cap_bytes")) if d.get("cap_bytes") else d.get("cap", "-")
        exit_text = d.get("exit", "-") if "step" not in d else "%s (step %s)" % (d.get("exit", "-"), d["step"])
        cells = [d.get("name", os.path.basename(path)), cap, exit_text, d.get("oom_killed", "-"), d.get("seconds", "-"),
                 d.get("load_before", "-"), d.get("load_after", "-")]
        print("| " + " | ".join(cells) + " |")
    for v in runs:
        name = os.path.basename(v.get("_path", ""))
        if not name.startswith("emu-"):
            continue
        ld = v.get("load") or {}
        cells = [name[:-5] + " (host, versitygw container for s3)", "none", "0 (JSON written)", "-", "-", str(ld.get("before") or "-"), str(ld.get("after") or "-")]
        print("| " + " | ".join(cells) + " |")


def run_log_commits(out):
    """The host commit at the start of each case, from run.log."""
    d = {}
    try:
        with open(os.path.join(out, "run.log")) as f:
            for line in f:
                w = kv(line)
                if line.startswith("case=") and "commit" in w:
                    d[w["case"]] = w["commit"]
    except OSError:
        pass
    return d


def print_method(out, runs):
    print()
    print("### Method facts")
    print()
    print("One row for each result file. `commit (JSON)` is what the bench found with `git rev-parse HEAD`; the container of a Linux")
    print("case holds no repository, so it is `unknown` there. `host commit at start` is the commit of the working tree when the")
    print("case started, from run.log (the helper builds the bench from that working tree). Load is the load average text that the")
    print("bench read at its start and at its end: for a Linux row it is the load of the Docker VM (/proc/loadavg of the container),")
    print("for a macOS row the load of the host. The load of the macOS host at the start and the end of each Linux case is in the")
    print("Outcomes table and in run.log. MemAvailable is of the VM at the start of the bench.")
    print()
    starts = run_log_commits(out)
    head = ["file", "system", "ids", "condition", "commit (JSON)", "host commit at start", "build s", "load before", "load after",
            "MemAvailable MiB", "cgroup memory_peak MiB", "heap peak MiB"]
    print("| " + " | ".join(head) + " |")
    print("|" + "|".join(["---"] * len(head)) + "|")
    json_commits, host_commits = set(), set()
    for v in runs:
        name = os.path.basename(v.get("_path", ""))
        case = name[:-5]
        cg = v.get("cgroup") or {}
        peak = cg.get("memory_peak")
        peak = int(peak) // (1 << 20) if isinstance(peak, str) and peak.isdigit() else None
        avail = v.get("mem_available")
        build = v.get("build") or {}
        ld = v.get("load") or {}
        hp = v.get("heap_peak")
        commit = v.get("commit") or "-"
        host = starts.get(case, "-")
        json_commits.add(commit)
        if host != "-":
            host_commits.add(host)
        cells = [name, v["machine"]["os"], str(v["args"]["ids"]), condition(v), commit[:8] if commit != "-" else "-", host[:8] if host != "-" else "-",
                 num_text(build["ms"] / 1000.0) if build.get("ms") is not None else "-", str(ld.get("before") or "-"), str(ld.get("after") or "-"),
                 num_text(avail // (1 << 20)) if avail is not None else "-", num_text(peak), num_text(hp // (1 << 20)) if hp is not None else "-"]
        print("| " + " | ".join(cells) + " |")
    print()
    known = sorted(c[:8] for c in json_commits if c not in ("-", "unknown"))
    print("- Commits in the JSON files: %s." % (", ".join(known) if known else "none known") +
          (" Some files have `unknown`." if "unknown" in json_commits else ""))
    if len(host_commits) <= 1:
        print("- Host commit at case start: %s (all cases the same)." % (next(iter(host_commits))[:8] if host_commits else "none logged"))
    else:
        print("- Host commit at case start differs: %s." % ", ".join(sorted(c[:8] for c in host_commits)))
    try:
        with open(os.path.join(out, "HOST.txt")) as f:
            host_txt = f.read().rstrip("\n")
    except OSError:
        host_txt = None
    if host_txt:
        print()
        print("HOST.txt (machine, Docker VM and knobs of the Linux runs):")
        print()
        print("```")
        print(host_txt)
        print("```")


def main(out):
    runs = []
    for path in sorted(glob.glob(os.path.join(out, "*.json"))):
        try:
            with open(path) as f:
                v = json.load(f)
        except (OSError, ValueError):
            continue
        if isinstance(v, dict) and v.get("mode") == "layouts":
            v["_path"] = path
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
        cells = [k[0], str(k[1]), k[2], k[3], exact(r["heap"]), exact(r["mapped"]), stat(r["resident"]), stat(r["side_share"]), stat(r["hit_ns"]),
                 stat(r["miss_ns"]), stat(r["hit_reads"]), stat(r["miss_reads"]), stat(r["hit_rbytes"]), stat(r["miss_rbytes"]),
                 stat(r["hit_mf"]), stat(r["miss_mf"]), stat(r["hit_runs"]), stat(r["miss_runs"]),
                 exact(r["build_runs"]), load_text, str(r["runs"])]
        print("| " + " | ".join(cells) + " |")
    print_shards(runs)
    print_store(runs)
    print_outcomes(out, runs)
    print_method(out, runs)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.stderr.write("usage: table.py OUT\n")
        sys.exit(2)
    main(sys.argv[1])
