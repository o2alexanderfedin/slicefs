import sys, json, collections, math, statistics
from statistics import median
def p95(x):
    return sorted(x)[math.ceil(len(x)*.95)-1]
rows=[json.loads(l) for l in open(sys.argv[1])]
assert len(rows)==100
for arm in (2,3):
    for kind in ('new','dup'):
        groups=[]
        long=[]
        for run,d,step,label,events,io,app in rows:
            if d!=arm or label!=kind: continue
            starts={}
            for t,tid,tag in events:
                if tag=='begin':
                    starts[tid]=[]
                starts[tid].append((t,tag))
                if tag=='end':
                    arr=starts.pop(tid)
                    r={a:(y-x)/1000 for (x,a),(y,b) in zip(arr,arr[1:])}
                    r['total']=(t-arr[0][0])/1000
                    for (x,a),(y,b) in zip(arr,arr[1:]):
                        if a=='content':
                            for when,dur,n in io:
                                if x<=when and when+dur<=y and n>1024**2:
                                    long.append((n/2**20,dur/1000))
                    groups.append(r)
            assert not starts
        assert len(groups)==80
        print('arm',arm,kind,'n',len(groups),'large syncs within content',len(long))
        if long:print('large MiB, ms p50/p95',[(round(median(z),2),round(p95(z),2)) for z in zip(*long)])
        print('stage count p50 p95 max sum share%')
        total=sum(r['total'] for r in groups)
        for a in ['total','begin','fence','gather','follow','head','gate','exclusive','content','cut','tree','objects','pre','drain','publish','retire','installed','wal','small']:
            x=[r[a] for r in groups if a in r]
            if x:print(a,len(x),*[round(z,2) for z in (median(x),p95(x),max(x),sum(x),100*sum(x)/total)])
        print('slowest 8 mean contribution',[(a,round(sum(r.get(a,0) for r in sorted(groups,key=lambda r:r['total'])[-8:])/8,2)) for a in sorted(set().union(*groups))])

        pre=[]
        for run,d,step,label,events,io,app in rows:
            if d!=arm or label!=kind: continue
            locks=[]
            waits=[]
            starts={}
            for t,tid,tag in events:
                if tag=='begin': starts[tid]=t
                if tag=='fence': waits.append((starts[tid],t))
                if tag=='exclusive': starts['locked']=t
                if tag=='wal': locks.append((starts['locked'],t))
            pre.extend((b-a,sum(max(0,min(b,y)-max(a,x)) for x,y in locks)) for a,b in waits)
        print('pre-fence microseconds, overlap, calls with overlap',sum(a for a,b in pre),sum(b for a,b in pre),sum(b>0 for a,b in pre))
