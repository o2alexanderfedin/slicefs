"""Usage: python3 summarize_io.py file.jsonl. One PAIRROW or STREAMROW JSON object per line."""
from statistics import median
import sys, json
from collections import Counter

rows = [json.loads(l) for l in open(sys.argv[1])]
arms = sorted(set(r["depth"] for r in rows))
names = ["ext4", "#803", "#804"] if len(arms)==3 else ["ext4", "develop", "#804", "#801"]
n = 6 if len(arms)==3 else 4
assert arms == list(range(len(names)))
assert len(rows)==n*len(arms)*4
samples = {}
for r in rows:
    stream = "labels" in r
    a = r["depth"]
    count = r["clients"]
    k = r["run"] if stream else r["round"]-1
    assert 0<=k<n and count in (1,4)
    key = (stream,count,k,a)
    assert key not in samples
    samples[key]=r
    if stream:
        assert Counter(r["labels"]) == {"warmup":2,"new":4,"dup":4}
        assert len(r["io"])==len(r["sec"])==len(r["syncmax"])==10
        for i,label in enumerate(r["labels"][2:],2):
            assert (r["plan"][i] in r["plan"][:i]) == (label=="dup")
    else:
        assert r["block"]==1048576 and r["mib"]==256
for stream in (False,True):
    for count in (1,4):
        for k in range(n):
            group=[samples[stream,count,k,a] for a in arms]
            assert sorted(r["order"] for r in group)==arms
            if stream:
                assert all(r["plan"]==group[0]["plan"] and r["labels"]==group[0]["labels"] for r in group)
        for a in arms:
            assert len(set(Counter(samples[stream,count,k,a]["order"] for k in range(n)).values()))==1
print("Maximum resident fraction before mount",max(r["pages"][0]/r["pages"][1] for r in rows if "pages" in r))
def values(r,phase):
    if "labels" not in r:
        return 256/r[phase],0,r[phase+"_io"]
    idx=[i for i,l in enumerate(r["labels"]) if l==phase]
    return (512/sum(r["sec"][i] for i in idx),
            median(r["syncmax"][i] for i in idx)*1000,
            {key:sum(r["io"][i][key] for i in idx) for key in r["io"][0]})
print("|Phase|Clients|"+"|".join(names)+f"|Paired vs {names[1]}|Wins|")
print("|---|---:|"+"---:|"*(len(names)+2))
diag=[]
for phase in ["first","warm","reopen","new","dup"]:
    stream=phase in ("new","dup")
    for count in (1,4):
        rates=[]
        for a in arms:
            v=[values(samples[stream,count,k,a],phase) for k in range(n)]
            rates.append([x[0] for x in v])
            def stat(key):
                return median(x[2].get(key,0) for x in v)
            diag.append((phase,count,names[a],median(x[1] for x in v),stat("cpu_ms"),stat("rchar")/2**20,stat("wchar")/2**20,stat("read_bytes")/2**20,stat("write_bytes")/2**20))
        changes=[(x/y-1)*100 for x,y in zip(rates[2],rates[1])]
        print("|"+phase+"|"+str(count)+"|"+"|".join(f"{median(x):.1f}" for x in rates)+f"|{median(changes):+.1f}%|{sum(x>0 for x in changes)}/{n}|")
print()
print("|Phase|Clients|Arm|Sync ms|CPU ms|rchar MiB|wchar MiB|read MiB|written MiB|")
print("|---|---:|---|---:|---:|---:|---:|---:|---:|")
for p,c,a,s,t,r,w,b,d in diag:
    if p=="warm" or (a=="ext4" and not s): continue
    print(f"|{p}|{c}|{a}|"+(f"{s:.1f}" if s else "–")+"|"+(f"{t:.0f}|{r:.1f}|{w:.1f}|{b:.1f}|{d:.1f}" if a!="ext4" else "–|–|–|–|–")+"|")
