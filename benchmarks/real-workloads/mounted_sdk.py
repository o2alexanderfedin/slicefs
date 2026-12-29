#!/usr/bin/env python3
"""Mounted POSIX SDK workload. JSONL stdout; never mounts/unmounts or changes host settings."""
import argparse
import hashlib
import json
import os
import pathlib
import re
import stat
import subprocess
import tempfile
import time

VERSIONS = {
    "1.23.5": "cbcad4a6482107c7c7926df1608106c189417163428200ce357695cc7e01d091",
    "1.23.6": "9379441ea310de000f33a4dc767bd966e72ab2826270e038e78b2c53c2e7802d",
    "1.23.7": "4741525e69841f2e22f9992af25df0c1112b07501f61f741c12c6389fcb119f3",
}
def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()

def manifest(root):
    result = {}
    for base, dirs, files in os.walk(root, followlinks=False, onerror=lambda e: (_ for _ in ()).throw(e)):
        for name in sorted(dirs + files):
            p = pathlib.Path(base) / name
            s = p.lstat()
            mode = stat.S_IMODE(s.st_mode)
            if stat.S_ISLNK(s.st_mode):
                item = ["symlink", os.readlink(p)]
            elif stat.S_ISREG(s.st_mode):
                item = ["file", mode, s.st_size, digest(p)]
            elif stat.S_ISDIR(s.st_mode):
                item = ["dir", mode]
            else:
                raise RuntimeError(f"unexpected object: {p}")
            result[str(p.relative_to(root))] = item
    return result

def measure(phase, version, fn, **fields):
    start = time.monotonic()
    value = fn()
    print(json.dumps(dict(phase=phase, version=version, seconds=time.monotonic()-start,
                          **fields)), flush=True)
    return value

def checked_mount(path, direct):
    path = path.resolve(strict=True)
    def unescape(value):
        return re.sub(r"\\([0-7]{3})", lambda m: chr(int(m.group(1), 8)), value)
    mounts = []
    for line in pathlib.Path("/proc/self/mountinfo").read_text().splitlines():
        before, after = line.split(" - ", 1)
        mount = pathlib.Path(unescape(before.split()[4]))
        if path == mount or mount in path.parents:
            mounts.append((mount, after.split()[0]))
    if not mounts:
        raise RuntimeError("cannot identify filesystem")
    mount, fs = max(mounts, key=lambda x: len(x[0].parts))
    is_fuse = fs == "fuse" or fs == "fuseblk" or fs.startswith(("fuse.", "fuseblk."))
    if direct:
        if is_fuse:
            raise RuntimeError("direct reference must not be FUSE")
    elif mount != path or not is_fuse:
        raise RuntimeError(f"required actual FUSE mount at {path}; got {mount} ({fs})")
    print(json.dumps(dict(phase="mount_identity", filesystem=fs, direct_reference=direct)), flush=True)
    return path

def prepare(fixtures):
    fixtures.mkdir(parents=True, exist_ok=False)
    for version, expected in VERSIONS.items():
        archive = fixtures / f"go{version}.tar.gz"
        subprocess.run(["curl", "--fail", "--silent", "--show-error", "--location",
                        "--proto", "=https", "--proto-redir", "=https", "--max-time", "300",
                        "-o", str(archive), f"https://go.dev/dl/go{version}.linux-amd64.tar.gz"], check=True)
        if digest(archive) != expected:
            raise RuntimeError(f"pinned hash mismatch: {archive}")
        directory = fixtures / version
        directory.mkdir()
        subprocess.run(["tar", "-xzf", str(archive), "-C", str(directory)], check=True)
        (directory / "expected.json").write_text(json.dumps(manifest(directory / "go"), sort_keys=True))

def sync_tree(root):
    for base, dirs, files in os.walk(root, topdown=False, followlinks=False):
        for name in files:
            p = pathlib.Path(base) / name
            if p.is_symlink():
                continue
            with p.open("rb") as f:
                os.fsync(f.fileno())
        fd = os.open(base, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)

def metadata(root):
    count = 0
    for base, dirs, files in os.walk(root, followlinks=False, onerror=lambda e: (_ for _ in ()).throw(e)):
        for name in dirs + files:
            (pathlib.Path(base) / name).lstat()
            count += 1
    return count

def build_run(sdk, version, scratch):
    with tempfile.TemporaryDirectory(prefix="sdk-build-", dir=scratch) as work:
        work = pathlib.Path(work)
        source = work / "main.go"
        source.write_text('package main\nimport "fmt"\nfunc main(){fmt.Println("mounted-sdk-ok")}\n')
        env = os.environ.copy()
        for k in list(env):
            if k.startswith("GO"):
                env.pop(k)
        env.update(GOROOT=str(sdk), GOTOOLCHAIN="local", GOPROXY="off", GOSUMDB="off",
                   GOCACHE=str(work / "cache"), GOPATH=str(work / "gopath"), GOMAXPROCS="2",
                   GOENV="off", CGO_ENABLED="0", GO111MODULE="off")
        def build():
            subprocess.run([str(sdk / "bin/go"), "build", "-o", str(work / "hello"), str(source)],
                           cwd=work, env=env, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            out = subprocess.check_output([str(work / "hello")], cwd=work, env=env, text=True)
            if out.strip() != "mounted-sdk-ok":
                raise RuntimeError("offline Go build/run incorrect")
        measure("compile_run_first", version, build)
        measure("compile_run_warm_local_build_cache", version, build)

def execute(fixtures, target, phase, direct):
    fixtures = fixtures.resolve(strict=True)
    mount = checked_mount(target, direct)
    if fixtures == mount or mount in fixtures.parents or fixtures in mount.parents:
        raise RuntimeError("fixture must be outside target mount")
    dataset = mount / "slicefs-sdk-benchmark"
    if phase == "populate":
        dataset.mkdir(exist_ok=False)
    elif not dataset.is_dir() or dataset.is_symlink():
        raise RuntimeError("missing dedicated dataset")
    for version in VERSIONS:
        source = fixtures / version / "go"
        expected = json.loads((fixtures / version / "expected.json").read_text())
        dest = dataset / version
        if phase == "populate":
            measure("posix_copy", version,
                    lambda: subprocess.run(["cp", "-a", "--reflink=never", str(source), str(dest)], check=True),
                    logical_bytes=sum(v[2] for v in expected.values() if v[0] == "file"))
            measure("file_directory_fsync", version, lambda: sync_tree(dest))
            for parent in (dataset, mount):
                fd = os.open(parent, os.O_RDONLY | os.O_DIRECTORY)
                try:
                    os.fsync(fd)
                finally:
                    os.close(fd)
        else:
            def go_version():
                env = dict(os.environ, GOTOOLCHAIN="local", GOENV="off", GOROOT=str(dest))
                out = subprocess.check_output([str(dest / "bin/go"), "version"], env=env, text=True)
                if f"go{version} " not in out:
                    raise RuntimeError("incorrect mounted executable version")
            measure("mounted_tool_first_use", version, go_version)
            count = measure("metadata_walk_first", version, lambda: metadata(dest))
            if count != len(expected):
                raise RuntimeError(f"path count mismatch: {version}")
            measure("metadata_walk_repeat", version, lambda: metadata(dest))
            expected_hash = expected["bin/go"][3]
            for read_phase in ("binary_read_after_execution", "binary_read_repeat"):
                got = measure(read_phase, version, lambda: digest(dest / "bin/go"),
                              logical_bytes=expected["bin/go"][2])
                if got != expected_hash:
                    raise RuntimeError("binary checksum mismatch")
            build_run(dest, version, fixtures)
            actual = manifest(dest)
            if actual != expected:
                raise RuntimeError(f"full manifest mismatch: {version}")
            print(json.dumps(dict(phase="verified_manifest", version=version,
                                  verified_paths=len(actual))), flush=True)

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("phase", choices=("prepare", "populate", "read"))
    p.add_argument("fixtures", type=pathlib.Path)
    p.add_argument("mountpoint", type=pathlib.Path, nargs="?")
    p.add_argument("--direct-reference", action="store_true")
    a = p.parse_args()
    if a.phase == "prepare":
        prepare(a.fixtures.resolve())
    else:
        if a.mountpoint is None:
            p.error("mountpoint required")
        execute(a.fixtures, a.mountpoint, a.phase, a.direct_reference)
