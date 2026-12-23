import json, sys
from statistics import median
rows = [json.loads(l) for l in open(sys.argv[1])]
assert len(rows)==36
d={(r["clients"],r["arm"],r["run"]):r for r in rows}
for c in [1,4]:
    assert len({tuple(d[c,a,k]["order"] for a in range(3)) for k in range(6)})==6
print("|Phase|Clients|Direct|develop|#801|Paired vs develop|Wins|")
print("|---|---:|---:|---:|---:|---:|---:|")
for phase in ["new","dup","publish","read_new","read_dup"]:
    for c in [1,4]:
        rates=[[(128 if phase=="publish" else 64)/d[c,a,k][phase] for k in range(6)] for a in range(3)]
        diff=[(x/y-1)*100 for x,y in zip(rates[2],rates[1])]
        print(f"|{phase}|{c}|"+"|".join(f"{median(x):.1f}" for x in rates)+f"|{median(diff):+.1f}%|{sum(x>0 for x in diff)}/6|")
