#!/usr/bin/env python3
"""Facts of the image files on the bench volume, one line each (images-in.sh).

usage: python3 -I imgstats.py LIST ROOTFS_DIR SAVE_DIR

LIST is the list of run-all.sh (key, image, id, roles; tab-separated), in the
order the images go into the stores. For each image:

  FILES key=K files= dirs= symlinks= hardlinks= other= apparent= new_content=
      from ROOTFS_DIR/K.tar (docker export). apparent = the bytes of the
      regular files. new_content = the bytes of the regular files whose
      SHA-256 no earlier image (and no earlier file of this image) has:
      what a store with whole-file dedup must add for this image.
  LAYER key=K i= diff= blob= media= csize= usize=
      from SAVE_DIR/K (docker save, OCI layout). diff = the layer diff_id
      (the digest of the uncompressed layer), blob = the digest of the
      stored blob, csize = its size, usize = its uncompressed size.
  BLOBS key=K count= bytes=
      all files under SAVE_DIR/K/blobs/sha256 (layers, configs, manifests).
Python 3 standard library only (zstd layers use the zstd program if present).
"""
import gzip
import hashlib
import json
import os
import subprocess
import sys
import tarfile


def files(key, path, seen):
    n = {"files": 0, "dirs": 0, "symlinks": 0, "hardlinks": 0, "other": 0}
    apparent = new = 0
    with tarfile.open(path, "r|") as tf:
        for m in tf:
            if m.isreg():
                n["files"] += 1
                apparent += m.size
                h = hashlib.sha256()
                f = tf.extractfile(m)
                while True:
                    b = f.read(1 << 20)
                    if not b:
                        break
                    h.update(b)
                d = h.digest()
                if d not in seen:
                    seen.add(d)
                    new += m.size
            elif m.isdir():
                n["dirs"] += 1
            elif m.issym():
                n["symlinks"] += 1
            elif m.islnk():
                n["hardlinks"] += 1
            else:
                n["other"] += 1
    print(f"FILES key={key} " + " ".join(f"{k}={v}" for k, v in n.items()) + f" apparent={apparent} new_content={new}", flush=True)


def blob(save, digest):
    return os.path.join(save, "blobs", *digest.split(":", 1))


def usize(path, media):
    if media.endswith("gzip"):
        n = 0
        with gzip.open(path, "rb") as f:
            while True:
                b = f.read(1 << 20)
                if not b:
                    return n
                n += len(b)
    if media.endswith("zstd"):
        try:
            p = subprocess.run(["zstd", "-dc", path], stdout=subprocess.PIPE, check=True)
            return len(p.stdout)
        except Exception:
            return None
    return os.path.getsize(path)


def manifest_of(save, arch):
    idx = json.load(open(os.path.join(save, "index.json")))
    stack = list(idx.get("manifests", []))
    while stack:
        d = stack.pop(0)
        doc = json.load(open(blob(save, d["digest"])))
        if "manifests" in doc:
            plat = [m for m in doc["manifests"] if m.get("platform", {}).get("architecture") in (arch, None)
                    and os.path.exists(blob(save, m["digest"]))]
            stack = plat + stack
            continue
        if "layers" in doc:
            return doc
    return None


def layers(key, save):
    man = manifest_of(save, "amd64") or manifest_of(save, "arm64")
    if not man:
        print(f"FAIL layers key={key} no manifest", flush=True)
        return
    cfg = json.load(open(blob(save, man["config"]["digest"])))
    diffs = cfg.get("rootfs", {}).get("diff_ids", [])
    for i, l in enumerate(man["layers"]):
        p = blob(save, l["digest"])
        media = l.get("mediaType", "")
        kind = "gzip" if media.endswith("gzip") else "zstd" if media.endswith("zstd") else "tar"
        u = usize(p, media) if os.path.exists(p) else None
        d = diffs[i] if i < len(diffs) else "-"
        print(f"LAYER key={key} i={i} diff={d.split(':')[-1][:16]} blob={l['digest'].split(':')[-1][:16]} media={kind} "
              f"csize={l['size']} usize={u if u is not None else '-'}", flush=True)
    c = b = 0
    for root, _, fs in os.walk(os.path.join(save, "blobs")):
        for f in fs:
            c += 1
            b += os.path.getsize(os.path.join(root, f))
    print(f"BLOBS key={key} count={c} bytes={b}", flush=True)


def main(argv):
    if len(argv) != 3:
        print(__doc__)
        return 2
    seen = set()
    for line in open(argv[0]):
        if not line.strip():
            continue
        key = line.split("\t")[0]
        t = os.path.join(argv[1], key + ".tar")
        if os.path.exists(t):
            files(key, t, seen)
        else:
            print(f"FAIL files key={key} no rootfs tar", flush=True)
        s = os.path.join(argv[2], key)
        if os.path.exists(os.path.join(s, "index.json")):
            layers(key, s)
        else:
            print(f"FAIL layers key={key} no saved image", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
