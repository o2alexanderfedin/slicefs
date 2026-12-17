# Spike #685: a weak index and a strong CLOCK tail for the decoded-chunk cache

This folder has the scripts, the raw output and the tables of the A/B test of
spike #685. Arm `slot` is the per-reader slot of Phase 55 (the default). Arm
`weak` is the new shared cache (`SLICEFS_CHUNK_CACHE=weak`). This page gives
the measured facts. It gives no recommendation.

## What the code does

- `pools::WeakCache<K, V>` (`crates/pools/src/weak_cache.rs`) is a generic
  cache of objects that do not change (immutable objects):
  - A sharded index (16 shards) maps a key to a `Weak` of its entry.
  - A strong tail keeps recently used entries alive. CLOCK (a clock-hand eviction
    algorithm) selects the victims. The tail has a byte cap.
  - Concurrent misses of one key share one load (single flight: one load for each key at a time). The waiters
    get the value or the error of that load. They do not look up again.
  - When the last strong reference of an entry drops, the entry removes its
    own key. It does this only if the index still points to the same
    allocation, so a new entry for the key stays.
  - No value drops while a lock of the cache is held. The code collects the
    victims under the lock and drops them after the unlock.
  - Objects that share one buffer give one group id. The tail counts the
    bytes of the group one time.
- `Buffers::pooled_weak()` puts the cache into the read buffers, keyed by chunk
  id. The tail cap is the slot cap (64 MiB). The slots of these buffers keep
  nothing.
- `FileReader::read_into` calls `read_into_weak` when the buffers have the
  cache. It looks up each chunk that is not a zero run, of any size. It
  claims the misses, fetches them in one batch as before, and fills the claims
  before it waits for the loads of other READs.
- `AppBuilder::chunk_cache` selects the arm. The slot stays the default. The
  CLI reads the variable `SLICEFS_CHUNK_CACHE` (only for the spike; it is not
  a configuration key).
- Memory pressure: `pools::pressure` has the port (`Pressure`,
  `PressureSource`, `Relieve`). `slicefs::pressure::Governor` is in `App`. It
  applies `Critical` at once and `Warning` after 1 s on the injected clock.
  `Warning` sets the tail cap to half. `Critical` sets it to 0. `Normal` puts
  the cap back. Then each shard table gives back its spare capacity. The
  cache and the slots are registered. The real sources (Linux PSI and cgroup
  events, the macOS memory pressure dispatch source) are not connected. The
  `PressureSource` trait is the place for them.
- Each reply (`ReadOut`) keeps the cache entries of its chunks until it
  drops. So a chunk of a reply in flight stays in the index, and another READ
  finds it. (This keep was added after the measurement runs. In the measured
  commit a2002107 a reply kept only the buffer, not the entry. So the
  measured hit rates are hits in the tail only.)
- The governor never removes an index entry that a live holder keeps.
  If it removed the entry, no memory would become free, because the holder
  keeps the object. The only result: the object is not shared. The next
  reader decodes a second copy and uses more memory.
- Other holders keep objects only as a cache and are not registered yet:
  the node cache (16 nodes) and the cursor path of each `FileReader`, the
  `readers` map of the file system with the seed reader of each inode (at
  most 64), the prolly `NodeCache` of the metadata trees, and the idle
  buffers and zstd contexts of the pools (they have `Shrink`, which nothing
  calls yet).

- The cache is one for each `App`, keyed by chunk id only. The slot had no
  lookup across owners. A chunk id is the hash tag and the digest of the
  checked bytes, so one id gives the same bytes in each store with the same
  hasher. Stores with a different (keyed) hasher give different ids.
- Deviations from the owner rules: `SLOT_LOCK` (the lock counters of the
  slot table) is a static of the process in `slots.rs`, not a field. The
  switch `SLICEFS_CHUNK_CACHE` is a variable that the CLI reads, not a
  `Config` key. No thread of the mount calls `Governor::pump` yet. After
  `Critical`, a `Warning` keeps the cap at 0 until `Normal` comes.

## Tests

- `crates/pools/src/weak_cache/tests.rs` (12 tests): the index is empty
  after all holders and the tail are gone; an entry in its drop does not
  remove a new entry of its key (the race is forced with a hook in `Drop`); 8 threads drop
  and insert the same keys, and the dead-entry count is 0 at the end; 8
  callers share 1 load; a load error reaches every waiter and is not kept; a
  loader that drops with no value frees its waiters; the byte cap holds and a
  group counts once; CLOCK gives a second chance; no value drops under a
  lock of the cache; pressure empties the tail, the index then has exactly the
  held objects, the shard capacity shrinks, the held objects stay valid, and
  a later read is a miss.
- `crates/chunk-store/tests/weak_cache_read.rs`: the weak arm gives the same
  bytes; concurrent READs leave no dead entry; pressure frees the tail and
  every taken buffer goes back to the pool; two files that share half of
  their chunks; a reply in flight keeps its chunks in the index under
  pressure, and a second READ does not decode them again.
- `crates/storage-engine/src/slots/relieve.rs` and `chunk_cache.rs`:
  `Relieve` of the slots; chunks of one buffer count it once, and the buffer
  goes back to the pool after the last chunk.
- `crates/slicefs/src/pressure.rs`: the debounce of `Warning`, and the `App`
  switch and registration.
- Loom: no model. Loom 0.7.3 has no `Weak`, so it cannot model the drop of
  the last strong reference. The forced-order test above covers that race.
- No real sleeps in the tests: the governor uses `ManualClock`, and the
  thread tests wait for counters.

## How to run

```sh
# Linux (privileged container, page cache drop):
OUT=$PWD/research_notes/weak-cache-685/raw SLICEFS_TARGET_VOL=slicefs-target-weak ROUNDS=3 \
  scripts/docker-linux-test/run.sh cold-read research_notes/weak-cache-685/ab-linux.sh /out/linux.txt
# macOS (FSKit on the host):
cargo build --release -p slicefs-cli
research_notes/weak-cache-685/ab-macos.sh target/release/slicefs research_notes/weak-cache-685/raw/macos.txt
# One pressure event at a full cap:
research_notes/weak-cache-685/pressure.sh research_notes/weak-cache-685/raw/pressure.txt
# Tables:
python3 research_notes/weak-cache-685/tables.py research_notes/weak-cache-685/raw/linux.txt \
  research_notes/weak-cache-685/raw/macos.txt > research_notes/weak-cache-685/tables.md
```

The rows with times use only the 4/8/32 KiB profile. The 1/4/16 MiB rows
(`mode=hit`) record only counters, not times.

## Method

- Lock wait was measured only on the 4/8/32 KiB profile. On that profile the
  slot takes its lock only a few times for each mount.
- Linux: OrbStack VM, 32 CPUs, kernel 7.2.12, release build of commit
  a2002107, 3 rounds, arms interleaved (order reversed in even rounds), 60
  rows, 0 failures. "Cold" is a new mount after a page cache drop. "Warm" is
  the same mount after a page cache drop, so the daemon gets every READ again.
  The four-reader test reads four quarters of the file at once on a new mount.
- macOS: FSKit on the host, 32 CPUs, macOS 26.2, 3 rounds, 36 rows, 0
  failures. `sudo -n purge` was not available. So the warm read on macOS came
  from the macOS file cache, and the daemon did not get it (daemon CPU 0). The
  macOS counters are from the cold read only. The host load was 22 to 31 from
  other work during the run.
- Every cell is the median of 3 rounds.
- "hit%" uses the counters of each arm. The slot looks up only chunks that are
  larger than the READ. The weak cache looks up every chunk. So the two hit
  rates count different lookups. "dec/MiB" (decodes per MiB read) is the same
  measure for both arms.

## Facts

See `tables.md` for all cells.

**Hit rate and decodes, 4/8/32 KiB profile.** The slot never ran (no chunk is
larger than a 128 KiB READ). The weak cache hit:

| Linux, 1 worker | slot dec/MiB | weak dec/MiB | weak hit% |
|---|---|---|---|
| 32 MiB random | 156.9 | 144.9 | 7.6 |
| 32 MiB text | 146.3 | 44.1 | 69.8 |
| 256 MiB random | 156.0 | 144.0 | 7.7 |
| 256 MiB text | 149.9 | 135.2 | 9.8 |

- The hits on random data are the chunks that a READ boundary cuts: the next
  READ finds them.
- The 32 MiB text file fits in the tail, so the warm read hit (warm daemon CPU
  0.94 ms/MiB against 4.38; 762 MiB/s against 216). The 256 MiB files and the
  32 MiB random file do not fit.
- On macOS the weak hit rate was 0.3 to 4.2 %; decodes per MiB went down by
  1 to 9 %.

**What the tail holds.** The tail counts the capacity of the whole buffer that
a chunk is in. On random data one 8 KiB chunk keeps its batch buffer alive. At
the 64 MiB cap the tail held 292 to 1059 random-data chunks (about 2 to 8 MiB
of chunk bytes) and about 2500 to 2800 text chunks.

**Group charge and CLOCK.** The tail counts a buffer while one or more of its
chunks are in the tail. A chunk with a second chance keeps its whole
buffer. In the pressure run, `Warning` freed 790 entries and 33.2 MB, and
`Critical` freed the last 45 entries and 33.4 MB. The hit rates and the
decodes of the 4/8/32 KiB rows come from this charge, not from the weak
index alone.

**Hit rate, 1/4/16 MiB profile (counters only, 64 MiB files).**

| | slot hit% | weak hit% | slot dec/MiB | weak dec/MiB |
|---|---|---|---|---|
| Linux random | 94.6 | 94.6 | 0.67 | 0.35 |
| Linux text | 94.1 | 94.1 | 0.73 | 0.38 |
| macOS random | 51.9 | 46.8 | 0.61 | 0.25 |
| macOS text | 56.2 | 54.1 | 0.52 | 0.17 |

**Two files that share half of their chunks (read f, then g, cold).**
Decodes:

| | slot | weak |
|---|---|---|
| Linux 4/8/32, 32 MiB random | 10026 | 9258 |
| Linux 4/8/32, 32 MiB text | 9467 | 7269 |
| Linux 4/8/32, 256 MiB random | 80040 | 73896 |
| Linux 4/8/32, 256 MiB text | 77772 | 70772 |
| Linux 1/4/16, 64 MiB random | 86 | 30 |
| Linux 1/4/16, 64 MiB text | 93 | 48 |
| macOS 4/8/32, 32 MiB random | 6193 | 4583 |
| macOS 4/8/32, 256 MiB text | 42452 | 39440 |
| macOS 1/4/16, 64 MiB random | 89 | 30 |
| macOS 1/4/16, 64 MiB text | 80 | 19 |

With 4/8/32 KiB chunks the shared half of f was mostly gone from the tail
before g was read (see "What the tail holds"). The in-memory test with 8 MiB
files (`weak_cache_read.rs`) gives 824 decodes for g with the slot and 383
with the weak cache.

**Lock wait (Linux, four readers at once).** Busy acquisitions / all, and the
sum of the waits:

| | 1 worker | 4 workers |
|---|---|---|
| slot, 256 MiB random | 0/6, 0 us | 0/12, 0 us |
| weak, 256 MiB random | 0/99788, 0 us | 397/100016, 4465 us |
| weak, 256 MiB text | 0/94066, 0 us | 408/93842, 3298 us |
| weak, 32 MiB random | 0/11872, 0 us | 78/11946, 2099 us |

The weak cache takes one shard lock per chunk and one tail lock per miss. The
slot takes its lock only for chunks larger than the READ. With 4 workers the
weak cache had 84 to 3627 joins per mount (READs that waited for the load
of another READ); with 1 worker it had 0 to 39.

**CPU and peak RSS (Linux, one reader; daemon ms/MiB; MiB).**

| | cold cpu slot / weak | warm cpu slot / weak | hwm slot / weak |
|---|---|---|---|
| 32 MiB random, 1 worker | 2.50 / 3.12 | 1.88 / 2.19 | 9 / 23 |
| 32 MiB text, 1 worker | 4.69 / 5.62 | 4.38 / 0.94 | 9 / 44 |
| 256 MiB random, 1 worker | 3.05 / 3.52 | 2.42 / 3.09 | 13 / 27 |
| 256 MiB text, 1 worker | 7.58 / 6.09 | 4.92 / 4.45 | 12 / 63 |
| 256 MiB random, 4 workers | 5.27 / 7.11 | 3.75 / 4.49 | 14 / 28 |
| 256 MiB text, 4 workers | 6.52 / 6.29 | 6.60 / 5.66 | 13 / 64 |

- The direct reads of the same rows vary from 624 to 1164 MiB/s, so the
  times have noise.
- With the weak cache the buffer pool missed more often: the tail keeps
  buffers, so they do not go back to the pool. On the 256 MiB random rows
  (cold and warm read) the pool had 2262 misses with the weak cache and 3
  with the slot (1 worker), and about 2200 against about 1600 (4 workers).
- macOS cold CPU (ms/MiB) slot / weak: 1.56 / 2.50, 4.69 / 4.69, 2.66 /
  3.05, 3.52 / 4.10. Peak RSS (maximum resident set size) slot / weak: 40 /
  59, 56 / 65, 68 / 151, 109 / 170 MiB. On the 1/4/16 MiB rows: 224 / 121
  and 302 / 138 MiB.

**One pressure event at a full cap** (`raw/pressure.txt`, macOS host, in
memory, median of 3):

| profile | tail before | Warning frees | time | Critical frees | time | index after |
|---|---|---|---|---|---|---|
| 4/8/32 | 66.7 MB, 835 entries | 33.2 MB, 790 entries | 1.6 ms | 33.4 MB, 45 entries | 4.6 ms | 0 entries, capacity 2153 -> 0 |
| 1/4/16 | 65.9 MB, 16 entries | 32.4 MB, 7 entries | 2.5 ms | 33.5 MB, 9 entries | 11.8 ms | 0 entries, capacity 55 -> 0 |

The dead-entry count was 0 in every pools line of the Linux run (84 lines)
and in every test.

## Files

- `ab-linux.sh`, `ab-macos.sh`, `pressure.sh`: the measurements.
- `tables.py`: the tables from the raw files; `tables.md`: its output.
- `raw/`: the raw output.
