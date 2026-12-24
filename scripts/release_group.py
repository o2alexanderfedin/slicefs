#!/usr/bin/env python3
"""Linux ext4, python3 checkpoints.py PATCH TMPDIR DEVELOP. Uses disposable stores only."""
if not __debug__:
    raise SystemExit("assertions required")

import concurrent.futures as futures
import contextlib
import ctypes
import shutil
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
    flags = ["--read-only", "--follow-interval", "0"] if read_only else ["--gc-interval", "0","--commit-interval","0"]
    env = dict(os.environ, SLICEFS_CHECKPOINT_FSYNC="1" if depth==2 else "0", SLICEFS_IO_MIB="0", SLICEFS_DISK_WRITERS="1", SLICEFS_DISK_MIB="64")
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
                global PID, DAEMON
                DAEMON = p
                PID = p.pid
                yield mp
            finally:
                if p.poll() in (-9,87):
                    sp.run([shutil.which("fusermount3") or "fusermount","-uz",mp],check=True)
                else:
                    call("unmount", mp)
                if p.wait(timeout=90) not in (0,-9,87):
                    raise RuntimeError("daemon exited with error")
        except BaseException:
            print(log.read_text(errors="replace")[-3500:])
            raise


@contextlib.contextmanager
def doomed(path):
    f=path.open("xb",buffering=0)
    try:
        yield f
    finally:
        try:
            f.close()
        except OSError as e:
            import errno
            if DAEMON.poll() not in (-9,87) or e.errno not in (errno.ENOTCONN,errno.EIO,errno.ECONNABORTED):
                raise


def setup(work):
    seed=work/"seed"
    seed.mkdir()
    (seed/"init").write_bytes(b"seed")
    store=work/"store"
    call("store","create",store)
    call("seed",store,seed,"--name","base")
    call("root","clone",store,"base","--name","main")
    return store


def kill():
    DAEMON.kill()
    assert DAEMON.wait(timeout=30)==-9



def run(work,point):
    setup(work)
    data=random.Random(77).randbytes(24*M)
    fragment=b'overlay'*20000
    os.environ['CUT_PROBE']=point
    with mounted(work,2,False) as root:
        with doomed((root/"big")) as f:
            assert f.write(data)==len(data)
            if point=="overlay":
                f.seek(512)
                assert f.write(fragment)==len(fragment)
                data=data[:512]+fragment+data[512+len(fragment):]
            try:
                os.fsync(f.fileno())
            except OSError:
                assert point in ('before','after')
                assert DAEMON.wait(timeout=20)==87
            else:
                assert point in ("overlay","complete")
                kill()
    del os.environ['CUT_PROBE']
    with mounted(work,1,False) as root:
        assert (root/"big").read_bytes()==data
        with doomed((root/"more")) as f:
            assert f.write(b"more")==4
            kill()
    with mounted(work,1,False) as root:
        assert (root/"big").read_bytes()==data
        assert (root/"more").read_bytes()==b"more"
    print("PASS",point)

for point in ("complete","overlay","before","after"):
    with tempfile.TemporaryDirectory(dir=sys.argv[2]) as td:
        run(Path(td),point)

def crash(work,short):
    store=setup(work)
    data=random.Random(892).randbytes(24*M)
    with mounted(work,2,False) as root:
        log=max((p for p in store.rglob("journal") if p.is_file()),key=lambda p:p.stat().st_mtime_ns)
        before=log.read_bytes()
        with doomed((root/"base-data")) as f:
            assert f.write(data)==len(data)
            if short:
                os.fsync(f.fileno())
                assert log.stat().st_size < M,log.stat().st_size
            kill()
    if short:
        # Model the old, short valid file after a durable head survived.
        with log.open("wb") as f:
            f.write(before)
            f.flush()
            os.fsync(f.fileno())
    with mounted(work,1,False) as root:
        assert (root/"base-data").read_bytes()==data
        with doomed((root/"next")) as f:
            assert f.write(b"after")==5
            kill()
    with mounted(work,1,False) as root:
        assert (root/"base-data").read_bytes()==data
        assert (root/"next").read_bytes()==b"after"
    print("RECOVERED",short,flush=True)



for short in (False,True):
    with tempfile.TemporaryDirectory(dir=sys.argv[2]) as td:
        crash(Path(td),short)

def concurrent(work):
    setup(work)
    data=[random.Random(117+i).randbytes(12*M) for i in range(4)]
    gate=threading.Barrier(4)
    with mounted(work,2,False) as root:
        with contextlib.ExitStack() as stack:
            files=[stack.enter_context(doomed(root/f"c{i}")) for i in range(4)]
            def write(i):
                f=files[i]
                assert f.write(data[i])==len(data[i])
                gate.wait(timeout=60)
                os.fsync(f.fileno())
            with futures.ThreadPoolExecutor(4) as pool:
                list(pool.map(write,range(4)))
            kill()
    with mounted(work,1,False) as root:
        for i in range(4):
            assert (root/f"c{i}").read_bytes()==data[i]
    print("PASS concurrent",flush=True)

with tempfile.TemporaryDirectory(dir=sys.argv[2]) as td:
    concurrent(Path(td))
def failed(work):
    import errno
    setup(work)
    os.environ['CUT_PROBE']='failed'
    data=[random.Random(117+i).randbytes(12*M) for i in range(4)]
    gate=threading.Barrier(4)
    with mounted(work,2,False) as root:
        with contextlib.ExitStack() as stack:
            files=[stack.enter_context(doomed(root/f"c{i}")) for i in range(4)]
            def write(i):
                f=files[i]
                assert f.write(data[i])==len(data[i])
                gate.wait(timeout=60)
                try:
                    os.fsync(f.fileno())
                except OSError as e:
                    assert e.errno==errno.EIO
                else:
                    raise AssertionError("failed group acknowledged")
            with futures.ThreadPoolExecutor(4) as pool:
                list(pool.map(write,range(4)))
            kill()
    del os.environ['CUT_PROBE']
    trace=(work/"daemon.log").read_text()
    assert trace.count("JOINED_FOLLOWER")==3,trace[-2000:]
    with mounted(work,1,False) as root:
        for i in range(4):
            assert (root/f"c{i}").read_bytes()==data[i]
    print("PASS shared EIO and recovery",flush=True)

with tempfile.TemporaryDirectory(dir=sys.argv[2]) as td:
    failed(Path(td))
