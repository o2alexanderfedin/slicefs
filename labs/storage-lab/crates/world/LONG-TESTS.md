# Long tests of lab-world

A long test runs only by hand, after the owner permits it. Until then its
status is NOT RUN, and it never counts as passed.

| Name | Command (from the root of the repository) | Time guess | Small twin in the gate | Status |
|---|---|---|---|---|
| `payload_on_disk_1gib` | `cargo +1.100.0 test --release --manifest-path labs/storage-lab/Cargo.toml -p lab-world --features extended-tests --test payload_rss -- --exact payload_on_disk_1gib --nocapture` | 1 minute; 2 GiB of temporary disk | `payload_on_disk_64mib` | NOT RUN |
