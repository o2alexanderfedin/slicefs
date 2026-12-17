#!/usr/bin/env python3
"""A/B of the default stress_harness test binary (debug), interleaved on one host.

  ab.py build COMMIT OUT [--patch P]  # detached worktree, cargo test --no-run, copy the binary to OUT, remove the worktree
                                      # (--patch, may repeat: run each script P in the worktree first, e.g. phases_patch.py)
  ab.py run --bin A=PATH --bin B=PATH [--blocks 5] [--out DIR]
  ab.py report DIR/runs.tsv       # the table again, from the raw rows only

`run` runs the binaries in palindrome blocks (A B B A, or A B C C B A), so a
load trend hits each binary the same. Each run: the binary with its default
args plus `-Z unstable-options --report-time` (nightly libtest; per-test
time), no STRESS_*/S7_* env, at most 300 s. It writes DIR/runs.tsv (one row
per run), DIR/tests.tsv (one row per test per run) and DIR/log/<n>-<label>.txt,
then prints the table. Host load is the 1-min load average before the run (info
only; there is no quiet-host gate).
The logs in this folder are filtered to the lines that the tables read:
grep -E '^(running |test |---- |STRESS|max_inflight)'.
"""
import argparse, json, os, re, shutil, signal, statistics, subprocess, sys, tempfile, time
from pathlib import Path

TIMEOUT_S = 300


def build(commit, out, patches=()):
    repo = subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip()
    wt = tempfile.mkdtemp(prefix="stress-ab-", dir=str(Path(repo).parent))
    os.rmdir(wt)
    subprocess.check_call(["git", "-C", repo, "worktree", "add", "--detach", wt, commit])
    try:
        for patch in patches:
            subprocess.check_call([sys.executable, patch], cwd=wt)
        env = dict(os.environ)
        env.setdefault("RUSTC_WRAPPER", "sccache")
        p = subprocess.run(["cargo", "test", "-p", "slicefs-cli", "--test", "stress_harness", "--no-run",
                            "--message-format=json"], cwd=wt, env=env, capture_output=True, text=True, timeout=3000)
        exe = None
        for line in p.stdout.splitlines():
            try:
                m = json.loads(line)
            except ValueError:
                continue
            if m.get("reason") == "compiler-artifact" and m["target"]["name"] == "stress_harness" and m.get("executable"):
                exe = m["executable"]
        if p.returncode != 0 or not exe:
            sys.exit(f"build failed rc={p.returncode}\n{p.stderr[-3000:]}")
        Path(out).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(exe, out)
        print(f"{commit} -> {out}")
    finally:
        subprocess.call(["git", "-C", repo, "worktree", "remove", "--force", wt])


TEST_RE = re.compile(r"^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED|ignored)(?: <([\d.]+)s>)?", re.M)
SUM_RE = re.compile(r"test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored.*finished in ([\d.]+)s")


def one_run(path, logf, extra):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("STRESS_", "S7_"))}
    load = os.getloadavg()[0]
    t0 = time.monotonic()
    with open(logf, "w") as f:
        p = subprocess.Popen([path, "-Z", "unstable-options", "--report-time", "--show-output", *extra], stdout=f,
                             stderr=subprocess.STDOUT, env=env)
        deadline = t0 + TIMEOUT_S
        while True:
            pid, status, ru = os.wait4(p.pid, os.WNOHANG)
            if pid:
                break
            if time.monotonic() > deadline:
                os.kill(p.pid, signal.SIGKILL)
                pid, status, ru = os.wait4(p.pid, 0)
                break
            time.sleep(0.05)
    wall = time.monotonic() - t0
    rc = os.waitstatus_to_exitcode(status)
    text = Path(logf).read_text(errors="replace")
    m = SUM_RE.search(text)
    tests = [(t, r, float(s) if s else None) for t, r, s in TEST_RE.findall(text) if r != "ignored"]
    return dict(load=load, wall=wall, user=ru.ru_utime, sys=ru.ru_stime, rss_mib=ru.ru_maxrss / 2**20,
                rc=rc, result=m.group(1) if m else "none", passed=int(m.group(2)) if m else 0,
                finished=float(m.group(5)) if m else float("nan")), tests


def run(args):
    bins = dict(b.split("=", 1) for b in args.bin)
    labels = list(bins)
    order = (labels + labels[::-1]) * args.blocks
    out = Path(args.out)
    (out / "log").mkdir(parents=True, exist_ok=True)
    runs = open(out / "runs.tsv", "w")
    runs.write("n\tlabel\tload1\twall_s\tuser_s\tsys_s\tcpu_s\tmaxrss_mib\trc\tresult\tpassed\tfinished_s\n")
    tests = open(out / "tests.tsv", "w")
    tests.write("n\tlabel\ttest\tresult\ttime_s\n")
    for n, lab in enumerate(order, 1):
        r, ts = one_run(bins[lab], out / "log" / f"{n:02d}-{lab}.txt", args.args)
        runs.write(f"{n}\t{lab}\t{r['load']:.1f}\t{r['wall']:.2f}\t{r['user']:.2f}\t{r['sys']:.2f}\t"
                   f"{r['user'] + r['sys']:.2f}\t{r['rss_mib']:.0f}\t{r['rc']}\t{r['result']}\t{r['passed']}\t"
                   f"{r['finished']:.2f}\n")
        runs.flush()
        for t, res, s in ts:
            tests.write(f"{n}\t{lab}\t{t}\t{res}\t{'' if s is None else f'{s:.3f}'}\n")
        tests.flush()
        print(f"run {n:2d} {lab}: wall {r['wall']:.2f} s cpu {r['user'] + r['sys']:.1f} s load {r['load']:.1f} "
              f"{r['result']} rc={r['rc']}", file=sys.stderr)
    runs.close()
    tests.close()
    with open(out / "table.txt", "w") as f:
        f.write(report(out / "runs.tsv"))
    print((out / "table.txt").read_text())


def rows(path):
    lines = Path(path).read_text().splitlines()
    head = lines[0].split("\t")
    return [dict(zip(head, l.split("\t"))) for l in lines[1:] if l]


def report(runs_tsv):
    rs = rows(runs_tsv)
    labels = list(dict.fromkeys(r["label"] for r in rs))
    out = ["Per run (order as run):", "", "| n | bin | load1 | wall s | user+sys s | finished s | result |",
           "|---|---|---|---|---|---|---|"]
    for r in rs:
        out.append(f"| {r['n']} | {r['label']} | {r['load1']} | {r['wall_s']} | {r['cpu_s']} | {r['finished_s']} | "
                   f"{r['result']} {r['passed']} rc={r['rc']} |")
    bad = [r["n"] for r in rs if r["rc"] != "0"]
    good = [r for r in rs if r["rc"] == "0"]
    out += ["", f"Summary (median, [min to max]); runs with rc != 0 left out: {', '.join(bad) or 'none'}", "",
            "| bin | runs | wall s | user+sys s | load1 |", "|---|---|---|---|---|"]
    med, col = {}, {}
    for lab in labels:
        sel = [r for r in good if r["label"] == lab]
        col[lab] = {k: [float(r[k]) for r in sel] for k in ("wall_s", "cpu_s", "load1")}
        med[lab] = {k: statistics.median(v) for k, v in col[lab].items()}
        rng = {k: f"{statistics.median(v):.2f} [{min(v):.2f} to {max(v):.2f}]" for k, v in col[lab].items()}
        out.append(f"| {lab} | {len(sel)} | {rng['wall_s']} | {rng['cpu_s']} | {rng['load1']} |")
    base = labels[0]
    # Pairs: each half of a palindrome block has one run of each binary, next to each other in time.
    halves = {}
    for r in rs:
        halves.setdefault((int(r["n"]) - 1) // len(labels), {})[r["label"]] = r
    for lab in labels[1:]:
        wr, cr = med[lab]["wall_s"] / med[base]["wall_s"], med[lab]["cpu_s"] / med[base]["cpu_s"]
        pr = [float(h[lab]["wall_s"]) / float(h[base]["wall_s"]) for h in halves.values()
              if lab in h and base in h and h[lab]["rc"] == "0" and h[base]["rc"] == "0"]
        up = sum(x > 1 for x in pr)
        apart = min(col[lab]["wall_s"]) > max(col[base]["wall_s"])
        # Verdict rule (the task's): slower when the median wall ratio is > 1.10 and the wall ranges do not overlap.
        verdict = "SLOWER beyond the noise" if wr > 1.10 and apart else "not slower beyond the noise"
        out += ["", f"{lab}/{base}: wall ratio of medians {wr:.3f}, user+sys ratio {cr:.3f}",
                f"{lab}/{base} per adjacent pair, wall: " + " ".join(f"{x:.2f}" for x in pr),
                f"{lab}/{base} pairs with {lab} slower: {up} of {len(pr)}, median pair ratio "
                f"{statistics.median(pr):.3f}" if pr else f"{lab}/{base}: no pairs",
                f"{lab}/{base} wall ranges apart: {'yes' if apart else 'no'}; verdict (ratio > 1.10 and ranges apart): "
                f"{verdict}"]
    tests_tsv = Path(runs_tsv).with_name("tests.tsv")
    if tests_tsv.exists():
        ts = [t for t in rows(tests_tsv) if t["n"] not in bad]
        names = list(dict.fromkeys(t["test"] for t in ts))
        out += ["", "Per test, median time s [min to max] (all tests run in parallel in one binary):", "",
                "| test | " + " | ".join(labels) + " |", "|---|" + "---|" * len(labels)]
        for name in names:
            cells = []
            for lab in labels:
                v = [float(t["time_s"]) for t in ts if t["test"] == name and t["label"] == lab and t["time_s"]]
                cells.append(f"{statistics.median(v):.2f} [{min(v):.2f} to {max(v):.2f}]" if v else "-")
            out.append(f"| {name} | " + " | ".join(cells) + " |")
    return "\n".join(out) + "\n"


def main():
    ap = argparse.ArgumentParser()
    sp = ap.add_subparsers(dest="cmd", required=True)
    b = sp.add_parser("build")
    b.add_argument("commit")
    b.add_argument("out")
    b.add_argument("--patch", action="append", default=[], type=lambda x: str(Path(x).resolve()))
    r = sp.add_parser("run")
    r.add_argument("--bin", action="append", required=True, help="LABEL=PATH, first one is the base")
    r.add_argument("--blocks", type=int, default=5, help="palindrome blocks (A B B A = 1 block)")
    r.add_argument("--out", default="out")
    r.add_argument("args", nargs="*", help="after --: args for each test binary (for example --exact short_one_file)")
    p = sp.add_parser("report")
    p.add_argument("runs_tsv")
    a = ap.parse_args()
    if a.cmd == "build":
        build(a.commit, a.out, a.patch)
    elif a.cmd == "run":
        run(a)
    else:
        print(report(a.runs_tsv), end="")


if __name__ == "__main__":
    main()
