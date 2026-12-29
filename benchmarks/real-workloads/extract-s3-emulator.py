"""Extract one executable from the same digest-pinned multi-arch image used by SliceFS.
No container daemon, privileged operations, archive path extraction, or host credentials.
"""
import hashlib, io, json, os, platform, shutil, sys, tarfile, tempfile
from pathlib import Path
from urllib.parse import urlencode
from urllib.request import Request, urlopen

repo, digest, binary, output = sys.argv[1:]
arch = {"x86_64": "amd64", "aarch64": "arm64"}[platform.machine()]
token_url = "https://auth.docker.io/token?" + urlencode(
    {"service": "registry.docker.io", "scope": "repository:" + repo + ":pull"}
)
with urlopen(token_url, timeout=60) as r:
    token = json.load(r)["token"]
registry = f"https://registry-1.docker.io/v2/{repo}"
headers = {
    "Authorization": "Bearer " + token,
    "Accept": ", ".join([
        "application/vnd.oci.image.index.v1+json",
        "application/vnd.docker.distribution.manifest.list.v2+json",
        "application/vnd.oci.image.manifest.v1+json",
        "application/vnd.docker.distribution.manifest.v2+json",
    ]),
}

def checked(endpoint, sha, target):
    hash_ = hashlib.sha256()
    with urlopen(Request(f"{registry}/{endpoint}/{sha}", headers=headers), timeout=180) as r:
        while block := r.read(1 << 20):
            hash_.update(block)
            target.write(block)
    if "sha256:" + hash_.hexdigest() != sha:
        raise RuntimeError(f"registry digest mismatch: {sha}")
    target.seek(0)

def obj(endpoint, sha):
    buf = io.BytesIO()
    checked(endpoint, sha, buf)
    return json.load(buf)

index = obj("manifests", digest)
if "manifests" in index:
    desc = next(x for x in index["manifests"]
                if x.get("platform", {}).get("os") == "linux"
                and x["platform"].get("architecture") == arch)
    image = obj("manifests", desc["digest"])
else:
    image = index
config = obj("blobs", image["config"]["digest"])
assert config["architecture"] == arch and config["os"] == "linux"
print("Verified image", repo, digest, "arch", arch,
      "entrypoint", config.get("config", {}).get("Entrypoint"))
output = Path(output)
found = False
for layer in image["layers"]:
    with tempfile.TemporaryFile() as buf:
        checked("blobs", layer["digest"], buf)
        with tarfile.open(fileobj=buf, mode="r:*") as tar:
            for m in tar:
                # Never extract paths, symlinks, hard links, devices or metadata.
                if m.isfile() and Path(m.name).name == binary and m.mode & 0o111:
                    with tar.extractfile(m) as src:
                        if src.read(4) != b"\x7fELF":
                            continue
                        with output.open("wb") as out:
                            out.write(b"\x7fELF")
                            shutil.copyfileobj(src, out)
                    found = True
if not found:
    raise RuntimeError(f"no executable ELF named {binary} in pinned image")
output.chmod(0o700)
print("Verified and extracted", output)
