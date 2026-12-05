# API Coverage — S3 (through crates/storage-s3; emulators VersityGW and RustFS only)

> Full coverage by default. Opt-outs are explicit, reasoned decisions.
> Phase 41 does not call aws-sdk-s3 itself. It uses the existing crate `storage-s3`
> through the engine traits `SharedPacks` and `Values` (plan 41-25), plus
> `S3Store::create_bucket` for `slicefs-store make-bucket` (plan 41-03).
> The S3 backend itself is owned by Phase 42 (S3-01 to S3-04).
>
> Pack writes: one `put_object` request per pack. A pack is at most 64 MiB
> (`max_write`); chunk profiles with 16 MiB chunks use 64 MiB packs (owner order
> 2026-12-04). 64 MiB is far below the 5 GiB limit of one S3 PUT, so no multipart
> upload is needed. SHA-256 and BLAKE3 stores with chunks up to 16 MiB are tested on
> both emulators in plan 41-25 (`sha256_16mib_chunks_on_s3_stay_below_512mib`).

| capability | decision | reason |
|---|---|---|
| put_object: pack write, one request, up to 64 MiB | INTEGRATE | |
| put_object if_none_match: create-once value | INTEGRATE | |
| put_object if_match: compare-and-swap of a value | INTEGRATE | |
| get_object with a range: pack read, value read | INTEGRATE | |
| head_object | INTEGRATE | |
| list_objects_v2: packs and values | INTEGRATE | |
| delete_object and delete_objects | INTEGRATE | |
| create_bucket: slicefs-store make-bucket | INTEGRATE | |
| SHA-256 and BLAKE3 stores with 16 MiB chunks on S3 | INTEGRATE | |
| multipart upload (create, upload_part, complete, abort) | OPT-OUT | not needed: each pack (at most 64 MiB, also with 16 MiB chunks) is one put_object, far below the 5 GiB single-PUT limit; parts are Phase 42 scope (S3-03) |
| bucket lifecycle rule for unfinished uploads | OPT-OUT | explicitly out of scope: left to a bucket lifecycle rule (owner decision, S3-03) |
| versioning, object lock, tagging, SSE settings, presigned URLs | OPT-OUT | not needed: no feature of SliceFS uses them |
| real AWS endpoints and IAM setup | OPT-OUT | explicitly out of scope: the owner has no AWS account; only the emulators are used (CONTEXT Deferred Ideas) |
