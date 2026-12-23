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
            t = clock()
            barrier.wait(timeout=15)
            for job in jobs:
                job.result()
            row[label] = round(clock()-t, 7)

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


def main():
    orders = list(itertools.permutations([0, 1, 2]))
    for k in range(RUNS):
        for j, (kind, count, block) in enumerate([
                ("random", 1, M), ("random", 4, M), ("hex", 1, M), ("random", 1, M//8)]):
            rng = random.Random(803000 + 10*k+j)
            size = SIZE//count
            data = [rng.randbytes(size) if kind == "random" else
                    rng.randbytes(size//2).hex().encode() for _ in range(count)]
            print("CORPUS", k+1, kind, count, block, hashlib.sha256(data[0]).hexdigest(), flush=True)
            for pos, depth in enumerate(orders[(k+j) % len(orders)]):
                with tempfile.TemporaryDirectory(dir=sys.argv[2]) as tmp:
                    trial(Path(tmp), depth, data, block, k+1, kind, pos)
    print("VERIFIED", RUNS*12, flush=True)


if __name__ == "__main__":
    main()
