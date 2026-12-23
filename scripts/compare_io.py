#!/usr/bin/env python3
"""Linux FUSE. Usage: compare_io.py PATCHED TEMP_DIR DEVELOP POOL.
depth is a variant ID (0 ext4, 1 develop, 2 patched, 3 pool enabled). All mounts use one disk writer."""
import concurrent.futures as futures
import contextlib
import ctypes
import hashlib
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
    env = dict(os.environ, SLICEFS_DISK_WRITERS="1", SLICEFS_DISK_MIB="64")
    env["SLICEFS_IO_MIB"] = "96" if depth == 3 else "0"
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
                global PID
                PID = p.pid
                yield mp
            finally:
                call("unmount", mp)
                if p.wait(timeout=90):
                    raise RuntimeError("daemon exited with error")
        except BaseException:
            print(log.read_text(errors="replace")[-3500:])
            raise


def evict(files):
    # Advise only files of this case. Check actual Linux page residency before reads.
    pages = present = 0
    libc = ctypes.CDLL(None, use_errno=True)
    for path in files:
        with path.open("rb") as f:
            n = os.fstat(f.fileno()).st_size
            if not n:
                continue
            os.posix_fadvise(f.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
            with mmap.mmap(f.fileno(), n, access=mmap.ACCESS_COPY) as mm:
                count = (n + mmap.PAGESIZE - 1) // mmap.PAGESIZE
                vec = (ctypes.c_ubyte * count)()
                ptr = ctypes.addressof(ctypes.c_char.from_buffer(mm))
                if libc.mincore(ctypes.c_void_p(ptr), ctypes.c_size_t(n), vec):
                    raise OSError(ctypes.get_errno(), "mincore")
                pages += count
                present += sum(x & 1 for x in vec)
    assert pages
    return [present, pages]


def counters(depth):
    if not depth:
        return {}
    d = {k: int(v) for k, v in (l.split(":") for l in Path(f"/proc/{PID}/io").read_text().splitlines())}
    stat = Path(f"/proc/{PID}/stat").read_text().split()
    d["cpu_ms"] = (int(stat[13])+int(stat[14]))*1000//os.sysconf("SC_CLK_TCK")
    return d


def delta(depth, before):
    return {k: v-before[k] for k,v in counters(depth).items()}


def trial(work, depth, data, block, round_no, kind, position):
    n = len(data)
    size = len(data[0])
    row = dict(kind=kind, clients=n, mib=n*size//M, block=block, round=round_no,
               order=position, depth=depth)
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
    with futures.ThreadPoolExecutor(n) as pool:
        def timed(label, fn):
            barrier = threading.Barrier(n+1)
            def task(i):
                barrier.wait(timeout=15)
                fn(i)
            jobs = [pool.submit(task, i) for i in range(n)]
            before = counters(depth)
            t = clock()
            barrier.wait(timeout=15)
            for job in jobs:
                job.result()
            row[label] = round(clock()-t, 7)
            row[label+"_io"] = delta(depth, before)

        with target(False) as root:
            for label in ["new", "duplicate"]:
                def write(i):
                    with (root / f"{label}{i}").open("xb", buffering=0) as f:
                        view = memoryview(data[i])
                        for off in range(0, size, block):
                            part = view[off:off+block]
                            if f.write(part) != len(part):
                                raise IOError("short write")
                        os.fsync(f.fileno())
                timed(label, write)
        backing = store if depth else work
        files = [p for p in backing.rglob("*") if p.is_file()]
        row["allocated"] = sum(p.stat().st_blocks * 512 for p in files)
        row["pages"] = evict(files)
        with target(True) as root:
            buf = [bytearray(size) for _ in range(n)]
            def read(i):
                view = memoryview(buf[i])
                for off in range(0, size, block):
                    part = view[off:off+block]
                    if handles[i].readinto(part) != len(part):
                        raise IOError("short read")
            for repeat in [False, True]:
                with contextlib.ExitStack() as stack:
                    handles = [stack.enter_context((root / f"new{i}").open("rb", buffering=0)) for i in range(n)]
                    for label in (["reopen"] if repeat else ["first", "warm"]):
                        for f in handles:
                            f.seek(0)
                        timed(label, read)
                        assert all(buf[i] == data[i] and handles[i].read(1) == b"" for i in range(n))
            for i in range(n):
                with (root / f"duplicate{i}").open("rb", buffering=0) as f:
                    assert f.readinto(buf[i]) == size and buf[i] == data[i] and f.read(1) == b""
    print("PAIRROW", json.dumps(row, separators=(",", ":")), flush=True)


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
                  plan=plan, labels=labels, sec=[], syncmax=[], io=[])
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
    global BIN
    binaries = [None, str(Path(sys.argv[3]).resolve()), BIN, str(Path(sys.argv[4]).resolve())]
    orders = [[0,1,3,2], [1,2,0,3], [2,3,1,0], [3,0,2,1]]
    for k in range(RUNS):
        for j, (kind, count, block) in enumerate([
                ("random", 1, M), ("random", 4, M)]):
            rng = random.Random(803000 + 10*k+j)
            size = SIZE//count
            data = [rng.randbytes(size) if kind == "random" else
                    rng.randbytes(size//2).hex().encode() for _ in range(count)]
            print("CORPUS", k+1, kind, count, block, hashlib.sha256(data[0]).hexdigest(), flush=True)
            for pos, depth in enumerate(orders[(k+j) % len(orders)]):
                with tempfile.TemporaryDirectory(dir=sys.argv[2]) as tmp:
                    BIN = binaries[depth]
                    trial(Path(tmp), depth, data, block, k+1, kind, pos)
    for run in range(RUNS):
        for clients in [1,4]:
            rng = random.Random(8031000+10*run+clients)
            corpus = [rng.randbytes(128*M) for _ in range(6)]
            # Alternate on the runner and keep the phase order balanced.
            order = list(orders[run % len(orders)])
            if clients==4:
                order.reverse()
            for pos, depth in enumerate(order):
                with tempfile.TemporaryDirectory(dir=sys.argv[2]) as tmp:
                    BIN = binaries[depth]
                    stream(Path(tmp), depth, clients, corpus, run, pos)
            del corpus
    print("VERIFIED", RUNS*16,flush=True)


if __name__ == "__main__":
    main()

