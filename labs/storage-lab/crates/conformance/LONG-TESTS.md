# Long tests of lab-conformance

A long test runs only by hand, after the owner permits it. Until then its
status is NOT RUN, and it never counts as passed.

| Name | Command (from the root of the repository) | Time guess | Small twin in the gate | Status |
|---|---|---|---|---|
| `bounded_memory_1gib` | `cargo +1.100.0 test --release --manifest-path labs/storage-lab/Cargo.toml -p lab-conformance --features extended-tests --test bounded_memory -- --exact bounded_memory_1gib` | 2 minutes; 2 GiB of temporary disk | `bounded_memory_64mib` | NOT RUN |
