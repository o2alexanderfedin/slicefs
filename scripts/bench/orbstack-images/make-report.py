#!/usr/bin/env python3
"""Write the whole report docs/research/orbstack-images-on-slicefs.md from the raw output.

usage: python3 -I scripts/bench/orbstack-images/make-report.py RAWDIR [--out DOC] [--check]

  RAWDIR   the raw dir of run-all.sh (research_notes/OrbStack images on SliceFS/raw):
           host.txt, images-raw.txt, prof/*.folded.gz. A file
           images-raw-<part>.txt (a run of one part) replaces that part of
           images-raw.txt; host-<part>.txt adds its lines to host.txt.
  --out    the document to write (default docs/research/orbstack-images-on-slicefs.md)
  --check  write nothing; exit 1 if DOC differs from the output

The static text is report-template.md (next to this file). Each line
<!-- generated:NAME --> of the template is replaced by the block NAME, which
code computes from the raw files with fixed rules. The same raw input gives
the same document, byte for byte.

Fixed rules:
  - time ratio = SliceFS time / plain time of the same round; the median over
    the rounds, with the range. Worse: median > 1.10. Better: median < 0.90.
    Else: about equal (within noise).
  - space ratio = SliceFS bytes / the other bytes. Below 1: SliceFS uses less.
  - noise: a row whose slowest round took more than 1.5 times its fastest
    round is listed.
The profile steps come from scripts/bench/vs-direct/steps.tsv through
make-tables.py of that dir. Python 3 standard library only.
"""
import collections
import importlib.util
import os
import re
import statistics
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
_spec = importlib.util.spec_from_file_location("make_tables", os.path.join(HERE, "..", "vs-direct", "make-tables.py"))
mt = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mt)

WORSE, BETTER, SPREAD = 1.10, 0.90, 1.5
MiB = 1048576
PART_OF = {"FILES": "dedup", "LAYER": "dedup", "BLOBS": "dedup", "DEDUP": "dedup", "CHECK": "dedup",
           "BLOBSTORE": "dedup", "PROF": "profile"}
OPS = [("import", "Import: tar -x of the rootfs, then sync", "import"),
       ("read_all_cold", "Read every file through the overlay, cold", "read"),
       ("read_all_warm", "Read every file through the overlay, warm", "read"),
       ("start_cold", "Start-like commands in a chroot, cold", "read"),
       ("start_warm", "Start-like commands in a chroot, warm", "read"),
       ("lower_cold", "Read every file in the lower dir itself (no overlay), cold", "lowerread"),
       ("lower_warm", "Read every file in the lower dir itself (no overlay), warm", "lowerread")]


def med(xs):
    return statistics.median(xs) if xs else None


fmt, rng = mt.fmt, mt.rng


def kv(line):
    out = {}
    for p in line.split()[1:]:
        if "=" in p:
            k, v = p.split("=", 1)
            out[k] = v
    return out


def part_of(line):
    tag = line.split(" ", 1)[0]
    if tag in PART_OF:
        return PART_OF[tag]
    if tag in ("ROW", "SPACE", "UNMOUNT"):
        d = kv(line)
        if "part" in d:
            return d["part"]
        if d.get("store") == "rootfs":
            return "dedup"
    if tag == "FAIL":
        for p in ("dedup", "blobs", "import", "lowerread", "readdiag", "read", "start", "profile", "perf"):
            if line.startswith(f"FAIL {p}") or f"FAIL={p}" in line:
                return {"blobs": "dedup", "start": "read", "perf": "profile"}.get(p, p)
    if tag == "==":
        for p in ("dedup", "import", "lowerread", "readdiag", "read", "profile"):
            if line.startswith(f"== {p} "):
                return p
    if tag == "done":
        return line.split()[1]
    return None


def load(raw):
    lines = []
    main = os.path.join(raw, "images-raw.txt")
    parts = {}
    for fn in sorted(os.listdir(raw)):
        m = re.match(r"images-raw-(\w+)\.txt$", fn)
        if m:
            parts[m.group(1)] = open(os.path.join(raw, fn), encoding="utf-8").read().splitlines()
    cur = None
    if os.path.exists(main):
        for l in open(main, encoding="utf-8").read().splitlines():
            if l.startswith("== "):
                cur = part_of(l)
            if (part_of(l) or cur) in parts:
                continue
            lines.append(l)
    for p in sorted(parts):
        lines += parts[p]
    host = []
    for fn in sorted(os.listdir(raw)):
        if re.match(r"host(-\w+)?\.txt$", fn):
            host += open(os.path.join(raw, fn), encoding="utf-8").read().splitlines()
    return lines, host


class Data:
    def __init__(self, raw):
        self.lines, self.host = load(raw)
        self.images = []  # (key, image, note, roles)
        seen = set()
        for l in self.host:
            if l.startswith("IMAGE ") and kv(l)["key"] not in seen:
                d = kv(l)
                note = l.split(" note=", 1)[1] if " note=" in l else ""
                self.images.append((d["key"], d["image"], note, d.get("roles", "")))
                seen.add(d["key"])
        self.img = {k: i for k, i, _, _ in self.images}
        self.files = {}
        self.layers = collections.defaultdict(list)
        self.blobs = {}
        self.dedup = {}
        self.blobstore = {}
        self.rows = collections.defaultdict(dict)  # (img, op, side) -> {r: row}
        self.space = []
        self.unmount = collections.defaultdict(list)
        self.fails = []
        self.prof = {}
        for l in self.lines:
            t = l.split(" ", 1)[0]
            d = kv(l)
            if t == "FILES":
                self.files[d["key"]] = {k: int(v) for k, v in d.items() if k != "key"}
            elif t == "LAYER":
                self.layers[d["key"]].append(d)
            elif t == "BLOBS":
                self.blobs[d["key"]] = d
            elif t == "DEDUP":
                self.dedup[(d["key"], d["side"])] = d
            elif t == "BLOBSTORE":
                self.blobstore[d["key"]] = d
            elif t == "ROW":
                for k in ("sec", "ccpu", "mib"):
                    d[k] = float(d[k])
                d["files"] = int(d["files"])
                d["dcpu"] = None if d["dcpu"] == "-" else float(d["dcpu"])
                d["hwm"] = None if d["hwm"] == "-" else float(d["hwm"])
                self.rows[(d["img"], d["op"], d["side"])][int(d["r"])] = d
            elif t == "SPACE":
                self.space.append(d)
            elif t == "UNMOUNT":
                self.unmount[d["img"]].append(float(d["sec"]))
            elif t == "FAIL" or l.startswith("FAIL"):
                self.fails.append(l)
            elif t == "PROF":
                self.prof[d["name"]] = d
        self.fails += [l for l in self.host if l.startswith("FAIL")]
        self.order = [k for k, _, _, _ in self.images if k in self.files or (k, "slicefs") in self.dedup]

    def get(self, img, op, side):
        return self.rows.get((img, op, side), {})

    def ratio(self, img, op):
        a, b = self.get(img, op, "slicefs"), self.get(img, op, "plain")
        return [a[r]["sec"] / b[r]["sec"] for r in sorted(a) if r in b and b[r]["sec"] > 0]

    def secs(self, img, op, side):
        return [d["sec"] for _, d in sorted(self.get(img, op, side).items())]

    def per(self, img, op, side, what):
        out = []
        for d in self.get(img, op, side).values():
            if what == "files_s":
                out.append(d["files"] / d["sec"] if d["sec"] > 0 else 0)
            elif what == "mib_s":
                m = d["mib"]
                if d.get("part") == "import" and self.files.get(img, {}).get("apparent"):
                    m = self.files[img]["apparent"] / MiB  # the tar bytes, the same for both sides
                out.append(m / d["sec"] if d["sec"] > 0 else 0)
            elif what == "cpu_file":
                out.append((d["ccpu"] + (d["dcpu"] or 0)) * 1000 / max(d["files"], 1))
            elif what == "dcpu_file" and d["dcpu"] is not None:
                out.append(d["dcpu"] * 1000 / max(d["files"], 1))
            elif what == "ccpu":
                out.append(d["ccpu"])
            elif what == "dcpu" and d["dcpu"] is not None:
                out.append(d["dcpu"])
            elif what == "hwm" and d["hwm"] is not None:
                out.append(d["hwm"])
        return out


def mib(b):
    return None if b is None else b / MiB


def cumulative(D):
    """Per image in order: a dict of cumulative and new sizes (bytes)."""
    out = []
    diffs, blobs = {}, {}
    c = collections.Counter()
    for k in D.order:
        f = D.files.get(k, {})
        row = {"key": k}
        row["files"] = f.get("files")
        row["apparent"] = f.get("apparent")
        c["apparent"] += f.get("apparent", 0)
        c["new_content"] += f.get("new_content", 0)
        new_u = new_c = 0
        shared = 0
        for l in D.layers.get(k, []):
            u = int(l["usize"]) if l["usize"] != "-" else 0
            if l["diff"] in diffs:
                shared += 1
            else:
                diffs[l["diff"]] = u
                new_u += u
            if l["blob"] not in blobs:
                blobs[l["blob"]] = int(l["csize"])
                new_c += int(l["csize"])
        row["layers"] = len(D.layers.get(k, []))
        row["layers_shared"] = shared
        c["docker_u"] += new_u
        c["docker_c"] += new_c
        row["new_docker_u"], row["new_docker_c"] = new_u, new_c
        p = D.dedup.get((k, "plain"))
        s = D.dedup.get((k, "slicefs"))
        if p:
            c["plain_kib"] += int(p["kib"])
        row["plain_kib_new"] = int(p["kib"]) if p else None
        row["slicefs_kib"] = int(s["kib"]) if s else None
        bs = D.blobstore.get(k)
        row["blobstore_kib"] = int(bs["kib"]) if bs else None
        row["blob_bytes_cum"] = None
        for key in ("apparent", "new_content", "docker_u", "docker_c", "plain_kib"):
            row["cum_" + key] = c[key]
        out.append(row)
    prev = 0
    for r in out:
        if r["slicefs_kib"] is not None:
            r["new_slicefs_kib"] = r["slicefs_kib"] - prev
            prev = r["slicefs_kib"]
        else:
            r["new_slicefs_kib"] = None
    cb = 0
    for r in out:
        bs = D.blobstore.get(r["key"])
        if bs:
            cb += int(bs["new_bytes"])
            r["blob_bytes_cum"] = cb
    return out


def ratio_s(a, b, nd=2):
    if a is None or not b:
        return "-"
    return f"{a / b:.{nd}f}"


def summary_space(D, cum):
    if not cum:
        return None, "(no data for the space rows)"
    last = cum[-1]
    s_kib = next((r["slicefs_kib"] for r in reversed(cum) if r["slicefs_kib"] is not None), None)
    b_kib = next((r["blobstore_kib"] for r in reversed(cum) if r["blobstore_kib"] is not None), None)
    s = mib(s_kib * 1024) if s_kib is not None else None
    du = mib(last["cum_plain_kib"] * 1024)
    rows = [
        ("Plain: the rootfs of each image as files (sum of `du`, VM disk)", du),
        ("Plain: the bytes of the regular files (sum, apparent size)", mib(last["cum_apparent"])),
        ("Whole-file dedup: each file content once (SHA-256), no compression", mib(last["cum_new_content"])),
        ("Docker: unpacked layers, each layer (diff_id) once", mib(last["cum_docker_u"])),
        ("Docker: stored layer blobs (compressed), each digest once", mib(last["cum_docker_c"])),
        ("Docker: both (what the containerd image store keeps for these layers)", mib(last["cum_docker_u"] + last["cum_docker_c"])),
        ("SliceFS: one store with the rootfs of all images (chunk dedup + zstd)", s),
        ("SliceFS: one store with the stored layer blobs, each digest once", mib(b_kib * 1024) if b_kib is not None else None),
    ]
    head = ["| What is stored | MiB | SliceFS rootfs store / this |", "|---|---|---|"]
    for name, v in rows:
        head.append(f"| {name} | {fmt(v)} | {('**' + ratio_s(s, v) + '**') if s is not None and v else '-'} |")
    head.append("")
    head.append(f"Images: {len(cum)}. Files: {fmt(sum(r['files'] or 0 for r in cum))} regular files in all rootfs. "
                f"Layers: {sum(r['layers'] for r in cum)} in all images, {sum(r['layers'] - r['layers_shared'] for r in cum)} "
                f"different (by diff_id).")
    return s, "\n".join(head)


def summary_time(D):
    lines = ["| Operation | Image | Plain (VM disk) | SliceFS | Time ratio SliceFS / plain |", "|---|---|---|---|---|"]
    for op, label, _ in OPS:
        for k in D.order:
            if not D.get(k, op, "plain"):
                continue
            if op == "import":
                a, b = med(D.per(k, op, "plain", "files_s")), med(D.per(k, op, "slicefs", "files_s"))
                cells = f"{fmt(a)} files/s | {fmt(b)} files/s"
            else:
                a, b = med(D.secs(k, op, "plain")), med(D.secs(k, op, "slicefs"))
                cells = f"{fmt(a, 2)} s | {fmt(b, 2)} s"
            lines.append(f"| {label} | {D.img[k]} | {cells} | **{rng(D.ratio(k, op), 2)}** |")
    return "\n".join(lines) if len(lines) > 2 else "(no timed rows)"


def dedup_table(D, cum):
    lines = ["| # | Image | Note | Files | Bytes, MiB | Layers (shared with earlier) | Docker new unpacked, MiB | "
             "Whole-file new, MiB | SliceFS store growth, MiB | Cumulative: plain `du` | Docker unpacked | Whole-file | SliceFS | SliceFS / Docker unpacked |",
             "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"]
    notes = {k: n for k, _, n, _ in D.images}
    for i, r in enumerate(cum, 1):
        k = r["key"]
        s = r["slicefs_kib"] * 1024 if r["slicefs_kib"] is not None else None
        f = D.files.get(k, {})
        lines.append(
            f"| {i} | {D.img[k]} | {notes.get(k, '')} | {fmt(r['files'])} | {fmt(mib(r['apparent']))} | "
            f"{r['layers']} ({r['layers_shared']}) | {fmt(mib(r['new_docker_u']))} | {fmt(mib(f.get('new_content')))} | "
            f"{fmt(mib(r['new_slicefs_kib'] * 1024) if r['new_slicefs_kib'] is not None else None)} | "
            f"{fmt(mib(r['cum_plain_kib'] * 1024))} | {fmt(mib(r['cum_docker_u']))} | {fmt(mib(r['cum_new_content']))} | "
            f"{fmt(mib(s))} | {ratio_s(s, r['cum_docker_u'])} |")
    return "\n".join(lines)


def beyond(D, cum):
    """Images where Docker adds new layer bytes: how much of it SliceFS adds."""
    lines = ["| Image | Docker adds (new layers, unpacked), MiB | Whole-file dedup adds, MiB | SliceFS store grows, MiB | "
             "SliceFS growth / Docker growth |", "|---|---|---|---|---|"]
    for r in cum:
        if r["new_docker_u"] <= 0 or r["new_slicefs_kib"] is None:
            continue
        f = D.files.get(r["key"], {})
        g = r["new_slicefs_kib"] * 1024
        lines.append(f"| {D.img[r['key']]} | {fmt(mib(r['new_docker_u']))} | {fmt(mib(f.get('new_content')))} | {fmt(mib(g))} | "
                     f"**{ratio_s(g, r['new_docker_u'])}** |")
    tot_d = sum(r["new_docker_u"] for r in cum if r["new_slicefs_kib"] is not None)
    tot_s = sum(r["new_slicefs_kib"] * 1024 for r in cum if r["new_slicefs_kib"] is not None)
    lines.append(f"| **All images** | **{fmt(mib(tot_d))}** | **{fmt(mib(sum(D.files.get(r['key'], {}).get('new_content', 0) for r in cum)))}** | "
                 f"**{fmt(mib(tot_s))}** | **{ratio_s(tot_s, tot_d)}** |")
    return "\n".join(lines)


def blob_table(D, cum):
    lines = ["| Image | Layer blobs: kind | New blobs (all files of the saved image) | New bytes, MiB | Cumulative blob bytes, MiB | "
             "SliceFS blob store, MiB | Store / blob bytes |", "|---|---|---|---|---|---|---|"]
    for r in cum:
        bs = D.blobstore.get(r["key"])
        if not bs:
            continue
        kinds = sorted({l["media"] for l in D.layers.get(r["key"], [])})
        s = int(bs["kib"]) * 1024
        lines.append(f"| {D.img[r['key']]} | {', '.join(kinds) or '-'} | {bs['new_blobs']} | {fmt(mib(int(bs['new_bytes'])))} | "
                     f"{fmt(mib(r['blob_bytes_cum']))} | {fmt(mib(s))} | {ratio_s(s, r['blob_bytes_cum'])} |")
    return "\n".join(lines) if len(lines) > 2 else "(no blob store rows)"


def ingest_table(D):
    lines = ["| Image | Files | MiB | Plain: s | SliceFS: s | SliceFS / plain | SliceFS: unmount, s | "
             "SliceFS daemon CPU, s | Client CPU plain / SliceFS, s | Daemon peak RSS, MiB |",
             "|---|---|---|---|---|---|---|---|---|---|"]
    for k in D.order:
        p, s = D.dedup.get((k, "plain")), D.dedup.get((k, "slicefs"))
        if not p or not s:
            continue
        ap = D.files.get(k, {}).get("apparent")
        lines.append(f"| {D.img[k]} | {fmt(int(p['files']))} | {fmt(mib(ap))} | {p['sec']} | {s['sec']} | "
                     f"{ratio_s(float(s['sec']), float(p['sec'])) if s['sec'] != '-' else '-'} | {s['unmount_sec']} | {s['dcpu']} | {p['ccpu']} / {s['ccpu']} | {s['hwm']} |")
    return "\n".join(lines)


def timed_table(D, part):
    lines = ["| Operation | Image | Files | MiB | Side | Wall, s | files/s | MiB/s | CPU ms/file (client + daemon) | "
             "Daemon CPU ms/file | Daemon peak RSS, MiB | Time ratio |", "|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for op, label, pt in OPS:
        if pt not in part.split(","):
            continue
        for k in D.order:
            for side in ("plain", "slicefs"):
                rows = D.get(k, op, side)
                if not rows:
                    continue
                any_ = dict(next(iter(rows.values())))
                if part == "import" and D.files.get(k, {}).get("apparent"):
                    # the bytes of the regular files of the tar, the same for both sides
                    any_["mib"] = D.files[k]["apparent"] / MiB
                start = op.startswith("start")
                lines.append(
                    f"| {label} | {D.img[k]} | {'-' if start else fmt(any_['files'])} | {'-' if start else fmt(any_['mib'], 1)} | "
                    f"{'SliceFS' if side == 'slicefs' else 'plain'} | {rng(D.secs(k, op, side), 2)} | "
                    f"{'-' if start else fmt(med(D.per(k, op, side, 'files_s')))} | {'-' if start else fmt(med(D.per(k, op, side, 'mib_s')), 1)} | "
                    f"{'-' if start else fmt(med(D.per(k, op, side, 'cpu_file')), 3)} | "
                    f"{'-' if start or side == 'plain' else fmt(med(D.per(k, op, side, 'dcpu_file')), 3)} | "
                    f"{rng(D.per(k, op, side, 'hwm')) if side == 'slicefs' else '-'} | "
                    f"{('**' + rng(D.ratio(k, op), 2) + '**') if side == 'slicefs' else ''} |")
    if part == "import":
        lines.append("")
        lines.append("| Image | Plain dir, MiB (`du`) | SliceFS store right after the sync, MiB | SliceFS store after the unmount, MiB | Unmount, s |")
        lines.append("|---|---|---|---|---|")
        for k in D.order:
            sp = lambda side, st=None: [int(d["kib"]) / 1024 for d in D.space if d.get("part") == "import" and d.get("img") == k
                                        and d["side"] == side and (st is None or d.get("state") == st)]
            if sp("plain"):
                lines.append(f"| {D.img[k]} | {rng(sp('plain'))} | {rng(sp('slicefs', 'after_sync'))} | "
                             f"{rng(sp('slicefs', 'after_unmount'))} | {rng(D.unmount.get(k, []), 2)} |")
    return "\n".join(lines) if len(lines) > 2 else "(no timed rows)"


DIAG = [("walk", "stat of every file"), ("opens", "open and close of every file"), ("treerd", "read of every file")]


def diag_table(D):
    keys = sorted({d for (d, op, _) in D.rows if op.startswith("walk_")})
    if not keys:
        return "(no readdiag rows)"
    lines = []
    for k in keys:
        lines.append(f"Image: {D.img.get(k, k)}. Seconds, median [range] over the rounds; daemon CPU in seconds.")
        lines.append("")
        lines.append("| Step | Plain dir | SliceFS, store of this image only | SliceFS, store of all images | "
                     "Daemon CPU, one image / all images | All images / one image (time, paired) |")
        lines.append("|---|---|---|---|---|---|")
        for op, label in DIAG:
            for t in ("cold", "warm"):
                o = f"{op}_{t}"
                a, b = D.get(k, o, "single"), D.get(k, o, "shared")
                pr = [b[r]["sec"] / a[r]["sec"] for r in sorted(b) if r in a and a[r]["sec"] > 0]
                lines.append(f"| {label}, {t} | {rng(D.secs(k, o, 'plain'), 2)} | {rng(D.secs(k, o, 'single'), 2)} | "
                             f"{rng(D.secs(k, o, 'shared'), 2)} | {fmt(med(D.per(k, o, 'single', 'dcpu')), 1)} / "
                             f"{fmt(med(D.per(k, o, 'shared', 'dcpu')), 1)} | {rng(pr, 2)} |")
        sp = [d for d in D.space if d.get("part") == "readdiag" and d.get("store") == "one"]
        if sp:
            lines.append("")
            lines.append(f"The store with only this image uses {fmt(int(sp[-1]['kib']) / 1024)} MiB.")
    return "\n".join(lines)


def lists(D, cum, s_mib):
    out = {"better": [], "worse": [], "equal": []}
    for op, label, _ in OPS:
        for k in D.order:
            rs = D.ratio(k, op)
            if not rs:
                continue
            m = med(rs)
            v = "worse" if m > WORSE else "better" if m < BETTER else "equal"
            out[v].append(f"- **{label}, {D.img[k]}:** SliceFS needs {m:.2f}x the time of the plain dir "
                          f"(range {min(rs):.2f}-{max(rs):.2f}; {fmt(med(D.secs(k, op, 'plain')), 2)} s plain, "
                          f"{fmt(med(D.secs(k, op, 'slicefs')), 2)} s SliceFS).")
    if cum and s_mib:
        last = cum[-1]
        for name, v in (("the plain rootfs (`du`)", mib(last["cum_plain_kib"] * 1024)),
                        ("Docker's unpacked layers", mib(last["cum_docker_u"])),
                        ("Docker's unpacked layers + stored blobs", mib(last["cum_docker_u"] + last["cum_docker_c"])),
                        ("whole-file dedup", mib(last["cum_new_content"]))):
            if not v:
                continue
            r = s_mib / v
            out["better" if r < 1 else "worse" if r > 1 else "equal"].append(
                f"- **Space, all {len(cum)} images:** the SliceFS store is {fmt(s_mib)} MiB, {name} is {fmt(v)} MiB "
                f"(SliceFS / that = {r:.2f}).")
    rss = [h for k in D.order for op, _, _ in OPS for h in D.per(k, op, "slicefs", "hwm")]
    if rss:
        out["worse"].append(f"- **Memory:** the plain dir has no daemon. The peak RSS of the SliceFS daemon in the timed rows "
                            f"is {rng(rss)} MiB (median [range]).")
    return {k: "\n".join(v) if v else "- (none)" for k, v in out.items()}


def noise(D):
    lines = []
    for op, label, _ in OPS:
        for k in D.order:
            for side in ("plain", "slicefs"):
                w = D.secs(k, op, side)
                if len(w) > 1 and min(w) > 0 and max(w) / min(w) > SPREAD:
                    lines.append(f"- {label}, {D.img[k]}, {'SliceFS' if side == 'slicefs' else 'plain'}: the slowest round "
                                 f"took {max(w) / min(w):.2f}x the time of the fastest round.")
    return "\n".join(lines) if lines else "- (none)"


def profiles(raw, D):
    d = os.path.join(raw, "prof")
    if not os.path.isdir(d):
        return "(no profile data)"
    names = [("import", "Import (tar -x into a new store)"), ("read_all_cold", "Read every file, cold (overlay on a tag mount)"),
             ("start_cold", "Start-like commands, cold")]
    found = {}
    for fn in os.listdir(d):
        m = re.match(r"(.+)\.folded(\.gz)?$", fn)
        if m:
            found[m.group(1)] = mt.load_folded(os.path.join(d, fn))
    steps = sorted(mt.STEP_NAMES)
    cols = [n for n, _ in names if n in found]
    if not cols:
        return "(no profile data)"
    sh = {n: mt.shares(found[n], False, with_mem=True) for n in cols}
    lines = ["| Step | " + " | ".join(dict(names)[n] for n in cols) + " |", "|---|" + "---|" * len(cols)]
    order = sorted(steps, key=lambda s: -sum(sh[n][0].get(s, 0) for n in cols))
    for s in order:
        if all(sh[n][0].get(s, 0) == 0 for n in cols):
            continue
        lines.append(f"| {mt.STEP_NAMES[s]} | " + " | ".join(f"{sh[n][0].get(s, 0) * 100:.1f}% (memory {sh[n][1].get(s, 0) * 100:.1f}%)"
                                                             for n in cols) + " |")
    lines.append("| Profile samples (on CPU) | " + " | ".join(str(sh[n][2]) for n in cols) + " |")
    for n in cols:
        c = mt.mem_callers(found[n], False)
        if c:
            lines.append(f"\n{dict(names)[n]}: memory work happens under {c}.")
    return "\n".join(lines)


def records(D):
    keep = ("COMMIT", "CMD", "HOSTOS", "DOCKER", "PULLED", "HOST", "FS ", "TOOLS", "EXIT", "== ", "done ", "CHECK")
    out = [l for l in D.host + D.lines if l.startswith(keep) and not l.startswith("DOCKERDF")]
    ld = [l for l in D.host if l.startswith("LOAD host")]
    loads = [float(re.findall(r"[\d.]+", l.split()[3] if "{" not in l else l.split("{")[1])[0]) for l in ld if re.findall(r"[\d.]+", l)]
    if loads:
        out.append(f"LOAD host (1-minute load average every 60 s while the container ran): {rng(loads, 1)} (median [range]), {len(loads)} samples")
    return "```text\n" + "\n".join(out) + "\n```"


def images_table(D):
    df = {kv(l)["key"]: kv(l) for l in D.host if l.startswith("DOCKERDF ")}
    lines = ["| Image | Architecture | Image id (12) | Pulled by this run | `docker system df -v`: size / shared / unique |", "|---|---|---|---|---|"]
    pulled = {l.split()[1] for l in D.host if l.startswith("PULLED ")}
    for l in D.host:
        if not l.startswith("IMAGE "):
            continue
        d = kv(l)
        x = df.get(d["key"], {})
        lines.append(f"| {d['image']} | {d['arch']} | {d['id'].split(':')[-1][:12]} | {'yes' if d['image'] in pulled else 'no'} | "
                     f"{x.get('size', '-')} / {x.get('shared', '-')} / {x.get('unique', '-')} |")
    return "\n".join(lines)


def header(D):
    trees, codes = [], []
    for l in D.host:
        if l.startswith("COMMIT "):
            m = re.match(r"COMMIT (\S+)(?: \(code: (\S+)\))?", l)
            if m.group(1) not in trees:
                trees.append(m.group(1))
            if m.group(2) and m.group(2) not in codes:
                codes.append(m.group(2))
    dates = sorted(set(re.findall(r"date=(\d{4}-\d\d-\d\dT[\d:]+Z)", "\n".join(l for l in D.host + D.lines if l.startswith("==")))))
    span = f"{dates[0]} to {dates[-1]}" if dates else "unknown"
    code = (f"Code under test: commit `{'`, `'.join(codes)}` (the last commit that changed `crates/`, `vendor/`, "
            f"`Cargo.toml` or `Cargo.lock`). ") if codes else ""
    return (f"{code}The git trees of the runs: `{'`, `'.join(trees) or 'unknown'}`. "
            f"Start times of the runs (UTC, from the raw files): {span}.")


def fails(D):
    if not D.fails:
        return "- (none: every step of the run completed)"
    out = []
    for l in D.fails:
        m = re.match(r"FAIL blobs key=(\S+) cp: cp: missing file operand", l)
        note = ""
        if m and D.blobstore.get(m.group(1), {}).get("new_blobs") == "0":
            note = (" This image brings no new blob, so `cp` got no file name. This is a fault of the script"
                    " (fixed after this run), not of SliceFS; the row of this image in section 3.3 is correct.")
        elif re.match(r"FAIL dedup key=\S+ on the live mount, content differs", l):
            note = " Issue #706: the same files have the correct content after a new mount (see the CHECK lines in section 8.2)."
        out.append(f"- `{l[:300]}`{note}")
    return "\n".join(out)


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__)
        return 0 if argv else 2
    raw = argv[0]
    out = os.path.join(REPO, "docs", "research", "orbstack-images-on-slicefs.md")
    if "--out" in argv:
        out = argv[argv.index("--out") + 1]
    check = "--check" in argv
    D = Data(raw)
    cum = cumulative(D)
    s_mib, space = summary_space(D, cum)
    ls = lists(D, cum, s_mib)
    blocks = {
        "header": header(D),
        "summary_space": space,
        "summary_time": summary_time(D),
        "better": ls["better"], "worse": ls["worse"], "equal": ls["equal"],
        "dedup_table": dedup_table(D, cum),
        "beyond": beyond(D, cum),
        "blob_table": blob_table(D, cum),
        "ingest_table": ingest_table(D),
        "import_table": timed_table(D, "import"),
        "read_table": timed_table(D, "read,lowerread"),
        "diag_table": diag_table(D),
        "profiles": profiles(raw, D),
        "noise": noise(D),
        "fails": fails(D),
        "images_table": images_table(D),
        "records": records(D),
    }
    tpl = open(os.path.join(HERE, "report-template.md"), encoding="utf-8").read()
    missing = []

    def sub(m):
        k = m.group(1)
        if k not in blocks:
            missing.append(k)
            return f"(no data for {k})"
        return blocks[k]
    doc = re.sub(r"^<!-- generated:(\S+) -->$", sub, tpl, flags=re.M)
    if check:
        cur = open(out, encoding="utf-8").read() if os.path.exists(out) else ""
        if cur != doc:
            print(f"not up to date: {out}")
            return 1
        return 0
    open(out, "w", encoding="utf-8").write(doc)
    if missing:
        print("no data for:", " ".join(missing))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
