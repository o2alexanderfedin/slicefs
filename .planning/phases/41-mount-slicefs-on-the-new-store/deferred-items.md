# Phase 41: deferred items

Found by plan 41-28. Not fixed there: they are outside its files, and none of
them fails a test.

## Read cost of a writable front (storage-engine, `Writer::get_many`)

`get_many` calls `from_buffer` for the open pack first, under the `open` lock,
and then for each sealed pack that waits for its upload. `from_buffer` makes a
`HashMap` of the wanted ids and then walks all entries of the pack buffer. So
every read on a writable front does work in proportion to the number of
objects in the open pack (up to `pack_objects`, 16 Ki by default), also when
the object is in a pack that was uploaded long ago, and a put waits for that
walk because both use the `open` lock. The walk also hashes with SipHash
(the std `HashMap`).

Seen as: a lib test of `prolly` took 60 s in a debug build (a read of each node
of a tree of 100,000 keys). The dev profile of the workspace now builds
`storage-engine`, `storage` and `blake3` at opt-level 3, which hides most of it
in tests. It is not hidden in a release build. Look at it in the A/B numbers
of the PR (`small_file_bench`, `commit_bench`).

A fix is small: find the wanted ids in the entries by a lookup (a map of the
open pack kept next to `entries`, or `entries` sorted by id) instead of a walk,
and take the read out of the `open` lock. Plan 41-27 (open time and speed)
is the place for it.
