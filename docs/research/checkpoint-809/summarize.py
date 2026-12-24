"""python3 summarize.py mixed.jsonl unique.jsonl"""
import sys,json,math
from statistics import median as med

for path in sys.argv[1:]:
    rows=[json.loads(l) for l in open(path)]
    assert len(rows)==36
    for c in [1,4]:
        r={(x['depth'],x['run']):x for x in rows if x['clients']==c}
        assert len(r)==18
        for k in range(6):
            assert len({tuple(r[d,k]['plan']) for d in range(3)})==1
            assert sorted(r[d,k]['order'] for d in range(3))==[0,1,2]
        for label in ['new','dup','total']:
            if label=='dup' and 'dup' not in r[0,0]['labels']:
                continue
            print(path,c,label,'MiB/s disk(min,max) gross canceled journalMaxMiB fsync50/95ms cpuMs/MiB')
            rates=[]
            for d in range(3):
                mbps=[]; disk=[]; gross=[]; canceled=[]; peak=[]; sync=[]; cpu=[]
                for k in range(6):
                    x=r[d,k]
                    total=label=='total'
                    ix=[i for i,l in enumerate(x['labels']) if total or l==label]
                    size=len(ix)*128
                    mbps.append(size/(sum(x['sec'][i] for i in ix)+(x['teardown'] if total else 0)))
                    disk.append((x['device'] if total else sum(x['disk'][i] for i in ix))/(size*2**20))
                    for arr,key in [(gross,'write_bytes'),(canceled,'cancelled_write_bytes'),(cpu,'cpu_ms')]:
                        arr.append(sum(x['io'][i][key] for i in ix)/size/(1 if key=='cpu_ms' else 2**20))
                    peak.append(max(x['journal'][i] for i in ix)/2**20)
                    sync.extend(t*1000 for i in ix for t in x['sync'][i])
                rates.append(mbps)
                print(d,*(round(v,4) for v in [med(mbps),med(disk),min(disk),max(disk),med(gross),med(canceled),med(peak),med(sync),sorted(sync)[math.ceil(len(sync)*.95)-1],med(cpu)]))
            ratios=[a/b for a,b in zip(rates[2],rates[1])]
            print('paired',round(med(ratios),4),sum(t>1 for t in ratios),[round(i,3) for i in ratios])
