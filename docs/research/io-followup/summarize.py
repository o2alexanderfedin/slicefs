"""Recompute the controlled SliceFS comparisons from the archived JSON lines."""
from pathlib import Path
import json
from statistics import median

def read(name):
    return [json.loads(line) for line in (Path(__file__).parent / name).read_text().splitlines()]

def compare(rows, arms, rounds, field, metric, baseline, candidate):
    assert len(rows)==arms*rounds
    grid={(r["run"],r[field]):r for r in rows}
    assert len(grid)==len(rows)
    for k in range(rounds):
        group=[grid[k,i] for i in range(arms)]
        assert sorted(r["order"] for r in group)==list(range(arms))
        assert len({str(r.get("plan")) for r in group})==1
    for i in range(arms):
        assert sorted(grid[k,i]["order"] for k in range(rounds))==sorted(list(range(arms))*(rounds//arms))
    rates=[[metric(grid[k,i]) for k in range(rounds)] for i in range(arms)]
    ratios=[(x/y-1)*100 for x,y in zip(rates[candidate],rates[baseline])]
    print([round(median(a),2) for a in rates],"paired change %",round(median(ratios),2),"wins",sum(v>0 for v in ratios),"/",rounds)

for name,arms,rounds in (("wal.jsonl",3,6),("mixed.jsonl",4,4)):
    rows=read(name)
    for label in ["new","dup"]:
        def rate(row):
            assert row["clients"]==4 and row["labels"].count(label)==4
            return 512/sum(s for s,l in zip(row["sec"],row["labels"]) if l==label)
        print(name,label)
        compare(rows,arms,rounds,"depth",rate,arms-2,arms-1)
        if arms==4:
            compare(rows,arms,rounds,"depth",rate,1,2)
        for i in range(1,arms):
            cpu=[sum(io["cpu_ms"] for io,l in zip(r["io"],r["labels"]) if l==label)
                 for r in rows if r["depth"]==i]
            print("daemon CPU ms",i,median(cpu))
for clients in (1,4):
    rows=[r for r in read("manifest.jsonl") if r["clients"]==clients]
    for phase in ["read_new","read_dup","publish"]:
        print("RustFS",clients,phase)
        compare(rows,3,6,"arm",lambda r: r["mib"]*(2 if phase=="publish" else 1)/r[phase],1,2)
for r in read("profile.jsonl"):
    print("range profile",r["clients"],r["arm"],r["ranges"],r["small"],r["bytes"])
