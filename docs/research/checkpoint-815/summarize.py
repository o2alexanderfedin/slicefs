"""python3 summarize.py first.jsonl repeat.jsonl"""
import json
import math
from pathlib import Path
from statistics import median
import sys

arms = ["direct", "develop", "#809", "#812", "#815"]


def pct(values, p):
    if not values:
        return "–"
    return f"{sorted(values)[math.ceil(p * len(values) / 100) - 1]:.3f}"


def show(file):
    rows = [json.loads(line) for line in Path(file).read_text().splitlines()]
    assert len(rows) == 100
    print(f"## {Path(file).stem}\n")
    for clients in [1, 4]:
        D = {(r["run"], r["depth"]): r for r in rows if r["clients"] == clients}
        assert len(D) == 50
        for k in range(10):
            assert sorted(D[k,d]["order"] for d in range(5)) == list(range(5))
            assert len({tuple(D[k,d]["plan"]) for d in range(5)}) == 1
        for d in range(5):
            assert sorted(D[k,d]["order"] for k in range(10)) == sorted(list(range(5))*2)
        print(f"### {clients} writer(s)\n")
        print("| Data | Arm | MiB/s | fsync p50 ms | p95 | p99 | n | head p95 ms | gate wait p95 ms | combined wait p95 ms | hold p50 ms | hold p95 ms | cuts |")
        print("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
        notes = []
        for label in ["new", "dup"]:
            rates, tails = [], []
            for d, name in enumerate(arms):
                times, gates, speeds, per_run = [], [], [], []
                cuts = 0
                for k in range(10):
                    r = D[k,d]
                    ix = [i for i,v in enumerate(r["labels"]) if v == label]
                    assert len(ix)==4
                    batch = [t*1000 for i in ix for t in r["sync"][i]]
                    assert len(batch) == clients*4
                    times.extend(batch)
                    per_run.append(max(batch))
                    gates.extend(g for i in ix for g in r["gates"][i])
                    speeds.append(512 / sum(r["sec"][i] for i in ix))
                    cuts += sum(r["commits"][i] for i in ix)
                rates.append(speeds)
                tails.append(per_run)
                hold = [g[-1]/1e6 for g in gates]
                wait = [sum(g[:-1])/1e6 for g in gates]
                head = [g[0]/1e6 for g in gates if len(g)==3]
                exclusive = [g[1]/1e6 for g in gates if len(g)==3]
                print("|", " | ".join(map(str,[label,name,round(median(speeds),2),
                    *[pct(times,q) for q in (50,95,99)],len(times),pct(head,95),pct(exclusive,95),
                    pct(wait,95),pct(hold,50),pct(hold,95),cuts])),"|")
            ratios = [a/b for a,b in zip(rates[4], rates[2])]
            wins = sum(a<b for a,b in zip(tails[4],tails[2]))
            notes.append(f"{label} #815 vs #809, median paired throughput {100*(median(ratios)-1):+.1f}%, faster in {sum(x>1 for x in ratios)}/10, smaller maximum fsync in {wins}/10.")
        print("\n"+"\n\n".join(notes)+"\n")
        print("| Arm | WA | peak RSS MiB | fsync files | fsync dirs | fdatasync | block flushes | read+compare MiB/s | GC ms |")
        print("|---|---:|---:|---:|---:|---:|---:|---:|---:|")
        for d,name in enumerate(arms):
            group = [D[k,d] for k in range(10)]
            assert all(r["allcalls"][3]==0 for r in group)
            if d==0:
                assert all(r["allcalls"][:3]==[10*clients,0,0] for r in group)
            calls = [sum(r["allcalls"][j] for r in group) for j in (0,1,2,4)]
            if any(r["allcalls"][4]<0 for r in group):
                calls[-1]="–"
            wa = median(r["device"]/(1280*2**20) for r in group)
            rss = median(r["hwm_kib"]/1024 for r in group)
            read = [1280/r["verify_s"] for r in group if "verify_s" in r]
            gc = [r["gc_s"]*1000 for r in group if "gc_s" in r]
            print("|", " | ".join(map(str,[name,round(wa,4),round(rss,1),*calls,
                round(median(read),1) if read else "–",round(median(gc),1) if gc else "–"])),"|")
        print()


if __name__ == "__main__":
    for source in sys.argv[1:]:
        show(source)
