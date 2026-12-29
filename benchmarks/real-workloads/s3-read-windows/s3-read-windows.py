import hashlib, json, os, subprocess, sys, time
from pathlib import Path
mnt, fixture, audit, trace = map(Path,sys.argv[1:])
paths=["bin/go","src/runtime/runtime.h"]
# use a known actual header from the same SDK (fallback not allowed).
if not (fixture/paths[1]).is_file(): paths[1]="src/runtime/textflag.h"
assert (fixture/paths[1]).is_file()
def counters():
    with audit.open() as f: n=sum(1 for _ in f)
    with trace.open() as f: reads=sum("[FUSE] read: ENTRY" in l for l in f)
    return n,reads
def digest(fd,n):
    h=hashlib.sha256(); count=0
    while count<n:
        b=os.read(fd,min(1024*1024,n-count))
        if not b:break
        h.update(b);count+=len(b)
    assert count==n,(count,n)
    return h.hexdigest()
rows=[]
for path in paths:
    src=fixture/path; expected=hashlib.file_digest(src.open("rb"),"sha256").hexdigest(); n=src.stat().st_size
    fd=None
    for phase in ("first","same_fd","fresh_process"):
        before= counters(); t0=time.time_ns(); m0=time.monotonic_ns()
        if phase=="first":
            fd=os.open(mnt/path,os.O_RDONLY); got=digest(fd,n)
        elif phase=="same_fd":
            os.lseek(fd,0,os.SEEK_SET); got=digest(fd,n); os.close(fd);fd=None
        else:
            got=subprocess.check_output([sys.executable,"-c","import hashlib,sys; print(hashlib.file_digest(open(sys.argv[1],'rb'),'sha256').hexdigest())",str(mnt/path)],text=True).strip()
        elapsed=time.monotonic_ns()-m0; t1=time.time_ns(); after=counters()
        assert got==expected,(path,phase)
        rows.append(dict(path_class="executable" if path==paths[0] else "header",phase=phase,bytes=n,sha256=got,elapsed_ns=elapsed,t0=t0,t1=t1,gateway_record_delta=after[0]-before[0],fuse_read_callbacks=after[1]-before[1]))
print(json.dumps(rows))
