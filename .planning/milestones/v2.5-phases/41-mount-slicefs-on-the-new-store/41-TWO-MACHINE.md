# Phase 41, plan 41-26: the two-machine test

Machine 1 and machine 2 are two Docker containers on one host. They use one S3 emulator. The run is made two times: first VersityGW, then RustFS.

1. Machine 1 copies the Boost 1.85.0 tree through a mount of its branch. Then it unmounts.
2. Machine 2 mounts that branch read-only and reads the files. The tree hash is the same. A write on machine 2 fails with a read-only error.
3. Machine 1 writes 20 files and commits them. It starts a large write.
4. The host runs `docker kill` on the container of machine 1. Then it starts the container again with the same volume.
5. Machine 1 mounts its own branch again. It does not use a force option. The mount is up in less than 60 seconds. All files that were committed before the kill read back.
6. Machine 2 mounts the branch read-only with a follow interval of 2 seconds. It keeps one file open. Machine 1 changes that file, adds a new file, and commits. The new file shows on machine 2 within 10 seconds. The open file keeps its old bytes.

The run records the number of packs before and after. It also records the peak memory of each daemon. The peak memory must be less than 512 MiB.

The result lines below come from the result files of the script. They were copied by command. They were not typed.

Date: 2026-12-06
Commit of the scripts: cb32613
Docker: CPUs: 32, Total Memory: 15.68GiB
Build: release, with the feature s3

## VersityGW, Boost tree

```
TWO ok server=versitygw tree=boost hash=518ecdfb8c38912acd9fadf160093312d6d10023aacc9affc3eb89c87a2c293d remount_s=0.71 follow_s=1.5 packs_before=2 packs_after=29 m1_peak_rss_mib=149 m2_peak_rss_mib=54
```

## RustFS, Boost tree

```
TWO ok server=rustfs tree=boost hash=518ecdfb8c38912acd9fadf160093312d6d10023aacc9affc3eb89c87a2c293d remount_s=1.28 follow_s=1.6 packs_before=2 packs_after=28 m1_peak_rss_mib=146 m2_peak_rss_mib=55
```
