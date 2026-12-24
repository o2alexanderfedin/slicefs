SliceFS 2.9.0 keeps store format 11 and includes the failed-upload recovery fix from 2.8.2.

### Local writes and recovery

- The write log submits framed records together and starts writeback earlier on Linux. The usual durability fences still apply.
- Local writable mounts using the per-operation write log can opt in to experimental checkpointing with `SLICEFS_CHECKPOINT_FSYNC=1`. A large file sync can publish the entire branch, making other changes visible to followers sooner and adding history. It can also delay concurrent writers. Leave this setting off to retain the usual publication policy.
- A durable checkpoint can retire a fully covered journal before the kernel writes all its dirty pages. A remaining suffix still requires a journal sync. Savings depend on the workload and kernel writeback.
- **Before downgrading** after an interrupted checkpoint, reopen the affected branch with this version and unmount it cleanly. Older versions cannot repair a journal that ends before the position covered by the durable head.

### Reads and background work

- Read and write helpers can share limits on CPU and retained data. The disk backend can overlap pack IO within configured limits.
- Snapshot page caching reduces repeat reads. The release also includes changes to garbage collection and unmount handling.
