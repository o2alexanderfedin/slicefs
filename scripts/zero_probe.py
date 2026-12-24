#!/usr/bin/env python3
"""Compare untouched zero buffers to explicitly faulted pages, without changing bytes."""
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
    chunk=128*M//clients
    with futures.ThreadPoolExecutor(clients) as pool:
        with target(False) as root:
            for step in range(12):
                touched=(step//2+step)%2
                src=bytearray(128*M) if touched else bytes(128*M)
                if touched:
                    for i in range(0,len(src),4096):
                        src[i]=0
                def write(i):
                    view=memoryview(src)[i*chunk:(i+1)*chunk]
                    with (root/f"{step}-{i}").open("xb",buffering=0) as f:
                        for off in range(0,chunk,M):
                            assert f.write(view[off:off+M])==M
                        os.fsync(f.fileno())
                before=counters(depth)
                start=clock()
                list(pool.map(write,range(clients)))
                elapsed=clock()-start
                print("ZEROROW",json.dumps(dict(clients=clients,run=run,step=step,touched=touched,seconds=elapsed,**delta(depth,before))),flush=True)
                del src
    with target(True) as root:
        buf=bytearray(chunk)
        zeros=bytes(chunk)
        for k in range(12):
            for i in range(clients):
                with (root/f"{k}-{i}").open("rb",buffering=0) as f:
                    assert f.readinto(buf)==chunk and buf==zeros and f.read(1)==b''

for n in [1,4]:
    for k in range(2):
        with tempfile.TemporaryDirectory(dir=sys.argv[2]) as tmp:
            stream(Path(tmp),3,n,None,k,0)
print('VERIFIED 48')
