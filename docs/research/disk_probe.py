#!/usr/bin/env python3
"""Local syscall probe, not a SliceFS or device benchmark. Run inside a scratch directory."""
import concurrent.futures as cf
import fcntl
import os
from pathlib import Path
import statistics
import tempfile
import threading
import time

MIB = 1 << 20
PACK = 8 * MIB
N = 16
ROUNDS = 5


def put(fd, data):
    view = memoryview(data)
    while view:
        n = os.write(fd, view)
        if not n:
            raise IOError("short write")
        view = view[n:]


def probe(root):
    payload = os.urandom(PACK)
    tmp = root / "temp"
    sub = root / "pack"
    tmp.mkdir()
    sub.mkdir()
    lock = root / "lock-pack"
    lock.touch()
    directory = os.open(sub, os.O_RDONLY)
    # Warm 64 files, one 128 KiB read from each in rotation.
    fds = []
    for i in range(64):
        f = os.open(root / str(i), os.O_CREAT | os.O_RDWR, 0o600)
        put(f, payload[:131072])
        fds.append(f)
    os.fsync(directory)

    def reads(snapshot):
        gate = threading.Lock()
        start = threading.Barrier(4)
        def reader(worker):
            waits = []
            start.wait()
            for j in range(2048):
                t = time.perf_counter_ns()
                with gate:
                    waits.append(time.perf_counter_ns() - t)
                    fd = fds[(j + worker) % 64]
                    scan = tuple(fds) if j % 64 == worker * 16 else ()
                    if not snapshot:
                        for f in scan:
                            os.fstat(f)
                if snapshot:
                    for f in scan:
                        os.fstat(f)
                if len(os.pread(fd, 131072, 0)) != 131072:
                    raise IOError("short read")
            return waits
        with cf.ThreadPoolExecutor(4) as ex:
            t = time.perf_counter()
            samples = sorted(v for row in ex.map(reader, range(4)) for v in row)
            return 1024 / (time.perf_counter() - t), samples[len(samples)*99//100] / 1000

    def writes(depth):
        gate = threading.Semaphore(depth)
        def writer(i):
            with gate:
                part = tmp / f"{i}.part"
                new = sub / f"{i}.new"
                t = time.perf_counter()
                with part.open("xb", buffering=0) as out:
                    fcntl.flock(out, fcntl.LOCK_EX)
                    put(out.fileno(), payload)
                    os.fsync(out.fileno())
                    with lock.open("r+b") as lk:
                        fcntl.flock(lk, fcntl.LOCK_EX)
                        if new.exists() or (sub / str(i)).exists():
                            raise FileExistsError(i)
                        part.rename(new)
                        os.fsync(directory)
                    new.rename(sub / str(i))
                return 1000 * (time.perf_counter() - t)
        with cf.ThreadPoolExecutor(4) as ex:
            t = time.perf_counter()
            lat = list(ex.map(writer, range(N)))
            speed = N * PACK / MIB / (time.perf_counter() - t)
        for i in range(N):
            (sub / str(i)).unlink()
        os.fsync(directory)
        return speed, max(lat)

    try:
        for fn, modes, other in [(reads, [False, True], "lock_p99_us"),
                                 (writes, [1, 2, 4], "max_service_ms")]:
            results = {m: [] for m in modes}
            for r in range(ROUNDS):
                order = modes[r % len(modes):] + modes[:r % len(modes)]
                for m in order:
                    results[m].append(fn(m))
            for m, vals in results.items():
                rates, tail = zip(*vals)
                print(fn.__name__, m, "MiB/s", [round(v, 1) for v in rates],
                      "median", round(statistics.median(rates), 1), other,
                      round(statistics.median(tail), 2), flush=True)
    finally:
        for fd in fds + [directory]:
            os.close(fd)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=".") as work:
        probe(Path(work))
