# API Coverage — S3 (through crates/storage-s3; emulators VersityGW and RustFS only)

> Full coverage by default. Opt-outs are explicit, reasoned decisions.
> Phase 41 does not call aws-sdk-s3 itself. It uses the existing crate `storage-s3`
> through the engine traits `SharedPacks` and `Values` (plan 41-25), plus
> `S3Store::create_bucket` for `slicefs-store make-bucket` (plan 41-03).
> The S3 backend itself is owned by Phase 42 (S3-01 to S3-04).

| capability | decision | reason |
|---|---|---|
| put_object (pack write, SharedPacks::write) | INTEGRATE | |
| put_object with if_none_match (create-once value, Values::swap from none) | INTEGRATE | |
| put_object with if_match (compare-and-swap of a value, Values::swap) | INTEGRATE | |
| get_object with a range (pack read, SharedPacks::read; Values::get) | INTEGRATE | |
| head_object | INTEGRATE | |
| list_objects_v2 (SharedPacks::each, Values::list) | INTEGRATE | |
| delete_object and delete_objects (SharedPacks::remove, Values::remove, remove_if) | INTEGRATE | |
| create_bucket (slicefs-store make-bucket) | INTEGRATE | |
| create_multipart_upload, upload_part, complete_multipart_upload, abort_multipart_upload | OPT-OUT | the engine writes each pack (at most 32 MiB) with one request; parts are Phase 42 scope (S3-03) |
| bucket lifecycle rule for unfinished uploads | OPT-OUT | explicitly out of scope: left to a bucket lifecycle rule (owner decision, S3-03) |
| object versioning, object lock, tagging, server-side encryption settings, presigned URLs | OPT-OUT | not needed: no feature of SliceFS uses them |
| real AWS endpoints and IAM setup | OPT-OUT | explicitly out of scope: the owner has no AWS account; only the emulators are used (CONTEXT Deferred Ideas) |
