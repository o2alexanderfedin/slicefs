#!/usr/bin/env python3
"""Real public SDK artifact retention + full restore benchmark; local disk only."""
import bz2, csv, hashlib, json, os, pathlib, platform, resource, shutil, stat, subprocess, time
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
 "2.8.0":"313553753740811f5f33c87a1368ecf1be2509b9644def732650a46b9d562cc6",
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
asset="restic_0.20.0_linux_amd64.bz2"
p=download("https://github.com/restic/restic/releases/download/v0.20.0/"+asset,asset,RESTIC_SHA)
RESTIC=T/"restic"; RESTIC.write_bytes(bz2.decompress(p.read_bytes())); RESTIC.chmod(0o700)
print(cmd([RESTIC,"version"],capture_output=True,text=True).stdout,flush=True)
# This generated password protects only scratch test repository; never log it.
pw=W/"restic-test-password"; pw.write_text(os.urandom(24).hex()); pw.chmod(0o600)
env["RESTIC_PASSWORD_FILE"]=str(pw)
ARMS=["slice-2.8.0","slice-2.9.2","tar-gzip","restic-0.20.0"]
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
        raise AssertionError(f"{v}: restored manifest mismatch; {len(diff)} differences, first {diff[:2]}")
    assert (output/"bin"/"go").is_file()
    return len(m)
# Four-arm Latin square to spread ordering effects. Fresh stores and no
# host cache flush. This is process-cold, OS cache unspecified.
for rnd in range(4):
    for offset in range(4):
        arm=ARMS[(offset+rnd)%4]; trial=W/f"trial-{rnd}-{arm}"; trial.mkdir()
        repo=trial/"repository"; cache=trial/"cache"
        r_env={"RESTIC_CACHE_DIR":str(cache)}
        is_slice=arm.startswith("slice-")
        if is_slice:
            exe=BIN[arm.removeprefix("slice-")]
            cmd([exe,"store","create",repo])
        elif arm.startswith("restic"):
            cmd([RESTIC,"-r",repo,"init"],capture_output=True)
        else:
            repo.mkdir()
        previous=[]; snapshots={}
        for v in VERSIONS:
            (F/v/"go").rename(GO)
            try:
                before,ab=stored(repo)
                if is_slice:
                    args=[exe,"seed","--tar-view","--jobs","2","--name",v]
                    for old in reversed(previous): args+=["--dedup-from",old]
                    args +=[repo,GO]
                    final=None
                elif arm.startswith("restic"):
                    args=[RESTIC,"-r",repo,"--json","backup","--read-concurrency","2","--host","sdk-benchmark","--tag",v,GO]
                    final=None
                else:
                    archive=repo/(v+".tar.gz")
                    args=["tar","-czf",archive,"-C",GO,"."]
                    final=lambda:fsync_file_and_parent(archive)
                t,c,log=timed(args,f"{rnd}-{arm}-{v}-ingest",final,r_env if arm.startswith("restic") else None)
                if arm.startswith("restic"):
                    messages=[json.loads(s) for s in log.read_text().splitlines() if s.startswith("{")]
                    snapshot=[m["snapshot_id"] for m in messages if m.get("message_type")=="summary" and m.get("snapshot_id")]
                    assert len(snapshot)==1,"restic backup must produce exactly one snapshot"
                    snapshots[v]=snapshot[0]
                after,aa=stored(repo); ca,cb=stored(cache)
                add(dict(round=rnd,position=offset,arm=arm,phase="ingest",version=v,seconds=t,cpu_seconds=c,
                    repository_apparent_bytes=after,repository_allocated_bytes=aa,
                    apparent_delta=after-before,allocated_delta=aa-ab,cache_apparent_bytes=ca,cache_allocated_bytes=cb,
                    fixture_logical_bytes=sum(x[2] for x in EXPECTED[v].values() if x[0]=="file")))
                previous.append(v)
            finally: GO.rename(F/v/"go")
        # Restore newest, older, newest again to exercise a rollback/re-activation.
        for ri,v in enumerate([VERSIONS[-1],VERSIONS[0],VERSIONS[-1],VERSIONS[1]]):
            output=trial/f"restore-{ri}"; output.mkdir()
            if is_slice:
                args=["bash","-c",'set -euo pipefail; "$1" root tar "$2" "$3" | tar -xf - -C "$4"',"_",exe,repo,v,output]
            elif arm.startswith("restic"):
                # Snapshot path is exactly the stable absolute source directory.
                args=[RESTIC,"-r",repo,"restore",snapshots[v]+":"+str(GO),"--target",output]
            else: args=["tar","-xzf",repo/(v+".tar.gz"),"-C",output]
            t,c,_=timed(args,f"{rnd}-{arm}-{v}-restore-{ri}",extra_env=r_env if arm.startswith("restic") else None)
            count=verify(output,v)
            ar,alloc=stored(output)
            add(dict(round=rnd,position=offset,arm=arm,phase="restore",version=v,restore_sequence=ri,seconds=t,cpu_seconds=c,
                verified_paths=count,restore_apparent_bytes=ar,restore_allocated_bytes=alloc))
            shutil.rmtree(output)
        shutil.rmtree(trial)
        print("ARM_PASS",rnd,arm,flush=True)
# Median, min and max; four rounds are too few for percentile claims.
summary=[]
groups={}
for row in rows:
    k=(row["arm"],row["phase"],row["version"],row.get("restore_sequence",-1))
    groups.setdefault(k,[]).append(row)
for key,group in sorted(groups.items()):
    assert len(group)==4, (key,len(group))
    out=dict(zip(["arm","phase","version","restore_sequence"],key))
    for f in group[0]:
        if f in ("round","position","arm","phase","version","restore_sequence"): continue
        values=[x[f] for x in group]
        out[f+"_median"]=median(values)
        if f in ("seconds","cpu_seconds"): out[f+"_min"]=min(values); out[f+"_max"]=max(values)
    summary.append(out)
(L/"summary.json").write_text(json.dumps(summary,indent=2,sort_keys=True))
print("ALL_PASS",len(rows),"measurements",flush=True)
