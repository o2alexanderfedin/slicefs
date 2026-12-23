#!/usr/bin/env python3
"""Usage: paired_s3.py SCHEDULER TEMP_DIR DEVELOP. Disposable loopback RustFS only."""
import concurrent.futures as futures
import contextlib
import boto3
from botocore.config import Config
import itertools
import json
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
SIZE = int(os.environ.get("SIZE_MIB", 64)) * M
clock = time.perf_counter


def call(*args):
    r = sp.run([BIN, *FLAGS, *args], stdout=sp.PIPE, stderr=sp.STDOUT, timeout=90)
    if r.returncode:
        raise RuntimeError((args, r.stdout[-3000:]))


@contextlib.contextmanager
def mounted(work, depth, read_only):
    mp = work / "mnt"
    mp.mkdir(exist_ok=True)
    store = STORE
    log = work / "daemon.log"
    flags = ["--read-only", "--follow-interval", "0"] if read_only else ["--gc-interval", "0"]
    env = dict(os.environ, SLICEFS_IO_MIB="96")
    with log.open("ab") as output:
        p = sp.Popen([BIN, *FLAGS, "mount", "--store", store, "--branch", "main",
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
                if read_only and os.environ.get("RANGE_PROFILE"):
                    print("MOUNT",depth,flush=True)
                yield mp
            finally:
                call("unmount", mp)
                if p.wait(timeout=90):
                    raise RuntimeError("daemon exited with error")
        except BaseException:
            print(log.read_text(errors="replace")[-3500:])
            raise


if not __debug__:
    raise RuntimeError("run without -O to enforce verification")
endpoint = "http://127.0.0.1:19000"
bucket = "slicefs-test"
client = boto3.client("s3", endpoint_url=endpoint, region_name="us-east-1",
                      config=Config(s3={"addressing_style":"path"},signature_version="s3v4",
                                    request_checksum_calculation="when_required",
                                    response_checksum_validation="when_required"))
client.create_bucket(Bucket=bucket)


def trial(work, depth, data, run, pos):
    global BIN, FLAGS, STORE
    BIN = sys.argv[1 if depth==2 else 3]
    n = len(data)
    prefix = f"r{run}-c{n}-v{depth}"
    STORE = f"s3://{bucket}/{prefix}"
    FLAGS = ["--s3-endpoint", endpoint, "--s3-path-style", "--s3-allow-http", "--local-dir", work/"local"]
    row = dict(run=run, clients=n, arm=depth, order=pos, mib=SIZE//M)
    if depth:
        seed = work/"seed"
        seed.mkdir()
        (seed/"init").write_bytes(b"seed")
        (work/"local").mkdir()
        call("store","create",STORE)
        call("seed",STORE,seed,"--name","base")
        call("root","clone",STORE,"base","--name","main")
    def target(ro):
        return mounted(work,depth,ro) if depth else contextlib.nullcontext(work)
    with futures.ThreadPoolExecutor(n) as pool:
        def timed(label,fn):
            barrier = threading.Barrier(n+1)
            def task(i):
                barrier.wait(timeout=30)
                fn(i)
            jobs = [pool.submit(task,i) for i in range(n)]
            start = clock()
            barrier.wait(timeout=30)
            for j in jobs:
                j.result()
            row[label] = clock()-start
        with target(False) as root:
            for label in ("new","dup"):
                def write(i):
                    name = f"{label}{i}"
                    if not depth:
                        client.put_object(Bucket=bucket,Key=f"{prefix}/{name}",Body=data[i])
                    else:
                        with (root/name).open("xb",buffering=0) as f:
                            for off in range(0,len(data[i]),M):
                                assert f.write(memoryview(data[i])[off:off+M])==M
                            os.fsync(f.fileno())
                timed(label,write)
            start = clock()
        row["teardown"] = clock()-start if depth else 0
        row["publish"] = row["new"]+row["dup"]+row["teardown"]
        if depth:
            FLAGS[-1] = work/"fresh"
            FLAGS[-1].mkdir()
        if depth:
            (work/"daemon.log").write_text("")
        with target(True) as root:
            buf = [bytearray(len(d)) for d in data]
            for label in ("new","dup"):
                def read(i):
                    name = f"{label}{i}"
                    if not depth:
                        with contextlib.closing(client.get_object(Bucket=bucket,Key=f"{prefix}/{name}")["Body"]) as f:
                            for off in range(0,len(data[i]),M):
                                buf[i][off:off+M]=f.read(M)
                            assert not f.read(1)
                    else:
                        with (root/name).open("rb",buffering=0) as f:
                            for off in range(0,len(data[i]),M):
                                assert f.readinto(memoryview(buf[i])[off:off+M])==M
                            assert not f.read(1)
                for dest in buf:
                    dest[:] = bytes(len(dest))
                timed("read_"+label,read)
                assert buf==data
    if os.environ.get("RANGE_PROFILE"):
        from collections import Counter
        lines=(work/"daemon.log").read_text().splitlines()
        calls=[int(l.split()[1]) for l in lines if l.startswith("RANGE ")]
        row.update(ranges=len(calls),small=calls.count(38),bytes=sum(calls))
        print("PROFILE",json.dumps(row),flush=True)
    else:
        print("S3ROW",json.dumps(row),flush=True)


orders = list(itertools.permutations([0,1,2]))
for k in range(RUNS):
    for n in (1,4):
        rng = random.Random(804000+k*10+n)
        data = [rng.randbytes(SIZE//n) for i in range(n)]
        for pos,depth in enumerate(orders[(k+n)%6]):
            with tempfile.TemporaryDirectory(dir=sys.argv[2]) as tmp:
                trial(Path(tmp),depth,data,k,pos)
print("VERIFIED", RUNS*6)

os.environ["RANGE_PROFILE"]="1"
for n in (1,4):
    rng=random.Random(804000+n)
    data=[rng.randbytes(SIZE//n) for i in range(n)]
    for arm in (1,2):
        with tempfile.TemporaryDirectory(dir=sys.argv[2]) as tmp:
            trial(Path(tmp),arm,data,99,0)
