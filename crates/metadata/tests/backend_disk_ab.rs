//! A/B of the real disk-backed user-facing full branch listing.
use metadata::names::RefMap;
use std::time::Instant;
use storage::{FileSync, SharedDir, Space, Values, encode};
use storage_engine::Store;

#[test]
fn disk_full_branch_listing_ab() {
    let rows = std::env::var("SLICEFS_DISK_AB_ROWS")
        .ok()
        .map(|n| n.parse::<usize>().unwrap())
        .unwrap_or(1100);
    assert!((1..=100_000).contains(&rows));
    let dir = tempfile::tempdir().unwrap();
    // Fixture only: no sync cost is measured. Read using a normal store.
    let s = SharedDir::shared_with(dir.path(), FileSync::Skip).unwrap();
    let mut expected = Vec::new();
    for i in 0..rows {
        let name = format!("branch/{i:06}");
        let len = if i % 3 == 0 { 24 } else { 64 };
        s.swap(Space::Branch, &encode(&name), None, &[0; 64][..len]).unwrap();
        if len > 24 {
            expected.push(name);
        }
    }
    drop(s);
    let s = SharedDir::shared(dir.path()).unwrap();
    let engine = Store::new(s.clone(), s, dir.path().to_path_buf());
    let refs = RefMap::new(engine, chunk_store::Options::default(), dir.path().to_owned(), [0; 16], None);
    for sample in 0..3 {
        let start = Instant::now();
        let got = refs.branch_names().unwrap();
        let elapsed = start.elapsed();
        assert_eq!(got, expected);
        println!("BACKEND_AB disk rows={rows} live={} sample={sample} ns={}", got.len(), elapsed.as_nanos());
    }
}
