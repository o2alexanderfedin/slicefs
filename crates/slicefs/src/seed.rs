//! `seed` subcommand — imports a directory tree into a SliceFS CAS store.
//!
//! Walks the source directory recursively, stores file content in the chunk
//! store (FastCDC + BLAKE3 in `pack/`),
//! builds inode and directory records in `DictMetadataStore`, then commits a
//! head record (`metadata::head`) to the engine branch of this host.
//!
//! Metadata nodes and file content go to `pack/`.

use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::content::{self, Content};
use chunk_store::ChunkProfile;
use metadata::names::RefId;
use metadata::store::{DictMetadataStore, RefsInit};
use crate::{Hashers, HostPlaces, OpenMode, StoreOpener};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, InodeId, MetadataStore};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// M20: `seed` into a store that exists (its tag `sys/format` is there and
/// its `segments/` already holds a segment).
pub fn msg_store_has_data(store: &Path) -> String {
    crate::header::msg_store_exists(store)
}

// POSIX type bits
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;

/// Import a directory tree rooted at `source_dir` into a CAS store at `store_path`.
///
/// Creates:
/// - `<store_path>/pack/` and the other engine spaces — metadata nodes and
///   file content (the engine front of the chunk store)
/// - the branch of this host (`--branch` names another) with its first commit,
///   whose root is the commit object
///
/// `hash` is `--hash`: the write hash of the new objects (`None`: the
/// store's recorded hash, blake3-256 for a new store). The chunk profile is
/// the recorded one (4/8/32 KiB for a new store): see [`run_seed_with`]. The
/// opens of the store and the branch of this host come from `app`.
pub fn run_seed(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, source_dir: &Path, hash: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    run_seed_with(app, store_path, source_dir, hash, None)
}

/// [`run_seed`] with `profile`, the chunk profile of `--chunk-profile`
/// (`None`: the recorded one, 4/8/32 KiB for a new store). A new store
/// records it in its first header write; a store with another profile is
/// refused before anything is written.
pub fn run_seed_with(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    source_dir: &Path,
    hash: Option<&str>,
    profile: Option<ChunkProfile>,
) -> Result<(), Box<dyn std::error::Error>> {
    run_seed_with_salt(app, store_path, source_dir, hash, profile, None)
}

/// [`run_seed_with`] with `salt`, the boundary salt of `--boundary-salt`
/// (`None`: no salt for a new store, the recorded one for an existing
/// store). A new store records it in its first header write. An existing
/// store refuses any salt that is not its own (M18) before anything is
/// written: the salt of a store is fixed when the store is made.
pub fn run_seed_with_salt(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    source_dir: &Path,
    hash: Option<&str>,
    profile: Option<ChunkProfile>,
    salt: Option<content::SaltOpt>,
) -> Result<(), Box<dyn std::error::Error>> {
    run_seed_full(app, store_path, source_dir, hash, profile, salt, &[])
}

/// [`run_seed_with_salt`] with `lines`, the hidden `--format-line` options:
/// header lines that a new store gets after its own lines (for the scripts that
/// test unknown feature flags). The whole header is parsed before anything is
/// written, so a bad line makes no store. An existing store ignores them.
pub fn run_seed_full(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    source_dir: &Path,
    hash: Option<&str>,
    profile: Option<ChunkProfile>,
    salt: Option<content::SaltOpt>,
    lines: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    // Seed takes no store lock: it writes the branch of this host, and it
    // takes the lease of that branch below, so a mount of the branch (or
    // another seed) makes it fail with `BranchBusy`. The directory is made
    // first so a new store can be made in it.
    if !crate::store_spec::StoreSpec::is_s3(store_path) {
        std::fs::create_dir_all(store_path)?;
    }
    // Then the source, before any store write: a bad source path must not
    // make the header (it fixes the chunk profile) or the packs of a store
    // with no data.
    let source_meta = std::fs::metadata(source_dir).map_err(|e| format!("source {}: {e}", source_dir.display()))?;
    if !source_meta.is_dir() {
        return Err(format!("source {} is not a directory", source_dir.display()).into());
    }
    std::fs::read_dir(source_dir).map_err(|e| format!("source {}: {e}", source_dir.display()))?;
    // Then the existing-store check (seed makes a new store only). The tag
    // `sys/format` is looked at first and read only, so a refused seed writes
    // nothing. A salt or profile that differs is refused first (M18, M16),
    // then a header that this build may not write (M1, M5, M6w), then a store
    // whose `segments/` holds a segment is refused (M20). A store that has the
    // header and no segment is a seed that a crash stopped: it goes on.
    if crate::header::read(app, store_path)?.is_some() && has_branch(app, store_path)? {
        content::check_seed_options(app, store_path, profile, salt)?;
        crate::header::check(app, store_path, crate::header::Want::Write)?;
        return Err(msg_store_has_data(store_path).into());
    }
    // Then the store header: a new store gets it durably, as the tag
    // `sys/format`, before any tree is written (with the hash of `--hash`, the
    // profile of `--chunk-profile`, the salt of `--boundary-salt` and the
    // lines of `--format-line`); a store that this build may not write, or
    // that has another profile or salt, is refused.
    if let Some(line) = content::check_write_full(app, store_path, hash, profile, salt, lines)? {
        println!("{line}");
    }

    // The node ID of the header. The flags of the header are not decided
    // here: the lines of `--format-line` are the caller's own.
    let node_id = crate::header::read(app, store_path)?
        .map(|text| crate::header::parse(store_path, &text))
        .transpose()?
        .and_then(|h| h.node())
        .ok_or("the store header has no node line")?;

    // The branch of this host (the journal is in `local/`): the writer lease
    // is taken here, and the first commit goes to this branch. It is an engine
    // branch of that name, and its properties are written once, into the note
    // of its commits: a new ref ID, the kind branch, the name, the time.
    let branch = app.branch()?;
    crate::roots::check_name(&branch)?;
    let now = crate::roots::Now::read();
    let mut props = metadata::names::Props::new(RefId::new_v7(now.ms, content::random_bytes::<10>()?), metadata::names::RefKind::Branch, now.secs);
    props.name = Some(branch.clone());
    let note = props.encode()?;
    let (node_io, log) = crate::open::store_io_on_branch_unchecked(app, store_path, &branch, None)?;
    let io = Arc::new(Mutex::new(node_io));
    let meta_store = DictMetadataStore::new(io.clone());
    meta_store.attach_refs(RefsInit { node_id, head: None, note: note.clone() });
    let cs = Arc::clone(io.lock().unwrap().store());
    let sync = Arc::clone(&cs);
    meta_store.set_pre_root_sync(Arc::new(move || sync.sync().map_err(std::io::Error::other)));

    // Update root inode (ino=1) permissions from source directory.
    // DictMetadataStore::new() creates it with uid=0/gid=0/0o755 by default,
    // which blocks non-root writes when DefaultPermissions is used.
    let root_inode_meta = dir_inode_meta(&source_meta);
    let mut root_inode = meta_store.get_inode(1)?;
    root_inode.mode = root_inode_meta.mode;
    root_inode.uid = root_inode_meta.uid;
    root_inode.gid = root_inode_meta.gid;
    meta_store.update_inode(&root_inode)?;

    // Walk source_dir: root maps to inode 1 (the pre-created root dir).
    walk_dir(source_dir, 1, &meta_store, &cs)?;

    // Commit the metadata nodes into the chunk store; get the root key.
    meta_store.commit()?;

    // The commit object is the root of the first commit of the branch.
    let commit = meta_store.head_commit().ok_or("seed: the commit wrote no commit object")?;
    cs.commit_branch(&log, chunk_store::ObjectId(commit.0), metadata::kinds::K_COMMIT, &note, None)?;
    cs.close()?;

    Ok(())
}

/// True when the store has a branch: one or more of its branches has a record.
/// A header with no branch is a seed that a crash stopped (see
/// `header::has_data`), and the same seed goes on.
fn has_branch(app: &impl StoreOpener, store: &Path) -> std::io::Result<bool> {
    if crate::store_spec::StoreSpec::is_s3(store) {
        let spec = crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?;
        let engine = crate::store_spec::open_store(app, &spec, &OpenMode::bare())?;
        return Ok(!engine.list_branches("", None, 1).map_err(|e| std::io::Error::other(chunk_store::engine::map_err(e)))?.is_empty());
    }
    match std::fs::read_dir(store.join("branch")) {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_some()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Recursively walk `dir_path`, creating inodes/dirs/manifests under `parent_ino`.
fn walk_dir(
    dir_path: &Path,
    parent_ino: InodeId,
    meta_store: &DictMetadataStore,
    cs: &Content,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir_path)? {
        let entry = entry?;
        entries.push(entry);
    }
    // Sort for deterministic output.
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        let fs_meta = std::fs::metadata(&path)?;

        if fs_meta.is_dir() {
            let dir_meta = dir_inode_meta(&fs_meta);
            let ino = meta_store.create_directory(parent_ino, &name, &dir_meta)?;
            walk_dir(&path, ino, meta_store, cs)?;
        } else if fs_meta.is_file() {
            let (ino, content_digest) = seed_file(&path, &fs_meta, meta_store, cs)?;
            meta_store.link(parent_ino, &name, ino)?;
            meta_store.set_manifest(ino, &[content_digest])?;
        }
        // Symlinks and other special files are skipped.
    }
    Ok(())
}

/// Create an inode for a regular file and write its content into the chunk store.
/// Returns (ino, content_digest).
fn seed_file(
    path: &Path,
    fs_meta: &std::fs::Metadata,
    meta_store: &DictMetadataStore,
    cs: &Content,
) -> Result<(InodeId, ObjectKey), Box<dyn std::error::Error>> {
    // Stream the content into the chunk store (FastCDC chunks): the memory
    // does not depend on the file size.
    let mut file = std::fs::File::open(path)?;
    let (content_digest, size) = content::put_reader(cs, &mut file)?;

    let inode_meta = file_inode_meta(fs_meta, size);
    let ino = meta_store.create_inode(&inode_meta)?;

    Ok((ino, content_digest))
}

/// Build an `InodeMeta` for a regular file.
fn file_inode_meta(fs_meta: &std::fs::Metadata, size: u64) -> InodeMeta {
    #[cfg(unix)]
    let (mode, uid, gid, mtime_sec, mtime_nsec) = {
        use std::os::unix::fs::MetadataExt;
        let m = fs_meta.permissions().mode();
        let mode = S_IFREG | (m & 0o7777);
        let uid = fs_meta.uid();
        let gid = fs_meta.gid();
        let mtime_sec = fs_meta.mtime();
        let mtime_nsec = fs_meta.mtime_nsec() as u32;
        (mode, uid, gid, mtime_sec, mtime_nsec)
    };
    #[cfg(not(unix))]
    let (mode, uid, gid, mtime_sec, mtime_nsec) = (S_IFREG | 0o644, 0u32, 0u32, 0i64, 0u32);

    let mut meta = InodeMeta::new_file(0, uid, gid, mode);
    meta.size = size;
    meta.mtime_sec = mtime_sec;
    meta.mtime_nsec = mtime_nsec;
    meta
}

/// Build an `InodeMeta` for a directory.
fn dir_inode_meta(fs_meta: &std::fs::Metadata) -> InodeMeta {
    #[cfg(unix)]
    let (mode, uid, gid) = {
        use std::os::unix::fs::MetadataExt;
        let m = fs_meta.permissions().mode();
        let mode = S_IFDIR | (m & 0o7777);
        (mode, fs_meta.uid(), fs_meta.gid())
    };
    #[cfg(not(unix))]
    let (mode, uid, gid) = (S_IFDIR | 0o755, 0u32, 0u32);

    InodeMeta::new_directory(0, uid, gid, mode)
}

// ─── tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use slicefs_traits::metadata::MetadataStore;
    use tempfile::TempDir;

    /// The node store of the seeded store, read on the branch of this host, and
    /// the tree root of its head.
    fn seeded(store: &Path) -> (Arc<Mutex<StoreIo>>, ObjectKey) {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let branch = crate::host::default_branch().unwrap();
        let (io, commit) = crate::open::store_io_read_branch(&app, store, &branch).expect("the branch opens");
        let cs = Arc::clone(io.store());
        let head = metadata::commit::read_head(&cs, &commit.expect("seed made a commit")).expect("the head commit reads");
        (Arc::new(Mutex::new(io)), head.root)
    }

    fn make_tempdir() -> TempDir {
        tempfile::tempdir().expect("failed to create tempdir")
    }

    /// Seed an empty directory — store/pack/ and the branch of this host are made.
    #[test]
    fn test_seed_empty_directory() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let branch = crate::host::default_branch().unwrap();
        assert!(store_dir.path().join("branch").join(branch).is_file(), "the branch of this host must exist after seed");
        assert!(!store_dir.path().join("segments").exists(), "no segment file: the head is in the engine");
        assert!(store_dir.path().join("pack").is_dir(), "pack/ must exist after seed (metadata nodes)");
        assert!(!store_dir.path().join("vt0").exists(), "nothing is stored in vt0/ any more");
    }

    /// A seed into a store path whose parent directories are not there makes
    /// the store (the engine open makes the directories), and the branch of
    /// this host reads back.
    #[test]
    fn test_seed_makes_a_store_whose_parent_is_missing() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = make_tempdir();
        let store = dir.path().join("a").join("b").join("store");
        let source_dir = make_tempdir();
        std::fs::write(source_dir.path().join("f.txt"), b"hello").unwrap();
        run_seed(&app, &store, source_dir.path(), None).expect("seed failed");
        drop(seeded(&store));
        assert!(has_branch(&app, &store).unwrap(), "the branch of this host is there");
    }

    /// A seed with a bad source fails before the store is made: the store
    /// path stays missing.
    #[test]
    fn test_seed_with_a_bad_source_makes_no_store_directory() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = make_tempdir();
        let store = dir.path().join("store");
        let err = run_seed(&app, &store, &dir.path().join("missing"), None).unwrap_err().to_string();
        assert!(err.contains("missing"), "{err}");
        assert!(!store.exists(), "a failed seed makes no store directory");
    }

    /// [`has_branch`]: a store with the header and no branch (a seed that a
    /// crash stopped) has no branch; through the engine.
    #[test]
    fn test_has_branch_of_a_store_with_the_header_only() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = make_tempdir();
        crate::header::create(&app, dir.path()).unwrap();
        assert!(!has_branch(&app, dir.path()).unwrap());
    }

    /// Seed commits the commit object to the branch of this host as the root of
    /// its first engine commit, with the properties of the branch in the note:
    /// the ID, the kind and the name of the branch.
    #[test]
    fn test_seed_commits_a_commit_object_with_the_properties_of_the_branch() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let branch = crate::host::default_branch().unwrap();
        let (io, commit) = crate::open::store_io_read_branch(&app, store_dir.path(), &branch).unwrap();
        let commit = commit.expect("the branch has a commit");
        assert_eq!(commit.kind, metadata::kinds::K_COMMIT, "the root of the commit is a commit object");
        let head = metadata::commit::read_head(io.store(), &commit).unwrap();
        assert_eq!(head.commit.0, commit.root.0, "the root is the head commit");
        let props = metadata::names::Props::decode(&commit.note).expect("the note holds the properties");
        assert_eq!((props.kind, props.name.as_deref()), (metadata::names::RefKind::Branch, Some(branch.as_str())));
        assert_ne!(props.id, metadata::names::RefId::NIL);
    }

    /// Seed a directory with one file — content is retrievable via get_node.
    #[test]
    fn test_seed_single_file_content_round_trip() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        let content = b"hello from SliceFS seed test";
        std::fs::write(source_dir.path().join("hello.txt"), content).unwrap();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let (io, root) = seeded(store_dir.path());
        let reloaded = DictMetadataStore::load_from_root(io.clone(), &root).expect("load_from_root failed");

        // Find the file inode via lookup.
        let file_ino = reloaded.lookup(1, "hello.txt").expect("lookup failed");

        // Get the manifest (content digest).
        let manifest = reloaded.get_manifest(file_ino).expect("get_manifest failed");
        assert_eq!(manifest.len(), 1, "expected exactly one block in manifest");

        // Read the content back from the chunk store.
        let cs = crate::open::open(&app, store_dir.path()).unwrap();
        let read_back = content::get_all(&cs, &manifest[0]).expect("content read failed");
        assert_eq!(read_back, content.as_slice(), "content mismatch after round-trip");
    }

    /// Seed a directory with nested subdirectories — all dirs appear after load_from_root.
    #[test]
    fn test_seed_nested_directories() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        // Build: source/
        //   a/
        //     b/
        //       deep.txt
        //   top.txt
        std::fs::create_dir_all(source_dir.path().join("a").join("b")).unwrap();
        std::fs::write(source_dir.path().join("top.txt"), b"top level").unwrap();
        std::fs::write(source_dir.path().join("a").join("b").join("deep.txt"), b"deep file").unwrap();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let (io, root) = seeded(store_dir.path());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        // top.txt in root
        assert!(reloaded.lookup(1, "top.txt").is_ok(), "top.txt not found in root");

        // dir "a" in root
        let a_ino = reloaded.lookup(1, "a").expect("dir a not found");

        // dir "b" in a
        let b_ino = reloaded.lookup(a_ino, "b").expect("dir b not found");

        // deep.txt in b
        assert!(reloaded.lookup(b_ino, "deep.txt").is_ok(), "deep.txt not found in b");
    }

    /// A file larger than the read buffer is stored in parts and reads back
    /// byte-exact, with the correct size.
    #[test]
    fn test_seed_file_larger_than_read_buffer() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        let data = content::tests::random_bytes(2 * content::READ_BUF + 4321, 9);
        std::fs::write(source_dir.path().join("big.bin"), &data).unwrap();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let (io, root) = seeded(store_dir.path());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        let ino = reloaded.lookup(1, "big.bin").unwrap();
        assert_eq!(reloaded.get_inode(ino).unwrap().size, data.len() as u64);
        let manifest = reloaded.get_manifest(ino).unwrap();
        let cs = crate::open::open(&app, store_dir.path()).unwrap();
        assert_eq!(manifest[0], content::put_all(&cs, &data).unwrap(), "key differs from put_all");
        assert!(content::get_all(&cs, &manifest[0]).unwrap() == data, "content mismatch");
    }

    /// Seed preserves file metadata — size matches original file size in InodeMeta.
    #[test]
    fn test_seed_preserves_file_size() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        let content: Vec<u8> = (0u8..200u8).collect();
        std::fs::write(source_dir.path().join("sized.bin"), &content).unwrap();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let (io, root) = seeded(store_dir.path());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        let ino = reloaded.lookup(1, "sized.bin").unwrap();
        let meta = reloaded.get_inode(ino).unwrap();
        assert_eq!(meta.size, 200, "file size mismatch: expected 200, got {}", meta.size);
    }
}
