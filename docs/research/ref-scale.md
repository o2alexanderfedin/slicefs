# The cost of many refs that share one state

Question: what does it cost to keep many refs (tags, branches, pins) in one
store when they all name commits of nearly the same 1,000,000-file state? Two
costs matter. One is the ref registry, which is held whole in RAM and written
whole in every commit. The other is the GC mark, which must walk every root
that a ref names ([#86](https://github.com/o2alexanderfedin/slicefs/issues/86)).

Short answer: with 10,000 refs the registry is 768,900 bytes and a commit
takes 95 to 104 ms (85 ms with 1 ref). The GC mark of 10,000 roots takes
11.24 s, against 3.95 s for 1 root. The test state shares its file content, so
these mark times are the time of the tree walk, not of a store with distinct
content. Before the visited set (plan 32-04), the
mark cost about 4 s for each distinct root. The soft limit of about 10,000
refs holds on the measured host.

## How it was measured

The test `crates/metadata/tests/ref_scale_bench.rs` is ignored by the normal
suite and was run once by hand, in release mode, after the visited set was
in the mark:

```
FILES=1000000 REFS=1,100,10000 cargo test --release -p metadata \
  --test ref_scale_bench -- --ignored --nocapture
```

- The store is `testkit::bulk_store` with 1,000,000 files in 1,000
  directories, an xattr on every 10th file and one refcount entry per file.
  It has 30,290 objects: the files share their content (one content object
  for each group), so nearly all objects are prolly nodes, and a mark time
  here is the time of the tree walk. No FUSE mount is used; the store is built and read
  with the metadata API.
- The write log is the real one (`WalConfig::PerOp`), so every `put_ref` and
  every commit pays its fsync.
- For each ref, one file is edited and the state is committed. Then a tag
  named `t{N}` is made at that commit. So N tags name N distinct commits that
  share all but one path of the state. The tag is made while its commit is
  the head, so `put_ref` takes the path with no verify walk.
- At 1, 100 and 10,000 refs the test prints the size of the registry
  checkpoint, `gc_roots` time and the GC mark (`live_objects_exact` over all
  roots, then the GC is aborted, so nothing is deleted). After the mark it
  makes 3 more commits, each after one more edit, and prints the shortest and
  longest time of `commit_head`. These commits are not tagged.
- Machine: macOS 26.2, x86_64, Intel Xeon W-3245 at 3.20 GHz, local disk. The
  run was on 2026-11-30 and took 1,194 s in total.

## Before the fix

Measured on the same host and store shape, with the old mark that walked each
root whole (before plan 32-04):

| Roots | Mark time | How |
|---|---|---|
| 1 | 4.05 s | measured |
| 2 | 7.98 s | measured |
| 6 | 23.97 s | measured |
| 100 | about 400 s | extrapolated, not run |
| 10,000 | about 40,000 s (11 hours) | extrapolated, not run |

Each distinct root cost about 4.0 s, and the cost was linear in the number of
roots.

## After the fix

The rows are copied from the log of the run. The "mark s per extra root"
column is (mark at N minus mark at 1 ref) divided by (N minus 1).

| refs | checkpoint B | B per ref | put_ref ms | commit ms (min-max) | gc_roots ms | meta roots | mark s | marked objects | mark s per extra root |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 80 | 80.0 | 20.6 | 85-85 | 0.0 | 1 | 3.95 | 30296 |  |
| 100 | 7498 | 75.0 | 21.4 | 85-107 | 0.6 | 100 | 4.03 | 31401 | 0.00087 |
| 10000 | 768900 | 76.9 | 21.4 | 95-104 | 503.3 | 10000 | 11.24 | 140317 | 0.00073 |

Each extra root costs less than 1 ms of mark time, not about 4 s. The first
root costs the same as before (3.95 s here, 4.05 s before). The mark time at
10,000 refs is 11.24 s, so the extra roots add 7.29 s in total. A root that
shares its state walks only the path that changed, and the visited set skips
the rest before it is read.

## Raw-hash ref verify

Question: what does `slicefs pin add <store> <hash>` cost on a 1,000,000-file
state? A ref made from a raw commit hash that is not the head and that no ref
names must be verified first: `put_ref` reads the commit and walks the whole
tree of the commit, with a `contains` check for each chunk. A ref at the head,
or at a commit that a ref already names, takes no walk. A pin made with
`--ref` takes the commit of a ref that exists, so it takes no walk either
(Phase 32 review IN-04).

Short answer: the raw-hash `put_ref` took 7142.1 ms and the `put_ref` at the
head took 19.9 ms, on a state of 1000000 files.

How it was measured: the ignored case `raw_hash_verify` in
`crates/metadata/tests/ref_scale_bench.rs`, run once by hand in release mode:

```
FILES=1000000 cargo test --release -p metadata --test ref_scale_bench \
  raw_hash_verify -- --ignored --nocapture
```

- The store is the same as in the run above (`testkit::bulk_store`, the real
  write log with `WalConfig::PerOp`). The run printed
  `os=macos arch=x86_64 files=1000000 objects=30290 bulk_store_s=2.48`. The
  host is the same as for the run above.
- The case edits one file and commits (commit A), then edits another file and
  commits (commit B). B is the head and A is neither the head nor named by a
  ref. It times `put_ref` of a tag at A (the verify path), then `put_ref` of a
  tag at B (no walk).
- The table is copied from the log:

| files | objects | raw-hash put_ref ms | head put_ref ms |
|---|---|---|---|
| 1000000 | 30290 | 7142.1 | 19.9 |

Caveat: the fixture has 30290 objects, because its files share their content.
So the `contains` part of the verify is small here. A store with many distinct
chunks has more chunks to check, and pays more for that part. The number is one
run on one host, and it is a cost of the walk of one commit. It is paid once for
each `pin add <hash>`.

A second run after the change of review IN-06 (the chunk check gives an
index read error as an I/O error) took 9812.6 and 9877.3 ms (head: 21.0 and
21.2 ms). The host was busy then (load average about 30), and `bulk_store`
took 3.46 s, not 2.48 s. The two numbers are higher by about the same ratio,
so the change did not make the verify slower in a way that this run can
show. The table above keeps the number from the quiet host.

## Registry size and commit time

- The checkpoint grows by about 75 to 80 bytes for each ref that has one
  short name property. At 10,000 refs it is 768,900 bytes. It is written in
  every commit.
- Commit time does not depend on the number of refs here: 85 ms at 1 ref,
  85 to 107 ms at 100 refs and 95 to 104 ms at 10,000 refs. The time is
  mostly the fixed fsyncs of a commit.
- `put_ref` takes about 21 ms (one synced record) at all three sizes.
- A ref with a long name and a parent is larger, about 200 bytes. The hard
  caps are 16,384 refs and a 32 MiB checkpoint. The count cap comes first
  unless refs average more than 2 KiB each (32 MiB divided by 16,384), for
  example refs with large properties.

## Known costs not fixed

- `GcRoots::push_commit` checks a list with `Vec::contains`, so its cost is
  quadratic in the number of distinct commits. Measured on the same host in
  the same run, with synthetic distinct pairs:

  | push_commit pairs | ms |
  |---|---|
  | 10000 | 445 |
  | 16384 | 1193 |

  This is most of the `gc_roots` time at 10,000 refs (503.3 ms). It runs
  once per GC part, outside the gate, and the hard cap of 16,384 refs bounds
  it at about 1.2 s. It is recorded and not fixed: it has no value at this
  size.
- The visited set holds internal nodes and leaves, at most 262,144 entries
  (16 MiB counted at 64 bytes each; the hash tables of 33-byte IDs take about
  18 MiB when full, and up to about 27 MiB for a short time while a table
  grows), with leaves at most a quarter of it (65,536 leaves). So each extra ref walks only its changed path. If the shared state
  has more than 65,536 leaf nodes, the leaves are not all remembered, and an
  extra ref walks again the leaves under the level-1 nodes that its changes
  reach. Past the whole cap the cost grows toward one walk per ref. This is
  not measured here: the measured state has 30,290 objects. The temp-space
  check of the mark follows this. All roots of one mark share the leaf
  quota. The check counts the leaves of the largest root (its sorter keys
  divided by 64) and 3 new leaves for each other root. The marked objects of
  the run above grow by about 11 for each extra root (30,296 at 1 ref,
  140,317 at 10,000 refs): about one leaf and two internal nodes in each of
  three maps, plus the new value. The extra roots that fit in the quota count
  4,096 sorter keys each. The other roots count one level-1 subtree (131,072
  keys) each. When the largest root alone has more than about 4.2M sorter
  keys (a store of about 2M files), every extra root counts 131,072 keys. At
  2.1M keys (this state), 10,908 extra roots fit, so the 10,000 refs above
  count 4,096 keys each. The value 3 has no slack: with 4, some of these
  10,000 refs would count 131,072 keys, and the check could refuse the GC.

## Platform

These are macOS numbers. The cost of an fsync on Linux differs, so the
numbers of `put_ref` and of a commit can differ there. The mark time is
mostly CPU and reads, and was not measured on Linux in this test.
