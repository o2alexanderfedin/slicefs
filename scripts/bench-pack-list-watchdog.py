#!/usr/bin/env python3
"""Run prebuilt pack_list binaries in paired ABBA blocks (#854).

Never compiles, retries, or changes a test watchdog. The command exits nonzero
if any measured run fails; logs and JSONL retain both successes and failures.
Run in a dedicated development/CI machine, not on a production host.
"""
import argparse
import concurrent.futures
import json
import multiprocessing as mp
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import time


def cpu_worker(stop, ready):
    value = 1
    ready.set()
    while not stop.is_set():
        for _ in range(50_000):
            value = (value * 1664525 + 1013904223) & 0xFFFFFFFF


def io_worker(stop, ready, root):
    # Each worker owns its own directory and at most one 16 KiB scratch file.
    # No fsync is added: the workload models scratch metadata contention.
    with tempfile.TemporaryDirectory(dir=root, prefix="load-") as work:
        source = Path(work) / "source"
        target = Path(work) / "target"
        data = b"x" * 16_384
        ready.set()
        while not stop.is_set():
            source.write_bytes(data)
            source.rename(target)
            target.read_bytes()
            target.unlink()


def measure(label, binary, args, env, output, serial, block, slot):
    log = output / f"{serial:05d}-{label}.log"
    before = os.getloadavg()
    start = time.monotonic()
    # wait4 gives the resources for this specific child rather than cumulative
    # RUSAGE_CHILDREN, which would mix the concurrent runs.
    command = [str(binary), "--nocapture"]
    if args.test == "tracer":
        command += ["--exact", "a_commit_names_more_than_453000_packs"]
    with log.open("w") as out, subprocess.Popen(command, env=env, stdout=out, stderr=subprocess.STDOUT) as proc:
        _, status, usage = os.wait4(proc.pid, 0)
        proc.returncode = os.waitstatus_to_exitcode(status)
    # ru_maxrss is bytes on Darwin and KiB on Linux.
    rss_bytes = usage.ru_maxrss * (1 if platform.system() == "Darwin" else 1024)
    result = dict(variant=label, block=block, slot=slot, elapsed_s=time.monotonic() - start,
                  exit_code=proc.returncode, load_before=before, load_after=os.getloadavg(),
                  user_cpu_s=usage.ru_utime, system_cpu_s=usage.ru_stime, peak_rss_bytes=rss_bytes,
                  log=log.name)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path, help="Prebuilt baseline pack_list test binary")
    parser.add_argument("candidate", type=Path, help="Prebuilt candidate pack_list test binary")
    parser.add_argument("--output", required=True, type=Path, help="New directory for raw logs")
    parser.add_argument("--scratch", type=Path, default=Path(tempfile.gettempdir()),
                        help="Parent for isolated test and load scratch files (same filesystem)")
    parser.add_argument("--rounds", type=int, default=1, help="ABBA blocks (2 runs per variant per block)")
    parser.add_argument("--parallel", type=int, default=1, help="Identical concurrent binaries per slot")
    parser.add_argument("--test", choices=["tracer", "all"], default="tracer")
    parser.add_argument("--cpu-burners", type=int, default=0)
    parser.add_argument("--io-burners", type=int, default=0)
    args = parser.parse_args()
    if args.rounds < 1 or args.parallel < 1 or min(args.cpu_burners, args.io_burners) < 0:
        parser.error("rounds and parallel must be positive; burner counts must be nonnegative")
    if platform.system() not in {"Linux", "Darwin"} or not hasattr(os, "wait4"):
        parser.error("requires Linux or macOS with wait4")
    binaries = {"A": args.baseline.resolve(), "B": args.candidate.resolve()}
    for binary in binaries.values():
        if not binary.is_file() or not os.access(binary, os.X_OK):
            parser.error(f"not an executable test binary: {binary}")
    args.output.mkdir(parents=True, exist_ok=False)
    output = args.output.resolve()
    context = mp.get_context("spawn")
    stop = context.Event()
    workers = []
    readiness = []
    serial = failures = 0

    with tempfile.TemporaryDirectory(dir=args.scratch, prefix="pack-list-854-") as scratch:
        env = os.environ.copy()
        env.update(TMPDIR=scratch, TMP=scratch, TEMP=scratch, RUST_BACKTRACE="1")
        metadata = dict(platform=platform.platform(), cpu_count=os.cpu_count(),
                        binaries={key: str(path) for key, path in binaries.items()},
                        rounds=args.rounds, parallel=args.parallel, test=args.test,
                        cpu_burners=args.cpu_burners, io_burners=args.io_burners,
                        scratch_parent=str(args.scratch.resolve()))
        (output / "metadata.json").write_text(json.dumps(metadata, indent=2) + "\n")
        try:
            for target, count, extra in (
                (cpu_worker, args.cpu_burners, ()),
                (io_worker, args.io_burners, (scratch,)),
            ):
                for _ in range(count):
                    ready = context.Event()
                    process = context.Process(target=target, args=(stop, ready, *extra))
                    process.start()
                    workers.append(process)
                    readiness.append(ready)
            # Wait for load workers to initialize before the first measurement.
            for ready in readiness:
                if not ready.wait(timeout=30):
                    raise RuntimeError("load worker did not start; no run is valid")
            with (output / "runs.jsonl").open("w") as results, concurrent.futures.ThreadPoolExecutor(max_workers=args.parallel) as pool:
                for block in range(args.rounds):
                    for slot, label in enumerate("ABBA"):
                        if any(not worker.is_alive() for worker in workers):
                            raise RuntimeError("a load worker exited; results are incomplete")
                        jobs = []
                        for _ in range(args.parallel):
                            serial += 1
                            jobs.append(pool.submit(measure, label, binaries[label], args, env,
                                                    output, serial, block, slot))
                        for job in concurrent.futures.as_completed(jobs):
                            result = job.result()
                            results.write(json.dumps(result) + "\n")
                            results.flush()
                            print(json.dumps(result), flush=True)
                            failures += result["exit_code"] != 0
                        if any(not worker.is_alive() for worker in workers):
                            raise RuntimeError("a load worker exited during a run; results are incomplete")
        finally:
            stop.set()
            for worker in workers:
                worker.join(timeout=5)
                if worker.is_alive():
                    worker.terminate()
                    worker.join()
    print(f"{serial} runs, {failures} failures; logs: {output}")
    return int(failures != 0)


if __name__ == "__main__":
    raise SystemExit(main())
