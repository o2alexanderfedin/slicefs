"""python3 report.py bench.jsonl burst.jsonl"""
from statistics import median
import math,sys,json
from collections import Counter

for name in sys.argv[1:]:
    rows=[json.loads(line) for line in open(name)]
    burst="burst" in name
    mb=32 if burst else 128
    assert len(rows)==(32 if burst else 64)
    for c in ([4] if burst else [1,4]):
        data={(x['depth'],x['run']):x for x in rows if x['clients']==c}
        assert len(data)==32
        for k in range(8):
            assert sorted(data[d,k]['order'] for d in range(4))==list(range(4))
            assert len({tuple(data[d,k]['plan']) for d in range(4)})==1
        for label in (['new','all'] if burst else ['new','dup','all']):
            print(name,c,label,'MiB/s  p50 p90 p95 p99 max(ms)  n file dir data err block commits WA')
            rates=[]
            for d in range(4):
                times=[]; speeds=[]; pubs=0; counts=[0]*5; wa=[]
                for k in range(8):
                    r=data[d,k]
                    total=label=='all'
                    ix=[i for i,l in enumerate(r['labels']) if total or l==label]
                    for i in ix:
                        times.extend(t*1000 for t in r['sync'][i])
                        assert len(r['sync'][i])==c
                        assert r['calls'][i][3]==0
                        if d==0: assert r['calls'][i][:3]==[c,0,0]
                        pubs+=r['commits'][i]
                    for j in range(5):
                        counts[j]+=r['allcalls'][j] if total else sum(r['calls'][i][j] for i in ix)
                    elapsed=sum(r['sec'][i] for i in ix)+(r['teardown'] if total else 0)
                    speeds.append(mb*len(ix)/elapsed)
                    wa.append((r['device'] if total else sum(r['disk'][i] for i in ix))/(mb*len(ix)*2**20))
                rates.append(speeds)
                times.sort()
                print(d,round(median(speeds),2),*(round(times[math.ceil(q*len(times)/100)-1],2) for q in (50,90,95,99,100)),len(times),*counts,pubs,round(median(wa),4))
            ratios=[a/b for a,b in zip(rates[3],rates[2])]
            print('paired vs 809',round(median(ratios),4),sum(i>1 for i in ratios),[round(i,3) for i in ratios])
