# How the format-11 fixture was made

This directory contains one SliceFS store of format 11. The official release
binary of `v2.6.0` made this store one time, on 2026-12-16 (UTC). The fixture
is made one time only and is never made again. The node IDs and the commit
times are random, thus a new run makes different bytes. Each later release
must read these bytes.

This page records that one run: the release asset, the checks of the asset,
the exact commands, and the report of `v2.6.0` about the result.

## The release asset

- Asset: `slicefs-v2.6.0-linux-x86_64-musl.tar.gz`
- SHA-256: `39bfe0471169ffcd5457bfca7cd864aee2dab46bce86fc15c871980c9bbe276f`
- The line of the release `SHA256SUMS`:
  `39bfe0471169ffcd5457bfca7cd864aee2dab46bce86fc15c871980c9bbe276f  slicefs-v2.6.0-linux-x86_64-musl.tar.gz`
- `shasum -a 256 -c` of that line: `slicefs-v2.6.0-linux-x86_64-musl.tar.gz: OK`
- `gh attestation verify`: exit code 0. Source ref `refs/heads/main`, source
  commit `c257befd29a458ef8442cbdc418964476e080fa0`, signer
  `https://github.com/o2alexanderfedin/slicefs/.github/workflows/release.yml@refs/heads/main`.
- `slicefs --version` of the binary: `slicefs 2.6.0` (the maker script
  checks this output before all other steps).

The binary ran only in the container, never on the host.

## The container

The image is `slicefs-fusetest`. It was built from
`scripts/docker-linux-test/Dockerfile` at commit `6a0ce702` of this
repository. The host is x86_64, thus the musl binary runs without emulation.
The lister `scripts/docker-linux-test/fixture-list.py` at the same commit
wrote the entry lines of `MANIFEST`.

## The host commands

`$WORK` is an empty directory outside the repository. `$REPO` is the root
directory of this repository.

```sh
mkdir -p $WORK/dl
timeout 300 gh release download v2.6.0 -R o2alexanderfedin/slicefs --pattern slicefs-v2.6.0-linux-x86_64-musl.tar.gz --pattern SHA256SUMS --dir $WORK/dl
cd $WORK/dl
grep ' slicefs-v2.6.0-linux-x86_64-musl.tar.gz$' SHA256SUMS | shasum -a 256 -c
timeout 120 gh attestation verify slicefs-v2.6.0-linux-x86_64-musl.tar.gz -R o2alexanderfedin/slicefs
timeout 120 gh attestation verify slicefs-v2.6.0-linux-x86_64-musl.tar.gz -R o2alexanderfedin/slicefs --format json > att.json
tar -tzf slicefs-v2.6.0-linux-x86_64-musl.tar.gz
mkdir $WORK/bin
tar -xzf slicefs-v2.6.0-linux-x86_64-musl.tar.gz -C $WORK/bin --strip-components 1 slicefs-v2.6.0-linux-x86_64-musl/slicefs
timeout 500 docker build -q -t slicefs-fusetest $REPO/scripts/docker-linux-test
mkdir $WORK/out
timeout 600 docker run --rm --hostname slicefs-fixture --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined -e ASSET_SHA=39bfe0471169ffcd5457bfca7cd864aee2dab46bce86fc15c871980c9bbe276f -v "$WORK/bin":/rel:ro -v "$WORK/mk":/mk:ro -v "$REPO/scripts/docker-linux-test":/dk:ro -v "$WORK/out":/out slicefs-fusetest unshare -m --propagation private bash /mk/make.sh
```

The `docker run` command exited with code 0. Then the files `$WORK/out/store/*`,
`$WORK/out/MANIFEST` and `$WORK/out/SHA256SUMS` were copied into this directory.

## The maker script

This is the full text of `$WORK/mk/make.sh`:

```bash
#!/bin/bash
# Make the format-11 fixture store one time with the official v2.6.0 binary.
# Runs inside the container only: /rel holds the release binary, /dk the
# lister, /out takes the result. The work dir is on the container file system.
set -euo pipefail
umask 022
B=/rel/slicefs; W=/tmp/w; L=/dk/fixture-list.py; O=/out; MP=
trap 'rc=$?; set +e; [ -n "$MP" ] && kill -9 $MP 2>/dev/null; for m in $W/mnt-*; do umount -l $m 2>/dev/null; done; exit $rc' EXIT
fail(){ echo "make.sh: $*" >&2; exit 1; }

[ "$($B --version)" = "slicefs 2.6.0" ] || fail "the binary is not slicefs 2.6.0"
echo "$ASSET_SHA" | grep -qxE '[0-9a-f]{64}' || fail "ASSET_SHA is not a SHA-256"
rm -rf $W; mkdir -p $W/srcA/data; cd $W

# The source trees.
printf 'SliceFS store format 11 fixture file.\n' > srcA/small.txt
: > srcA/empty
head -c 100000 /dev/urandom > srcA/data/random.bin
cp srcA/data/random.bin srcA/data/random-copy.bin
printf 'SliceFS fixture line of text %05d\n' $(seq 1 2000) > srcA/data/text.txt
ln -s data/random.bin srcA/link
RAW="raw-$(printf '\xff\xfe').txt"
printf 'raw name\n' > "srcA/$RAW"; chmod 0600 "srcA/$RAW"
mkdir srcB; cp -a srcA/. srcB/
printf 'SliceFS store format 11 fixture, second root.\n' > srcB/small.txt
printf 'added\n' > srcB/data/added.txt

# The store: branch fixture, tag v1, tag fixture-clone.
$B --branch fixture --local-dir $W/local seed $W/store $W/srcA
$B --branch fixture --local-dir $W/local seed $W/store $W/srcB --name v1 --dedup-from fixture
$B --branch fixture --local-dir $W/local root clone $W/store fixture --name fixture-clone --kind tag

# Only the known names at the top level of the store.
for e in $(ls -A $W/store); do
  case "$e" in
    pack|snap|name|branch|gc|lease|moved|temp|local) [ -d "$W/store/$e" ] || fail "$e is not a dir" ;;
    lock-*) [ -f "$W/store/$e" ] && [ ! -s "$W/store/$e" ] || fail "$e is not an empty file" ;;
    *) fail "an unknown name in the store: $e" ;;
  esac
done
[ -z "$(ls -A $W/store/temp 2>/dev/null)" ] || fail "temp/ is not empty"
[ -z "$(find $W/store/local -mindepth 1 ! -type d 2>/dev/null)" ] || fail "local/ holds a file"
[ -z "$(cd $W/store && find . -type f | tr '[:upper:]' '[:lower:]' | sort | uniq -d)" ] || fail "two names differ only in case"

# Copy the shared dirs that hold a file.
mkdir $O/store
: > $O/dirs.txt
for d in pack snap name branch gc lease moved; do
  if [ -n "$(find $W/store/$d -type f 2>/dev/null)" ]; then
    cp -a $W/store/$d $O/store/; echo "kept $d" >> $O/dirs.txt
  else echo "empty $d" >> $O/dirs.txt; fi
done

# From here v2.6.0 only reads a second copy of the result.
cp -a $O/store $W/check
mkdir -p $W/check/{pack,snap,name,lease,gc,branch,moved,temp}
$B --local-dir $W/local2 root list $W/check --json > $O/refs.json
$B --branch fixture --local-dir $W/local2 stats $W/check > $O/stats.txt
$B --branch fixture --local-dir $W/local2 scrub $W/check > $O/scrub.txt
python3 -I $L list $W/srcA > $O/A.list
python3 -I $L list $W/srcB > $O/B.list

# Mount each ref with v2.6.0 and list it.
w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w
mnt(){ local ref=$1; shift; local m=$W/mnt-$ref
  mkdir -p $m
  $B --local-dir $W/local2 mount --store $W/check "$@" $m </dev/null > $W/mount-$ref.log 2>&1 &
  MP=$!
  for i in $(seq 1 20); do mountpoint -q $m && break; sleep 0.5; done
  mountpoint -q $m || { cat $W/mount-$ref.log >&2; fail "mount $ref: not mounted"; }
  timeout -s KILL 60 python3 -I $L list $m > $O/mnt-$ref.list
  timeout -s KILL 15 $B unmount $m
  for i in $(seq 1 20); do kill -0 $MP 2>/dev/null || break; sleep 0.5; done
  kill -0 $MP 2>/dev/null && fail "mount $ref: the daemon runs 10 s after unmount"
  MP=
}
mnt fixture --read-only --branch fixture
mnt v1 --root v1
mnt fixture-clone --root fixture-clone
cmp $O/mnt-fixture.list $O/A.list || fail "the fixture mount differs from srcA"
cmp $O/mnt-fixture-clone.list $O/A.list || fail "the fixture-clone mount differs from srcA"
cmp $O/mnt-v1.list $O/B.list || fail "the v1 mount differs from srcB"

# MANIFEST, SHA256SUMS, size.
[ "$(jq -r '[.refs[].name] | sort | join(" ")' $O/refs.json)" = "fixture fixture-clone v1" ] || fail "the refs are not fixture, v1, fixture-clone"
{
  echo "format 11"
  echo "hash blake3-256"
  echo "made-by v2.6.0 $ASSET_SHA"
  jq -r '.refs[] | "ref \(.name) \(.kind) \(.target)"' $O/refs.json
  for r in $(jq -r '.refs[].name' $O/refs.json); do
    echo; echo "entries $r"; cat $O/mnt-$r.list
  done
} > $O/MANIFEST
(cd $O/store && find . -type f -printf '%P\n' | LC_ALL=C sort | while IFS= read -r p; do sha256sum "$p"; done) > $O/SHA256SUMS
echo "bytes $(find $O/store -type f -printf '%s\n' | awk '{s += $1} END {print s + 0}') files $(find $O/store -type f | wc -l)" > $O/size.txt
echo "make.sh: done"
```

The script makes three refs (a ref is a branch or a tag):

- the branch `fixture`, with the first `seed`;
- the tag `v1`, with the second `seed` (`--name v1 --dedup-from fixture`);
- the tag `fixture-clone`, with `root clone`.

After this step, `v2.6.0` only reads a second copy of the result. It mounts
each ref and lists the mount. Each listing must be equal to the listing of
its source tree. `MANIFEST` contains these listings.

## What v2.6.0 reported

`root list --json` of the copy:

```json
{
  "schema": 2,
  "refs": [
    {
      "id": "01a27c63-6de7-7f58-8baa-87e81847ffc6",
      "id_short": "01a27c636d",
      "kind": "branch",
      "name": "fixture",
      "engine_name": "fixture",
      "target": "1e2c05197e532a623d4f02af93380cc7ba608264a12f3eecdd98bc0da4ec3dd58f",
      "parent": null,
      "created_at": 1797383220,
      "expires_at": null,
      "mounted": false,
      "writer": null,
      "damaged": null,
      "props": {}
    },
    {
      "id": "01a27c63-6e20-78d4-99ff-ba92de356e59",
      "id_short": "01a27c636e2",
      "kind": "tag",
      "name": "v1",
      "engine_name": "v1",
      "target": "1e35f604c4b1d25e7b5c6999c59920805f12396d92edeebf1e6bd7e3857dad0f98",
      "parent": null,
      "created_at": 1797383220,
      "expires_at": null,
      "mounted": false,
      "writer": null,
      "damaged": null,
      "props": {}
    },
    {
      "id": "01a27c63-6e4b-7079-9010-96cfde9ea74f",
      "id_short": "01a27c636e4",
      "kind": "tag",
      "name": "fixture-clone",
      "engine_name": "fixture-clone",
      "target": "1e2c05197e532a623d4f02af93380cc7ba608264a12f3eecdd98bc0da4ec3dd58f",
      "parent": "01a27c63-6de7-7f58-8baa-87e81847ffc6",
      "created_at": 1797383220,
      "expires_at": null,
      "mounted": false,
      "writer": null,
      "damaged": null,
      "props": {}
    }
  ]
}
```

`stats` of the copy:

```text
SliceFS Store Statistics
========================
Logical bytes    : 263.73 KiB (270062 bytes)
Unique content   : 166.06 KiB (170047 bytes) (each distinct file content once)
CAS bytes        : 104.58 KiB (107086 bytes) (5 packs)
File dedup ratio : 1.59x (logical / unique content; whole-file duplicates)
Overall ratio    : 2.52x (logical / CAS bytes; block dedup and format cost included)
Content sharing  : 3 unique, 1 shared by 2, 0 shared by 3+
Mounted          : no
Store format     : 11
Chunk profile    : 4/8/32 KiB
Feature flags    : incompat refs (needs SliceFS v2.5; known here)
                   incompat engine (needs SliceFS v2.5; known here)
Access           : read-write
```

`scrub` of the copy:

```text
SliceFS Scrub Report
====================
Roots verified   : 2
Corrupted roots  : 0
Status           : clean
Mounted          : no
Objects verified : 73
Bad objects      : 0
```

The size of the store files (`size.txt`):

```text
bytes 120064 files 13
```

The directories `gc/`, `lease/` and `moved/` were empty after the run. Thus
they are not in the fixture. The fixture contains `pack/`, `snap/`, `name/`
and `branch/`.
