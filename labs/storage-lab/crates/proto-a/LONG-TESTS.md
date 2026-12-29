# Long tests of prototype A

None of these ran yet. NOT RUN is not a pass.

| Test | Command (in `labs/storage-lab`) | State |
|---|---|---|
| `bounded_memory_1gib` (gate G2) | `cargo test --release -p lab-proto-a --features extended-tests --test bounded_memory -- --exact bounded_memory_1gib` | NOT RUN |
| `bounded_memory` on a real directory | no test yet; it needs a process of its own | NOT RUN |
| Every property on an S3 server | no test yet; the lane is not ready | NOT RUN |
| `Scale::Full` of the other properties | no test yet | NOT RUN |
