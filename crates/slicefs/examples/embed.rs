//! A program that embeds SliceFS as a library (DI-05).
//!
//! The program configures SliceFS in code: it has no flag parser, it reads no
//! environment variable and no configuration file. It builds one `Config` and
//! one `App`, and gives the `App` to each library call:
//!
//! 1. `store_create::create` makes a new, empty store.
//! 2. `seed::run_seed_opts` puts a folder into the store as the tag `first`.
//!    A seed makes no branch.
//! 3. `roots::clone` makes the branch `embed` from the tag `first`.
//! 4. `mount::load_store` opens the branch for writing (no mount).
//! 5. One file is written through the metadata API, and one commit is made.
//! 6. A new open of the branch reads the file back.
//!
//! Run it with `cargo run -p slicefs --example embed`. `cargo test` runs it too.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;

use metadata::names::RefKind;
use metadata::wal::WalConfig;
use slicefs::{App, Config, content, mount, roots, seed, store_create};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};

/// The inode number of the root folder of a store.
const ROOT: u64 = 1;
/// The bytes of the file that the program writes.
const TEXT: &[u8] = b"hello from a program that embeds SliceFS\n";

/// Makes a store in `dir`, writes `hello.txt` on its branch, commits, and
/// gives the bytes of `hello.txt` that a new open of the branch reads.
fn run(dir: &Path) -> Result<Vec<u8>, Box<dyn Error>> {
    // The composition root: the configuration and the services, in code.
    let config = Config::builder().branch("embed").local_dir(dir.join("local")).build()?;
    let app = App::builder(config).build()?;

    // A new store with the default settings.
    let store = dir.join("store");
    store_create::create(&app, &store, &store_create::Request::default())?;

    // The seed: a folder with one file becomes the tag `first`.
    let source = dir.join("source");
    std::fs::create_dir_all(&source)?;
    std::fs::write(source.join("seed.txt"), b"the first commit\n")?;
    seed::run_seed_opts(&app, &store, &source, &seed::SeedOptions { name: "first".into(), ..seed::SeedOptions::default() })?;

    // The branch `embed` (the branch of the `Config`), a clone of the tag.
    roots::clone(&app, &store, "first", Some("embed"), RefKind::Branch, false)?;

    // Open the branch for writing, write one file, commit.
    {
        let (meta, io, _log) = mount::load_store(&app, &store, WalConfig::PerOp, None)?;
        let chunks = Arc::clone(io.lock().map_err(|_| "the node store lock is poisoned")?.store());
        let (digest, size) = content::put_reader(&chunks, &mut &TEXT[..])?;
        let mut file = InodeMeta::new_file(0, 0, 0, 0o100_644);
        file.size = size;
        let ino = meta.create_inode(&file)?;
        meta.link(ROOT, "hello.txt", ino)?;
        meta.set_manifest(ino, &[digest])?;
        meta.commit()?;
        meta.shutdown_wal()?;
    }

    // A new open of the branch reads the committed file.
    let (meta, io, _log) = mount::load_store(&app, &store, WalConfig::PerOp, None)?;
    let chunks = Arc::clone(io.lock().map_err(|_| "the node store lock is poisoned")?.store());
    let ino = meta.lookup(ROOT, "hello.txt")?;
    let digest = *meta.get_manifest(ino)?.first().ok_or("hello.txt has no content")?;
    let bytes = content::get_all(&chunks, &digest).ok_or("the content of hello.txt is missing")?;
    meta.shutdown_wal()?;
    Ok(bytes)
}

fn main() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let bytes = run(dir.path())?;
    print!("{}", String::from_utf8_lossy(&bytes));
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_program_commits_a_file_and_reads_it_back() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(super::run(dir.path()).unwrap(), super::TEXT);
    }
}
