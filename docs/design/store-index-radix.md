# Experimental content-addressed shard manifest (#714, #715)

This is a prototype of the radix directory, not a new production store format.
It is available only with the existing `index-internals` feature for tests
and benchmarks. The current format-11 manifest and GC remain untouched.

## Why a fixed radix

Object digests distribute uniformly; the shard key is their leading bits.
A 7-bit stride gives up to 128 entries per node, with leaf records of 83 B
(slot + existing run/filter names) and internal records of 36 B (slot +
content ID + encoded length), plus four bytes of header. Full leaves are
10,628 B; full internal nodes are 4,612 B. Every node is checked against its
tagged content hash with the store's hash algorithm.

A 16-bit directory has three levels and at most 517 nonempty nodes at full
density (512 leaves, four intermediate nodes, one root). Its top node is
148 B instead of 5,373,954 B for the flat v1 manifest. A 32-bit sparse
directory has five levels, with an equally bounded root. After the root is
cached, a cold path needs at most four child requests. These are design
counts, not measured production latency. At 40 ms added RTT, a worst-case
five-node serial walk is 200 ms; cached upper nodes and batched lookups
reduce that cost.

The prototype accepts caller-bounded sorted change batches. It recursively
groups them by prefix, writes each changed node once, keeps exactly the
old references to unchanged children, and returns a root without publishing
it. Old roots are immutable and remain readable. Input validation rejects
duplicate/out-of-range shards, and a corrupted node cannot supply a shard.
Tests compare dense, sparse, removed, no-op and corrupted cases. A full
initial production build must use a streaming bottom-up builder from the
sorted GC places, rather than allocating an array of all shards.

## Production integration, not yet implemented

1. Add a v2 manifest value under a new immutable manifest generation
   containing the root reference, shard bits, algorithm and node version.
   A v2 reader must still decode v1. An older reader encountering v2 must
   use its existing unknown-version fallback, not guess the tree contents.
   No required store-format flag, no new pack or commit representation.
2. Store content-addressed tree nodes as create-once index metadata, with
   a distinct prefix; old collectors ignore them. Publish the root only
   after all changed nodes, run objects and filters are durable. Keep v1
   as the default until measured scale requires v2.
3. Make v2 GC traverse the tree with bounded memory, marking all named
   nodes and runs, preserving shared subtrees across retained roots and
   the collector ownership fence. Delete old root keys first, only then
   unreachable metadata; never pin data packs from advisory index alone.
   Do not remove objects or keys of unknown versions. A collector takeover
   must leave the last durable root readable. Keys published after its cut
   stay. Use the same repair, old-writer coverage and required-read fallback
   as the v1 path.
4. Build a sparse directory directly from the sorted locations. Preserve
   uniform digest prefix partitioning; measure CPU, bytes, request counts,
   memory, and repair/GC costs, including a cold vs warm comparison at
   16-bit and simulated 32-bit scale. Batch changes to avoid root contention.
5. Add mixed v1/v2 clients, SHA-256/BLAKE3, damaged node/range, publication
   crash, concurrent writer/collector, and lost-lease conformance tests.
   Validate the v1 format fixtures unchanged before enabling v2.

The variant has bounded root size and path-copy updates but does not yet
establish production GC reachability, format migration or performance
benefits. Those are merge prerequisites for enabling it.
