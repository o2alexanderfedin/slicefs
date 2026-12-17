#!/usr/bin/env python3
"""Table of the STRESSAB lines (phases_patch.py) of an `ab.py run` folder.

  phases.py DIR   # DIR has runs.tsv and log/<n>-<label>.txt

One row per binary, test and mode: the median over the runs of each field
(real time, ms). work = the wall time of the workers and the commit thread;
commit = the sum of the commit passes, split into pre (the sync before the
gate), cut (gate wait and cut) and post (after the gate); op_sum, gate_wait_sum
and adv_sum are sums over the 4 workers (adv: in ManualClock::advance).
"""
import re, statistics, sys
from pathlib import Path

FIELDS = ["setup_ms", "work_ms", "verify_ms", "ops", "commits", "commit_sum_ms", "commit_pre_ms", "commit_cut_ms",
          "commit_post_ms", "op_sum_ms", "gate_wait_sum_ms", "adv_sum_ms"]
SECTION = re.compile(r"^---- (\S+) stdout ----$")


def main(d):
    d = Path(d)
    rows = {}
    for f in sorted((d / "log").glob("*.txt")):
        label = f.stem.split("-", 1)[1]
        test = "?"
        for line in f.read_text(errors="replace").splitlines():
            m = SECTION.match(line)
            if m:
                test = m.group(1)
            if line.startswith("STRESSAB "):
                kv = dict(x.split("=", 1) for x in line.split()[1:])
                rows.setdefault((test, kv["mode"], label), []).append({k: float(kv[k]) for k in FIELDS})
    labels = sorted({k[2] for k in rows})
    short = {"setup_ms": "setup", "work_ms": "work", "verify_ms": "verify", "commit_sum_ms": "commit",
             "commit_pre_ms": "pre", "commit_cut_ms": "cut", "commit_post_ms": "post", "op_sum_ms": "op_sum",
             "gate_wait_sum_ms": "gate_wait", "adv_sum_ms": "adv_sum"}
    print("Median per run, ms (ops and commits: count). n = runs.\n")
    print("| test | mode | bin | n | " + " | ".join(short.get(f, f) for f in FIELDS) + " |")
    print("|---|---|---|---|" + "---|" * len(FIELDS))
    for test, mode in sorted({(k[0], k[1]) for k in rows}):
        for lab in labels:
            rs = rows.get((test, mode, lab))
            if not rs:
                continue
            cells = [f"{statistics.median(r[f] for r in rs):.0f}" for f in FIELDS]
            print(f"| {test} | {mode} | {lab} | {len(rs)} | " + " | ".join(cells) + " |")


if __name__ == "__main__":
    main(sys.argv[1])
