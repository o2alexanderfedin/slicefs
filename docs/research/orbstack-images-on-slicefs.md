# Container images on SliceFS in OrbStack: measured facts

Code under test: commit `616afe3b` (the last commit that changed `crates/`, `vendor/`, `Cargo.toml` or `Cargo.lock`). The git trees of the runs: `e30d7347`, `e7b40468`, `5dde158a`. Start times of the runs (UTC, from the raw files): 2026-12-17T23:08:03Z to 2026-12-18T00:51:58Z.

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

| What is stored | MiB | SliceFS rootfs store / this |
|---|---|---|
| Plain: the rootfs of each image as files (sum of `du`, VM disk) | 14,190 | **0.11** |
| Plain: the bytes of the regular files (sum, apparent size) | 13,481 | **0.12** |
| Whole-file dedup: each file content once (SHA-256), no compression | 4,046 | **0.39** |
| Docker: unpacked layers, each layer (diff_id) once | 5,642 | **0.28** |
| Docker: stored layer blobs (compressed), each digest once | 1,938 | **0.81** |
| Docker: both (what the containerd image store keeps for these layers) | 7,581 | **0.21** |
| SliceFS: one store with the rootfs of all images (chunk dedup + zstd) | 1,573 | **1.00** |
| SliceFS: one store with the stored layer blobs, each digest once | 1,956 | **0.80** |

Images: 25. Files: 256,405 regular files in all rootfs. Layers: 118 in all images, 77 different (by diff_id).

### 1.2 Time

The **time ratio** is the time of SliceFS divided by the time of the plain
dir, for the same step in the same round. The table gives the median of
the rounds, with the range in brackets. A ratio above 1 means SliceFS is
slower. The SliceFS read rows use a tag mount of the store that holds all
images of section 3. Section 5.1 compares it with a store that holds only
one image.

| Operation | Image | Plain (VM disk) | SliceFS | Time ratio SliceFS / plain |
|---|---|---|---|---|
| Import: tar -x of the rootfs, then sync | debian:bookworm | 4,891 files/s | 566 files/s | **8.36 [7.71-9.36]** |
| Import: tar -x of the rootfs, then sync | python:3.12-bookworm | 3,045 files/s | 365 files/s | **8.26 [7.91-8.76]** |
| Read every file through the overlay, cold | python:3.12-bookworm | 2.37 s | 77.80 s | **33.95 [21.09-44.89]** |
| Read every file through the overlay, cold | node:lts-bookworm | 3.60 s | 82.57 s | **22.06 [21.58-26.83]** |
| Read every file through the overlay, warm | python:3.12-bookworm | 0.75 s | 71.12 s | **96.50 [87.43-98.41]** |
| Read every file through the overlay, warm | node:lts-bookworm | 0.85 s | 76.26 s | **89.71 [83.06-100.38]** |
| Start-like commands in a chroot, cold | python:3.12-bookworm | 0.07 s | 1.40 s | **19.55 [18.51-20.66]** |
| Start-like commands in a chroot, cold | node:lts-bookworm | 0.16 s | 3.28 s | **19.47 [17.28-31.61]** |
| Start-like commands in a chroot, warm | python:3.12-bookworm | 0.04 s | 0.61 s | **17.13 [11.44-18.00]** |
| Start-like commands in a chroot, warm | node:lts-bookworm | 0.07 s | 0.66 s | **9.78 [9.29-11.12]** |
| Read every file in the lower dir itself (no overlay), cold | python:3.12-bookworm | 2.37 s | 76.12 s | **34.44 [19.76-48.19]** |
| Read every file in the lower dir itself (no overlay), cold | node:lts-bookworm | 3.60 s | 74.30 s | **20.92 [19.93-21.81]** |
| Read every file in the lower dir itself (no overlay), warm | python:3.12-bookworm | 0.67 s | 66.99 s | **100.28 [97.21-103.81]** |
| Read every file in the lower dir itself (no overlay), warm | node:lts-bookworm | 0.76 s | 69.24 s | **90.61 [36.27-95.77]** |

## 2. Where SliceFS is better, worse, or about equal

The lists use fixed rules. A time ratio above 1.10 is "worse", below 0.90
is "better", and from 0.90 to 1.10 is "about equal (within noise)". For
space, SliceFS is "better" when the store uses fewer bytes.

### 2.1 Better

- **Space, all 25 images:** the SliceFS store is 1,573 MiB, the plain rootfs (`du`) is 14,190 MiB (SliceFS / that = 0.11).
- **Space, all 25 images:** the SliceFS store is 1,573 MiB, Docker's unpacked layers is 5,642 MiB (SliceFS / that = 0.28).
- **Space, all 25 images:** the SliceFS store is 1,573 MiB, Docker's unpacked layers + stored blobs is 7,581 MiB (SliceFS / that = 0.21).
- **Space, all 25 images:** the SliceFS store is 1,573 MiB, whole-file dedup is 4,046 MiB (SliceFS / that = 0.39).

### 2.2 Worse

- **Import: tar -x of the rootfs, then sync, debian:bookworm:** SliceFS needs 8.36x the time of the plain dir (range 7.71-9.36; 1.07 s plain, 9.26 s SliceFS).
- **Import: tar -x of the rootfs, then sync, python:3.12-bookworm:** SliceFS needs 8.26x the time of the plain dir (range 7.91-8.76; 8.05 s plain, 67.16 s SliceFS).
- **Read every file through the overlay, cold, python:3.12-bookworm:** SliceFS needs 33.95x the time of the plain dir (range 21.09-44.89; 2.37 s plain, 77.80 s SliceFS).
- **Read every file through the overlay, cold, node:lts-bookworm:** SliceFS needs 22.06x the time of the plain dir (range 21.58-26.83; 3.60 s plain, 82.57 s SliceFS).
- **Read every file through the overlay, warm, python:3.12-bookworm:** SliceFS needs 96.50x the time of the plain dir (range 87.43-98.41; 0.75 s plain, 71.12 s SliceFS).
- **Read every file through the overlay, warm, node:lts-bookworm:** SliceFS needs 89.71x the time of the plain dir (range 83.06-100.38; 0.85 s plain, 76.26 s SliceFS).
- **Start-like commands in a chroot, cold, python:3.12-bookworm:** SliceFS needs 19.55x the time of the plain dir (range 18.51-20.66; 0.07 s plain, 1.40 s SliceFS).
- **Start-like commands in a chroot, cold, node:lts-bookworm:** SliceFS needs 19.47x the time of the plain dir (range 17.28-31.61; 0.16 s plain, 3.28 s SliceFS).
- **Start-like commands in a chroot, warm, python:3.12-bookworm:** SliceFS needs 17.13x the time of the plain dir (range 11.44-18.00; 0.04 s plain, 0.61 s SliceFS).
- **Start-like commands in a chroot, warm, node:lts-bookworm:** SliceFS needs 9.78x the time of the plain dir (range 9.29-11.12; 0.07 s plain, 0.66 s SliceFS).
- **Read every file in the lower dir itself (no overlay), cold, python:3.12-bookworm:** SliceFS needs 34.44x the time of the plain dir (range 19.76-48.19; 2.37 s plain, 76.12 s SliceFS).
- **Read every file in the lower dir itself (no overlay), cold, node:lts-bookworm:** SliceFS needs 20.92x the time of the plain dir (range 19.93-21.81; 3.60 s plain, 74.30 s SliceFS).
- **Read every file in the lower dir itself (no overlay), warm, python:3.12-bookworm:** SliceFS needs 100.28x the time of the plain dir (range 97.21-103.81; 0.67 s plain, 66.99 s SliceFS).
- **Read every file in the lower dir itself (no overlay), warm, node:lts-bookworm:** SliceFS needs 90.61x the time of the plain dir (range 36.27-95.77; 0.76 s plain, 69.24 s SliceFS).
- **Memory:** the plain dir has no daemon. The peak RSS of the SliceFS daemon in the timed rows is 89 [67-132] MiB (median [range]).

### 2.3 About equal (within noise)

- (none)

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

| # | Image | Note | Files | Bytes, MiB | Layers (shared with earlier) | Docker new unpacked, MiB | Whole-file new, MiB | SliceFS store growth, MiB | Cumulative: plain `du` | Docker unpacked | Whole-file | SliceFS | SliceFS / Docker unpacked |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | debian:bookworm | base: Debian 12 | 5,242 | 111 | 1 (0) | 116 | 109 | 51 | 126 | 116 | 109 | 51 | 0.44 |
| 2 | python:3.12-bookworm | Debian 12 + build tools + Python 3.12 | 24,497 | 964 | 7 (1) | 875 | 825 | 316 | 1,156 | 991 | 934 | 367 | 0.37 |
| 3 | python:3.13-bookworm | version N+1 of the image before | 24,529 | 966 | 7 (4) | 87 | 65 | 29 | 2,189 | 1,079 | 999 | 396 | 0.37 |
| 4 | node:lts-bookworm | Debian 12 + build tools + Node.js | 27,162 | 1,100 | 7 (4) | 222 | 164 | 62 | 3,360 | 1,300 | 1,163 | 458 | 0.35 |
| 5 | golang:bookworm | Debian 12 + build tools + Go | 30,555 | 803 | 7 (3) | 495 | 234 | 85 | 4,246 | 1,795 | 1,397 | 543 | 0.30 |
| 6 | rust:1.100.0-bookworm | Debian 12 + build tools + Rust | 22,569 | 1,501 | 5 (3) | 1,190 | 647 | 253 | 5,809 | 2,985 | 2,044 | 796 | 0.27 |
| 7 | slicefs-fusetest:latest | local: built FROM the Rust image before | 22,947 | 2,251 | 11 (5) | 752 | 550 | 214 | 8,122 | 3,737 | 2,594 | 1,010 | 0.27 |
| 8 | debian:bookworm-slim | base: Debian 12 slim | 3,266 | 71 | 1 (0) | 74 | 0 | 0 | 8,204 | 3,811 | 2,594 | 1,010 | 0.26 |
| 9 | python:3.12-slim | Debian 12 slim + Python 3.12: same Python, other base | 4,415 | 111 | 4 (0) | 118 | 88 | 35 | 8,327 | 3,929 | 2,683 | 1,045 | 0.27 |
| 10 | postgres:17-bookworm | Debian 12 slim + PostgreSQL | 8,568 | 429 | 13 (1) | 389 | 267 | 104 | 8,780 | 4,319 | 2,950 | 1,148 | 0.27 |
| 11 | ubuntu:22.04 | base: Ubuntu 22.04 | 2,629 | 75 | 1 (0) | 77 | 72 | 29 | 8,862 | 4,396 | 3,022 | 1,178 | 0.27 |
| 12 | alpine:3 | base: Alpine | 87 | 8 | 1 (0) | 8 | 8 | 4 | 8,871 | 4,404 | 3,030 | 1,182 | 0.27 |
| 13 | alpine:3.20 | older Alpine | 90 | 7 | 1 (0) | 8 | 7 | 3 | 8,880 | 4,412 | 3,037 | 1,185 | 0.27 |
| 14 | alpine:latest | Alpine, other tag | 87 | 8 | 1 (0) | 8 | 8 | 3 | 8,890 | 4,420 | 3,045 | 1,189 | 0.27 |
| 15 | curlimages/curl:8.11.1 | Alpine + curl | 179 | 21 | 3 (1) | 21 | 21 | 9 | 8,912 | 4,441 | 3,065 | 1,197 | 0.27 |
| 16 | amazon/aws-cli:latest | Amazon Linux + AWS CLI | 14,796 | 450 | 5 (0) | 467 | 431 | 146 | 9,403 | 4,908 | 3,496 | 1,343 | 0.27 |
| 17 | rustfs/rustfs:1.0.7 | an S3 server | 599 | 335 | 9 (0) | 343 | 332 | 147 | 9,742 | 5,251 | 3,828 | 1,490 | 0.28 |
| 18 | koalaman/shellcheck:stable | one static binary | 6 | 8 | 2 (0) | 8 | 8 | 2 | 9,750 | 5,259 | 3,836 | 1,493 | 0.28 |
| 19 | rhysd/actionlint:latest | Alpine + one binary | 1,525 | 69 | 4 (0) | 70 | 59 | 22 | 9,823 | 5,329 | 3,895 | 1,514 | 0.28 |
| 20 | hello-world:latest | one tiny binary | 6 | 0 | 1 (0) | 0 | 0 | 0 | 9,823 | 5,329 | 3,895 | 1,514 | 0.28 |
| 21 | slicefs-release-bench:latest | local SliceFS image | 6,289 | 159 | 2 (1) | 97 | 1 | 1 | 10,000 | 5,426 | 3,896 | 1,515 | 0.28 |
| 22 | slicefs-release-smoke-debian:latest | local SliceFS image on Debian | 4,977 | 118 | 2 (1) | 55 | 0 | 0 | 10,133 | 5,481 | 3,896 | 1,515 | 0.28 |
| 23 | slicefs-release-smoke-alpine:latest | local SliceFS image on Alpine | 1,918 | 56 | 2 (1) | 50 | 43 | 12 | 10,195 | 5,531 | 3,939 | 1,528 | 0.28 |
| 24 | slicefs-gcmem:latest | local test image | 22,947 | 2,251 | 11 (11) | 0 | 0 | 2 | 12,508 | 5,531 | 3,939 | 1,530 | 0.28 |
| 25 | slicefs-powerloss:latest | local test image | 26,520 | 1,608 | 10 (5) | 111 | 107 | 43 | 14,190 | 5,642 | 4,046 | 1,573 | 0.28 |

### 3.2 Dedup that the shared layers of Docker do not give

This table has only the images that bring new layers. When Docker adds a
layer, SliceFS can still find chunks of it in the store, for example the
same packages on another base, or version N and N+1 of an image. The last
column is the SliceFS growth divided by Docker's growth. The SliceFS growth
includes the zstd compression, so the column shows dedup and compression
together. The "Whole-file" column shows what a dedup of whole files gets
alone, with no compression.

| Image | Docker adds (new layers, unpacked), MiB | Whole-file dedup adds, MiB | SliceFS store grows, MiB | SliceFS growth / Docker growth |
|---|---|---|---|---|
| debian:bookworm | 116 | 109 | 51 | **0.44** |
| python:3.12-bookworm | 875 | 825 | 316 | **0.36** |
| python:3.13-bookworm | 87 | 65 | 29 | **0.33** |
| node:lts-bookworm | 222 | 164 | 62 | **0.28** |
| golang:bookworm | 495 | 234 | 85 | **0.17** |
| rust:1.100.0-bookworm | 1,190 | 647 | 253 | **0.21** |
| slicefs-fusetest:latest | 752 | 550 | 214 | **0.28** |
| debian:bookworm-slim | 74 | 0 | 0 | **0.00** |
| python:3.12-slim | 118 | 88 | 35 | **0.29** |
| postgres:17-bookworm | 389 | 267 | 104 | **0.27** |
| ubuntu:22.04 | 77 | 72 | 29 | **0.38** |
| alpine:3 | 8 | 8 | 4 | **0.46** |
| alpine:3.20 | 8 | 7 | 3 | **0.45** |
| alpine:latest | 8 | 8 | 3 | **0.41** |
| curlimages/curl:8.11.1 | 21 | 21 | 9 | **0.42** |
| amazon/aws-cli:latest | 467 | 431 | 146 | **0.31** |
| rustfs/rustfs:1.0.7 | 343 | 332 | 147 | **0.43** |
| koalaman/shellcheck:stable | 8 | 8 | 2 | **0.30** |
| rhysd/actionlint:latest | 70 | 59 | 22 | **0.31** |
| hello-world:latest | 0 | 0 | 0 | **4.17** |
| slicefs-release-bench:latest | 97 | 1 | 1 | **0.01** |
| slicefs-release-smoke-debian:latest | 55 | 0 | 0 | **0.01** |
| slicefs-release-smoke-alpine:latest | 50 | 43 | 12 | **0.25** |
| slicefs-powerloss:latest | 111 | 107 | 43 | **0.39** |
| **All images** | **5,642** | **4,046** | **1,573** | **0.28** |

### 3.3 The layer blobs as Docker stores them

`docker save` gives the stored blobs of each image: the compressed layers,
the image config and the manifests. Each blob (by digest) goes into a
second SliceFS store once. When one byte of the content of a compressed
layer changes, the compressed bytes after it change too, so chunk dedup can
find little in such blobs.

| Image | Layer blobs: kind | New blobs (all files of the saved image) | New bytes, MiB | Cumulative blob bytes, MiB | SliceFS blob store, MiB | Store / blob bytes |
|---|---|---|---|---|---|---|
| debian:bookworm | gzip | 6 | 50 | 50 | 47 | 0.95 |
| python:3.12-bookworm | gzip | 12 | 333 | 383 | 367 | 0.96 |
| python:3.13-bookworm | gzip | 9 | 48 | 431 | 402 | 0.93 |
| node:lts-bookworm | gzip | 9 | 79 | 509 | 468 | 0.92 |
| golang:bookworm | gzip | 10 | 167 | 676 | 626 | 0.93 |
| rust:1.100.0-bookworm | gzip | 8 | 431 | 1,107 | 1,043 | 0.94 |
| slicefs-fusetest:latest | gzip | 8 | 263 | 1,370 | 1,307 | 0.95 |
| debian:bookworm-slim | gzip | 6 | 29 | 1,399 | 1,335 | 0.95 |
| python:3.12-slim | gzip | 10 | 43 | 1,442 | 1,377 | 0.95 |
| postgres:17-bookworm | gzip | 18 | 143 | 1,585 | 1,514 | 0.96 |
| ubuntu:22.04 | gzip | 6 | 30 | 1,615 | 1,543 | 0.96 |
| alpine:3 | gzip | 7 | 4 | 1,619 | 1,547 | 0.96 |
| alpine:3.20 | gzip | 7 | 4 | 1,622 | 1,550 | 0.96 |
| alpine:latest | gzip | 7 | 4 | 1,626 | 1,554 | 0.96 |
| curlimages/curl:8.11.1 | gzip | 5 | 9 | 1,635 | 1,563 | 0.96 |
| amazon/aws-cli:latest | gzip | 7 | 140 | 1,775 | 1,703 | 0.96 |
| rustfs/rustfs:1.0.7 | gzip | 15 | 134 | 1,909 | 1,837 | 0.96 |
| koalaman/shellcheck:stable | gzip | 6 | 2 | 1,911 | 1,839 | 0.96 |
| rhysd/actionlint:latest | gzip | 9 | 24 | 1,935 | 1,863 | 0.96 |
| hello-world:latest | gzip | 6 | 0 | 1,935 | 1,863 | 0.96 |
| slicefs-release-bench:latest | gzip | 3 | 29 | 1,963 | 1,892 | 0.96 |
| slicefs-release-smoke-debian:latest | gzip | 3 | 14 | 1,978 | 1,906 | 0.96 |
| slicefs-release-smoke-alpine:latest | gzip | 3 | 13 | 1,991 | 1,919 | 0.96 |
| slicefs-gcmem:latest | gzip | 0 | 0 | 1,991 | 1,919 | 0.96 |
| slicefs-powerloss:latest | gzip | 7 | 36 | 2,027 | 1,956 | 0.96 |

### 3.4 Time to add each image to the shared store (one pass)

This is one pass, not interleaved rounds: for each image, the plain dir
first, then the SliceFS store. The page cache was dropped before each step,
and the source tar was read once before the timer started. Section 4 has
the timed rounds.

| Image | Files | MiB | Plain: s | SliceFS: s | SliceFS / plain | SliceFS: unmount, s | SliceFS daemon CPU, s | Client CPU plain / SliceFS, s | Daemon peak RSS, MiB |
|---|---|---|---|---|---|---|---|---|---|
| debian:bookworm | 5,244 | 111 | 1.453 | 8.385 | 5.77 | 0.045 | 6.160 | 0.680 / 1.110 | 68 |
| python:3.12-bookworm | 24,503 | 964 | 9.133 | 54.925 | 6.01 | 0.195 | 43.440 | 3.647 / 7.277 | 111 |
| python:3.13-bookworm | 24,535 | 966 | 9.247 | 43.689 | 4.72 | 0.080 | 33.070 | 3.925 / 6.951 | 65 |
| node:lts-bookworm | 27,168 | 1,100 | 11.084 | 53.400 | 4.82 | 0.232 | 40.680 | 5.557 / 10.159 | 91 |
| golang:bookworm | 30,558 | 803 | 7.270 | 41.402 | 5.69 | 0.056 | 30.930 | 3.478 / 6.388 | 93 |
| rust:1.100.0-bookworm | 22,575 | 1,501 | 13.168 | 72.573 | 5.51 | 0.056 | 54.030 | 6.631 / 12.006 | 108 |
| slicefs-fusetest:latest | 22,953 | 2,251 | 16.023 | 104.546 | 6.52 | 0.069 | 78.810 | 9.278 / 17.121 | 102 |
| debian:bookworm-slim | 3,268 | 71 | 1.704 | 5.067 | 2.97 | 0.030 | 3.550 | 0.502 / 0.795 | 17 |
| python:3.12-slim | 4,416 | 111 | 1.237 | 8.227 | 6.65 | 0.035 | 6.090 | 0.565 / 1.063 | 54 |
| postgres:17-bookworm | 8,571 | 429 | 4.407 | 24.834 | 5.64 | 0.041 | 18.280 | 2.185 / 3.029 | 90 |
| ubuntu:22.04 | 2,631 | 75 | 0.630 | 6.268 | 9.95 | 0.043 | 4.560 | 0.257 / 0.794 | 48 |
| alpine:3 | 87 | 8 | 0.566 | 1.162 | 2.05 | 0.025 | 0.660 | 0.055 / 0.143 | 19 |
| alpine:3.20 | 90 | 7 | 0.118 | 0.881 | 7.47 | 0.017 | 0.580 | 0.062 / 0.129 | 18 |
| alpine:latest | 87 | 8 | 0.105 | 0.923 | 8.79 | 0.017 | 0.620 | 0.053 / 0.132 | 18 |
| curlimages/curl:8.11.1 | 179 | 21 | 0.161 | 2.126 | 13.20 | 0.017 | 1.370 | 0.077 / 0.257 | 24 |
| amazon/aws-cli:latest | 16,097 | 450 | 5.622 | 32.861 | 5.85 | 0.047 | 25.010 | 3.399 / 4.375 | 107 |
| rustfs/rustfs:1.0.7 | 853 | 335 | 1.647 | 23.137 | 14.05 | 0.028 | 16.600 | 0.547 / 2.210 | 83 |
| koalaman/shellcheck:stable | 6 | 8 | 0.068 | 0.381 | 5.60 | 0.020 | 0.280 | 0.038 / 0.051 | 17 |
| rhysd/actionlint:latest | 1,525 | 69 | 0.514 | 5.081 | 9.89 | 0.027 | 3.730 | 0.203 / 0.744 | 38 |
| hello-world:latest | 6 | 0 | 0.034 | 0.040 | 1.18 | 0.017 | 0.010 | 0.020 / 0.019 | 14 |
| slicefs-release-bench:latest | 6,292 | 159 | 1.400 | 10.946 | 7.82 | 0.039 | 7.390 | 0.658 / 1.629 | 20 |
| slicefs-release-smoke-debian:latest | 4,980 | 118 | 1.196 | 7.518 | 6.29 | 0.026 | 5.180 | 0.514 / 1.111 | 19 |
| slicefs-release-smoke-alpine:latest | 1,919 | 56 | 0.862 | 4.893 | 5.68 | 0.028 | 3.390 | 0.221 / 0.630 | 30 |
| slicefs-gcmem:latest | 22,953 | 2,251 | 37.495 | 85.327 | 2.28 | 0.067 | 65.610 | 14.222 / 15.372 | 34 |
| slicefs-powerloss:latest | 26,526 | 1,608 | 10.601 | 66.163 | 6.24 | 0.062 | 50.900 | 6.262 / 12.245 | 70 |

## 4. Import time in detail

Each round uses a new plain dir, or a new store and a new daemon. The page
cache of the VM is dropped, then the source tar is read once, so the source
comes from the page cache. The timer covers `tar -x` and `sync`. The order
of the two sides alternates in each round. CPU is the user and kernel time
of `tar` and `sync`, plus the CPU of the SliceFS daemon. Peak RSS is the
peak resident set size of the daemon in the step.

| Operation | Image | Files | MiB | Side | Wall, s | files/s | MiB/s | CPU ms/file (client + daemon) | Daemon CPU ms/file | Daemon peak RSS, MiB | Time ratio |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Import: tar -x of the rootfs, then sync | debian:bookworm | 5,244 | 111.2 | plain | 1.07 [0.98-1.21] | 4,891 | 103.7 | 0.097 | - | - |  |
| Import: tar -x of the rootfs, then sync | debian:bookworm | 5,244 | 111.2 | SliceFS | 9.26 [8.49-9.44] | 566 | 12.0 | 1.544 | 1.306 | 68 [67-68] | **8.36 [7.71-9.36]** |
| Import: tar -x of the rootfs, then sync | python:3.12-bookworm | 24,503 | 963.5 | plain | 8.05 [7.93-8.67] | 3,045 | 119.7 | 0.190 | - | - |  |
| Import: tar -x of the rootfs, then sync | python:3.12-bookworm | 24,503 | 963.5 | SliceFS | 67.16 [63.12-73.89] | 365 | 14.4 | 2.464 | 2.068 | 130 [126-132] | **8.26 [7.91-8.76]** |

| Image | Plain dir, MiB (`du`) | SliceFS store right after the sync, MiB | SliceFS store after the unmount, MiB | Unmount, s |
|---|---|---|---|---|
| debian:bookworm | 126 [126-126] | 146 [146-146] | 51 [51-51] | 0.04 [0.03-0.04] |
| python:3.12-bookworm | 1,030 [1,030-1,030] | 428 [386-475] | 367 [366-367] | 0.07 [0.06-0.07] |

## 5. Read path in detail

Cold: the page cache of the VM is dropped. For SliceFS, the daemon is also
new (a new mount of the tag). Warm: the same step again at once. Each cold
step uses a new overlay mount with an empty upper dir. The rows "in the
lower dir itself" use no overlay mount. Compare them with the overlay rows
to see the part of the time that the overlay adds.

| Operation | Image | Files | MiB | Side | Wall, s | files/s | MiB/s | CPU ms/file (client + daemon) | Daemon CPU ms/file | Daemon peak RSS, MiB | Time ratio |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Read every file through the overlay, cold | python:3.12-bookworm | 24,503 | 964.3 | plain | 2.37 [1.73-3.40] | 10,459 | 411.6 | 0.101 | - | - |  |
| Read every file through the overlay, cold | python:3.12-bookworm | 24,503 | 964.3 | SliceFS | 77.80 [71.77-81.34] | 315 | 12.4 | 3.577 | 3.341 | 89 [88-91] | **33.95 [21.09-44.89]** |
| Read every file through the overlay, cold | node:lts-bookworm | 27,168 | 1,100.3 | plain | 3.60 [3.08-3.87] | 7,540 | 305.4 | 0.138 | - | - |  |
| Read every file through the overlay, cold | node:lts-bookworm | 27,168 | 1,100.3 | SliceFS | 82.57 [76.08-84.25] | 329 | 13.3 | 3.445 | 3.205 | 91 [88-93] | **22.06 [21.58-26.83]** |
| Read every file through the overlay, warm | python:3.12-bookworm | 24,503 | 964.3 | plain | 0.75 [0.73-0.77] | 32,781 | 1,290.1 | 0.033 | - | - |  |
| Read every file through the overlay, warm | python:3.12-bookworm | 24,503 | 964.3 | SliceFS | 71.12 [67.32-73.91] | 345 | 13.6 | 3.360 | 3.167 | 90 [89-91] | **96.50 [87.43-98.41]** |
| Read every file through the overlay, warm | node:lts-bookworm | 27,168 | 1,100.3 | plain | 0.85 [0.79-0.90] | 32,041 | 1,297.7 | 0.034 | - | - |  |
| Read every file through the overlay, warm | node:lts-bookworm | 27,168 | 1,100.3 | SliceFS | 76.26 [74.53-79.60] | 356 | 14.4 | 3.280 | 3.085 | 91 [91-92] | **89.71 [83.06-100.38]** |
| Start-like commands in a chroot, cold | python:3.12-bookworm | - | - | plain | 0.07 [0.07-0.08] | - | - | - | - | - |  |
| Start-like commands in a chroot, cold | python:3.12-bookworm | - | - | SliceFS | 1.40 [1.33-1.41] | - | - | - | - | 79 [78-80] | **19.55 [18.51-20.66]** |
| Start-like commands in a chroot, cold | node:lts-bookworm | - | - | plain | 0.16 [0.12-0.20] | - | - | - | - | - |  |
| Start-like commands in a chroot, cold | node:lts-bookworm | - | - | SliceFS | 3.28 [3.00-3.67] | - | - | - | - | 81 [80-81] | **19.47 [17.28-31.61]** |
| Start-like commands in a chroot, warm | python:3.12-bookworm | - | - | plain | 0.04 [0.04-0.05] | - | - | - | - | - |  |
| Start-like commands in a chroot, warm | python:3.12-bookworm | - | - | SliceFS | 0.61 [0.60-0.67] | - | - | - | - | 80 [79-81] | **17.13 [11.44-18.00]** |
| Start-like commands in a chroot, warm | node:lts-bookworm | - | - | plain | 0.07 [0.06-0.07] | - | - | - | - | - |  |
| Start-like commands in a chroot, warm | node:lts-bookworm | - | - | SliceFS | 0.66 [0.58-0.77] | - | - | - | - | 80 [78-80] | **9.78 [9.29-11.12]** |
| Read every file in the lower dir itself (no overlay), cold | python:3.12-bookworm | 24,503 | 964.3 | plain | 2.37 [1.38-3.64] | 10,478 | 412.4 | 0.101 | - | - |  |
| Read every file in the lower dir itself (no overlay), cold | python:3.12-bookworm | 24,503 | 964.3 | SliceFS | 76.12 [66.69-80.91] | 323 | 12.7 | 3.487 | 3.281 | 90 [87-91] | **34.44 [19.76-48.19]** |
| Read every file in the lower dir itself (no overlay), cold | node:lts-bookworm | 27,168 | 1,100.3 | plain | 3.60 [3.27-3.95] | 7,573 | 306.7 | 0.138 | - | - |  |
| Read every file in the lower dir itself (no overlay), cold | node:lts-bookworm | 27,168 | 1,100.3 | SliceFS | 74.30 [66.65-86.20] | 366 | 14.8 | 3.242 | 3.047 | 92 [91-92] | **20.92 [19.93-21.81]** |
| Read every file in the lower dir itself (no overlay), warm | python:3.12-bookworm | 24,503 | 964.3 | plain | 0.67 [0.60-0.78] | 36,355 | 1,430.7 | 0.030 | - | - |  |
| Read every file in the lower dir itself (no overlay), warm | python:3.12-bookworm | 24,503 | 964.3 | SliceFS | 66.99 [62.70-77.12] | 366 | 14.4 | 3.181 | 3.014 | 90 [89-91] | **100.28 [97.21-103.81]** |
| Read every file in the lower dir itself (no overlay), warm | node:lts-bookworm | 27,168 | 1,100.3 | plain | 0.76 [0.71-2.30] | 35,568 | 1,440.5 | 0.030 | - | - |  |
| Read every file in the lower dir itself (no overlay), warm | node:lts-bookworm | 27,168 | 1,100.3 | SliceFS | 69.24 [67.61-83.31] | 393 | 15.9 | 3.055 | 2.892 | 91 [91-93] | **90.61 [36.27-95.77]** |

### 5.1 Where the read time of a tag mount goes

One image, three lower dirs: the plain dir, a tag mount of a store that
holds only this image, and the tag mount of the store of all images. Three
steps on every file of the image: `stat`, open and close, and a full read.
Each step is cold first (a new mount, the page cache dropped), then warm
(again at once). The order of the three lower dirs alternates in each
round. The last column divides the time of the store of all images by the
time of the store of one image, in the same round.

Image: python:3.12-bookworm. Seconds, median [range] over the rounds; daemon CPU in seconds.

| Step | Plain dir | SliceFS, store of this image only | SliceFS, store of all images | Daemon CPU, one image / all images | All images / one image (time, paired) |
|---|---|---|---|---|---|
| stat of every file, cold | 0.72 [0.69-0.73] | 3.63 [3.33-3.80] | 3.80 [3.74-3.87] | 1.8 / 2.0 | 1.07 [0.98-1.14] |
| stat of every file, warm | 0.57 [0.47-0.59] | 0.62 [0.58-1.00] | 0.57 [0.51-1.13] | 0.2 / 0.2 | 0.93 [0.51-1.96] |
| open and close of every file, cold | 0.31 [0.30-0.40] | 3.43 [3.28-4.12] | 4.17 [3.55-4.28] | 2.2 / 2.7 | 1.08 [1.04-1.21] |
| open and close of every file, warm | 0.12 [0.12-0.15] | 1.93 [1.92-2.00] | 2.09 [1.96-2.21] | 1.2 / 1.3 | 1.09 [0.98-1.15] |
| read of every file, cold | 2.26 [1.41-2.30] | 26.12 [24.38-26.30] | 80.17 [76.96-80.29] | 23.1 / 83.6 | 3.07 [3.05-3.16] |
| read of every file, warm | 0.78 [0.63-0.81] | 6.73 [6.26-11.06] | 75.95 [71.27-76.03] | 3.7 / 80.5 | 10.58 [6.87-12.14] |

The store with only this image uses 380 MiB.

## 6. Where the SliceFS time goes

These are `perf` samples of the SliceFS daemon (on CPU only), from a
separate pass after the timed rounds. The steps come from the fixed map
`scripts/bench/vs-direct/steps.tsv` (the same map as the report on direct
disk access). "Memory" is the part of the step that is allocation, free,
page faults or buffer pools.

| Step | Import (tar -x into a new store) | Read every file, cold (overlay on a tag mount) | Start-like commands, cold |
|---|---|---|---|
| Compression or decompression (zstd) | 19.8% (memory 0.8%) | 49.9% (memory 9.6%) | 48.3% (memory 9.4%) |
| Pack I/O, copies and metadata | 14.9% (memory 4.2%) | 28.9% (memory 11.4%) | 34.6% (memory 10.8%) |
| FUSE round trip and kernel (request receive, dispatch) | 26.2% (memory 0.7%) | 10.1% (memory 0.5%) | 9.0% (memory 0.5%) |
| Write log (WAL) and fsync | 19.8% (memory 4.9%) | 0.0% (memory 0.0%) | 0.0% (memory 0.0%) |
| Other (no step matched) | 8.5% (memory 1.2%) | 2.8% (memory 0.3%) | 2.0% (memory 0.0%) |
| Hashing (BLAKE3) | 1.9% (memory 0.0%) | 6.6% (memory 0.0%) | 4.9% (memory 0.0%) |
| Thread hand-off (futex, scheduler) | 5.9% (memory 0.0%) | 1.5% (memory 0.0%) | 0.8% (memory 0.0%) |
| Chunking (FastCDC) | 1.5% (memory 0.2%) | 0.0% (memory 0.0%) | 0.0% (memory 0.0%) |
| Index lookup | 1.3% (memory 0.0%) | 0.0% (memory 0.0%) | 0.0% (memory 0.0%) |
| Reply to the kernel | 0.3% (memory 0.0%) | 0.1% (memory 0.0%) | 0.5% (memory 0.0%) |
| Profile samples (on CPU) | 29893 | 44454 | 636 |

Import (tar -x into a new store): memory work happens under `<storage::journal::FileJournal as storage::Journal>::append` 25%, `<slicefs::filesystem::SliceFsFilesystem>::stream_step_in` 12%, `<slicefs::oplog::Record>::encode` 9%, `<zstd::bulk::compressor::Compressor>::compress` 7%.

Read every file, cold (overlay on a tag mount): memory work happens under `<zstd::bulk::decompressor::Decompressor>::decompress` 42%, `<storage_engine::snapshot::SnapshotReader<alloc::boxed::Box<dyn for<'a> core::ops::functio` 18%, `<storage_engine::snap_file::PageCache>::put` 16%, `<storage::scratch::TempScratch as storage::Scratch>::read` 13%.

Start-like commands, cold: memory work happens under `<zstd::bulk::decompressor::Decompressor>::decompress` 44%, `<storage::scratch::TempScratch as storage::Scratch>::read` 17%, `<storage_engine::snap_file::PageCache>::put` 15%, `<storage_engine::snapshot::SnapshotReader<alloc::boxed::Box<dyn for<'a> core::ops::functio` 15%.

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

- Read every file through the overlay, cold, python:3.12-bookworm, plain: the slowest round took 1.97x the time of the fastest round.
- Start-like commands in a chroot, cold, node:lts-bookworm, plain: the slowest round took 1.72x the time of the fastest round.
- Start-like commands in a chroot, warm, python:3.12-bookworm, plain: the slowest round took 1.54x the time of the fastest round.
- Read every file in the lower dir itself (no overlay), cold, python:3.12-bookworm, plain: the slowest round took 2.63x the time of the fastest round.
- Read every file in the lower dir itself (no overlay), warm, node:lts-bookworm, plain: the slowest round took 3.25x the time of the fastest round.

### 7.2 Not measured, or failed

Each `FAIL` line of the raw output:

- `FAIL dedup key=alpine-3 on the live mount, content differs in 24 files: Files /vol/plain/alpine-3/usr/lib/libssl.so.3 and /mnt/s/alpine-3/usr/lib/libssl.so.3 differ Files /vol/plain/alpine-3/usr/lib/libz.so.1.4 and /mnt/s/alpine-3/usr/lib/libz.so.1.4 differ Files /vol/plain/alpine-3/usr/lib/os-relea` Issue #706: the same files have the correct content after a new mount (see the CHECK lines in section 8.2).
- `FAIL blobs key=slicefs-gcmem cp: cp: missing file operand` This image brings no new blob, so `cp` got no file name. This is a fault of the script (fixed after this run), not of SliceFS; the row of this image in section 3.3 is correct.

## 8. Run records

### 8.1 The images

| Image | Architecture | Image id (12) | Pulled by this run | `docker system df -v`: size / shared / unique |
|---|---|---|---|---|
| debian:bookworm | amd64 | 1d04200c2ece | no | 391MB / 180.8MB / 210.6MB |
| python:3.12-bookworm | amd64 | d1f53c761efb | yes | 1.48GB / 1.344GB / 140.4MB |
| python:3.13-bookworm | amd64 | 24350ce1cdf7 | yes | 1.49GB / 1.344GB / 145.7MB |
| node:lts-bookworm | amd64 | 004bcd5f996f | yes | 1.67GB / 1.344GB / 322MB |
| golang:bookworm | amd64 | d4287285014a | yes | 1.24GB / 512.4MB / 730.7MB |
| rust:1.100.0-bookworm | amd64 | 75d26c23c24c | no | 2.23GB / 2.217GB / 15.89MB |
| slicefs-fusetest:latest | amd64 | 4af198b87f64 | no | 3.28GB / 3.282GB / 2.462kB |
| debian:bookworm-slim | amd64 | e67eeead736f | no | 116MB / 113.7MB / 2.362MB |
| python:3.12-slim | amd64 | aa943ce41142 | no | 178MB / 176MB / 2.184MB |
| postgres:17-bookworm | amd64 | d37cf83f4258 | yes | 683MB / 113.7MB / 568.9MB |
| ubuntu:22.04 | amd64 | f8094bc50f64 | no | 118MB / 0B / 117.8MB |
| alpine:3 | amd64 | 694479177966 | no | 14.1MB / 13.98MB / 88.03kB |
| alpine:3.20 | amd64 | d9e853e87e55 | no | 13.2MB / 0B / 13.15MB |
| alpine:latest | amd64 | f59abe656b69 | no | 14MB / 13.92MB / 88.02kB |
| curlimages/curl:8.11.1 | amd64 | c1fe1679c34d | no | 33.3MB / 0B / 33.31MB |
| amazon/aws-cli:latest | amd64 | a78e90514d53 | no | 664MB / 0B / 664.2MB |
| rustfs/rustfs:1.0.7 | amd64 | 69bd3c4d8d79 | no | 503MB / 2B / 503.3MB |
| koalaman/shellcheck:stable | amd64 | c9a9cafadb13 | no | 10.4MB / 2B / 10.39MB |
| rhysd/actionlint:latest | amd64 | b1934ee5f1c5 | no | 103MB / 0B / 102.6MB |
| hello-world:latest | amd64 | 11a3eb1597e8 | no | 21.8kB / 0B / 21.78kB |
| slicefs-release-bench:latest | amd64 | d55d2fc72aa1 | no | 251MB / 113.7MB / 136.9MB |
| slicefs-release-smoke-debian:latest | amd64 | bff03f556a25 | no | 189MB / 113.7MB / 75.76MB |
| slicefs-release-smoke-alpine:latest | amd64 | 31aa083d76c9 | no | 83.4MB / 13.98MB / 69.44MB |
| slicefs-gcmem:latest | amd64 | ba1299f55a98 | no | 3.28GB / 3.282GB / 2.459kB |
| slicefs-powerloss:latest | amd64 | 383056505849 | no | 2.38GB / 2.217GB / 163.7MB |
| debian:bookworm | amd64 | 1d04200c2ece | no | 391MB / 180.8MB / 210.6MB |
| python:3.12-bookworm | amd64 | d1f53c761efb | yes | 1.48GB / 1.344GB / 140.4MB |
| python:3.13-bookworm | amd64 | 24350ce1cdf7 | yes | 1.49GB / 1.344GB / 145.7MB |
| node:lts-bookworm | amd64 | 004bcd5f996f | yes | 1.67GB / 1.344GB / 322MB |
| golang:bookworm | amd64 | d4287285014a | yes | 1.24GB / 512.4MB / 730.7MB |
| rust:1.100.0-bookworm | amd64 | 75d26c23c24c | no | 2.23GB / 2.217GB / 15.89MB |
| slicefs-fusetest:latest | amd64 | 3e0ce7941603 | no | 3.28GB / 3.282GB / 2.462kB |
| debian:bookworm-slim | amd64 | e67eeead736f | no | 116MB / 113.7MB / 2.362MB |
| python:3.12-slim | amd64 | aa943ce41142 | no | 178MB / 176MB / 2.184MB |
| postgres:17-bookworm | amd64 | d37cf83f4258 | yes | 683MB / 113.7MB / 568.9MB |
| ubuntu:22.04 | amd64 | f8094bc50f64 | no | 118MB / 0B / 117.8MB |
| alpine:3 | amd64 | 694479177966 | no | 14.1MB / 13.98MB / 88.03kB |
| alpine:3.20 | amd64 | d9e853e87e55 | no | 13.2MB / 0B / 13.15MB |
| alpine:latest | amd64 | f59abe656b69 | no | 14MB / 13.92MB / 88.02kB |
| curlimages/curl:8.11.1 | amd64 | c1fe1679c34d | no | 33.3MB / 0B / 33.31MB |
| amazon/aws-cli:latest | amd64 | a78e90514d53 | no | 664MB / 0B / 664.2MB |
| rustfs/rustfs:1.0.7 | amd64 | 69bd3c4d8d79 | no | 503MB / 2B / 503.3MB |
| koalaman/shellcheck:stable | amd64 | c9a9cafadb13 | no | 10.4MB / 2B / 10.39MB |
| rhysd/actionlint:latest | amd64 | b1934ee5f1c5 | no | 103MB / 0B / 102.6MB |
| hello-world:latest | amd64 | 11a3eb1597e8 | no | 21.8kB / 0B / 21.78kB |
| slicefs-release-bench:latest | amd64 | d55d2fc72aa1 | no | 251MB / 113.7MB / 136.9MB |
| slicefs-release-smoke-debian:latest | amd64 | bff03f556a25 | no | 189MB / 113.7MB / 75.76MB |
| slicefs-release-smoke-alpine:latest | amd64 | 31aa083d76c9 | no | 83.4MB / 13.98MB / 69.44MB |
| slicefs-gcmem:latest | amd64 | ba1299f55a98 | no | 3.28GB / 3.282GB / 2.459kB |
| slicefs-powerloss:latest | amd64 | 383056505849 | no | 2.38GB / 2.217GB / 163.7MB |
| debian:bookworm | amd64 | 1d04200c2ece | no | 391MB / 180.8MB / 210.6MB |
| python:3.12-bookworm | amd64 | d1f53c761efb | yes | 1.48GB / 1.344GB / 140.4MB |
| python:3.13-bookworm | amd64 | 24350ce1cdf7 | yes | 1.49GB / 1.344GB / 145.7MB |
| node:lts-bookworm | amd64 | 004bcd5f996f | yes | 1.67GB / 1.344GB / 322MB |
| golang:bookworm | amd64 | d4287285014a | yes | 1.24GB / 512.4MB / 730.7MB |
| rust:1.100.0-bookworm | amd64 | 75d26c23c24c | no | 2.23GB / 2.217GB / 15.89MB |
| slicefs-fusetest:latest | amd64 | a050a13c619d | no | 3.28GB / 3.282GB / 2.462kB |
| debian:bookworm-slim | amd64 | e67eeead736f | no | 116MB / 113.7MB / 2.362MB |
| python:3.12-slim | amd64 | aa943ce41142 | no | 178MB / 176MB / 2.184MB |
| postgres:17-bookworm | amd64 | d37cf83f4258 | yes | 683MB / 113.7MB / 568.9MB |
| ubuntu:22.04 | amd64 | f8094bc50f64 | no | 118MB / 0B / 117.8MB |
| alpine:3 | amd64 | 694479177966 | no | 14.1MB / 13.98MB / 88.03kB |
| alpine:3.20 | amd64 | d9e853e87e55 | no | 13.2MB / 0B / 13.15MB |
| alpine:latest | amd64 | f59abe656b69 | no | 14MB / 13.92MB / 88.02kB |
| curlimages/curl:8.11.1 | amd64 | c1fe1679c34d | no | 33.3MB / 0B / 33.31MB |
| amazon/aws-cli:latest | amd64 | a78e90514d53 | no | 664MB / 0B / 664.2MB |
| rustfs/rustfs:1.0.7 | amd64 | 69bd3c4d8d79 | no | 503MB / 2B / 503.3MB |
| koalaman/shellcheck:stable | amd64 | c9a9cafadb13 | no | 10.4MB / 2B / 10.39MB |
| rhysd/actionlint:latest | amd64 | b1934ee5f1c5 | no | 103MB / 0B / 102.6MB |
| hello-world:latest | amd64 | 11a3eb1597e8 | no | 21.8kB / 0B / 21.78kB |
| slicefs-release-bench:latest | amd64 | d55d2fc72aa1 | no | 251MB / 113.7MB / 136.9MB |
| slicefs-release-smoke-debian:latest | amd64 | bff03f556a25 | no | 189MB / 113.7MB / 75.76MB |
| slicefs-release-smoke-alpine:latest | amd64 | 31aa083d76c9 | no | 83.4MB / 13.98MB / 69.44MB |
| slicefs-gcmem:latest | amd64 | ba1299f55a98 | no | 3.28GB / 3.282GB / 2.459kB |
| slicefs-powerloss:latest | amd64 | 383056505849 | no | 2.38GB / 2.217GB / 163.7MB |
| debian:bookworm | amd64 | 1d04200c2ece | no | 391MB / 180.8MB / 210.6MB |
| python:3.12-bookworm | amd64 | d1f53c761efb | yes | 1.48GB / 1.344GB / 140.4MB |
| python:3.13-bookworm | amd64 | 24350ce1cdf7 | yes | 1.49GB / 1.344GB / 145.7MB |
| node:lts-bookworm | amd64 | 004bcd5f996f | yes | 1.67GB / 1.344GB / 322MB |
| golang:bookworm | amd64 | d4287285014a | yes | 1.24GB / 512.4MB / 730.7MB |
| rust:1.100.0-bookworm | amd64 | 75d26c23c24c | no | 2.23GB / 2.217GB / 15.89MB |
| slicefs-fusetest:latest | amd64 | 52bd4d7102c4 | no | 3.28GB / 3.282GB / 2.462kB |
| debian:bookworm-slim | amd64 | e67eeead736f | no | 116MB / 113.7MB / 2.362MB |
| python:3.12-slim | amd64 | aa943ce41142 | no | 178MB / 176MB / 2.184MB |
| postgres:17-bookworm | amd64 | d37cf83f4258 | yes | 683MB / 113.7MB / 568.9MB |
| ubuntu:22.04 | amd64 | f8094bc50f64 | no | 118MB / 0B / 117.8MB |
| alpine:3 | amd64 | 694479177966 | no | 14.1MB / 13.98MB / 88.03kB |
| alpine:3.20 | amd64 | d9e853e87e55 | no | 13.2MB / 0B / 13.15MB |
| alpine:latest | amd64 | f59abe656b69 | no | 14MB / 13.92MB / 88.02kB |
| curlimages/curl:8.11.1 | amd64 | c1fe1679c34d | no | 33.3MB / 0B / 33.31MB |
| amazon/aws-cli:latest | amd64 | a78e90514d53 | no | 664MB / 0B / 664.2MB |
| rustfs/rustfs:1.0.7 | amd64 | 69bd3c4d8d79 | no | 503MB / 2B / 503.3MB |
| koalaman/shellcheck:stable | amd64 | c9a9cafadb13 | no | 10.4MB / 2B / 10.39MB |
| rhysd/actionlint:latest | amd64 | b1934ee5f1c5 | no | 103MB / 0B / 102.6MB |
| hello-world:latest | amd64 | 11a3eb1597e8 | no | 21.8kB / 0B / 21.78kB |
| slicefs-release-bench:latest | amd64 | d55d2fc72aa1 | no | 251MB / 113.7MB / 136.9MB |
| slicefs-release-smoke-debian:latest | amd64 | bff03f556a25 | no | 189MB / 113.7MB / 75.76MB |
| slicefs-release-smoke-alpine:latest | amd64 | 31aa083d76c9 | no | 83.4MB / 13.98MB / 69.44MB |
| slicefs-gcmem:latest | amd64 | ba1299f55a98 | no | 3.28GB / 3.282GB / 2.459kB |
| slicefs-powerloss:latest | amd64 | 383056505849 | no | 2.38GB / 2.217GB / 163.7MB |

### 8.2 Host, VM, file systems and tools

```text
== run-all.sh date=2026-12-18T00:14:35Z
COMMIT e30d7347 (code: 616afe3b)
CMD scripts/bench/orbstack-images/run-all.sh --part lowerread --keep-volume
HOSTOS Darwin 25.2.0 26.2 arch=x86_64 cpus=32
DOCKER server=29.8.2 os=OrbStack kernel=7.2.12-orbstack-00394-gbecdd6130068 ncpu=32 mem=16837259264 driver=overlayfs arch=x86_64
DOCKER storage:  Storage Driver: overlayfs driver-type: io.containerd.snapshotter.v1 
CMD inner: scripts/docker-linux-test/run.sh cold-read scripts/bench/orbstack-images/images-in.sh /out --rounds 4 --part lowerread
EXIT run.sh rc=0 date=2026-12-18T00:37:29Z
== run-all.sh date=2026-12-18T00:38:09Z
COMMIT e30d7347 (code: 616afe3b)
CMD scripts/bench/orbstack-images/run-all.sh --part profile --keep-volume
HOSTOS Darwin 25.2.0 26.2 arch=x86_64 cpus=32
DOCKER server=29.8.2 os=OrbStack kernel=7.2.12-orbstack-00394-gbecdd6130068 ncpu=32 mem=16837259264 driver=overlayfs arch=x86_64
DOCKER storage:  Storage Driver: overlayfs driver-type: io.containerd.snapshotter.v1 
CMD inner: scripts/docker-linux-test/run.sh cold-read scripts/bench/orbstack-images/images-in.sh /out --rounds 4 --part profile
EXIT run.sh rc=0 date=2026-12-18T00:44:37Z
== run-all.sh date=2026-12-18T00:49:25Z
COMMIT e7b40468 (code: 616afe3b)
CMD scripts/bench/orbstack-images/run-all.sh --part readdiag --rounds 3 --keep-volume
HOSTOS Darwin 25.2.0 26.2 arch=x86_64 cpus=32
DOCKER server=29.8.2 os=OrbStack kernel=7.2.12-orbstack-00394-gbecdd6130068 ncpu=32 mem=16837259264 driver=overlayfs arch=x86_64
DOCKER storage:  Storage Driver: overlayfs driver-type: io.containerd.snapshotter.v1 
CMD inner: scripts/docker-linux-test/run.sh cold-read scripts/bench/orbstack-images/images-in.sh /out --rounds 3 --part readdiag
EXIT run.sh rc=0 date=2026-12-18T01:04:06Z
== run-all.sh date=2026-12-17T23:08:03Z
COMMIT 5dde158a
CMD scripts/bench/orbstack-images/run-all.sh --keep-volume
HOSTOS Darwin 25.2.0 26.2 arch=x86_64 cpus=32
DOCKER server=29.8.2 os=OrbStack kernel=7.2.12-orbstack-00394-gbecdd6130068 ncpu=32 mem=16837259264 driver=overlayfs arch=x86_64
DOCKER storage:  Storage Driver: overlayfs driver-type: io.containerd.snapshotter.v1 
PULLED python:3.12-bookworm
PULLED python:3.13-bookworm
PULLED node:lts-bookworm
PULLED golang:bookworm
PULLED postgres:17-bookworm
CMD inner: scripts/docker-linux-test/run.sh cold-read scripts/bench/orbstack-images/images-in.sh /out --rounds 4 --part all
EXIT run.sh rc=0 date=2026-12-18T00:12:41Z
== images-in.sh commit=5dde158a part=all rounds=4 quick=0 date=2026-12-17T23:18:26Z
HOST nproc=32 kernel=7.2.12-orbstack-00394-gbecdd6130068 mem_kib=16442636 load=1.75 2.79 1.94 1/776 28
HOST slicefs=slicefs 2.7.0 store_profile=default(4/8/32) compression=default
FS dir=/work type=overlayfs mount=overlay,overlay,rw,relatime,lowerdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20707/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19298/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19297/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19116/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19115/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/12029/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/12028/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10759/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10758/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10757/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10756/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10755/fs,upperdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20708/fs,workdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20708/work size=661G
FS dir=/vol type=btrfs mount=/dev/vdb1[/docker/volumes/slicefs-orbimg-bench/_data],btrfs,,rw,noatime,nodatasum,nodatacow,ssd,discard,space_cache=v2,subvolid=256,subvol=/docker size=661G
TOOLS tar (GNU tar) 1.34; x86_64
== dedup date=2026-12-17T23:18:26Z load=1.75
CHECK key=debian-bookworm live_mount content=same
CHECK key=debian-bookworm after_new_mount content=same
CHECK key=python-3.12-bookworm live_mount content=same
CHECK key=python-3.12-bookworm after_new_mount content=same
CHECK key=node-lts-bookworm live_mount content=same
CHECK key=node-lts-bookworm after_new_mount content=same
CHECK key=ubuntu-22.04 live_mount content=same
CHECK key=ubuntu-22.04 after_new_mount content=same
CHECKDETAIL key=alpine-3 file=alpine-3/usr/lib/libssl.so.3 size_plain=851832 size_slicefs=0 cmp=cmp:_EOF_on_/mnt/s/alpine-3/usr/lib/libssl.so.3_which_is_empty
CHECK key=alpine-3 after_new_mount content=same
done dedup load=1.07
== import rounds=4 date=2026-12-17T23:40:54Z load=1.07
done import fails=0 load=2.09
== read rounds=4 date=2026-12-17T23:47:32Z load=2.09
done read fails=0 load=1.84
== images-in.sh commit=e30d7347 (code: 616afe3b) part=lowerread rounds=4 quick=0 date=2026-12-18T00:17:18Z
HOST nproc=32 kernel=7.2.12-orbstack-00394-gbecdd6130068 mem_kib=16442636 load=1.45 1.75 1.85 1/789 28
HOST slicefs=slicefs 2.7.0 store_profile=default(4/8/32) compression=default
FS dir=/work type=overlayfs mount=overlay,overlay,rw,relatime,lowerdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20767/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19298/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19297/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19116/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19115/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/12029/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/12028/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10759/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10758/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10757/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10756/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10755/fs,upperdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20768/fs,workdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20768/work size=654G
FS dir=/vol type=btrfs mount=/dev/vdb1[/docker/volumes/slicefs-orbimg-bench/_data],btrfs,,rw,noatime,nodatasum,nodatacow,ssd,discard,space_cache=v2,subvolid=256,subvol=/docker size=654G
TOOLS tar (GNU tar) 1.34; x86_64
== lowerread rounds=4 date=2026-12-18T00:17:18Z load=1.45
done lowerread fails=0 load=2.00
== images-in.sh commit=e30d7347 (code: 616afe3b) part=profile rounds=4 quick=0 date=2026-12-18T00:40:59Z
HOST nproc=32 kernel=7.2.12-orbstack-00394-gbecdd6130068 mem_kib=16442636 load=1.13 1.77 1.90 1/786 28
HOST slicefs=slicefs 2.7.0 store_profile=default(4/8/32) compression=default
FS dir=/work type=overlayfs mount=overlay,overlay,rw,relatime,lowerdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20827/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19298/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19297/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19116/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19115/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/12029/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/12028/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10759/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10758/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10757/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10756/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10755/fs,upperdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20828/fs,workdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20828/work size=651G
FS dir=/vol type=btrfs mount=/dev/vdb1[/docker/volumes/slicefs-orbimg-bench/_data],btrfs,,rw,noatime,nodatasum,nodatacow,ssd,discard,space_cache=v2,subvolid=256,subvol=/docker size=651G
TOOLS tar (GNU tar) 1.34; x86_64
== profile date=2026-12-18T00:41:00Z load=1.13
TOOLS perf version 6.1.195
done profile load=2.16
== images-in.sh commit=e7b40468 (code: 616afe3b) part=readdiag rounds=3 quick=0 date=2026-12-18T00:51:58Z
HOST nproc=32 kernel=7.2.12-orbstack-00394-gbecdd6130068 mem_kib=16442636 load=1.70 1.47 1.60 1/785 29
HOST slicefs=slicefs 2.7.0 store_profile=default(4/8/32) compression=default
FS dir=/work type=overlayfs mount=overlay,overlay,rw,relatime,lowerdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20887/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19298/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19297/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19116/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/19115/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/12029/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/12028/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10759/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10758/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10757/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10756/fs:/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/10755/fs,upperdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20888/fs,workdir=/var/lib/docker/containerd/daemon/io.containerd.snapshotter.v1.overlayfs/snapshots/20888/work size=650G
FS dir=/vol type=btrfs mount=/dev/vdb1[/docker/volumes/slicefs-orbimg-bench/_data],btrfs,,rw,noatime,nodatasum,nodatacow,ssd,discard,space_cache=v2,subvolid=256,subvol=/docker size=650G
TOOLS tar (GNU tar) 1.34; x86_64
== readdiag rounds=3 date=2026-12-18T00:51:58Z load=1.70
done readdiag load=1.90
LOAD host (1-minute load average every 60 s while the container ran): 55.8 [26.8-132.6] (median [range]), 95 samples
```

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
