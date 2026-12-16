#!/usr/bin/env python3
"""The lister of the format-11 fixture manifest (Phase 52, issue #156).

The one place that writes and reads the entry lines of
`crates/slicefs/tests/fixtures/store-v11/MANIFEST`. The maker of the fixture
used it once (over the source trees and over the v2.6.0 mounts); the Linux
FUSE check uses it on each run.

Usage: python3 -I fixture-list.py MODE ARGS...

  list DIR              the entry lines of the tree DIR (the root itself is
                        not listed), sorted by the raw path bytes
  section MANIFEST REF  the entry lines of the block `entries REF`, as they are
  refs MANIFEST         `NAME KIND TARGET` for each `ref` line
  sums MANIFEST REF     one `sha256sum` line (`<sha>  <raw path>`, bytes) for
                        each regular file of the block `entries REF`
  selftest              check the encoder and the modes on a temp tree

An entry line is `<path>  <sha256>  <size>  <mode>` (two spaces between the
fields). The path is relative to the root, parts joined by `/`. Each byte from
0x21 to 0x7E except `%` is kept; every other byte is `%XX` (uppercase hex).
A regular file: the SHA-256 of the content, the size, `st_mode` in octal. A
symlink: the SHA-256 of the target bytes, the target length, always `120777`.
A directory: `-`, `-`, `st_mode` in octal. Any other file type: exit 2.

Python 3 standard library only.
"""
import hashlib
import os
import stat
import sys
import tempfile

PIECE = 64 * 1024


def enc(raw):
    """The path rule of the manifest: bytes 0x21..0x7E except `%` stay."""
    out = []
    for b in raw:
        if 0x21 <= b <= 0x7E and b != 0x25:
            out.append(chr(b))
        else:
            out.append("%%%02X" % b)
    return "".join(out)


def dec(text):
    """The inverse of `enc`: `%XX` back to its byte."""
    out = bytearray()
    i = 0
    while i < len(text):
        c = text[i]
        if c == "%":
            out.append(int(text[i + 1:i + 3], 16))
            i += 3
        else:
            out.append(ord(c))
            i += 1
    return bytes(out)


def entry(root, rel):
    """The entry line of `rel` (bytes, relative to `root`)."""
    path = os.path.join(root, rel)
    st = os.lstat(path)
    if stat.S_ISREG(st.st_mode):
        h = hashlib.sha256()
        with open(path, "rb") as f:
            while True:
                piece = f.read(PIECE)
                if not piece:
                    break
                h.update(piece)
        return "%s  %s  %d  %o" % (enc(rel), h.hexdigest(), st.st_size, st.st_mode)
    if stat.S_ISLNK(st.st_mode):
        target = os.readlink(path)
        return "%s  %s  %d  120777" % (enc(rel), hashlib.sha256(target).hexdigest(), len(target))
    if stat.S_ISDIR(st.st_mode):
        return "%s  -  -  %o" % (enc(rel), st.st_mode)
    sys.stderr.write("fixture-list: %s: not a file, a directory or a symlink\n" % enc(rel))
    sys.exit(2)


def walk(root):
    """The relative paths (bytes) of every entry under `root`, no symlink followed."""
    rels = []
    todo = [b""]
    while todo:
        d = todo.pop()
        for name in os.listdir(os.path.join(root, d) if d else root):
            rel = d + b"/" + name if d else name
            rels.append(rel)
            if stat.S_ISDIR(os.lstat(os.path.join(root, rel)).st_mode):
                todo.append(rel)
    return sorted(rels)


def listing(root):
    root = os.fsencode(root)
    return [entry(root, rel) for rel in walk(root)]


def read_manifest(path):
    with open(path, "rb") as f:
        return f.read().decode("ascii").split("\n")


def section(lines, ref):
    """The entry lines of the block `entries REF` (None: no such block)."""
    head = "entries " + ref
    if head not in lines:
        return None
    out = []
    for line in lines[lines.index(head) + 1:]:
        if line == "":
            break
        out.append(line)
    return out


def refs(lines):
    out = []
    for line in lines:
        if line.startswith("ref "):
            parts = line.split(" ")
            if len(parts) != 4:
                sys.stderr.write("fixture-list: a bad ref line: %s\n" % line)
                sys.exit(2)
            out.append(" ".join(parts[1:]))
    return out


def sums(block):
    """The `sha256sum` lines (bytes) of the regular files of a block."""
    out = b""
    for line in block:
        path, sha, _size, mode = line.split("  ")
        if not mode.startswith("100"):
            continue
        raw = dec(path)
        if b"\n" in raw or b"\\" in raw:
            sys.stderr.write("fixture-list: %s: sha256sum cannot check this name\n" % path)
            sys.exit(2)
        out += sha.encode("ascii") + b"  " + raw + b"\n"
    return out


def need_section(manifest, ref):
    block = section(read_manifest(manifest), ref)
    if block is None:
        sys.stderr.write("fixture-list: %s has no block entries %s\n" % (manifest, ref))
        sys.exit(2)
    return block


def check(name, got, want):
    if got != want:
        sys.stderr.write("selftest %s: FAIL\n  want: %r\n  got:  %r\n" % (name, want, got))
        sys.exit(1)


def selftest():
    check("enc-raw", enc(b"r\xff\xfe.txt"), "r%FF%FE.txt")
    check("enc-space-percent", enc(b"x y%z"), "x%20y%25z")
    check("dec-raw", dec("r%FF%FE.txt"), b"r\xff\xfe.txt")
    check("dec-space-percent", dec("x%20y%25z"), b"x y%z")
    with tempfile.TemporaryDirectory() as tmp:
        os.mkdir(os.path.join(tmp, "d"))
        with open(os.path.join(tmp, "d", "f.txt"), "wb") as f:
            f.write(b"abc\n")
        open(os.path.join(tmp, "empty"), "wb").close()
        os.symlink("d/f.txt", os.path.join(tmp, "link"))
        os.chmod(os.path.join(tmp, "d"), 0o750)
        os.chmod(os.path.join(tmp, "d", "f.txt"), 0o600)
        os.chmod(os.path.join(tmp, "empty"), 0o644)
        abc = hashlib.sha256(b"abc\n").hexdigest()
        nothing = hashlib.sha256(b"").hexdigest()
        target = hashlib.sha256(b"d/f.txt").hexdigest()
        want = [
            "d  -  -  40750",
            "d/f.txt  %s  4  100600" % abc,
            "empty  %s  0  100644" % nothing,
            "link  %s  7  120777" % target,
        ]
        got = listing(tmp)
        check("list", got, want)
        manifest = os.path.join(tmp, "MANIFEST")
        with open(manifest, "w") as f:
            f.write("format 11\nhash blake3-256\nmade-by v2.6.0 %s\n" % ("0" * 64))
            f.write("ref a branch 1e%s\nref b tag 1e%s\n" % ("1" * 64, "2" * 64))
            f.write("\nentries a\n" + "\n".join(want) + "\n")
            f.write("\nentries b\nx%%20y%%25z  %s  0  100644\n" % nothing)
        lines = read_manifest(manifest)
        check("section-a", section(lines, "a"), want)
        check("section-none", section(lines, "c"), None)
        check("refs", refs(lines), ["a branch 1e" + "1" * 64, "b tag 1e" + "2" * 64])
        check("sums-a", sums(section(lines, "a")), ("%s  d/f.txt\n%s  empty\n" % (abc, nothing)).encode())
        check("sums-b", sums(section(lines, "b")), ("%s  x y%%z\n" % nothing).encode())
    print("selftest ok")


def main(argv):
    mode = argv[1] if len(argv) > 1 else ""
    args = argv[2:]
    if mode == "list" and len(args) == 1:
        for line in listing(args[0]):
            print(line)
    elif mode == "section" and len(args) == 2:
        for line in need_section(args[0], args[1]):
            print(line)
    elif mode == "refs" and len(args) == 1:
        for line in refs(read_manifest(args[0])):
            print(line)
    elif mode == "sums" and len(args) == 2:
        sys.stdout.buffer.write(sums(need_section(args[0], args[1])))
    elif mode == "selftest" and not args:
        selftest()
    else:
        sys.stderr.write(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
