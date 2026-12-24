#!/usr/bin/env python3
"""Five-way local checkpoint controls. Use the accompanying workflow."""
if not __debug__:
    raise SystemExit("assertions required")

import concurrent.futures as futures
import contextlib
import struct
import re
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
    env = dict(os.environ, COUNT_FILE=host, SLICEFS_CHECKPOINT_OVERLAP="1" if depth==4 else "0", SLICEFS_CHECKPOINT_FSYNC="1" if depth>=2 else "0", SLICEFS_IO_MIB="0", SLICEFS_DISK_WRITERS="1", SLICEFS_DISK_MIB="64")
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
                if p.poll()==-9:
                    sp.run([shutil.which("fusermount3") or "fusermount","-uz",mp],check=True)
                else:
                    call("unmount", mp)
                if p.wait(timeout=90) not in (0,-9):
                    raise RuntimeError("daemon exited with error")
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
    if run % 2:
        plan = [0,1,0,2,3,1,2,4,5,3]
        labels = ["warmup","warmup","dup","new","new","dup","dup","new","new","dup"]

    chunk = 128*M//clients
    result = dict(run=run, order=position, clients=clients, depth=depth,
                  plan=plan, labels=labels, sec=[], syncmax=[], sync=[], io=[], disk=[], journal=[])
    def sectors():
        dev=os.stat(work).st_dev
        stat=Path(f"/sys/dev/block/{os.major(dev)}:{os.minor(dev)}/stat")
        return int(stat.read_text().split()[6])*512 if stat.exists() else 0
    dev=os.stat(work).st_dev
    node=Path(f"/sys/dev/block/{os.major(dev)}:{os.minor(dev)}").resolve()
    parent=node.parent if (node/"partition").exists() else node
    def snapshot():
        v=struct.unpack("=4Q", Path(host if depth else os.environ["COUNT_FILE"]).read_bytes()[:32])
        stats=(parent/"stat").read_text().split()
        return [*v,int(stats[15]) if len(stats)>=17 else -1]
    def diff(old):
        return [x-y for x,y in zip(snapshot(),old)]
    result["calls"]=[]
    result["block"]=str(parent)
    result["commits"]=[]
    result["gates"]=[]
    def gates():
        if not depth: return []
        return [[int(a),int(b),int(c)] for a,b,c in re.findall(rb"815gate (\d+) (\d+) (\d+)",(work/"daemon.log").read_bytes())]
    def commits():
        return (work/"daemon.log").read_bytes().count(b"[commit-cut] finish_ms=") if depth else 0
    with futures.ThreadPoolExecutor(clients) as pool:
        with target(False) as root:
            os.sync()
            initial=sectors()
            baseline=snapshot()
            if run==0: print("BLOCK",parent,(parent/"stat").read_text().strip())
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
                startcalls=snapshot()
                pubs=commits()
                first=len(gates())
                sector=sectors()
                before = counters(depth)
                t = clock()
                group.wait(timeout=30)
                times = [j.result() for j in jobs]
                result["sec"].append(round(clock()-t,7))
                result["io"].append(delta(depth,before))
                result["disk"].append(sectors()-sector)
                result["calls"].append(diff(startcalls))
                result["commits"].append(commits()-pubs)
                result["gates"].append(gates()[first:])
                result["journal"].append(sum(p.stat().st_size for p in store.rglob("journal") if p.is_file()) if depth else 0)
                result["sync"].append(times)
                result["syncmax"].append(round(max(times),7))
            result["hwm_kib"]=int(re.search(r"VmHWM:\s+(\d+)",Path(f"/proc/{PID if depth else os.getpid()}/status").read_text()).group(1))
            finish = clock()
        result["teardown"] = round(clock()-finish,7)
    os.sync()
    result["allcalls"]=diff(baseline)
    result["device"]=sectors()-initial
    with target(True) as root:
        buf = bytearray(chunk)
        reading=clock()
        for step,idx in enumerate(plan):
            for i in range(clients):
                with (root / f"p{step}-{i}").open("rb",buffering=0) as f:
                    assert f.readinto(buf)==chunk and f.read(1)==b""
                    assert buf == memoryview(corpus[idx])[i*chunk:(i+1)*chunk]
        result["verify_s"]=clock()-reading
    if depth:
        start=clock()
        call("gc",store)
        result["gc_s"]=clock()-start
        with target(True) as root:
            for step,idx in enumerate(plan):
                for i in range(clients):
                    assert (root/f"p{step}-{i}").read_bytes()==memoryview(corpus[idx])[i*chunk:(i+1)*chunk]
    print("STREAMROW",json.dumps(result,separators=(",",":")),flush=True)




def main():
    global BIN, host
    binaries=[None,*[str(Path(p).resolve()) for p in sys.argv[2:6]]]
    with tempfile.NamedTemporaryFile(dir="/dev/shm") as f:
        host=f.name
        os.ftruncate(f.fileno(),4096)
        for run in range(int(os.getenv("ROUNDS","10"))):
            for clients in (1,4):
                rng=random.Random(8031000+10*run+clients)
                corpus=[rng.randbytes(128*M) for _ in range(6)]
                order=[(x+run//2)%5 for x in (0,1,4,2,3)]
                if (run%2) != (clients==4):
                    order.reverse()
                for pos,depth in enumerate(order):
                    BIN=binaries[depth]
                    with tempfile.TemporaryDirectory(dir=sys.argv[1]) as tmp:
                        stream(Path(tmp),depth,clients,corpus,run,pos)
                del corpus
    print("VERIFIED",flush=True)

if __name__=="__main__":
    main()
