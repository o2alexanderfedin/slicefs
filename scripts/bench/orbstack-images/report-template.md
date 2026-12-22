# Container images on SliceFS in OrbStack: measured facts

<!-- generated:header -->

A script writes this whole page: `scripts/bench/orbstack-images/make-report.py`
reads the raw output in `research_notes/OrbStack images on SliceFS/raw/` and
fills the template `scripts/bench/orbstack-images/report-template.md`. The
template holds the text that does not depend on the data. Code with fixed
rules writes every number, table and list that depends on the data. This
page gives facts only. It gives no recommendation.

## 0. The question and the setup

The question: what happens when SliceFS is the base storage of the images
in OrbStack? Many images share the same parts: the same base, the same
packages, or the same files in different layers. Docker shares a layer only
when the full layer is the same (the same digest). SliceFS shares chunks
(FastCDC, a content-defined chunker; 4/8/32 KiB) across all files, and
compresses each chunk (zstd level 3). Dedup (deduplication) means that the
store keeps each piece of data only once.

All steps run in the OrbStack Linux VM (virtual machine) on one Mac, in one privileged test
container (`scripts/docker-linux-test/run.sh cold-read`). The stores and the
plain dirs are on one Docker volume, on the VM disk (section 8 gives the
file system).

Three parts:

1. **Space (dedup).** The rootfs (`docker export`) of each image goes, in
   the list order, into a plain dir and into one SliceFS store. After each
   image, the script records the size of the store. The same is done for the
   layer blobs as Docker stores them (`docker save`). Docker's numbers come
   from the layer list of each image: a layer that an earlier image has
   (the same diff_id) is counted once.
2. **Import time.** `tar -x` of a rootfs, then `sync`, into a plain dir and
   into a new SliceFS store. This is the work of an image pull after the
   download.
3. **Read path of a container start.** An overlay mount, as Docker makes
   for a container: the upper dir is on the VM disk. The lower dir is the
   plain dir (A), or the image dir in a read-only SliceFS mount of a tag of
   the store of part 1 (B). The script reads every file, and runs
   start-like commands (`sh`, `ls -lR /etc`, `python3 -c pass`,
   `node -e 0`) in a chroot of the overlay. As a control, the script also
   reads every file in the lower dir itself, with no overlay: the plain dir,
   or the tag mount.

Not measured, on purpose: SliceFS as a volume or a mount of one container
(a named volume, a bind mount, a build dir, big files, small fsync writes).
When only one container uses a SliceFS mount, no two images share data
through it, so these rows do not answer the question.

SliceFS runs with its default settings: the chunk profile 4/8/32 KiB, zstd
level 3, and the pools on.

## 1. Summary

### 1.1 Space: all images together

How to read the table: each row is one way to keep the same images. The
last column is the size of the SliceFS rootfs store divided by the row. A
value below 1 means SliceFS uses less space than that row.

<!-- generated:summary_space -->

### 1.2 Time

The **time ratio** is the time of SliceFS divided by the time of the plain
dir, for the same step in the same round. The table gives the median of
the rounds, with the range in brackets. A ratio above 1 means SliceFS is
slower. The SliceFS read rows use a tag mount of the store that holds all
images of section 3. Section 5.1 compares it with a store that holds only
one image.

<!-- generated:summary_time -->

## 2. Where SliceFS is better, worse, or about equal

The lists use fixed rules. A time ratio above 1.10 is "worse", below 0.90
is "better", and from 0.90 to 1.10 is "about equal (within noise)". For
space, SliceFS is "better" when the store uses fewer bytes.

### 2.1 Better

<!-- generated:better -->

### 2.2 Worse

<!-- generated:worse -->

### 2.3 About equal (within noise)

<!-- generated:equal -->

## 3. Space in detail

### 3.1 Each image, as the images are added

The images go into the stores in this order. The "new" columns give what
the image adds to the stores that already hold the images above it:

- **Docker new unpacked**: the unpacked size of the layers that no earlier
  image has (by diff_id).
- **Whole-file new**: the bytes of the files whose content (SHA-256) no
  earlier file has. A store with dedup of whole files adds this much.
- **SliceFS store growth**: the growth of the SliceFS store (`du`, after
  the unmount).

The "Cumulative" columns give the totals after the image is added. "SliceFS /
Docker unpacked" compares the SliceFS store with the unpacked layers.

<!-- generated:dedup_table -->

### 3.2 Dedup that the shared layers of Docker do not give

This table has only the images that bring new layers. When Docker adds a
layer, SliceFS can still find chunks of it in the store, for example the
same packages on another base, or version N and N+1 of an image. The last
column is the SliceFS growth divided by Docker's growth. The SliceFS growth
includes the zstd compression, so the column shows dedup and compression
together. The "Whole-file" column shows what a dedup of whole files gets
alone, with no compression.

<!-- generated:beyond -->

### 3.3 The layer blobs as Docker stores them

`docker save` gives the stored blobs of each image: the compressed layers,
the image config and the manifests. Each blob (by digest) goes into a
second SliceFS store once. When one byte of the content of a compressed
layer changes, the compressed bytes after it change too, so chunk dedup can
find little in such blobs.

<!-- generated:blob_table -->

### 3.4 Time to add each image to the shared store (one pass)

This is one pass, not interleaved rounds: for each image, the plain dir
first, then the SliceFS store. The page cache was dropped before each step,
and the source tar was read once before the timer started. Section 4 has
the timed rounds.

<!-- generated:ingest_table -->

## 4. Import time in detail

Each round uses a new plain dir, or a new store and a new daemon. The page
cache of the VM is dropped, then the source tar is read once, so the source
comes from the page cache. The timer covers `tar -x` and `sync`. The order
of the two sides alternates in each round. CPU is the user and kernel time
of `tar` and `sync`, plus the CPU of the SliceFS daemon. Peak RSS is the
peak resident set size of the daemon in the step.

<!-- generated:import_table -->

## 5. Read path in detail

Cold: the page cache of the VM is dropped. For SliceFS, the daemon is also
new (a new mount of the tag). Warm: the same step again at once. Each cold
step uses a new overlay mount with an empty upper dir. The rows "in the
lower dir itself" use no overlay mount. Compare them with the overlay rows
to see the part of the time that the overlay adds.

<!-- generated:read_table -->

### 5.1 Where the read time of a tag mount goes

One image, three lower dirs: the plain dir, a tag mount of a store that
holds only this image, and the tag mount of the store of all images. Three
steps on every file of the image: `stat`, open and close, and a full read.
Each step is cold first (a new mount, the page cache dropped), then warm
(again at once). The order of the three lower dirs alternates in each
round. The last column divides the time of the store of all images by the
time of the store of one image, in the same round.

<!-- generated:diag_table -->

## 6. Where the SliceFS time goes

These are `perf` samples of the SliceFS daemon (on CPU only), from a
separate pass after the timed rounds. The steps come from the fixed map
`scripts/bench/vs-direct/steps.tsv` (the same map as the report on direct
disk access). "Memory" is the part of the step that is allocation, free,
page faults or buffer pools.

<!-- generated:profiles -->

## 7. Method notes and limits

- **The machine is busy.** No step waits for a quiet machine. The two sides
  run one after the other in each round, and the order alternates, so both
  sides see the same load. Section 8 gives the host load.
- **Cold.** "Cold" means `echo 3 > /proc/sys/vm/drop_caches` in the
  privileged container. This drops the page cache of the whole OrbStack
  VM. It does not drop the cache of macOS under the VM disk, so a cold read
  can still come from the memory of the Mac.
- **sync.** The timed import ends with a global `sync`. On the SliceFS
  mount, `sync` sends the dirty pages to the daemon. The unmount time is
  in a column of its own.
- **Docker's numbers.** The containerd image store of Docker keeps the
  compressed layer blobs and the unpacked layers (snapshots). Section 1.1
  gives both, and their sum. The unpacked size of a layer is the size of
  its uncompressed tar, so it does not include the block overhead of the
  file system. The columns of `docker system df -v` (section 8) are as
  Docker gives them. There, "shared" counts the layers that any other
  image on this machine has, also images that are not in this set.
- **Plain size.** This is `du` of the extracted rootfs on the VM disk: the
  blocks that the file system uses. So many small files use more space
  than their bytes.
- **The overlay test** uses the kernel overlay file system, as Docker does
  for a container. But the lower dir is not the snapshot dir of Docker: it
  is a plain dir with the same files, on the same VM disk.
- **One platform.** All images are linux/amd64.
- **The image set.** The set is in `scripts/bench/orbstack-images/images.tsv`.
  Some images on this machine are not in it (the file gives the reasons).
  `ubuntu:24.04` is not in the set, because only its arm64 content is on
  this machine; `ubuntu:22.04` is in the set.
- **Not measured.** The container layers (the upper dirs of the
  containers that run) are not in the space numbers. The import uses only
  the images with the role `i`, and the read path only the images with the
  role `r`. The space part uses all images of the set.
- **Content check.** The script compares the files on the SliceFS mount
  with the plain dir (`diff -r`) only for the images with the role `c` or
  `r` in the image list (section 8.2 has the `CHECK` lines).

### 7.1 Noise

These rows have a slowest round that took more than 1.5 times the fastest
round:

<!-- generated:noise -->

### 7.2 Not measured, or failed

Each `FAIL` line of the raw output:

<!-- generated:fails -->

## 8. Run records

### 8.1 The images

<!-- generated:images_table -->

### 8.2 Host, VM, file systems and tools

<!-- generated:records -->

## 9. How to reproduce

1. Run the benchmark. It needs Docker (OrbStack) and GNU `timeout`.

   ```bash
   scripts/bench/orbstack-images/run-all.sh --remove-pulled
   ```

   The image list is `scripts/bench/orbstack-images/images.tsv`. The script
   pulls the public images that are not present. With `run-all.sh --remove-pulled`, it
   removes them at the end.
2. Write this page again from the raw output only:

   ```bash
   python3 -I scripts/bench/orbstack-images/make-report.py "research_notes/OrbStack images on SliceFS/raw"
   ```

3. Check that this page agrees with the raw output:

   ```bash
   python3 -I scripts/bench/orbstack-images/make-report.py "research_notes/OrbStack images on SliceFS/raw" --check
   ```
