#!/usr/bin/env python3
"""Run paired local directory vs mounted SliceFS measurements on a Linux FUSE host."""
import concurrent.futures as futures
import contextlib
import ctypes
import hashlib
import itertools
import json
import mmap
import os
from pathlib import Path
import random
import subprocess as sp
import sys
import tempfile
import threading
import time

M = 1 << 20
BIN = str(Path(sys.argv[1]).resolve())
RUNS = int(os.environ.get("PAIRS", 6))
SIZE = int(os.environ.get("SIZE_MIB", 256)) * M
clock = time.perf_counter


def call(*args):
    r = sp.run([BIN, *args], stdout=sp.PIPE, stderr=sp.STDOUT, timeout=90)
    if r.returncode:
        raise RuntimeError((args, r.stdout[-3000:]))


@contextlib.contextmanager
def mounted(work, depth, read_only):
    mp = work / "mnt"
    mp.mkdir(exist_ok=True)
    store = work / "store"
    log = work / "daemon.log"
    flags = ["--read-only", "--follow-interval", "0"] if read_only else ["--gc-interval", "0"]
    env = dict(os.environ, SLICEFS_DISK_WRITERS=str(depth), SLICEFS_DISK_MIB="64")
    with log.open("ab") as output:
        p = sp.Popen([BIN, "mount", "--store", store, "--branch", "main",
                      "--workers", "4", *flags, mp], stdin=sp.DEVNULL, stdout=output,
                     stderr=sp.STDOUT, env=env)
        try:
            for _ in range(600):
                if os.path.ismount(mp):
                    break
                if p.poll() is not None:
                    raise RuntimeError("mount failed")
                time.sleep(.05)
            else:
                raise TimeoutError("mount")
            try:
                yield mp
            finally:
                call("unmount", mp)
                if p.wait(timeout=90):
                    raise RuntimeError("daemon exited with error")
        except BaseException:
            print(log.read_text(errors="replace")[-3500:])
            raise


def stream(work, depth, clients, corpus, run, position):
    if depth:
        seed = work / "seed"
        seed.mkdir()
        (seed / "init").write_bytes(b"seed")
        store = work / "store"
        call("store", "create", store)
        call("seed", store, seed, "--name", "base")
        call("root", "clone", store, "base", "--name", "main")
    def target(ro):
        return mounted(work, depth, ro) if depth else contextlib.nullcontext(work)
    # Preload two distinct datasets then write 1 GiB in eight fsync batches.
    # The second half of each ABBA block reverses the previous pair.
    plan = [0,1,2,0,1,3,4,2,3,5]
    labels = ["warmup","warmup","new","dup","dup","new","new","dup","dup","new"]
    if run % 2:
        plan = [0,1,0,2,3,1,2,4,5,3]
        labels = ["warmup","warmup","dup","new","new","dup","dup","new","new","dup"]
    chunk = 128*M//clients
    result = dict(run=run, order=position, clients=clients, depth=depth,
                  plan=plan, labels=labels, sec=[], syncmax=[])
    with futures.ThreadPoolExecutor(clients) as pool:
        with target(False) as root:
            for step, idx in enumerate(plan):
                group = threading.Barrier(clients+1)
                def write(i):
                    src = memoryview(corpus[idx])[i*chunk:(i+1)*chunk]
                    group.wait(timeout=30)
                    with (root / f"p{step}-{i}").open("xb", buffering=0) as f:
                        for off in range(0, chunk, M):
                            if f.write(src[off:off+M]) != M:
                                raise IOError("short write")
                        start = clock()
                        os.fsync(f.fileno())
                        sync = clock()-start
                    return sync
                jobs = [pool.submit(write,i) for i in range(clients)]
                t = clock()
                group.wait(timeout=30)
                times = [j.result() for j in jobs]
                result["sec"].append(round(clock()-t,7))
                result["syncmax"].append(round(max(times),7))
            finish = clock()
        result["teardown"] = round(clock()-finish,7)
    with target(True) as root:
        buf = bytearray(chunk)
        for step,idx in enumerate(plan):
            for i in range(clients):
                with (root / f"p{step}-{i}").open("rb",buffering=0) as f:
                    assert f.readinto(buf)==chunk and f.read(1)==b""
                    assert buf == memoryview(corpus[idx])[i*chunk:(i+1)*chunk]
    print("STREAMROW",json.dumps(result,separators=(",",":")),flush=True)


def main():
    for run in range(6):
        for clients in [1,4]:
            rng = random.Random(8031000+10*run+clients)
            corpus = [rng.randbytes(128*M) for _ in range(6)]
            # Alternate on the runner and keep the phase order balanced.
            order = [0,1] if run in [0,3,4] else [1,0]
            if clients==4:
                order.reverse()
            for pos, depth in enumerate(order):
                with tempfile.TemporaryDirectory(dir=sys.argv[2]) as tmp:
                    stream(Path(tmp), depth, clients, corpus, run, pos)
            del corpus
    print("VERIFIED 24",flush=True)


if __name__ == "__main__":
    main()
