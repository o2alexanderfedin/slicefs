#!/usr/bin/env python3
"""Turn the raw output of the vs-direct benchmark into markdown tables.

usage: python3 -I scripts/bench/vs-direct/make-tables.py RAWDIR [--doc DOC] [--check]

  RAWDIR   the raw dir of run-linux.sh / run-macos.sh (linux-raw.txt,
           linux-prof.txt, prof/*.folded.gz, macos-raw.txt, macos-prof.txt)
  --doc    replace each generated block of DOC (between the lines
           <!-- generated:NAME begin --> and <!-- generated:NAME end -->)
  --check  do not write; exit 1 if DOC or RAWDIR/tables.md is not up to date

It always writes RAWDIR/tables.md (all blocks), except with --check.
Medians and ranges are over the rounds. A ratio is SliceFS time / direct
time of the same round, so its median is the median of the paired ratios.
Python 3 standard library only.
"""
import collections
import gzip
import os
import re
import statistics
import sys

OPS = [
    ("cold_write", "Cold write (new data, fsync)"),
    ("warm_write", "Warm write (same data, new name, fsync)"),
    ("overwrite", "Overwrite in place (same data, fsync)"),
    ("cold_read", "Cold read"),
    ("warm_read", "Warm read (again at once)"),
    ("snapshot", "Snapshot of 2 files (direct: full copy)"),
]
TREE_OPS = [
    ("tree_copy", "Small files: copy in, then sync"),
    ("tree_cold_read", "Small files: cold read"),
    ("tree_warm_read", "Small files: warm read"),
]
SETS = [("rand", "random"), ("text", "text")]
PLATS = [("linux", "Linux"), ("macos", "macOS")]

# The FUSE floor is reused from docs/research/io-performance.md (sections 6.4
# and 8.2, commit f53bb182): a patched daemon that replied at once with no
# work. The patch is not in the repo, so these scripts do not rerun it.
FUSE_FLOOR = {
    "write": {"wall_ms_mib": 1000 / 1232, "cpu_ms_mib": 0.2},
    "read": {"wall_ms_mib": 1000 / 2497, "cpu_ms_mib": 0.35},
}

# Steps of the cost breakdown. Each perf or sample stack is walked from the
# leaf to the root; the first frame that matches a strong pattern gives the
# step. When no frame matches a strong pattern, the first weak (kernel or
# libc) match gives it. Order of the list = order of the test of one frame.
STEPS = [
    ("hash", "Hashing (BLAKE3)", r"blake3"),
    ("zstd", "Compression or decompression (zstd)", r"zstd|ZSTD|HIST_count|FSE_|HUF_"),
    ("chunk", "Chunking (FastCDC)", r"fastcdc|cut_gear|[Cc]hunker"),
    ("index", "Index lookup", r"storage_engine::index|5index|Index4find|Index>::find|::lookup|from_buffer|10from_buffer"),
    ("wal", "Write log (WAL) and fsync", r"oplog|::wal|3wal|per_op|journal|7journal"),
    ("reply", "Reply to the kernel", r"fuser::reply|5reply|ReplyData|data_iov|ResponseSlices|send_reply|reply_raw"),
    ("fuse", "FUSE round trip (request receive, dispatch)", r"fuser::channel|7channel|fuser::session|7session|fuser::request|7request|fuser::ll|Request>::dispatch|dispatch_req"),
    ("pack", "Pack I/O, copies and metadata", r"storage_engine|14storage_engine|chunk_store|11chunk_store|pack|metadata|8metadata|prolly|6prolly|manifest|load_node|slicefs::|7slicefs"),
    ("mem", "Memory (alloc, free, page faults)", r"malloc|free|realloc|mmap|munmap|madvise|page_fault|exc_page_fault|clear_page|_platform_bzero|__rust_alloc|__rust_dealloc|alloc::alloc"),
]
WEAK = [
    ("fuse", r"fuse_dev|fuse_|/dev/fuse"),
    ("pack", r"pread|pwrite|vfs_read|vfs_write|filemap|copy_user|copy_to_user|copy_from_user|ext4|btrfs|ovl_|xfs_|memcpy|memmove|_platform_memmove"),
    ("wal", r"fsync|fdatasync|sync_file_range"),
    ("thread", r"futex|schedule|__psynch|pthread_cond|__ulock|swtch|sched_yield|try_to_wake_up"),
]
STEP_NAMES = dict((k, n) for k, n, _ in STEPS)
STEP_NAMES["thread"] = "Thread hand-off (futex, scheduler)"
STEP_NAMES["other"] = "Not attributed"
STEP_ORDER = ["fuse", "chunk", "hash", "zstd", "index", "wal", "pack", "reply", "mem", "thread", "other"]
# Leaf frames of a thread that waits (macOS `sample` counts waiting threads).
MAC_WAIT = re.compile(r"^(__psynch_cvwait|__ulock_wait2?|kevent\w*|__select\w*|mach_msg\w*|__workq_kernreturn|"
                      r"__semwait_signal|__recvfrom\w*|__accept\w*|poll|__wait4\w*|__sigsuspend\w*|__open\w*|read|recv\w*)$")


def med(xs):
    return statistics.median(xs) if xs else None


def fmt(x, nd=0):
    if x is None:
        return "-"
    if nd == 0:
        return f"{x:,.0f}"
    return f"{x:,.{nd}f}"


def rng(xs, nd=0):
    if not xs:
        return "-"
    if len(xs) == 1:
        return fmt(xs[0], nd)
    return f"{fmt(med(xs), nd)} [{fmt(min(xs), nd)}-{fmt(max(xs), nd)}]"


def kv(line):
    return dict(p.split("=", 1) for p in line.split()[1:] if "=" in p)


def load_raw(path):
    rows, space, mem, info = [], [], [], []
    if not os.path.exists(path):
        return rows, space, mem, info
    for line in open(path, encoding="utf-8", errors="replace"):
        line = line.rstrip("\n")
        if line.startswith("ROW "):
            d = kv(line)
            for k in ("units", "sec", "ccpu"):
                d[k] = float(d[k])
            for k in ("dcpu", "fcpu", "hwm"):
                d[k] = float(d[k]) if d.get(k, "-") not in ("-", "") else None
            d["r"] = int(d["r"])
            rows.append(d)
        elif line.startswith("SPACE "):
            d = kv(line)
            d["kib"] = float(d["kib"])
            space.append(d)
        elif line.startswith("MEM "):
            mem.append(kv(line))
        elif line.startswith(("HOST", "COMMIT", "CMD", "DATA", "LOAD", "==", "done", "FAIL", "CONTENT_MISMATCH", "UNMOUNT")):
            info.append(line)
    return rows, space, mem, info


class Plat:
    def __init__(self, name, rows, space, mem):
        self.name, self.rows, self.space, self.mem = name, rows, space, mem
        self.by = collections.defaultdict(dict)  # (set, op, side) -> {r: row}
        for d in rows:
            self.by[(d["set"], d["op"], d["side"])][d["r"]] = d

    def get(self, s, op, side):
        return self.by.get((s, op, side), {})

    def rate(self, s, op, side):
        return [d["units"] / d["sec"] for d in self.get(s, op, side).values() if d["sec"] > 0]

    def wall(self, s, op, side):
        return [d["sec"] for d in self.get(s, op, side).values()]

    def ratio(self, s, op):
        a, b = self.get(s, op, "slicefs"), self.get(s, op, "direct")
        return [a[r]["sec"] / b[r]["sec"] for r in a if r in b and b[r]["sec"] > 0]

    def wall_per(self, s, op, side):
        return [d["sec"] * 1000 / d["units"] for d in self.get(s, op, side).values()]

    def cpu_per(self, s, op, side, part):
        out = []
        for d in self.get(s, op, side).values():
            if part == "total":
                v = d["ccpu"] + (d["dcpu"] or 0) + (d["fcpu"] or 0)
            else:
                v = d[part]
                if v is None:
                    continue
            out.append(v * 1000 / d["units"])
        return out

    def hwm(self, s, op):
        if self.name == "linux":
            return [d["hwm"] for d in self.get(s, op, "slicefs").values() if d["hwm"] is not None]
        life = "read" if "read" in op else "write"
        return [float(m["maxrss_mib"]) for m in self.mem if m["set"] == s and m["life"] == life and m.get("maxrss_mib")]

    def space_kib(self, s, side, state):
        return [d["kib"] for d in self.space if d["set"] == s and d["side"] == side and d["state"] == state]


def unit(op):
    if op == "snapshot":
        return "seconds"
    return "files/s" if op.startswith("tree") else "MiB/s"


def summary_table(plats):
    head = "| Operation | Data | " + " | ".join(
        f"{n} direct | {n} SliceFS | {n} time ratio" for _, n in PLATS) + " |"
    lines = [head, "|" + "---|" * (2 + 3 * len(PLATS))]
    for op, label in OPS + TREE_OPS:
        sets = [("tree", "tree")] if op.startswith("tree") else SETS
        for s, sname in sets:
            cells = []
            for p, _ in PLATS:
                pl = plats.get(p)
                if not pl or not pl.get(s, op, "direct"):
                    cells += ["-", "-", "-"]
                    continue
                if op == "snapshot":
                    cells += [fmt(med(pl.wall(s, op, "direct")), 2), fmt(med(pl.wall(s, op, "slicefs")), 2),
                              f"**{rng(pl.ratio(s, op), 2)}**"]
                else:
                    cells += [fmt(med(pl.rate(s, op, "direct"))), fmt(med(pl.rate(s, op, "slicefs"))),
                              f"**{rng(pl.ratio(s, op), 2)}**"]
            u = unit(op)
            lines.append(f"| {label} | {sname} ({u}) | " + " | ".join(cells) + " |")
    # space rows
    for s, sname in SETS + [("tree", "tree")]:
        cells = []
        for p, _ in PLATS:
            pl = plats.get(p)
            if not pl:
                cells += ["-", "-", "-"]
                continue
            if s == "tree":
                d, sl = pl.space_kib(s, "direct", "after_sync"), pl.space_kib(s, "slicefs", "after_unmount")
            else:
                d, sl = pl.space_kib(s, "direct", "after_snapshot"), pl.space_kib(s, "slicefs", "after_snapshot_unmount")
            r = (med(sl) / med(d)) if d and sl else None
            cells += [fmt(med(d) / 1024 if d else None), fmt(med(sl) / 1024 if sl else None), f"**{fmt(r, 2)}**"]
        what = "Space on disk, MiB: tree copy" if s == "tree" else "Space on disk, MiB: 2 files + snapshot"
        lines.append(f"| {what} | {sname} | " + " | ".join(cells) + " |")
    return "\n".join(lines)


def detail_table(pl):
    lines = ["| Operation | Data | Direct | SliceFS | Time ratio | CPU direct, ms/unit | CPU SliceFS, ms/unit | CPU ratio | SliceFS peak RSS, MiB |",
             "|---|---|---|---|---|---|---|---|---|"]
    for op, label in OPS + TREE_OPS:
        sets = [("tree", "tree")] if op.startswith("tree") else SETS
        for s, sname in sets:
            if not pl.get(s, op, "direct"):
                continue
            cd = med(pl.cpu_per(s, op, "direct", "total"))
            cs = med(pl.cpu_per(s, op, "slicefs", "total"))
            cr = cs / cd if cd and cs is not None and cd > 0 else None
            u = "file" if op.startswith("tree") else "MiB"
            if op == "snapshot":
                vd, vs = rng(pl.wall(s, op, "direct"), 2), rng(pl.wall(s, op, "slicefs"), 2)
            else:
                vd, vs = rng(pl.rate(s, op, "direct")), rng(pl.rate(s, op, "slicefs"))
            lines.append(f"| {label} | {sname} ({unit(op)}) | {vd} | {vs} | "
                         f"{rng(pl.ratio(s, op), 2)} | {fmt(cd, 2)} | {fmt(cs, 2)} | {fmt(cr, 1)} | {fmt(med(pl.hwm(s, op)))} |")
    return "\n".join(lines)


def cpu_split_table(pl):
    mac = pl.name == "macos"
    head = "| Operation | Data | Direct client | SliceFS client | SliceFS daemon |" + (" FUSE-T processes |" if mac else "") + " Unit |"
    lines = [head, "|---|---|---|---|---|" + ("---|" if mac else "") + "---|"]
    for op, label in OPS + TREE_OPS:
        sets = [("tree", "tree")] if op.startswith("tree") else SETS
        for s, sname in sets:
            if not pl.get(s, op, "direct"):
                continue
            u = "ms/file" if op.startswith("tree") else "ms/MiB"
            cells = [rng(pl.cpu_per(s, op, "direct", "ccpu"), 2), rng(pl.cpu_per(s, op, "slicefs", "ccpu"), 2),
                     rng(pl.cpu_per(s, op, "slicefs", "dcpu"), 2)]
            if mac:
                cells.append(rng(pl.cpu_per(s, op, "slicefs", "fcpu"), 2))
            lines.append(f"| {label} | {sname} | " + " | ".join(cells) + f" | {u} |")
    return "\n".join(lines)


def space_table(pl):
    lines = ["| Data | State | Logical data, MiB | Direct, MiB | SliceFS, MiB | SliceFS / direct |", "|---|---|---|---|---|---|"]
    for s, sname in SETS:
        for dst, sst, what in [("after_fsync", "after_fsync", "2 files, after fsync (SliceFS: with the write log)"),
                               ("after_snapshot", "after_snapshot_unmount", "2 files + a snapshot (SliceFS: after unmount)")]:
            d, sl = pl.space_kib(s, "direct", dst), pl.space_kib(s, "slicefs", sst)
            logical = [float(x["logical_mib"]) for x in pl.space if x["set"] == s and x["state"] == sst]
            if not d or not sl:
                continue
            lines.append(f"| {sname} | {what} | {fmt(med(logical))} | {fmt(med(d) / 1024, 1)} | {fmt(med(sl) / 1024, 1)} | {fmt(med(sl) / med(d), 2)} |")
    d = pl.space_kib("tree", "direct", "after_sync")
    for st, what in [("after_sync", "tree, after sync (SliceFS: with the write log)"), ("after_unmount", "tree, after unmount")]:
        sl = pl.space_kib("tree", "slicefs", st)
        if d and sl:
            lines.append(f"| tree | {what} | - | {fmt(med(d) / 1024, 1)} | {fmt(med(sl) / 1024, 1)} | {fmt(med(sl) / med(d), 2)} |")
    return "\n".join(lines)


def tree_table(pl, tree_mib):
    lines = ["| Operation | Direct files/s | SliceFS files/s | Direct MiB/s | SliceFS MiB/s | Time ratio | Direct CPU ms/file | SliceFS CPU ms/file |",
             "|---|---|---|---|---|---|---|---|"]
    for op, label in TREE_OPS:
        if not pl.get("tree", op, "direct"):
            continue
        fd, fs = med(pl.rate("tree", op, "direct")), med(pl.rate("tree", op, "slicefs"))
        n = next(iter(pl.get("tree", op, "direct").values()))["units"]
        md = fd * tree_mib / n if fd and tree_mib else None
        ms = fs * tree_mib / n if fs and tree_mib else None
        lines.append(f"| {label} | {fmt(fd)} | {fmt(fs)} | {fmt(md, 1)} | {fmt(ms, 1)} | {rng(pl.ratio('tree', op), 2)} | "
                     f"{fmt(med(pl.cpu_per('tree', op, 'direct', 'total')), 3)} | {fmt(med(pl.cpu_per('tree', op, 'slicefs', 'total')), 3)} |")
    return "\n".join(lines)


# ---- profiles ---------------------------------------------------------------
STRONG = [(k, re.compile(p)) for k, _, p in STEPS]
WEAKR = [(k, re.compile(p)) for k, p in WEAK]


def classify(frames):
    """frames: leaf first."""
    weak = None
    for f in frames:
        for k, rx in STRONG:
            if rx.search(f):
                return k
        if weak is None:
            for k, rx in WEAKR:
                if rx.search(f):
                    weak = k
                    break
    return weak or "other"


def load_folded(path):
    op = gzip.open if path.endswith(".gz") else open
    out = []
    with op(path, "rt", encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.rstrip("\n")
            if not line:
                continue
            stack, _, n = line.rpartition(" ")
            out.append((stack.split(";")[::-1], int(n)))
    return out


def parse_sample(text):
    """macOS `sample` call graph -> list of (frames leaf first, self count)."""
    out, stack = [], []  # stack of (col, name, count, childsum)
    pat = re.compile(r"^([ +!:|]*)(\d+) (.*?)(?:  \(in .*)?$")

    def pop_to(col):
        while stack and stack[-1][0] >= col:
            c, name, cnt, cs = stack.pop()
            self_n = cnt - cs
            if self_n > 0:
                out.append(([name] + [s[1] for s in reversed(stack)], self_n))
    for line in text.splitlines():
        m = pat.match(line)
        if not m:
            continue
        col = len(m.group(1))
        name = m.group(3).strip()
        cnt = int(m.group(2))
        pop_to(col)
        if stack:
            stack[-1][3] += cnt
        stack.append([col, name, cnt, 0])
    pop_to(-1)
    return out


def shares(samples, mac=False):
    c = collections.Counter()
    for frames, n in samples:
        if mac and frames and MAC_WAIT.match(frames[0].split()[0] if frames[0] else ""):
            continue
        if any(f.startswith("Thread_") for f in frames) and len(frames) == 1:
            continue
        c[classify(frames)] += n
    tot = sum(c.values())
    return {k: c[k] / tot for k in c} if tot else {}, tot


def load_linux_prof(raw):
    prof = {}
    d = os.path.join(raw, "prof")
    if os.path.isdir(d):
        for fn in sorted(os.listdir(d)):
            m = re.match(r"(.+)\.folded(\.gz)?$", fn)
            if m:
                prof[m.group(1)] = load_folded(os.path.join(d, fn))
    strace = {}
    p = os.path.join(raw, "linux-prof.txt")
    if os.path.exists(p):
        cur = None
        for line in open(p, encoding="utf-8", errors="replace"):
            m = re.match(r"--- strace .* name=(\S+) units=(\S+) unit=(\S+)", line)
            if m:
                cur = m.group(1)
                strace[cur] = {"units": float(m.group(2)), "unit": m.group(3), "calls": {}, "secs": {}}
                continue
            if line.startswith("--- "):
                cur = None
                continue
            f = line.split()
            if cur and len(f) >= 5 and re.match(r"^[\d.]+$", f[0]) and f[-1] not in ("total", "syscall"):
                try:
                    strace[cur]["calls"][f[-1]] = int(f[3])
                    strace[cur]["secs"][f[-1]] = float(f[1])
                except ValueError:
                    pass
    return prof, strace


def load_mac_prof(raw):
    p = os.path.join(raw, "macos-prof.txt")
    out = {}
    if not os.path.exists(p):
        return out
    cur, buf = None, []
    for line in open(p, encoding="utf-8", errors="replace"):
        m = re.match(r"--- sample name=(\S+)", line)
        if m or line.startswith("== "):
            if cur:
                out[cur] = parse_sample("".join(buf))
            cur, buf = (m.group(1) if m else None), []
            continue
        if cur:
            buf.append(line)
    if cur:
        out[cur] = parse_sample("".join(buf))
    return out


BREAK = [
    ("cold_read", "rand", "Cold read, random data"),
    ("cold_read", "text", "Cold read, text data"),
    ("warm_read", "rand", "Warm read, random data"),
    ("cold_write", "rand", "Cold write (new data), random"),
    ("cold_write", "text", "Cold write (new data), text"),
    ("warm_write", "rand", "Warm write (duplicate data), random"),
    ("warm_write", "text", "Warm write (duplicate data), text"),
    ("tree_copy", "tree", "Small files: copy in"),
    ("tree_cold_read", "tree", "Small files: cold read"),
]


def mem_callers(samples, mac, n=4):
    c, tot = collections.Counter(), 0
    for frames, k in samples:
        if mac and frames and MAC_WAIT.match(frames[0].split()[0] if frames[0] else ""):
            continue
        if classify(frames) != "mem":
            continue
        tot += k
        u = next((f for f in frames if "::" in f and not re.match(r"<?(alloc|core|std)::", f)), "other")
        u = re.sub(r"::\{closure#\d+\}", "", u)
        c[u[:90]] += k
    if not tot:
        return None
    return ", ".join(f"`{name}` {v * 100 / tot:.0f}%" for name, v in c.most_common(n))


def breakdown(pl, prof_samples, mac, op, s):
    key = op if s == "tree" else f"{op}.{s}"
    smp = prof_samples.get(key)
    if not pl or not pl.get(s, op, "slicefs") or not smp:
        return None
    sh, nsamp = shares(smp, mac)
    u = "ms/file" if s == "tree" else "ms/MiB"
    wd, ws = med(pl.wall_per(s, op, "direct")), med(pl.wall_per(s, op, "slicefs"))
    dcpu = med(pl.cpu_per(s, op, "slicefs", "dcpu"))
    ccs, ccd = med(pl.cpu_per(s, op, "slicefs", "ccpu")), med(pl.cpu_per(s, op, "direct", "ccpu"))
    col = "Share of busy daemon samples" if mac else "Share of daemon CPU"
    lines = [f"| Item | {col} | {u} | Kind |", "|---|---|---|---|"]
    lines.append(f"| Wall time, direct | - | {fmt(wd, 3)} | measured |")
    lines.append(f"| Wall time, SliceFS | - | {fmt(ws, 3)} | measured |")
    lines.append(f"| **Gap to direct (wall)** | - | **{fmt(ws - wd if ws is not None and wd is not None else None, 3)}** | measured |")
    lines.append(f"| Client CPU, direct (user + kernel) | - | {fmt(ccd, 3)} | measured |")
    lines.append(f"| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | {fmt(ccs, 3)} | measured |")
    if mac:
        lines.append(f"| FUSE-T processes CPU (not profiled) | - | {fmt(med(pl.cpu_per(s, op, 'slicefs', 'fcpu')), 3)} | measured |")
    lines.append(f"| Daemon CPU, all steps | 100% | {fmt(dcpu, 3)} | measured |")
    for k in STEP_ORDER:
        if k not in sh:
            continue
        if mac:
            lines.append(f"| - {STEP_NAMES[k]} | {sh[k] * 100:.1f}% | - | sample: on CPU or in a system call |")
            continue
        v = sh[k] * dcpu if dcpu is not None else None
        lines.append(f"| - {STEP_NAMES[k]} | {sh[k] * 100:.1f}% | {fmt(v, 3)} | derived: share x daemon CPU |")
    if not mac and s != "tree":
        fl = FUSE_FLOOR["read" if "read" in op else "write"]
        lines.append(f"| FUSE floor, wall (a reply with no work; reused, not rerun) | - | {fmt(fl['wall_ms_mib'], 3)} | reused |")
        lines.append(f"| FUSE floor, daemon CPU (reused, not rerun) | - | {fmt(fl['cpu_ms_mib'], 3)} | reused |")
    callers = mem_callers(smp, mac)
    if callers:
        lines.append(f"\nThe memory step happens under these functions (share of the memory step): {callers}.")
    lines.append(f"\nProfile samples: {nsamp} ({'macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy' if mac else 'Linux perf, on CPU only'}).")
    return "\n".join(lines)


def syscall_table(strace):
    names = ["read", "writev", "write", "pread64", "pwrite64", "fsync", "fdatasync", "futex"]
    lines = ["| Run | Unit | Total calls/unit | " + " | ".join(names) + " | Other | fsync+fdatasync wall, ms/unit |",
             "|---|---|---|" + "---|" * (len(names) + 2)]
    for key in sorted(strace):
        st = strace[key]
        u = st["units"]
        tot = sum(st["calls"].values())
        named = sum(st["calls"].get(n, 0) for n in names)
        fs = (st["secs"].get("fsync", 0) + st["secs"].get("fdatasync", 0)) * 1000 / u
        lines.append(f"| {key} | {st['unit']} | {tot / u:.1f} | " + " | ".join(f"{st['calls'].get(n, 0) / u:.1f}" for n in names)
                     + f" | {(tot - named) / u:.1f} | {fs:.3f} |")
    return "\n".join(lines)


def top_steps(prof_samples, mac, op, s, n=3):
    key = op if s == "tree" else f"{op}.{s}"
    smp = prof_samples.get(key)
    if not smp:
        return None
    sh, _ = shares(smp, mac)
    best = sorted(sh.items(), key=lambda kv_: -kv_[1])[:n]
    return ", ".join(f"{STEP_NAMES[k].split(' (')[0].lower()} {v * 100:.0f}%" for k, v in best)


def plat_phrase(pl, s, op):
    r = med(pl.ratio(s, op)) if pl else None
    if r is None:
        return None
    if op == "snapshot":
        return f"{r:.2f}x the time ({fmt(med(pl.wall(s, op, 'direct')), 2)} s direct, {fmt(med(pl.wall(s, op, 'slicefs')), 2)} s SliceFS)"
    return f"{r:.2f}x the time ({fmt(med(pl.rate(s, op, 'direct')))} against {fmt(med(pl.rate(s, op, 'slicefs')))} {unit(op)})"


def worse_list(plats, lprof, mprof):
    out = []
    for op, label in OPS + TREE_OPS:
        sets = [("tree", "small files")] if op.startswith("tree") else SETS
        for s, sname in sets:
            parts, slower = [], False
            for p, n in PLATS:
                pl = plats.get(p)
                ph = plat_phrase(pl, s, op)
                if ph:
                    parts.append(f"{n}: {ph}")
                    slower = slower or med(pl.ratio(s, op)) > 1.1
            if not slower:
                continue
            line = f"- **{label}, {sname}.** SliceFS needs " + "; ".join(parts) + "."
            pl = plats.get("linux")
            if pl and pl.get(s, op, "slicefs"):
                u = "ms per file" if s == "tree" else "ms per MiB"
                line += (f" Linux CPU: {fmt(med(pl.cpu_per(s, op, 'slicefs', 'total')), 2)} {u} (daemon + client) against "
                         f"{fmt(med(pl.cpu_per(s, op, 'direct', 'total')), 2)} {u} (direct client).")
            ts = top_steps(lprof, False, op, s)
            if ts:
                line += f" Largest steps of the daemon CPU (Linux perf): {ts}."
            ts = top_steps(mprof, True, op, s)
            if ts:
                line += f" (macOS sample, busy threads, with time blocked in system calls: {ts}.)"
            out.append(line)
    # memory and the write log
    pl = plats.get("linux")
    if pl:
        w = [h for s, _ in SETS for op in ("cold_write", "warm_write", "overwrite") for h in pl.hwm(s, op)]
        r = [h for s, _ in SETS for op in ("cold_read", "warm_read") for h in pl.hwm(s, op)]
        out.append(f"- **Memory.** Direct access has no daemon. The SliceFS daemon peak RSS (resident memory) on Linux: "
                   f"{rng(w)} MiB in the write steps and {rng(r)} MiB in the read steps.")
    for p, n in PLATS:
        pl = plats.get(p)
        if not pl:
            continue
        bits = []
        for s, sname in SETS:
            d, sl = pl.space_kib(s, "direct", "after_fsync"), pl.space_kib(s, "slicefs", "after_fsync")
            if d and sl:
                bits.append(f"{sname}: {fmt(med(sl) / 1024)} MiB against {fmt(med(d) / 1024)} MiB direct")
        if bits:
            out.append(f"- **Space before the commit ({n}).** Right after the fsync of 2 files, the write log also holds the data: "
                       + "; ".join(bits) + ".")
    return "\n".join(out)


def better_list(plats):
    out = []
    for op, label in OPS + TREE_OPS:
        sets = [("tree", "small files")] if op.startswith("tree") else SETS
        for s, sname in sets:
            parts, faster = [], False
            for p, n in PLATS:
                pl = plats.get(p)
                ph = plat_phrase(pl, s, op)
                if ph:
                    parts.append(f"{n}: {ph}")
                    faster = faster or med(pl.ratio(s, op)) < 0.9
            if faster:
                out.append(f"- **{label}, {sname}.** SliceFS needs " + "; ".join(parts) + ".")
    for s, sname in SETS:
        parts = []
        for p, n in PLATS:
            pl = plats.get(p)
            if not pl:
                continue
            d, sl = pl.space_kib(s, "direct", "after_snapshot"), pl.space_kib(s, "slicefs", "after_snapshot_unmount")
            logical = [float(x["logical_mib"]) for x in pl.space if x["set"] == s and x["state"] == "after_snapshot_unmount"]
            if d and sl and logical:
                one = med(logical) / 4
                parts.append(f"{n}: {fmt(med(sl) / 1024)} MiB against {fmt(med(d) / 1024)} MiB direct "
                             f"({med(sl) / med(d):.2f}x; {med(sl) / 1024 / one:.2f} MiB per MiB of unique data)")
        if parts:
            out.append(f"- **Space, {sname} data: 2 files with the same content plus a snapshot of both "
                       f"(4 logical copies).** " + "; ".join(parts) + ".")
    parts = []
    for p, n in PLATS:
        pl = plats.get(p)
        if pl:
            d, sl = pl.space_kib("tree", "direct", "after_sync"), pl.space_kib("tree", "slicefs", "after_unmount")
            if d and sl:
                parts.append(f"{n}: {fmt(med(sl) / 1024, 1)} MiB against {fmt(med(d) / 1024, 1)} MiB direct ({med(sl) / med(d):.2f}x)")
    if parts:
        out.append("- **Space, small files (after unmount).** " + "; ".join(parts) + ".")
    return "\n".join(out)


def info_block(info, host):
    keep = [l for l in host + info if l.startswith(("COMMIT", "CMD", "HOST", "HOSTOS", "DOCKER", "DATA", "== "))]
    loads = [l for l in host + info if l.startswith("LOAD")]
    fails = [l for l in info if l.startswith(("FAIL", "CONTENT_MISMATCH"))]
    out = ["```text"] + keep
    if loads:
        out.append(f"LOAD samples: {len(loads)}; first: {loads[0]}; last: {loads[-1]}")
    out.append(f"failed rows: {len(fails)}" + ("".join("\n  " + f for f in fails)))
    out.append("```")
    return "\n".join(out)


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__)
        return 0 if argv else 2
    raw = argv[0]
    doc = None
    check = "--check" in argv
    if "--doc" in argv:
        doc = argv[argv.index("--doc") + 1]
    plats, infos = {}, {}
    for p, _ in PLATS:
        rows, space, mem, info = load_raw(os.path.join(raw, f"{p}-raw.txt"))
        if rows:
            plats[p] = Plat(p, rows, space, mem)
        infos[p] = info
    host = []
    hp = os.path.join(raw, "linux-host.txt")
    if os.path.exists(hp):
        host = [l.rstrip("\n") for l in open(hp, encoding="utf-8")]
    lprof, lstrace = load_linux_prof(raw)
    mprof = load_mac_prof(raw)

    def tree_mib(p):
        for l in infos.get(p, []):
            m = re.search(r"DATA tree files=(\d+) apparent_kib=(\d+)", l)
            if m:
                return int(m.group(2)) / 1024
        return None

    blocks = collections.OrderedDict()
    blocks["summary"] = summary_table(plats)
    blocks["better"] = better_list(plats)
    blocks["worse"] = worse_list(plats, lprof, mprof)
    for p, n in PLATS:
        if p in plats:
            blocks[f"detail-{p}"] = detail_table(plats[p])
            blocks[f"cpu-{p}"] = cpu_split_table(plats[p])
            blocks[f"space-{p}"] = space_table(plats[p])
            blocks[f"tree-{p}"] = tree_table(plats[p], tree_mib(p))
            blocks[f"info-{p}"] = info_block(infos[p], host if p == "linux" else [])
    for op, s, label in BREAK:
        for p, n in PLATS:
            b = breakdown(plats.get(p), lprof if p == "linux" else mprof, p == "macos", op, s)
            if b:
                blocks[f"break-{p}-{op}-{s}"] = f"**{n}: {label}**\n\n" + b
    if lstrace:
        blocks["syscalls-linux"] = syscall_table(lstrace)

    text = "".join(f"<!-- generated:{k} begin -->\n{v}\n<!-- generated:{k} end -->\n\n" for k, v in blocks.items())
    rc = 0
    tpath = os.path.join(raw, "tables.md")
    if check:
        if not os.path.exists(tpath) or open(tpath, encoding="utf-8").read() != text:
            print(f"not up to date: {tpath}")
            rc = 1
    else:
        open(tpath, "w", encoding="utf-8").write(text)
    if doc:
        src = open(doc, encoding="utf-8").read()
        new = src
        for k, v in blocks.items():
            rx = re.compile(rf"(<!-- generated:{re.escape(k)} begin -->\n).*?(\n<!-- generated:{re.escape(k)} end -->)", re.S)
            new = rx.sub(lambda m: m.group(1) + v + m.group(2), new)
        missing = [k for k in re.findall(r"<!-- generated:(\S+) begin -->", src) if k not in blocks]
        if missing:
            print("blocks in the doc with no data:", " ".join(missing))
            rc = 1
        if check:
            if new != src:
                print(f"not up to date: {doc}")
                rc = 1
        elif new != src:
            open(doc, "w", encoding="utf-8").write(new)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
