#!/usr/bin/env python3
"""Real SDK delivery via isolated VersityGW S3; loopback TCP bytes, not cloud latency."""
import socket, threading, select, hashlib, json, os, pathlib, platform, resource, shutil, stat, subprocess, time
from statistics import median

W=pathlib.Path(os.environ["WORKROOT"]).resolve()
assert W.name.startswith("slicefs-real-workloads.") and W.parent==pathlib.Path("/tmp")
L=W/"logs"; L.mkdir(exist_ok=True)
D=W/"downloads"; D.mkdir()
T=W/"tools"; T.mkdir()
F=W/"fixtures"; F.mkdir()
CURRENT=W/"current"; CURRENT.mkdir()
GO=CURRENT/"go"
VERSIONS=["1.23.5","1.23.6","1.23.7"]
GO_SHA={
 "1.23.5":"cbcad4a6482107c7c7926df1608106c189417163428200ce357695cc7e01d091",
 "1.23.6":"9379441ea310de000f33a4dc767bd966e72ab2826270e038e78b2c53c2e7802d",
 "1.23.7":"4741525e69841f2e22f9992af25df0c1112b07501f61f741c12c6389fcb119f3",
}
SLICE_SHA={
 "2.9.2":"e355a080bf06cc561801b358a1b955a550b63746c178173332b95756e09c7a5b",
}
RESTIC_SHA="0ccd9fa7885074a24603b051e01bf9bd8b5e45d6a1791e9d9887e9e9372107f7"
assert platform.system()=="Linux" and platform.machine()=="x86_64", "pin platform; do not silently substitute other builds"
assert shutil.disk_usage(W).free>=8*1024**3, "need 8 GiB isolated scratch capacity"
env=os.environ.copy()
for k in list(env):
    if k.startswith(("SLICEFS_","RESTIC_","AWS_")): env.pop(k)
env.update({"GOMAXPROCS":"2","LC_ALL":"C","TZ":"UTC"})
def digest(p):
    h=hashlib.sha256()
    with open(p,"rb") as f:
        for b in iter(lambda:f.read(1024*1024), b""): h.update(b)
    return h.hexdigest()
def download(url, filename, sha):
    p=D/filename
    subprocess.run(["curl","--fail","--silent","--show-error","--location","--proto","=https","--proto-redir","=https","--max-time","240","--retry","2","-o",str(p),url],check=True,env=env)
    assert digest(p)==sha, f"pinned checksum mismatch: {filename}"
    print("VERIFIED_DOWNLOAD",filename,p.stat().st_size,sha,flush=True)
    return p
def cmd(args, **kwargs):
    return subprocess.run([str(a) for a in args], check=True, env=env, **kwargs)
def fsync_file_and_parent(path):
    with open(path,"rb") as f: os.fsync(f.fileno())
    fd=os.open(path.parent,os.O_DIRECTORY)
    try: os.fsync(fd)
    finally: os.close(fd)
def manifest(root):
    """Strict relative paths, type, mode, size/hash, symlink text, empty directories.
    UID/GID/mtime/xattrs and hard-link equivalence not qualified by this fixture."""
    result={}
    for base, dirs, files in os.walk(root,followlinks=False):
        for name in sorted(dirs+files):
            p=pathlib.Path(base)/name
            s=p.lstat(); rel=str(p.relative_to(root))
            mode=stat.S_IMODE(s.st_mode)
            if stat.S_ISLNK(s.st_mode): item=["symlink",os.readlink(p)]
            elif stat.S_ISREG(s.st_mode): item=["file",mode,s.st_size,digest(p)]
            elif stat.S_ISDIR(s.st_mode): item=["dir",mode]
            else: raise ValueError(f"Unsupported fixture object: {rel}")
            result[rel]=item
    return result
def stored(p):
    if not p.exists(): return (0,0)
    a=int(cmd(["du","-sb",p],capture_output=True,text=True).stdout.split()[0])
    b=int(cmd(["du","-sB1",p],capture_output=True,text=True).stdout.split()[0])
    return a,b
def used_cpu():
    r=resource.getrusage(resource.RUSAGE_CHILDREN)
    return r.ru_utime+r.ru_stime
def timed(args,name,finalize=None,extra_env=None):
    start=time.monotonic(); cpu=used_cpu()
    p=L/(name+".log")
    with open(p,"wb") as out, open(L/(name+".err"),"wb") as err:
        subprocess.run([str(a) for a in args],env=env| (extra_env or {}),stdout=out,stderr=err,check=True)
    if finalize: finalize()
    return time.monotonic()-start,used_cpu()-cpu,p

EXPECTED={}
for v in VERSIONS:
    p=download(f"https://go.dev/dl/go{v}.linux-amd64.tar.gz",f"go{v}.linux-amd64.tar.gz",GO_SHA[v])
    d=F/v; d.mkdir()
    cmd(["tar","-xzf",p,"-C",d])
    assert (d/"go"/"bin"/"go").is_file()
    expected=manifest(d/"go")
    EXPECTED[v]=expected
    (L/f"fixture-{v}.json").write_text(json.dumps(expected,sort_keys=True))
    print("FIXTURE",v,len(expected),sum(x[2] for x in expected.values() if x[0]=="file"),flush=True)
BIN={}
for v,h in SLICE_SHA.items():
    asset=f"slicefs-v{v}-linux-x86_64-gnu.tar.gz"
    p=download(f"https://github.com/o2alexanderfedin/slicefs/releases/download/v{v}/{asset}",asset,h)
    d=T/v; d.mkdir(); cmd(["tar","-xzf",p,"-C",d])
    matches=[x for x in d.rglob("slicefs") if x.is_file() and os.access(x,os.X_OK)]
    assert len(matches)==1,matches
    BIN[v]=matches[0]
    print("SLIC EFS",v,cmd([BIN[v],"--version"],capture_output=True,text=True).stdout.strip(),flush=True)

# Actual S3 gateway from a verified OCI digest, extracted without Docker or privileges.
gateway=T/"versitygw"
extract=pathlib.Path(__file__).with_name("extract-s3-emulator.py")
cmd(["python3",extract,"versity/versitygw","sha256:8319a530d08d537426e2f855bae5280709795dc73a3f0c347973ef915d6343c5","versitygw",gateway])
credentials={"ROOT_ACCESS_KEY":"sdk-test-access","ROOT_SECRET_KEY":"sdk-test-secret"}
env.update({"AWS_ACCESS_KEY_ID":credentials["ROOT_ACCESS_KEY"],"AWS_SECRET_ACCESS_KEY":credentials["ROOT_SECRET_KEY"],
    "AWS_REGION":"us-east-1","AWS_DEFAULT_REGION":"us-east-1","AWS_EC2_METADATA_DISABLED":"true","NO_PROXY":"127.0.0.1,localhost","no_proxy":"127.0.0.1,localhost"})
def fresh_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1",0))
        return s.getsockname()[1]
port=fresh_port()
data=W/"gateway-data";data.mkdir()
gwlog=open(L/"versitygw.log","wb")
gw=subprocess.Popen([str(gateway),"--port",f"127.0.0.1:{port}","posix",str(data)],env=env|credentials,stdout=gwlog,stderr=gwlog)
# Transparent bidirectional TCP proxy: no HTTP rewriting, count actual application-stream
# bytes including HTTP headers, retries, request and response payloads. Excludes TCP/IP framing.
class Meter:
    def __init__(self, dest):
        self.dest=dest; self.s=socket.socket(); self.s.bind(("127.0.0.1",0)); self.s.listen(128)
        self.port=self.s.getsockname()[1]; self.lock=threading.Lock(); self.totals=[0,0]; self.active=0; self.failure=[]
        threading.Thread(target=self.accept,daemon=True).start()
    def accept(self):
        while True:
            try: client,_=self.s.accept()
            except OSError: return
            with self.lock: self.active+=1
            threading.Thread(target=self.forward,args=(client,),daemon=True).start()
    def forward(self,cl):
        sv=None
        try:
            sv=socket.create_connection(("127.0.0.1",self.dest),timeout=30)
            sv.settimeout(None)
            endpoints=[cl,sv]; reading=set(endpoints)
            while reading:
                ready,_,_=select.select(list(reading),[],[],300)
                if not ready: raise TimeoutError("idle proxy socket")
                for src in ready:
                    dst=sv if src is cl else cl; direction=0 if src is cl else 1
                    block=src.recv(65536)
                    if not block:
                        reading.remove(src)
                        try: dst.shutdown(socket.SHUT_WR)
                        except OSError: pass
                        continue
                    dst.sendall(block)
                    with self.lock: self.totals[direction]+=len(block)
        except (ConnectionResetError,BrokenPipeError) as e:
            # Do not silently count incomplete responses as successful: retain evidence.
            with self.lock: self.failure.append(str(e))
        except Exception as e:
            with self.lock: self.failure.append(repr(e))
        finally:
            cl.close()
            if sv: sv.close()
            with self.lock: self.active-=1
    def snapshot(self):
        deadline=time.monotonic()+30
        while time.monotonic()<deadline:
            with self.lock:
                if self.active==0:
                    assert not self.failure, self.failure
                    return tuple(self.totals)
            time.sleep(.025)
        raise TimeoutError("proxy did not drain after client exited")
meter=None
rows=[]
def add(row):
    rows.append(row)
    with open(L/"measurements.jsonl","a") as f: f.write(json.dumps(row,sort_keys=True)+"\n")
    print("MEASUREMENT",json.dumps(row,sort_keys=True),flush=True)
def verify(output,v):
    m=manifest(output)
    if m!=EXPECTED[v]:
        exp=EXPECTED[v]
        diff=[(k,exp.get(k),m.get(k)) for k in sorted(set(m)|set(exp)) if m.get(k)!=exp.get(k)]
        (L/"parity-failure.json").write_text(json.dumps(diff[:100],indent=2))
        raise AssertionError(f"{v}: restored manifest mismatch; {len(diff)} differences")
    return len(m)
try:
    for _ in range(100):
        assert gw.poll() is None, "VersityGW exited early"
        try:
            with socket.create_connection(("127.0.0.1",port),timeout=.5): break
        except OSError: time.sleep(.1)
    else: raise RuntimeError("VersityGW startup timeout")
    meter=Meter(port)
    endpoint=f"http://127.0.0.1:{meter.port}"
    curl=["curl","--fail","--silent","--show-error","--noproxy","*","--max-time","600",
          "--aws-sigv4","aws:amz:us-east-1:s3","--user",credentials["ROOT_ACCESS_KEY"]+":"+credentials["ROOT_SECRET_KEY"]]
    exe=BIN["2.9.2"]
    def cli(local):
        local.mkdir(exist_ok=True)
        return [exe,"--s3-endpoint",endpoint,"--s3-path-style","--s3-region","us-east-1","--local-dir",local]
    def measurement(args, name, finalize=None):
        before=meter.snapshot()
        t,c,p=timed(args,name,finalize)
        after=meter.snapshot()
        return dict(seconds=t,cpu_seconds=c,client_to_s3_stream_bytes=after[0]-before[0],
                    s3_to_client_stream_bytes=after[1]-before[1])
    for rnd in range(4):
        for offset in range(2):
            arm=["slicefs-2.9.2","prebuilt-tar.gz"][(offset+rnd)%2]
            trial=W/f"trial-{rnd}-{offset}";trial.mkdir()
            bucket=f"sdk-{rnd}-{offset}"
            cmd(curl+["-X","PUT",endpoint+"/"+bucket],capture_output=True)
            meter.snapshot()
            repo="s3://"+bucket+"/store"
            publisher=cli(trial/"publisher")
            if arm.startswith("slicefs"):
                cmd(publisher+["store","create",repo],capture_output=True);meter.snapshot()
            previous=[]
            for v in VERSIONS:
                if arm.startswith("slicefs"):
                    args=publisher+["seed","--tar-view","--jobs","2","--name",v]
                    for old in reversed(previous):args+=["--dedup-from",old]
                    args +=[repo,F/v/"go"]
                else:
                    # Same official already compressed SDK package, no artificial recompression cost.
                    args=curl+["-T",D/f"go{v}.linux-amd64.tar.gz",endpoint+"/"+bucket+"/"+v+".tar.gz"]
                r=measurement(args,f"{rnd}-{arm}-{v}-publish")
                add(dict(round=rnd,position=offset,arm=arm,phase="publish",version=v,**r))
                previous.append(v)
            # Every delivery starts with an empty output tree. The client local-dir is
            # retained across version switches; this does not preserve extracted trees.
            client=cli(trial/"client")
            for ri,v in enumerate([VERSIONS[0],VERSIONS[1],VERSIONS[2],VERSIONS[0]]):
                output=trial/f"restore-{ri}";output.mkdir()
                if arm.startswith("slicefs"):
                    args=["bash","-c",'set -euo pipefail; out="$1"; shift; "$@" | tar -xf - -C "$out"',"_",output]+client+["root","tar",repo,v]
                else:
                    args=["bash","-c",'set -euo pipefail; out="$1"; shift; "$@" | tar -xzf - --strip-components=1 -C "$out"',"_",output]+curl+[endpoint+"/"+bucket+"/"+v+".tar.gz"]
                def ready():
                    result=cmd([output/"bin"/"go","version"],capture_output=True,text=True).stdout.strip()
                    assert result==f"go version go{v} linux/amd64",result
                r=measurement(args,f"{rnd}-{arm}-{v}-deliver-{ri}",ready)
                count=verify(output,v)
                add(dict(round=rnd,position=offset,arm=arm,phase="delivery",version=v,delivery_sequence=ri,verified_paths=count,**r))
                shutil.rmtree(output)
            ar,alloc=stored(data/bucket)
            print("BUCKET_STORAGE",json.dumps(dict(round=rnd,arm=arm,apparent_bytes=ar,allocated_bytes=alloc)),flush=True)
            shutil.rmtree(trial)
            print("ARM_PASS",rnd,arm,flush=True)
    assert len(rows)==56,len(rows)
    groups={}
    for row in rows:
        k=(row["arm"],row["phase"],row["version"],row.get("delivery_sequence",-1))
        groups.setdefault(k,[]).append(row)
    summary=[]
    for key,group in sorted(groups.items()):
        assert len(group)==4,(key,len(group))
        out=dict(zip(["arm","phase","version","delivery_sequence"],key))
        for f in ("seconds","cpu_seconds","client_to_s3_stream_bytes","s3_to_client_stream_bytes"):
            vals=[x[f] for x in group];out[f+"_median"]=median(vals);out[f+"_min"]=min(vals);out[f+"_max"]=max(vals)
        summary.append(out)
    (L/"summary.json").write_text(json.dumps(summary,indent=2,sort_keys=True))
    print("ALL_PASS",len(rows),"measurements",flush=True)
finally:
    if meter: meter.s.close()
    gw.terminate()
    try: gw.wait(timeout=10)
    except subprocess.TimeoutExpired: gw.kill();gw.wait()
    gwlog.close()
