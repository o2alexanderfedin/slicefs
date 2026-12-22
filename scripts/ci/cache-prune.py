#!/usr/bin/env python3
"""Make a cargo build cache smaller before actions/cache saves it.

Usage: python3 -I scripts/ci/cache-prune.py --metadata FILE [--registry DIR] TARGET...
       python3 -I scripts/ci/cache-prune.py --self-test

FILE is the output of `cargo metadata --no-deps --format-version 1` of the
workspace that built TARGET. The script keeps the compiled dependencies and
removes what the next run builds again in any case:

  - in each profile folder (a folder with a .fingerprint folder or a
    .cargo-lock file, for example target/debug, target/release,
    target/cov/debug):
      incremental/, examples/, the files at the top of the folder (the final
      binaries), the files in deps/ of the workspace targets and the
      executables in deps/ (test binaries), the folders in .fingerprint/ and
      build/ of the workspace packages; with the newer build folder layout
      (build/<package>/<hash>/), the folder build/<package> of each
      workspace package and the test binaries of the other packages;
  - each *.profraw and *.profdata file;
  - DIR/src, the unpacked sources of the registry (cargo unpacks them again
    from DIR/cache, with no download).

A name matches only as NAME-<16 hex digits>, so a dependency whose name starts
with the name of a workspace crate stays.

Prints: CACHE-PRUNE <path> before=<MiB> after=<MiB>, for each TARGET and DIR.
"""
import json
import os
import re
import shutil
import stat
import sys
import tempfile

HASH = r"-[0-9a-f]{16}"


def size_mib(path):
    total = 0
    for root, dirs, files in os.walk(path):
        for f in files:
            try:
                total += os.lstat(os.path.join(root, f)).st_size
            except OSError:
                pass
    return total // (1024 * 1024)


LIB_KINDS = {"lib", "rlib", "dylib", "proc-macro", "cdylib", "staticlib"}


def workspace_names(meta):
    """(package names, library target names, all target names), each in the
    form with '-' and with '_'."""
    pkgs, libs, targets = set(), set(), set()
    both = lambda n: {n, n.replace("-", "_")}
    for p in meta.get("packages", []):
        pkgs |= both(p["name"])
        for t in p.get("targets", []):
            targets |= both(t["name"])
            if LIB_KINDS & set(t.get("kind", [])):
                libs |= both(t["name"])
    return pkgs, libs, targets


def remove(path):
    if os.path.isdir(path) and not os.path.islink(path):
        shutil.rmtree(path, ignore_errors=True)
    else:
        try:
            os.remove(path)
        except OSError:
            pass


def profile_dirs(root):
    """Folders up to three levels below root that have a .fingerprint folder
    or a .cargo-lock file. The build folder layout of cargo 1.100 has no
    .fingerprint folder at the top (each build/<package>/<hash>/ has its own
    fingerprint folder), but it has .cargo-lock."""
    out = []
    base = root.rstrip("/").count("/")
    for d, dirs, _ in os.walk(root):
        if os.path.isdir(os.path.join(d, ".fingerprint")) or os.path.isfile(os.path.join(d, ".cargo-lock")):
            out.append(d)
            dirs[:] = []
            continue
        if d.count("/") - base >= 3:
            dirs[:] = []
    return out


def is_exec(path):
    st = os.lstat(path)
    return stat.S_ISREG(st.st_mode) and bool(st.st_mode & 0o111)


TEST_BIN = re.compile(r"^[A-Za-z0-9_]+%s$" % HASH)


def prune_profile(d, pkg_re, tgt_re, pkg_names):
    for sub in ("incremental", "examples"):
        remove(os.path.join(d, sub))
    for e in os.listdir(d):
        p = os.path.join(d, e)
        if os.path.isfile(p) and e != ".cargo-lock":
            remove(p)
    deps = os.path.join(d, "deps")
    if os.path.isdir(deps):
        for e in os.listdir(deps):
            p = os.path.join(deps, e)
            if tgt_re.match(e):
                remove(p)
            elif "." not in e and is_exec(p):
                remove(p)
    for sub in (".fingerprint", "build"):
        s = os.path.join(d, sub)
        if os.path.isdir(s):
            for e in os.listdir(s):
                if pkg_re.match(e):
                    remove(os.path.join(s, e))
    # The build folder layout of newer cargo: build/<package>/<hash>/ holds
    # all output of a package (out/, the library, the test binaries).
    build = os.path.join(d, "build")
    if os.path.isdir(build):
        for e in os.listdir(build):
            p = os.path.join(build, e)
            if e in pkg_names and os.path.isdir(p):
                remove(p)
                continue
            for root, _, files in os.walk(p):
                for f in files:
                    fp = os.path.join(root, f)
                    if TEST_BIN.match(f) and not f.startswith("build_script") and is_exec(fp):
                        remove(fp)

def kept_report(t):
    """The size of each folder two levels below t, and the largest files."""
    lines, files = [], []
    for a in sorted(os.listdir(t)):
        pa = os.path.join(t, a)
        if not os.path.isdir(pa):
            continue
        for b in sorted(os.listdir(pa)):
            pb = os.path.join(pa, b)
            if os.path.isdir(pb):
                lines.append("CACHE-PRUNE kept %s/%s %d" % (a, b, size_mib(pb)))
    for root, _, fs in os.walk(t):
        for f in fs:
            p = os.path.join(root, f)
            try:
                files.append((os.lstat(p).st_size, os.path.relpath(p, t)))
            except OSError:
                pass
    for size, rel in sorted(files, reverse=True)[:10]:
        lines.append("CACHE-PRUNE largest %s %d" % (rel, size // (1024 * 1024)))
    return lines


def prune(meta, targets, registry):
    pkgs, libs, tgts = workspace_names(meta)
    alt = lambda names: "|".join(sorted(map(re.escape, names), key=len, reverse=True)) or "(?!)"
    pkg_re = re.compile(r"^(?:%s)%s$" % (alt(pkgs), HASH))
    # A library is lib<name>-<hash>.rlib/.rmeta/.so; a binary or test is
    # <name>-<hash>, with <name>-<hash>.d and the object files
    # <name>-<hash>.*.o of a build that stopped. A dependency has the second
    # form only for its .d file, which cargo does not read.
    tgt_re = re.compile(r"^(?:lib(?:%s)%s\.|(?:%s)%s(?:\..*)?$)" % (alt(libs), HASH, alt(tgts), HASH))
    lines = []
    for t in targets:
        if not os.path.isdir(t):
            lines.append("CACHE-PRUNE %s missing" % t)
            continue
        before = size_mib(t)
        for d in profile_dirs(t):
            prune_profile(d, pkg_re, tgt_re, {p["name"] for p in meta.get("packages", [])})
        for root, _, files in os.walk(t):
            for f in files:
                if f.endswith((".profraw", ".profdata")):
                    remove(os.path.join(root, f))
        lines.append("CACHE-PRUNE %s before=%d after=%d" % (t, before, size_mib(t)))
        lines += kept_report(t)
    if registry:
        if os.path.isdir(registry):
            before = size_mib(registry)
            remove(os.path.join(registry, "src"))
            lines.append("CACHE-PRUNE %s before=%d after=%d" % (registry, before, size_mib(registry)))
        else:
            lines.append("CACHE-PRUNE %s missing" % registry)
    return lines


def self_test():
    meta = {"packages": [
        {"name": "slicefs-cli", "targets": [{"name": "slicefs_cli", "kind": ["lib"]}, {"name": "slicefs", "kind": ["bin"]},
                                            {"name": "crash_inproc", "kind": ["test"]}, {"name": "crash_load", "kind": ["example"]},
                                            {"name": "tls", "kind": ["test"]}]},
        {"name": "storage", "targets": [{"name": "storage", "kind": ["lib"]}]},
    ]}
    h, h2 = "0123456789abcdef", "fedcba9876543210"
    keep = [
        "debug/deps/libserde-%s.rlib" % h, "debug/deps/libstorage_engine_x-%s.rlib" % h,
        "debug/deps/libstorage_ext-%s.rlib" % h, "debug/deps/libserde_derive-%s.so" % h,
        "debug/.fingerprint/serde-%s/x" % h, "debug/.fingerprint/storage-engine-%s/x" % h,
        "debug/build/serde-%s/out" % h, "debug/.cargo-lock", "debug/deps/libtls-%s.rlib" % h, "cov/debug/deps/libtokio-%s.rlib" % h,
        "reg/cache/x.crate", "reg/index/x",
        "debug/build/aws-sdk-s3/%s/out/libaws_sdk_s3-%s.rlib" % (h, h),
        "debug/build/zstd-sys/%s/out/build_script_build-%s" % (h, h),
        "debug/build/zstd-sys/%s/out/build-script-build" % h,
        # The build folder layout of cargo 1.100: no .fingerprint folder at the top.
        "new/debug/.cargo-lock", "new/debug/build/serde/%s/out/libserde-%s.rlib" % (h, h),
        "new/debug/build/serde/%s/fingerprint/lib-serde" % h,
    ]
    gone = [
        "debug/deps/libstorage-%s.rlib" % h, "debug/deps/libstorage-%s.rmeta" % h,
        "debug/deps/storage-%s.d" % h, "debug/deps/crash_inproc-%s" % h2,
        "debug/deps/slicefs-%s" % h, "debug/deps/fuser-%s" % h2,
        "debug/.fingerprint/slicefs-cli-%s/x" % h, "debug/build/storage-%s/out" % h,
        "debug/incremental/a", "debug/examples/crash_load", "debug/slicefs", "debug/slicefs.d",
        "release/deps/slicefs-%s" % h, "cov/debug/deps/libslicefs_cli-%s.rlib" % h,
        "debug/deps/crash_inproc-%s.abc.rcgu.o" % h,
        "debug/build/slicefs-cli/%s/out/crash_inproc-%s" % (h, h),
        "debug/build/storage/%s/out/libstorage-%s.rlib" % (h, h),
        "debug/build/fuser/%s/out/fuser-%s" % (h, h),
        "cov/fuse-profiles/a.profraw", "reg/src/x/lib.rs",
        "new/debug/slicefs", "new/debug/incremental/a",
        "new/debug/build/storage/%s/out/libstorage-%s.rlib" % (h, h),
        "new/debug/build/fuser/%s/out/fuser-%s" % (h, h),
    ]
    execs = {"debug/deps/crash_inproc-%s" % h2, "debug/deps/fuser-%s" % h2, "debug/deps/slicefs-%s" % h,
             "debug/slicefs", "release/deps/slicefs-%s" % h,
             "debug/build/fuser/%s/out/fuser-%s" % (h, h), "debug/build/slicefs-cli/%s/out/crash_inproc-%s" % (h, h),
             "debug/build/zstd-sys/%s/out/build_script_build-%s" % (h, h), "debug/build/zstd-sys/%s/out/build-script-build" % h,
             "new/debug/slicefs", "new/debug/build/fuser/%s/out/fuser-%s" % (h, h)}
    with tempfile.TemporaryDirectory() as tmp:
        os.makedirs(os.path.join(tmp, "release/.fingerprint"))
        os.makedirs(os.path.join(tmp, "cov/debug/.fingerprint"))
        for rel in keep + gone:
            p = os.path.join(tmp, rel)
            os.makedirs(os.path.dirname(p), exist_ok=True)
            with open(p, "w") as f:
                f.write("x")
            if rel in execs:
                os.chmod(p, 0o755)
        prune(meta, [tmp], os.path.join(tmp, "reg"))
        bad = [r for r in keep if not os.path.exists(os.path.join(tmp, r))]
        bad += [r for r in gone if os.path.exists(os.path.join(tmp, r))]
        if bad:
            print("SELF-TEST FAILED: %s" % ", ".join(bad))
            return 1
    print("SELF-TEST ok")
    return 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    meta_file, registry, targets = None, None, []
    it = iter(argv)
    for a in it:
        if a == "--metadata":
            meta_file = next(it, None)
        elif a == "--registry":
            registry = next(it, None)
        else:
            targets.append(a)
    if not meta_file or not targets:
        print(__doc__.strip().splitlines()[2], file=sys.stderr)
        return 2
    with open(meta_file) as f:
        meta = json.load(f)
    if not meta.get("packages"):
        print("CACHE-PRUNE no packages in %s" % meta_file, file=sys.stderr)
        return 2
    for line in prune(meta, targets, registry):
        print(line)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
