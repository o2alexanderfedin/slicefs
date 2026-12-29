import collections,csv,json,sys,decimal
from urllib.parse import urlsplit
from pathlib import Path
windows=json.loads(Path(sys.argv[1]).read_text()); reqs=[]
for line in Path(sys.argv[2]).read_text().splitlines():
    fields=line.split("\t")
    if len(fields)!=4: raise ValueError("Unexpected HTTP field count")
    tm,method,uri,rng=fields
    if not tm or not method or not uri: raise ValueError("Missing HTTP request field")
    t=int(decimal.Decimal(tm)*1000000000)
    key=urlsplit(uri).path # synthetic only; never emit raw keys
    reqs.append((t,method,key,rng))
prior={}
for w in windows:
    selected=[x for x in reqs if w["t0"]<=x[0]<=w["t1"]]
    gets=[(k,r) for _,m,k,r in selected if m=="GET"]
    def cls(k):
        for c in ("pack","snap","name","branch","lease","gc","moved","local"):
            if "/"+c+"/" in k:return c
        return "other"
    exact={(k,r) for k,r in gets if r}
    counts=collections.Counter(cls(k) for k,r in gets)
    w["http_requests_observed"]=len(selected);w["http_gets_observed"]=len(gets)
    w["get_classes"]=dict(counts)
    w["ranged_gets"]=sum(bool(r) for k,r in gets)
    w["distinct_key_range_pairs"]=len(exact)
    w["exact_range_pairs_seen_in_previous_windows"]=len(exact & prior.get(w["path_class"],set()))
    prior.setdefault(w["path_class"],set()).update(exact)
    del w["t0"],w["t1"]
# At least one HTTP trace and callback required for each actual arm; never
# confuse missing instrumentation with a successful cache hit.
assert reqs and windows[0]["http_gets_observed"]>0 and windows[0]["fuse_read_callbacks"]>0
print(json.dumps(dict(round=int(sys.argv[3]),arm=sys.argv[4],windows=windows),sort_keys=True))
