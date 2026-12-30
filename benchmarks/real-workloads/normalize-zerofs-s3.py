import json, pathlib, collections, re
root=pathlib.Path("artifact"); rows=[]
for p in sorted(root.glob("round-*/*/trial.json")):
    d=p.parent; ident=json.loads(p.read_text())
    assert ident["arm"] in ("slice-2.9.2","zerofs-1.2.5") and ident["round"] in (0,1)
    ops=[json.loads(l) for l in (d/"operations.jsonl").read_text().splitlines()]
    assert sum(o["phase"]=="verified_manifest" for o in ops)==3
    alloc=[]
    for stage in ("populate","read"):
        for metric in ("allocated","apparent"):
            for line in (d/f"{metric}-{stage}.txt").read_text().splitlines():
                n,path=line.split(maxsplit=1)
                component=pathlib.PurePosixPath(path).name
                assert component in {"store","iam","mnt","local-populate","local-read","cache-populate","cache-read","config.toml"}
                alloc.append(dict(stage=stage,metric=metric,component=component,bytes=int(n)))
    audit=[]
    for stage in ("populate","read"):
        n=0; schemas=collections.Counter(); opsc=collections.Counter(); status=collections.Counter()
        with (d/f"s3-{stage}.log").open() as f:
            for line in f:
                n+=1
                try: obj=json.loads(line)
                except json.JSONDecodeError: schemas["non_json"]+=1; continue
                if not isinstance(obj,dict):schemas["non_object"]+=1;continue
                schemas[",".join(sorted(obj.keys()))]+=1
                for key in ("operation","api","method","Operation","Method","eventName","action"):
                    v=obj.get(key)
                    if isinstance(v,str) and re.fullmatch(r"[A-Za-z0-9_.-]{1,50}",v):opsc[key+":"+v]+=1
                for key in ("status","statusCode","status_code","Status","httpStatus","http_status"):
                    v=obj.get(key)
                    if isinstance(v,(int,str)) and re.fullmatch(r"[1-5][0-9][0-9]",str(v)):status[key+":"+str(v)]+=1
        expected=[o["records"] for o in ops if o["phase"]=="s3_audit_records" and o["stage"]==stage]
        assert expected==[n],(ident,stage,expected,n)
        # VersityGW v1.11.0 s3log/file.go: AWS-style text, 26 fields,
        # timestamp contains space; all keys/URIs in this synthetic store have
        # no whitespace. Decode the leading documented fields; fail closed.
        operation=collections.Counter(); codes=collections.Counter(); requests=set(); get_keys=collections.Counter()
        bytes_logged=collections.Counter(); first_unparsed_shape=None; bad=0
        with (d/f"s3-{stage}.log").open() as f:
            for line in f:
                a=line.split()
                if len(a)<17 or not a[2].startswith("[") or not a[3].endswith("]") or not re.fullmatch(r"[1-5][0-9][0-9]",a[10]) or not re.fullmatch(r"[A-Za-z0-9_.-]{1,60}",a[7]) or not a[12].isdigit():
                    bad+=1
                    if first_unparsed_shape is None:
                        first_unparsed_shape={"tokens":len(a),"timestamp_brackets":len(a)>3 and a[2].startswith("[") and a[3].endswith("]"),"status_token":len(a)>10 and bool(re.fullmatch(r"[1-5][0-9][0-9]",a[10]))}
                    continue
                request,op,key,uri,statuscode=a[6:11]
                requests.add(request);operation[op]+=1;codes[statuscode]+=1
                bytes_logged[op]+=int(a[12])
                if "GetObject" in op or "GET.OBJECT" in op.upper():get_keys[key]+=1
        assert bad==0,(ident,stage,bad,first_unparsed_shape)
        assert sum(operation.values())==n
        audit.append(dict(stage=stage,records=n,unique_request_ids=len(requests),operations=dict(operation),http_status=dict(codes),gateway_logged_body_bytes=dict(bytes_logged),get_object_unique_keys=len(get_keys),get_object_max_requests_per_key=max(get_keys.values(),default=0),get_object_repeated_keys=sum(v>1 for v in get_keys.values()),get_object_count=sum(get_keys.values())))
    rows.append(dict(trial=ident,operations=ops,allocation=alloc,audit=audit))
assert len(rows)==4 and len({(r["trial"]["round"],r["trial"]["arm"]) for r in rows})==4
assert (root/"run.log").read_text().count("FUSE_ARM_PASS round=")==4
assert "MOUNTED_ZEROFS_S3_DIAGNOSTIC_PASS" in (root/"run.log").read_text()
print("S3_NORMALIZED_SUMMARY="+json.dumps(rows,separators=(",",":"),sort_keys=True))
print("S3_SUMMARY_PASS")
