# Storage backends

A backend is the place that keeps the data of a store. It can be a directory
on a local disk, the memory of a test, or an S3 bucket (S3: an object storage
API). This page tells:

- which traits a backend implements
- which backends there are
- how SliceFS selects a backend
- how an NVMe 2.0 device (NVMe: Non-Volatile Memory Express) can be a backend
  later.

| Crate | What it has |
|---|---|
| `storage` | the traits, the directory backend and the memory backends |
| `storage-s3` | the S3 backend, on `aws-sdk-s3` |
| `storage-engine` | the engine: tags, branches, leases, readers, the collector |
| `storage-cli` | the tool `slicefs-store` |
| `slicefs` | the trait `Backend` of the composition root, `DirBackend` and `S3Backend` |

The daemon and `chunk-store` use the engine. `ChunkStore` is a front over the
engine, and every call site of SliceFS uses it. The engine keeps the packs and
the values of a store through `SharedPacks` and `Values`. On this host, the
engine keeps the journal of a branch in a `Journal`. It keeps its index runs in
`Scratch` files.

## Many writers

`SharedPacks` and `Values` are the traits for many writers in one store. The
engine keeps all data of a store through these two traits. The protocol is in
[storage-many-writers.md](storage-many-writers.md).

| Trait | What it holds |
|---|---|
| `SharedPacks` | packs by writer and number; the request of a write is sent one time only |
| `Values` | small values by kind and key, with compare and swap, and lists in the order of the keys |

The kinds of values (`Space`) are `name`, `lease`, `gc`, `branch` and `moved`.
A key has a maximum of 240 bytes (`MAX_KEY`). A value has a maximum of 16 MiB
(`MAX_ROOT`). The full value is in RAM.

The backends are `SharedDir` (a directory), `MemShared` (memory, for tests) and
`S3Store`.

The GC (garbage collection) of a store is the engine collector. This is also
true on S3. See [storage-many-writers.md](storage-many-writers.md#collect).

## The traits of this host

| Trait | What it holds |
|---|---|
| `Journal` | a write log |
| `Scratch` | files that can be lost |

All calls block (D9: the rule that all traits are sync).

The engine uses `Journal` and `Scratch`. A `FileJournal` is the journal of a
branch on one machine. `TempScratch` keeps the index runs.

## The guarantees

- **A pack never changes.** A write to a name that is taken gives
  `AlreadyExists`. Readers see a full pack or no pack. A pack name is never
  used again. A `PackName` contains the id of its writer.
- **A pack has a size limit.** A pack of `SharedPacks` has a maximum of
  `max_pack()` bytes: 64 MiB in each backend. While the engine fills a pack, it
  keeps the pack in RAM. The maximum is `Tuning::pack_bytes` (32 MiB by
  default).
- **A value changes only by compare and swap.** No two writes have the same
  version, also when they write the same bytes.
- **Errors are exact.** `NotFound`, `AlreadyExists` and `CasConflict` are
  certain. `Ambiguous` means that the change can be there or not, or it can
  still arrive. Then the caller reads before it tries again. `Transient` means
  that nothing changed.
- **Durability.** A pack of `SharedPacks` is durable when the call gives Ok. A
  change of `Values` is also durable when the call gives Ok. A journal record is
  durable after `sync`. After a sync fails, each later call that changes the
  journal also fails.

## The backends

### A directory

`SharedDir` is the backend of the engine in a directory. Many processes can use
one directory.

- Each writer has its own directory `pack/<writer>`. First, a pack is a `.part`
  file with a lock. After the sync, the pack gets a name that ends in `.new`.
  Then the directory is synced, and the name loses its `.new`. Only a pack with
  no `.new` gives dedup hits (a dedup hit: a write finds that the object is
  already stored). See
  [storage-many-writers.md](storage-many-writers.md#a-local-directory).
- A snapshot object is at `snap/<h2>/<hex>`. The backend copies it from the
  spool file into `temp/` with a 1 MiB buffer, and then syncs the copy. Then
  the backend gets the lock `lock-snap`, moves the copy to its name and syncs
  the directory. If the name is already there, the write gives
  `AlreadyExists`.
- A value is a file with its version before the value. A swap holds a file
  lock. Then it writes a temporary file, syncs it, renames it and syncs the
  directory.

`FileJournal` is one append file. It starts with the text `slfsjrn1`. Each
record has a CRC (cyclic redundancy check), its length and its position. An
open cuts the file at the first record that is not correct.

`TempScratch` makes files that have no name in the directory after the open.
Thus nothing stays when the process ends.

### Memory

The memory backends are for tests.

- `MemShared` (many writers) keeps full packs and snapshot objects in RAM. Its
  switches can make reads, writes and swaps fail, can hold them, and can limit
  the free space.
- `MemStore` is a journal in RAM. It has these switches: failed sync, lost
  answer, and crash. A crash drops the records that are not synced.

### S3

`S3Store` (`storage-s3`) implements `SharedPacks` and `Values`. It uses `aws-sdk-s3`, the SDK (software development kit) of AWS
(Amazon Web Services) for Rust. Packs and values are objects. The journal and
the scratch files stay on the host (D1, D2: the owner decisions that keep the
write log on each host).

- Writes are conditional. A pack of the engine is one request with
  `If-None-Match: *`. A snapshot object of 16 MiB or less is also one such
  request. A larger snapshot object goes in a multipart upload. The last
  request of the upload (the complete) has `If-None-Match: *`. A swap of a
  value has `If-None-Match: *` for a create and `If-Match` for a change. A
  remove of a value with its version has `If-Match`.
- The SDK does not retry. The backend retries, because only the backend can
  tell if an earlier try was successful. It makes at most 4 tries. The wait
  before a try is 20 ms and grows 4 times with each try. The wait is on a
  tokio timer of the backend. `S3Store::connect_with_timer` gives the waits a
  runtime of their own, so a test with paused tokio time moves them with no
  real wait. One call to the server has a limit of 120 s (`CALL_LIMIT`).
- `TokioClock` (`crates/storage-s3/src/clock.rs`) is a `Clock` on a tokio
  runtime, for a program that has one (see [clocks.md](clocks.md)).
- Each write has a mark that no other write has. When an answer does not tell
  what occurred, the backend reads the object and looks for its mark.
- The `tokio` runtime of the backend is private. Do not call the backend from
  a `tokio` worker thread.
- The TLS (Transport Layer Security) library is `rustls`. Plain HTTP is only
  for this host, or when the caller asks for it (`allow_http`).
- The login is the standard login chain of AWS: variables, profiles, SSO
  (single sign-on), web identity, containers and instances. No error text
  contains the login.

### The lifecycle rule

The engine sends each pack in one request. A snapshot object of 16 MiB or
less also goes in one request. A larger snapshot object goes in a multipart
upload. The backend reads the spool file one part at a time, so an upload holds
only one part in RAM. Parts 1 to 1,000 have 16 MiB. After each 1,000 parts, the
part size doubles. Thus 10,000 parts (the S3 limit) hold more than 5 TiB (the
S3 limit for one object), and no part is larger than 4 GiB. Each part must
arrive in 120 s (`CALL_LIMIT`). Thus a part of 1 GiB needs approximately
9 MB/s. When an upload fails, the backend aborts it. But a lost answer or a
stopped process can leave an incomplete upload in the bucket. Its parts cost
money. Set the rule `AbortIncompleteMultipartUpload` on the bucket. Make the
time longer than your longest upload. SliceFS does not set the rule. The
example uses 7 days. If the rule removes the parts of an upload that is not
finished, the next part or the complete gives `NotFound`. Then nothing is
published, and the writer can start that upload again.

```json
{"Rules": [{"ID": "unfinished-uploads", "Status": "Enabled", "Filter": {"Prefix": ""},
  "AbortIncompleteMultipartUpload": {"DaysAfterInitiation": 7}}]}
```

The S3 backend is a feature (`s3`) of `slicefs` and `slicefs-cli`. The feature
is off by default. The default daemon has no async runtime, no TLS, no HTTP and
no S3 crate. `scripts/storage-s3/check-daemon.sh` checks this.

## How SliceFS selects a backend

The trait `Backend` (`crates/slicefs/src/backend.rs`) is a kind of storage. It
has these methods:

- `scheme()`: the URL scheme that the backend serves (`""` for a directory).
- `home_key(at)`: the bytes that name the place of the store. A keyed digest of
  these bytes names the host-local folder of the store.
- `connect(at, home)`: gives the `Parts` of the store: `packs`
  (`SharedPacks`), `values` (`Values`) and `scratch` (a folder of this host).

`DirBackend` serves a directory. Its `connect` calls
`chunk_store::engine::dir_store`. This call gives one `SharedDir` for the packs
and the values, and the scratch folder `local/scratch` in the store directory.
`S3Backend` (`crates/slicefs/src/backend/s3.rs`, feature `s3`) serves `s3://`.
It keeps one `S3Store` for each bucket and prefix. Its scratch folder is
`scratch` in the host-local folder of the store.

`App::open_store` finds the backend for the scheme of the store. An unknown
scheme gives an error that names the scheme. A store at a URL needs a local
folder: `--local-dir`, or `local_dir` of the configuration.
`AppBuilder::backend` adds a backend. It replaces the backend of the same
scheme. An `App` has `DirBackend` when no backend of the scheme `""` is given.
The CLI (the command-line program) adds `S3Backend` when the CLI is built with
the feature `s3`.

For the composition root and for the steps to add a backend, see
[composition-root.md](composition-root.md#location-backend-and-parts) and
[composition-root.md](composition-root.md#how-to-add-a-backend).

### The steps that only a directory store has

The module `crates/slicefs/src/backend/dir.rs` has the steps of a store command
that only a store in a directory has. These steps are free functions of the
directory backend, not methods of a backend trait. A command calls them only
for a store that is a directory. (A rehash target is the new store of a
rehash: a copy of a store with another hash.)

| Function | What it does |
|---|---|
| `old_format_line` | reads the first line of the `FORMAT` file of an older store, from at most 256 bytes, so that the store is refused |
| `has_names` | true when the directory has `name/`, so it can hold a header |
| `has_name_or_branch` | true when the directory has `name/` or `branch/`, so it can hold a tag or a branch |
| `looks_like_store` | true when the directory has `pack/`, `name/` or `branch/`, or a `FORMAT` file |
| `only_store_dirs` | true when each entry is a directory of `STORE_DIRS` (a rehash target that a crash left) |
| `missing_or_empty` | true when the directory is not there or is empty (a new rehash target) |
| `same_place` | true when two paths resolve to one directory |
| `space` | the space of the disk, with `statvfs`, and `statfs` when `statvfs` gives no block count |

`STORE_DIRS` are `pack`, `name`, `lease`, `gc`, `branch`, `moved`, `temp` and
`local`.

## Tests

- `storage::conformance` is one set of tests for each backend. It runs on
  memory and on a directory (`crates/storage/tests/backends.rs`), on a small S3
  server in the test process (`crates/storage-s3/tests/stub.rs`), and on real S3
  servers (`crates/storage-s3/tests/emulator.rs`).
- `crates/slicefs/tests/backend_conformance.rs` runs the suite of the shared
  store on the `Parts` of `DirBackend`.
- `crates/chunk-store/tests/front_bounded_memory.rs` sends a stream of data
  through `ChunkStore`. Then it checks the memory of the process.
- `scripts/storage-s3/emulator.sh test` runs the tests on two S3 servers in
  Docker: VersityGW 1.11.0 and RustFS 1.0.7. `.github/workflows/storage-s3.yml`
  does this on a push to `main` and by hand.
- `storage-engine` has a store that plays faults from a seed. See
  [storage-many-writers.md](storage-many-writers.md#tests).

## NVMe 2.0

No NVMe backend code exists. `Location::parse` knows only the scheme `s3://`.
`App::open_store` refuses a scheme that no backend serves (a test does this with
`nvme`). The code is postponed, but NVMe 2.0 has an effect on the design. The
research is in [nvme2.md](../research/nvme2.md).

### What NVMe 2.0 gives

- **The Key-Value (KV) command set.** It has the commands Store, Retrieve,
  Delete, Exist and List by key. A key has at most 16 bytes, but a BLAKE3-256
  digest has 32. Retrieve gives the start of a value. A change is atomic for
  each key, with no order across keys. The order of List is not defined.
- **Computational programs with subsystem local memory (SLM).** A program runs
  on the drive, on data that is copied into the memory of the device. The
  programs are specific to a device. No program runs BLAKE3 or FastCDC (the
  chunk algorithm of SliceFS). The results must be the same as the hash of the
  host, bit for bit.
- **Access.** The research found no drive with the standard command sets to
  buy. macOS has no API (application programming interface) to send NVMe
  commands. On Linux, only raw passthrough is possible.
- The limits of the stock KV command set are information, not constraints.
  With computational storage, SliceFS could run its own store logic on the
  device.

### How NVMe 2.0 maps onto the engine

This is the design. No code does it.

- The engine runs on the host. The device does single steps: check, sweep
  filter, exists, decompress and cut. Nothing moves inside the device, because
  the packs are blobs (objects of bytes) and not zones.
- Each step has a host path. The host checks the results of the device: each
  id that the device calls dead, each found id, each bad object, all bytes of a
  get, and a sample of the other results. The host never trusts a device alone
  (D6: an owner decision).
- The write log stays a local journal on each host (D1, D2). The scratch files
  stay on this host.
- The contract has no item that only a host has (N2). It has a host path and a
  host check of the device results (N4). N2 and N4 are hard gates of the
  design.

The traits of the engine and the KV command set are different in these points:

| NVMe 2.0 KV | The engine today |
|---|---|
| a key has at most 16 bytes | a key of `Values` has at most 240 bytes; an object id has 33 bytes |
| Retrieve gives the start of a value | `SharedPacks::read` reads from an offset |
| the order of List is not defined | `Values::list` gives the keys in order |
| atomic for each key, with no order across keys | `Values::swap` compares a version |

### Keys of format 11 on NVMe KV

This is the design. No code does it.

A pack key and a snapshot key have 33 bytes: the tag byte of the hash, then
the 32 bytes of the digest. A key of the NVMe KV (key-value) command set has
at most 16 bytes. Thus the full id does not fit in a KV key.

- **The KV key.** Byte 0 is the class of the value: a pack, a snapshot
  object, a value of a space, or a segment (see below). Bytes 1 to 15 are
  bytes 1 to 15 of the id: the first 15 bytes of the digest. The KV key does
  not contain the tag byte, because a store has one hash for all its life.
- **The full id in the value.** Each KV value starts with a head: the full
  33-byte id, the length of the object and the segment size. A reader reads
  the head first. It compares the id in the head with the id that it wants.
  A different id is a key clash.
- **Create once.** A writer stores a pack or a snapshot object with the
  condition IfAbsent. When the KV key is there, the writer reads the head.
  If the id is the same, the object is there (as `AlreadyExists` on S3). If
  the id is different, the write gives the error "key clash" and writes
  nothing. The design does not try a second key. The KV key has 120 bits of
  the digest. Thus the chance of a clash among 10^9 keys is approximately
  10^-18. A clash stops a write. But it never gives incorrect bytes, because
  each read checks the id in the head.
- **Delete.** A delete reads the head first. It deletes the KV key only when
  the id is the same. One KV key holds one id, because a clash writes
  nothing.
- **A value of a space.** A value at `<space dir>/<key>` (`name/`, `lease/`,
  `gc/`, `branch/`, `moved/`) gets a KV key with the class "value" and 15
  bytes of the store hash of the name text. The head holds the full name,
  and a reader compares it. `Values::swap` still needs a compare of a
  version (see "Open points").

The cost of large values:

- A pack has at most 64 MiB. A snapshot object can have many GB (at most
  5 TiB). A device has a limit for one KV value. The research notes give no
  number for this limit. Thus the design reads the limit from the device.
- An object above the limit is divided into segments. Each segment has at
  most the limit. The first segment is the value at the key of the object.
  Segment `n` (from 1) is a value of the class "segment". Its KV key has 15
  bytes of the store hash of the id and `n`. Its head has the id and `n`,
  and a reader checks the two.
- Retrieve gives the start of a value. Thus a read at an offset reads all
  bytes from the start of its segment to the end of the range. A small
  segment costs more commands. A large segment costs more bytes for each
  read.
- A snapshot object uses its page index as the map. Each page of the object
  is one segment. Thus a lookup reads one page with one Retrieve, and it
  reads no bytes before the page. By default, a page has 256 KiB of raw
  bytes.
- A pack uses segments of one fixed size. On average, a read of one object
  of a pack reads approximately half a segment more than the object. The
  table at the end of a pack is in the last segment.
- A write of an object with many segments is not atomic, because a KV
  command is atomic for one key only. The writer stores the other segments
  first and the first segment last. A reader finds the object only when its
  first segment is there. A segment with no first segment is a dead value.
  The collector deletes it.

Pack-list objects (#515) map as snapshot objects map, because they have the
same form and the same key space `snap/<h2>/<hex>` (see
[the pack-list object](store-format.md#pack-list-object)):

- **Key.** Each index object and each page object gets a KV key of the class
  "snapshot object", with bytes 1 to 15 of its id. Its value has the same
  head with the full 33-byte id. Create once, delete and a key clash have
  the rules above.
- **Value.** The value is the object. A page object holds at most
  `max_entries` packs (65,536 by default) of 41 bytes each: about 2.5 MiB.
  An index object holds one entry of 87 bytes (33 + 1 + 4 + 49) for each
  page. A page or an index above the KV value limit of the device is divided
  into segments with the rules above. Its page index is the map.
- **Writes.** A commit writes only the pages that changed and one new index.
  Each object is one create-once value. The commit record swap comes after
  all list objects are there. Thus a reader never sees a record that names a
  list object that is not there.
- **Reads.** A reader reads the index, then one page at a time. A lookup in
  a page needs one Retrieve of that page.
- **Collector.** The collector deletes a list object as a snapshot object.
  The device step "exists" can check the pages of a list in a batch. The
  host checks each result, as for each device step.
- No code does this. The NVMe backend is #558. It is not in v2.6.

### What the lab has

The lab has two mocks in memory, not a backend. The mocks have no timing model.

- `DeviceMock` has the form of NVMe 2.0 computational storage. Its programs
  (`labs/storage-lab/crates/facade/src/device.rs`) work on range sets of SLM:
  `VerifyHash`, `Decompress`, `GcFilter`, `ExistsBatch`, `CompactCopy` and
  `Chunk`.
- `KvLowerMock` has the limits of a stock NVMe KV device. Its trait `KvSpace`
  (`labs/storage-lab/crates/facade/src/kv.rs`) has `store`, `retrieve`, `exist`,
  `delete`, `list` and `flush`. A store has no condition (`Always`), or only
  the conditions `IfExists` and `IfAbsent`. The order of `list` can change at each write.

The mocks follow facts of the specification from the research notes. These
facts were not checked again against the text of the specification.

### Open points

- No source maps the KV commands or the programs onto `SharedPacks` and
  `Values`. The lab maps them onto its own contract.
- A key of 16 bytes cannot hold an object id of 33 bytes. "Keys of format 11
  on NVMe KV" gives a design for this. No test checks it.
- `Values::swap` needs a compare of a version. The KV mock has only the
  conditions `IfExists` and `IfAbsent`.
- Is a completed KV Store durable before Flush?
- The NVMe scores (N1 to N5) were not computed.
- The facts of [nvme2.md](../research/nvme2.md) were not checked again against
  the ratified texts yet. This check (DEC-02) is planned for the milestone
  of the NVMe backend.

## What is not done

- There is no NVMe backend (see [NVMe 2.0](#nvme-20)).
- There is no local copy of the index. Each open makes the index again from
  the pack tables.
- A store has one hash for all its life: BLAKE3-256 or SHA-256. The command
  `slicefs rehash` makes a copy with another hash.
