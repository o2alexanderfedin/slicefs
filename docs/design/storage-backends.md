# Storage backends

| Crate | What it has |
|---|---|
| `storage` | the traits, and the backends for a directory and for memory |
| `storage-s3` | the S3 backend, on `aws-sdk-s3` |
| `storage-engine` | tags, branches, leases, readers, the collector, builds |
| `storage-cli` | the tool `slicefs-store` |

The daemon and `chunk-store` use none of them yet.

## Many writers

`SharedPacks` and `Values` are the traits for many writers in one store. Their
backends are `SharedDir` and `S3Store`. The engine uses only these two. The
protocol is in [storage-many-writers.md](storage-many-writers.md).

| Trait | What it holds |
|---|---|
| `SharedPacks` | packs by writer and number; a name is sent one time only |
| `Values` | small values by kind and key, with compare and swap and lists |

The traits `Packs`, `Roots` and `RetireList` below are of the one-writer contract.
The engine does not use them.

## The traits for one writer

| Trait | What it holds | Where |
|---|---|---|
| `Packs` | packs, by a number | directory, memory or S3 |
| `Roots` | small values with compare and swap | directory, memory or S3 |
| `Journal` | the write log | always on this host |
| `Scratch` | files that can be lost | always on this host |

All calls block (D9). `open_writer` opens all four.

## The guarantees

- **A pack never changes.** A write of a taken name gives `AlreadyExists`.
  Readers see a whole pack or no pack. A pack number is never used again. The
  upper 32 bits of the number are the epoch of the writer.
- **No whole pack in RAM.** A pack is written in parts and read in ranges. A
  call holds one part at most. The limit of a part is 64 MiB. A test streams a
  large pack and checks the memory of the process.
- **A root changes only by compare and swap.** A version is never used again,
  also when the bytes are the same. A root is at most 16 MiB and is in RAM as a
  whole.
- **Errors are exact.** `AlreadyExists` and `CasConflict` are certain.
  `Ambiguous` means that the write can have happened and nobody can tell.
  `Transient` means that nothing changed.
- **Durability.** A pack or a root is durable after `barrier`. On S3 it is
  durable when its call returns. A journal record is durable after `sync`. After
  a failed sync, each later sync of the same handle fails.
- **Unfinished uploads are left alone** (owner decision, 2026-12-03). A writer
  drops its own parts after an error, as well as it can. Nobody looks for the parts
  of others. On S3 the bucket needs a lifecycle rule, see below. In a directory an
  open removes the part files of dead processes: a file lock shows who is dead.

## The backends

**Local.** A pack file gets its name with a hard link after its bytes are synced.
A root is replaced by a rename under a file lock. The journal is one append file
with a CRC for each record. An open cuts it at the first wrong record, as the
write log does.

**Memory.** For tests. Its switches are: torn write, failed sync, lost answer,
CAS conflict, and a crash that drops what is not synced. The bytes of packs are
in one file with no name, so large packs take no RAM here either.

**S3** (`storage-s3`, on `aws-sdk-s3`). Packs and roots are objects. The journal
and the scratch files stay on the host (D1, D2).

- Writes are conditional: `If-None-Match: *` for a create and for the end of a
  multipart upload, `If-Match` for a swap.
- The SDK does not retry. The backend does.
- Each write carries a mark that no other write has. After a lost answer, a 409
  or a 412, the backend reads the object. Its own mark means that the write
  worked. Another value after an unclear answer gives `Ambiguous` for a root.
- The tokio runtime is private. Do not call the backend from a tokio worker.
- TLS is rustls. Plain HTTP is only for this host, or with `allow_http`.
- The login is the standard chain of AWS. No error text has a key.

**The lifecycle rule.** A killed process can leave parts of an upload in the
bucket, and they cost money. Set the rule `AbortIncompleteMultipartUpload` for the
bucket, longer than your longest upload (7 days is a good value). SliceFS does not
set it. When the rule removes the parts of a live writer, the next part or the end
gives NotFound and nothing is published. The writer can start that pack again.

```json
{"Rules": [{"ID": "unfinished-uploads", "Status": "Enabled", "Filter": {"Prefix": ""},
  "AbortIncompleteMultipartUpload": {"DaysAfterInitiation": 7}}]}
```

The daemon must not depend on `storage-s3` (S3-01).
`scripts/storage-s3/check-daemon.sh` checks that.

## Retire, then purge

`RetireList` is the primitive for a GC that other writers run beside. The list is
a root, so each step is one swap.

1. `retire` puts packs on the list, with a time. They still can be read.
2. `rescue` takes packs off the list. A writer calls it before it publishes a
   root that needs an old pack.
3. `purge` marks the packs that are on the list for the grace bound or longer. It
   makes the mark durable. Then it removes the packs, and then the list entries.

A marked pack cannot be rescued. So a rescue and a purge of one pack never both
work. `claim` fences: an older epoch can change nothing. The caller gives the
time, and all callers must use one clock.

The product does not use `RetireList`. The GC of the product, also on S3, is the
engine collector (owner decision, 2026-12-07). It condemns packs, waits for each
writer lease, waits `grace`, and then deletes the packs. See
[storage-many-writers.md](storage-many-writers.md), part "Collect".

## Tests

- `storage-engine` has a backend that plays faults from a seed: see
  storage-many-writers.md, part "Tests".
- `storage::conformance` is one set of tests. It runs on memory, on a directory,
  on a small S3 server in the test process, and on real S3 servers.
- `scripts/storage-s3/emulator.sh test` runs it on VersityGW and RustFS in Docker.
  `.github/workflows/storage-s3.yml` does that on a push to `main` and by hand.

## What is not done

- The mount uses the engine (Phase 41). It can use a directory store. With the `s3` feature, it can also use an S3 store.
- No test has run against Amazon S3 itself. The bucket in the name of the host,
  and the logins other than by variables, are code of the SDK with no test here.
- Objects are named with BLAKE3 only. A store with SHA-256 ids needs more code.
- There is no local cache of the index: each open reads the tables again.
- Parts of one pack go up one after the other, not at the same time.
- There is no NVMe backend.
