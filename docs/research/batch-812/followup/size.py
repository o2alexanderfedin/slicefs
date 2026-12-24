"""python3 report.py size.jsonl"""
from statistics import median
import math,sys,json
from collections import Counter

for name in sys.argv[1:]:
    rows=[json.loads(line) for line in open(name)]
    burst="burst" in name
    mb=32 if burst else 128
    assert len(rows)==16
    for c in [4]:
        data={(x['depth'],x['run']):x for x in rows if x['clients']==c}
        assert len(data)==16
        for k in range(4):
            assert sorted(data[d,k]['order'] for d in range(2,6))==list(range(4))
            assert len({tuple(data[d,k]['plan']) for d in range(2,6)})==1
        for label in (['new','all'] if burst else ['new','dup','all']):
            print(name,c,label,'MiB/s  p50 p90 p95 p99 max(ms)  n file dir data err block commits WA')
            rates=[]
            for d in range(2,6):
                times=[]; speeds=[]; pubs=0; counts=[0]*5; wa=[]
                for k in range(4):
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
                print(32>>(d-2),round(median(speeds),2),*(round(times[math.ceil(q*len(times)/100)-1],2) for q in (50,90,95,99,100)),len(times),*counts,pubs,round(median(wa),4))
