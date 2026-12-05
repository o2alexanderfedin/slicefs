//! A store on the branch of a directory, and what a mount reads of it, for the
//! tests of the commit, the write log and the registry.
#![allow(dead_code, reason = "each test file that includes this uses some of it")]

use std::path::Path;
use std::sync::{Arc, Mutex};

use metadata::commit::{read_head, Head};
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use metadata::wal::{create_wal, replay, Record, WalConfig};
use storage_engine::BranchLog;

/// A new store on the branch `main` of `dir`, with the write log `config` on
/// its journal. No refs record is attached: a test that commits attaches one.
pub fn store_on(dir: &Path, config: WalConfig) -> DictMetadataStore {
    let (io, log) = StoreIo::open_on_branch(dir).unwrap();
    let mut meta = DictMetadataStore::new(Arc::new(Mutex::new(io)));
    meta.set_wal(create_wal(config, log).unwrap());
    meta
}

/// What a mount reads of the branch of `meta`.
pub struct View {
    /// The head of the last commit of the branch (`None`: no commit).
    pub head: Option<Head>,
    /// The requests of the journal that no commit covers, in order.
    pub ops: Vec<Vec<u8>>,
}

/// The [`View`] of the branch of `meta`: its head record and its journal.
pub fn view(meta: &DictMetadataStore) -> View {
    let cs = Arc::clone(meta.io().lock().unwrap().store());
    let log = meta.branch_log().expect("a store with a journal");
    view_of(&cs, &log)
}

/// The [`View`] of the branch that `cs` writes, with the journal `log`.
pub fn view_of(cs: &chunk_store::ChunkStore, log: &BranchLog) -> View {
    let head = cs.branch_head().map(|commit| read_head(cs, &commit).unwrap());
    let mut ops = Vec::new();
    replay(log, &mut |r| {
        let Record::Op(bytes) = r;
        ops.push(bytes.to_vec());
        Ok(())
    })
    .unwrap();
    View { head, ops }
}

/// What a mount does after a close: open the branch `main` of `dir`, read the
/// head record, load the tree, attach the head and the registry (with the ref
/// records of the journal applied), and take a per-op write log on the
/// journal. A store with no commit gives a new store.
pub fn reload(dir: &Path) -> DictMetadataStore {
    let (io, log) = StoreIo::open_on_branch(dir).unwrap();
    let cs = Arc::clone(io.store());
    let io = Arc::new(Mutex::new(io));
    let seen = view_of(&cs, &log);
    let note = cs.branch_head().map(|c| c.note).unwrap_or_default();
    let mut meta = match seen.head {
        Some(head) => {
            let meta = DictMetadataStore::load_from_root(io, &head.root).unwrap();
            meta.attach_refs(metadata::store::RefsInit { node_id: [0; 16], head: Some((head.commit, head.root)), note });
            meta
        }
        None => DictMetadataStore::new(io),
    };
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    meta
}

/// A commit object in the store of `meta` for the ref `n` (the same key for the
/// same `n`): a ref target must be a commit with a whole tree, and the head
/// record of a commit names the targets of its refs.
pub fn commit_for(meta: &DictMetadataStore, n: u8) -> slicefs_traits::key::ObjectKey {
    use metadata::commit::{write_commit, Commit};
    use metadata::testkit::BulkSpec;
    let spec = BulkSpec { files: 1, dirs: 1, xattr_every: 10, refcounts_per_file: 1 };
    let tree = metadata::testkit::bulk_store(meta.io(), &spec).unwrap();
    let c = Commit { tree, parents: vec![], time: n as u64, node: [n; 16], message: None };
    write_commit(&mut *meta.io().lock().unwrap(), &c)
}
