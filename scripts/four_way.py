#!/usr/bin/env python3
"""Usage: four_way.py CANDIDATE TEMP DEVELOP PR805. Disposable Linux FUSE test.
Arm 0 direct buffered ext4, 1 develop, 2 exact #805, 3 candidate.
Run without -O. The final diagnostic uses strace on separate stores."""
if not __debug__:
    raise SystemExit("assertions required")
profile = False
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
RUNS = int(os.environ.get("PAIRS", 4))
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
    env = dict(os.environ, SLICEFS_IO_MIB="0", SLICEFS_DISK_WRITERS="1", SLICEFS_DISK_MIB="64")
    with log.open("ab") as output:
        trace = ["strace","-f","-qq","-T","-yy","-s","0","-e","trace=pwrite64,pwritev,fdatasync,fsync,sync_file_range","-o",str(work/"trace.log")] if profile and not read_only else []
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
                global PID
                PID = p.pid
                if trace:
                    tracer=sp.Popen(["sudo","-n",*trace,"-p",str(p.pid)],stderr=output)
                    time.sleep(.25)
                    assert tracer.poll() is None
                yield mp
            finally:
                call("unmount", mp)
                if p.wait(timeout=90):
                    raise RuntimeError("daemon exited with error")
                if trace:
                    assert tracer.wait(timeout=20)==0
        except BaseException:
            print(log.read_text(errors="replace")[-3500:])
            raise


def counters(depth):
    pid = PID if depth else os.getpid()
    d = {k: int(v) for k, v in (l.split(":") for l in Path(f"/proc/{pid}/io").read_text().splitlines())}
    stat = Path(f"/proc/{pid}/stat").read_text().split()
    d["cpu_ms"] = (int(stat[13])+int(stat[14]))*1000//os.sysconf("SC_CLK_TCK")
    return d


def delta(depth, before):
    return {k: v-before[k] for k,v in counters(depth).items()}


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
    if (run if clients==4 else run//2) % 2:
        plan = [0,1,0,2,3,1,2,4,5,3]
        labels = ["warmup","warmup","dup","new","new","dup","dup","new","new","dup"]
    labels.append("zero")
    plan.append(6)
    chunk = 128*M//clients
    result = dict(run=run, order=position, clients=clients, depth=depth,
                  plan=plan, labels=labels, sec=[], syncmax=[], sync=[], io=[])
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
                before = counters(depth)
                t = clock()
                group.wait(timeout=30)
                times = [j.result() for j in jobs]
                result["sec"].append(round(clock()-t,7))
                result["io"].append(delta(depth,before))
                result["sync"].append(times)
                result["syncmax"].append(round(max(times),7))
            finish = clock()
        result["teardown"] = round(clock()-finish,7)
    if profile:
        summarize_trace(work,depth)
    with target(True) as root:
        buf = bytearray(chunk)
        for step,idx in enumerate(plan):
            for i in range(clients):
                with (root / f"p{step}-{i}").open("rb",buffering=0) as f:
                    assert f.readinto(buf)==chunk and f.read(1)==b""
                    assert buf == memoryview(corpus[idx])[i*chunk:(i+1)*chunk]
    if not profile:
        print("STREAMROW",json.dumps(result,separators=(",",":")),flush=True)


def summarize_trace(work,depth):
    import re
    bins={}
    for l in (work/"trace.log").read_text().splitlines():
        m=re.search(r'(pwrite64|pwritev|fdatasync|fsync|sync_file_range)\(\d+<([^>]+)>.* = (\d+) <([\d.]+)>',l)
        if not m:
            continue
        call,path,n,dt=m.groups()
        typ="journal" if path.endswith("/journal") else ("stage" if path.endswith(".part") else "other")
        item=bins.setdefault(typ+"_"+call,[0,0,0])
        item[0]+=1
        item[1]+=int(n)
        item[2]+=float(dt)
    print("TRACE",json.dumps([depth,bins]),flush=True)


def main():
    global BIN,profile
    binaries=[None,str(Path(sys.argv[3]).resolve()),str(Path(sys.argv[4]).resolve()),BIN]
    orders=[[0,1,3,2],[1,2,0,3],[2,3,1,0],[3,0,2,1]]
    for run in range(8):
        for clients in ([4,1] if run%2==0 else [4]):
            rng=random.Random(8031000+10*run+clients)
            corpus=[rng.randbytes(128*M) for _ in range(6)]+[bytes(128*M)]
            order=orders[(run if clients==4 else run//2)%4]
            if run>=4 and clients==4:
                order=order[::-1]
            for pos,depth in enumerate(order):
                BIN=binaries[depth]
                with tempfile.TemporaryDirectory(dir=sys.argv[2]) as tmp:
                    stream(Path(tmp),depth,clients,corpus,run,pos)
            del corpus
    print("VERIFIED 48",flush=True)
    profile=True
    rng=random.Random(8031004)
    corpus=[rng.randbytes(128*M) for _ in range(6)]+[bytes(128*M)]
    for depth in [1,2,3]:
        BIN=binaries[depth]
        with tempfile.TemporaryDirectory(dir=sys.argv[2]) as tmp:
            stream(Path(tmp),depth,4,corpus,0,0)


if __name__=="__main__":
    main()
