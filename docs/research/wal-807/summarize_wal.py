"""Run next to the archived JSON lines. No third-party dependencies."""
import json,math
from pathlib import Path
from statistics import median as med
root=Path(__file__).resolve().parent
def load(name):
    return [json.loads(line) for line in (root/name).read_text().splitlines() if line.strip()]
def pct(vals,q):
    return sorted(vals)[math.ceil(q*len(vals))-1]
def table(headers):
    print("|"+"|".join(headers)+"|")
    print("|"+"|".join(["---"]+["---:"]*(len(headers)-1))+"|")
def line(*cells):
    print("|"+"|".join(map(str,cells))+"|")
arms = ["ext4","develop","#805","#807"]
raw=load("timed.jsonl")
grid={(r["clients"],r["run"],r["depth"]):r for r in raw}
assert len(raw)==len(grid)==48
for c in [1,4]:
    runs = list(range(0,8,2 if c==1 else 1))
    for run in runs:
        group=[grid[c,run,i] for i in range(4)]
        assert sorted(r["order"] for r in group)==list(range(4))
        assert len({str(r["plan"]) for r in group})==1
        for r in group:
            assert len(r["sec"])==len(r["io"])==len(r["sync"])==len(r["labels"])==11
            assert all(len(v)==c for v in r["sync"])
            assert r["labels"][:2]==["warmup"]*2 and r["labels"][-1]=="zero"
            for j in range(2,10):
                assert r["labels"][j]==("dup" if r["plan"][j] in r["plan"][:j] else "new")
            assert r["plan"][-1]==6
    for i in range(4):
        assert sorted(grid[c,k,i]["order"] for k in runs)==sorted(list(range(4))*(len(runs)//4))
def metrics(r,kind):
    idx=[j for j,lab in enumerate(r["labels"]) if kind==lab or kind=="total"]
    m=128*len(idx)
    sec=sum(r["sec"][j] for j in idx)+(r["teardown"] if kind=="total" else 0)
    def sumio(key):
        return sum(r["io"][j][key] for j in idx)
    return [m/sec,sumio("write_bytes")/2**20/m,sumio("wchar")/2**20/m,sumio("syscw")/m,
            sumio("cpu_ms")/m,[t*1000 for j in idx for t in r["sync"][j]]]
def sample(c,kind,i):
    return [metrics(grid[c,k,i],kind) for k in range(0,8,2 if c==1 else 1)]
print("### Rates and paired changes\n")
table(["Workload","Clients",*arms,"vs develop","Wins","vs #805","Wins"])
for kind in ["new","dup","zero","total"]:
    for c in [1,4]:
        rates=[[m[0] for m in sample(c,kind,i)] for i in range(4)]
        def pairs(i):
            v=[(x/y-1)*100 for x,y in zip(rates[3],rates[i])]
            return f"{med(v):+.1f}%", f"{sum(x>0 for x in v)}/{len(v)}"
        line(kind,c,*[f"{med(v):.1f}" for v in rates],*pairs(1),*pairs(2))
for c in [4,1]:
    print(f"\n### I/O and latency with {c} client(s)\n")
    table(["Workload","Build","MiB/s range","Write ratio","wchar ratio","Writes/MiB","CPU ms/MiB","fsync p50 ms","p95 ms","p99 ms"])
    for kind in ["new","dup","zero"]:
        for i,arm in enumerate(arms):
            vals=sample(c,kind,i)
            rate=[m[0] for m in vals]
            times=[t for m in vals for t in m[-1]]
            line(kind,arm,f"{min(rate):.1f}–{max(rate):.1f}",*[f"{med(m[k] for m in vals):.3f}" for k in range(1,5)],
                 *[f"{f:.1f}" for f in (med(times),pct(times,.95),pct(times,.99))])
if (root/"diagnostic.jsonl").exists():
    print("\n### Four-client instrumentation\n")
    table(["Build","Round","Writer calls","Mean wait µs","Mean drain µs per batch*","Records/batch","Grouped batches","Max queue","Peak KiB","WAL syncs","Disk syncs","Joined","Gathers"])
    for r in sorted(load("diagnostic.jsonl"),key=lambda r:(r["depth"],r["run"])):
        q=max(r["QUEUE"],key=lambda q:q[4])
        calls,wait,hold,batches,recs,combined,peak,mem,syncs=q
        disk=r["DISKSYNC"]
        line((arms+["#805 port"])[r["depth"]],r["run"],calls,f"{wait/calls/1000:.1f}",f"{hold/batches/1000:.1f}",
             f"{recs/batches:.3f}",combined,peak,f"{mem/1024:.1f}",syncs,len(disk),sum(max(d[1]-1,0) for d in disk),max(d[2] for d in disk))
if (root/"syscalls.jsonl").exists():
    print("\n### Parsed syscalls\n")
    table(["Build","Kind","Calls","Returned MiB","Cumulative ms"])
    for i,bins in load("syscalls.jsonl"):
        for key,(n,b,t) in sorted(bins.items()):
            line(arms[i],key,n,f"{b/2**20:.1f}",f"{t*1000:.1f}")
