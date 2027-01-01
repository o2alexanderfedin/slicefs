# Store index v2: hierarchical manifest, compatibility and GC protocol
Issues #714 and #715; design checkpoint (not a deployed format).

## Scope

Keep the store format version at 11 and retain the v1 manifest reader.
Existing format-11 binaries already treat an unknown manifest version as
advisory absence and keep index objects rather than building over that
version. They can read and write file data via a full refresh, but do not
benefit from a v2 index. This is a required cross-version test, not an
assumption that a new layout is automatically safe.

A content-addressed radix shard directory is preferable to a prolly tree for
the fixed hash-prefix shard key: canonical prefix boundaries make lookup,
sparse construction and unchanged subtree reuse simple. A prolly tree is
still appropriate if the future key space is not prefix-partitioned.

## Proposed bounded directory

A v2 manifest stores the version, total shard bits, and the content address
and encoded length of a canonical root node. Nodes describe a level and
prefix, contain strictly ordered child slots and cryptographic child
addresses, and have a fixed maximum serialized size (target 16 KiB).
Leaves contain sparse shard-number to (run, filter) records. Empty subtrees
are absent; no vectors sized at 2^bits are allocated. Hash inputs include
the node kind, depth and prefix. All child addresses and serialized lengths
are validated, and a lookup is depth- and byte-bounded. A 16 KiB leaf holds
roughly 190 current 82-byte records after framing; upper levels depend on
encoded-child-record overhead. Exact counts require a prototype.

Use a separate immutable index-node value prefix, not an ambiguous snapshot
role that an older collector could delete. A full collector that encounters
a foreign manifest must leave these keys and index-run/filter objects
untouched. A new collector must treat missing, malformed, or unknown
directory nodes as a conservative index failure; it must not interpret a
partially walked directory as proof that an object is unreferenced.

## Reader path

1. Open and validate the v2 root (no leaf expansion).
2. Compute the shard prefix from the existing object digest, retrieve at most
   one child per level, coalesce identical concurrent GETs, verify the
   node's content address, and use a byte-bounded LRU cache.
3. Continue normal run/filter lookup; validate the actual pack table and
   lease/GC exclusions on a dedup hit.
4. If a directory node or run disappears, refresh the newest manifest once.
   If still unavailable, use the existing advisory miss / full-refresh
   fallback for required reads. Never infer that user data is absent.

## Publication and retention

- A collector owns the same CAS state and live lease as v1. All run/filter
  objects and directory children must be durable before their parent, and
  all parents durable before publishing a new numbered manifest key.
- Node writes use create-once content-addressed values. An existing key
  must verify to the same bytes; ambiguous writes must be resolved before
  publication. Fence collector ownership immediately before root publication.
- Only after the root is durable may the collector retire previous manifest
  keys. Compute the complete transitive reachable set of every retained
  known root using a bounded external-sort mark phase; never sweep when a
  manifest or child could not be read. Keep the newest root and its shared
  subtrees. Unknown versions disable directory and index-object reclamation.
- A reader that listed an older root may race retirement. Keep directory
  nodes for a grace/lease-aware retention window; missing nodes after that
  window remain advisory misses, with the normal required-read fallback.
  A crashed publisher leaves only unreachable immutable nodes; one later
  complete safe mark can reclaim them. No GC pack reachability rules change.
- A new repair request is cleared only after a completely published
  replacement. An old writer that creates no delta is handled by the existing
  full-GC pack coverage check.

## Scaling beyond 16 bits

Changing only the bytes of a manifest does not remove the 16-bit cap.
The current RunWriter allocates 2^bits Shard entries; GC reserves
2 * 2^bits origins, and collector/filter code validates MAX_BITS. Replace
all three with streaming/sparse shard construction, amortized bounded
origin allocation under the collector lease, and version-specific
limits. Use a u64 prefix rather than platform-sized usize for addressing.
The GC mark pass must spill to disk rather than flattening a very large
directory. Preserve v1 bytes and existing fixtures.

## Release gates

- Golden v1 and v2 encodings, zero/one/sparse/max-prefix cases, invalid
  lengths, invalid child hashes and prefixes; deterministic roots on
  repeated builds and subtree sharing after a one-shard change.
- V1 reader/writer and collector against a v2 store; v2 reader against v1;
  mixed-version concurrent writers and GC, including the established
  v2.6/v2.7 format-11 binary fixtures.
- Fault at each child write, root write, ownership fence, ambiguous CAS,
  old-root retirement and sweep. No live pack or snapshot lost. A dirty
  or foreign mark cut never deletes possibly reachable nodes.
- Simulate many shards without allocating their dense vector; verify
  bounded retained memory and external-sort scratch; measure cold open,
  first lookup, repeated same prefix and random-prefix request counts,
  bytes, latency distribution and incremental rebuild writes.
- Run all workspace and S3/FUSE suites and compare behavior to current
  develop before turning on v2 publication.

Until these gates are implemented and observed passing, production
publication remains v1. There is no format upgrade or silent migration
in the integrated maintenance candidate.
