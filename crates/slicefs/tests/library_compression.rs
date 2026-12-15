//! A program that embeds SliceFS picks the compression of new data with the
//! typed [`slicefs::Compression`] (DI-05: configured in code, no command
//! line). With `Compression::None` every new object is stored raw (kind 0 in
//! the pack table), and the data reads back.

use std::collections::BTreeMap;
use std::path::Path;

use slicefs::mount::{start, StartArgs};
use slicefs::seed::{run_seed_opts, SeedOptions};
use slicefs::{App, Compression, Config, Location, OpenMode, StoreOpener};
use storage_engine::{BranchLog, DirHome, Loc, ObjectId, OpenOptions, Reader, Tuning};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Text that zstd makes much shorter.
fn text(seed: u64, n: usize) -> Vec<u8> {
    let words: [&[u8]; 6] = [b"slice ", b"store ", b"chunk ", b"object ", b"engine ", b"pack "];
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(n + 8);
    while out.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(words[(x % 6) as usize]);
    }
    out.truncate(n);
    out
}

/// Each object in the packs of the directory store `store`, with its place.
fn places(store: &Path) -> Result<BTreeMap<ObjectId, Loc>> {
    let engine = chunk_store::engine::dir_store(store)?;
    let mut names = Vec::new();
    engine.packs.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })?;
    let mut out = BTreeMap::new();
    for name in names {
        out.extend(storage_engine::read_table(&*engine.packs, name)?.entries);
    }
    Ok(out)
}

/// The objects of `store` that are not raw (kind 0 with the stored length
/// equal to the raw length), but `skip`.
fn not_raw(store: &Path, skip: &[ObjectId]) -> Result<Vec<ObjectId>> {
    Ok(places(store)?.into_iter().filter(|(id, l)| !skip.contains(id) && (l.kind != 0 || l.stored != l.raw)).map(|(id, _)| id).collect())
}

/// The store header (the tag `sys/format`): it is written when the store is
/// made, with the engine default, before a command uses its compression.
fn header_id(store: &Path) -> Result<ObjectId> {
    Ok(chunk_store::engine::dir_store(store)?.tag(slicefs::header::FORMAT_TAG)?.root)
}

/// The text forms and the conversions of the type.
#[test]
fn the_type_has_none_and_zstd_levels() {
    assert_eq!("none".parse::<Compression>(), Ok(Compression::None));
    assert_eq!("off".parse::<Compression>(), Ok(Compression::None));
    assert_eq!("0".parse::<Compression>(), Ok(Compression::Zstd(0)));
    assert_eq!("zstd:19".parse::<Compression>(), Ok(Compression::Zstd(19)));
    assert!("zstd:23".parse::<Compression>().is_err());
    assert_eq!(Compression::from(5), Compression::Zstd(5));
    assert_eq!(slicefs::content::DEFAULT_COMPRESSION, Compression::Zstd(3));
    let c = Config::builder().mount_compression(Compression::None).build().unwrap();
    assert_eq!(c.mount.compression, Some(Compression::None));
    assert_eq!(Config::builder().mount_compression(7).build().unwrap().mount.compression, Some(Compression::Zstd(7)));
}

/// The engine: a writer whose `Tuning` has `Compression::None` stores text
/// raw, and the object reads back.
#[test]
fn an_engine_writer_with_no_compression_stores_raw() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let config = Config::builder().branch("lib").local_dir(dir.path().join("local")).build()?;
    let app = App::builder(config).tuning(Tuning { compression: Compression::None, ..Tuning::default() }).build()?;
    let at = Location::Dir(dir.path().join("store"));
    let store = app.open_store(&at, &OpenMode::bare())?;
    let home = DirHome::with_ids(&slicefs::HostPlaces::journal_dir(&app, &at, None), slicefs::HostPlaces::host_ids(&app, &at, None)?);
    let (writer, log) = BranchLog::open_with(&store, "lib", &home, &OpenOptions::default())?;
    let data = text(1, 100_000);
    let id = writer.put(&data)?;
    let lsn = log.append(b"put")?;
    log.commit(&writer, id, 0, b"", Some(lsn))?;
    drop((writer, log));
    let loc = places(&dir.path().join("store"))?[&id];
    assert_eq!((loc.kind, loc.stored, loc.raw), (0, data.len() as u32, data.len() as u32));
    assert_eq!(Reader::open_branch(&store, "lib", false)?.get(&id)?, data);
    Ok(())
}

/// A seed and a mount with `Compression::None`: every new object is raw (the
/// file data, the metadata, the commits), and the files read back through a
/// new mount.
#[test]
fn a_seed_and_a_mount_with_no_compression_store_raw_and_read_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src)?;
    let seeded = text(2, 300 << 10);
    std::fs::write(src.join("seeded.txt"), &seeded)?;
    let store = dir.path().join("store");
    let app = App::new(Config::default())?;
    let opts = SeedOptions { compression: Some(Compression::None), ..SeedOptions::default() };
    run_seed_opts(&app, &store, &src, &opts)?;
    let header = header_id(&store)?;
    assert_eq!(not_raw(&store, &[header])?, [], "a seed with no compression");

    let written = text(3, 200 << 10);
    let started = start(&app, &store, &StartArgs { compression: Compression::None, ..StartArgs::default() }, None)?;
    assert_eq!(started.fs.content().tuning().compression, Compression::None);
    let (ino, fh) = started.fs.test_create(1, "written.txt", 0o644, 0, 0, 0).map_err(|e| format!("create: {e}"))?;
    started.fs.test_write(fh, 0, &written).map_err(|e| format!("write: {e}"))?;
    started.fs.test_release(ino, fh).map_err(|e| format!("release: {e}"))?;
    assert!(started.fs.shutdown(), "the final commit");
    started.stop();
    assert_eq!(not_raw(&store, &[header])?, [], "a mount with no compression");

    // A new mount (the default compression) reads both files.
    let started = start(&app, &store, &StartArgs { compression: slicefs::content::DEFAULT_COMPRESSION, ..StartArgs::default() }, None)?;
    for (name, want) in [("seeded.txt", &seeded), ("written.txt", &written)] {
        let (ino, attr) = started.fs.test_lookup(1, name).map_err(|e| format!("lookup {name}: {e}"))?;
        assert_eq!(attr.size, want.len() as u64);
        let mut got = Vec::new();
        while got.len() < want.len() {
            let n = (want.len() - got.len()).min(1 << 20) as u32;
            got.extend(started.fs.test_read(ino, got.len() as u64, n).map_err(|e| format!("read {name}: {e}"))?);
        }
        assert!(got == **want, "{name} reads back");
    }
    started.stop();
    Ok(())
}

/// The opens of the node store take the typed value; the old call with a
/// bare level is a deprecated shim that gives `Compression::Zstd`.
#[test]
fn store_io_takes_a_compression_and_the_old_level_call_stays() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = dir.path().join("store");
    let app = App::new(Config::default())?;
    slicefs::header::create(&app, &store)?;
    let io = slicefs::open::store_io_with_compression(&app, &store, Some(Compression::None))?;
    assert_eq!(io.store().tuning().compression, Compression::None);
    io.store().close()?;
    drop(io);
    #[allow(deprecated, reason = "the test of the deprecated shim")]
    let io = slicefs::open::store_io_with_level(&app, &store, Some(5))?;
    assert_eq!(io.store().tuning().compression, Compression::Zstd(5));
    io.store().close()?;
    Ok(())
}
