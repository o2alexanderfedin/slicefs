//! A world in a temporary directory, and small helpers.


use lab_conformance::{Lab, Property, Scale, all};
use lab_facade::*;
use lab_local_world::LocalWorld;
use lab_stub::{Stub, StubBug};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

type OpenWorld = fn(&Path) -> Result<Arc<LocalWorld>>;

/// The world goes before its directory.
pub struct TempWorld {
    pub world: Arc<LocalWorld>,
    pub dir: TempDir,
    open: OpenWorld,
}

impl Default for TempWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl TempWorld {
    pub fn new() -> Self {
        Self::with(LocalWorld::open)
    }

    pub fn unsynced() -> Self {
        Self::with(LocalWorld::open_unsynced)
    }

    fn with(open: OpenWorld) -> Self {
        let dir = TempDir::new().unwrap();
        let world = open(dir.path()).unwrap();
        TempWorld { world, dir, open }
    }

    pub fn blobs(&self) -> &dyn BlobSpace {
        &*self.world
    }

    pub fn refs(&self) -> &dyn RefSpace {
        &*self.world
    }

    pub fn log(&self) -> &dyn LogSpace {
        &*self.world
    }

    pub fn local(&self) -> &dyn LocalSpace {
        &*self.world
    }

    /// Another handle on the same directory.
    pub fn handle(&self) -> Arc<LocalWorld> {
        (self.open)(self.dir.path()).unwrap()
    }

    /// A directory of the world.
    pub fn part(&self, name: &str) -> PathBuf {
        self.dir.path().join("spaces").join(name)
    }

    /// Drops the handle, changes the files by hand and opens again.
    pub fn reopen(self, hand: impl FnOnce(PathBuf)) -> Result<TempWorld> {
        let TempWorld { world, dir, open } = self;
        drop(world);
        hand(dir.path().join("spaces"));
        let world = open(dir.path())?;
        Ok(TempWorld { world, dir, open })
    }

    pub fn count(&self, name: &str) -> u64 {
        let m = self.world.meter().snapshot();
        m.get(name).copied().unwrap_or(0)
    }
}

impl World for TempWorld {
    fn location(&self) -> Location {
        self.world.location()
    }

    fn crash_model(&self, s: Space) -> CrashModel {
        self.world.crash_model(s)
    }

    fn blobs(&self) -> Option<&dyn BlobSpace> {
        World::blobs(&*self.world)
    }

    fn refs(&self) -> Option<&dyn RefSpace> {
        World::refs(&*self.world)
    }

    fn log(&self) -> Option<&dyn LogSpace> {
        World::log(&*self.world)
    }

    fn local(&self) -> Option<&dyn LocalSpace> {
        World::local(&*self.world)
    }

    fn device(&self) -> Option<&dyn Device> {
        self.world.device()
    }

    fn kv(&self) -> Option<&dyn KvSpace> {
        self.world.kv()
    }

    fn faults(&self) -> Option<&dyn Faults> {
        self.world.faults()
    }

    fn marks(&self) -> &dyn Marks {
        self.world.marks()
    }
    fn meter(&self) -> &Meter {
        self.world.meter()
    }

    fn crash(&self) {
        self.world.crash();
    }
}

#[track_caller]
pub fn fails<T: std::fmt::Debug>(r: Result<T>, kind: ErrorKind) {
    assert_eq!(r.unwrap_err().kind, kind);
}

/// The records of the log.
pub fn records(l: &dyn LogSpace, from: u64) -> Result<Vec<(u64, Vec<u8>)>> {
    let mut out = Vec::new();
    l.read(Lsn(from), &mut |l, r| {
        out.push((l.0, r.to_vec()));
        Ok(true)
    })?;
    Ok(out)
}

/// A whole blob.
pub fn blob(b: &dyn BlobSpace, key: &str) -> Vec<u8> {
    let (len, _) = b.head(key).unwrap().unwrap();
    let mut buf = vec![0; len as usize + 1];
    assert_eq!(b.get_range(key, 0, &mut buf).unwrap() as u64, len);
    buf.truncate(len as usize);
    buf
}

/// The names of all pages of `limit`.
pub fn list(b: &dyn BlobSpace, prefix: &str, limit: usize) -> Vec<String> {
    let (mut all, mut after) = (Vec::new(), None);
    loop {
        let p = b.list(prefix, after.as_deref(), limit).unwrap();
        assert!(p.items.len() <= limit);
        all.extend(p.items.into_iter().map(|(k, _)| k));
        after = p.next;
        if after.is_none() {
            return all;
        }
    }
}

/// The stub over this world. Each world has a new directory.
pub fn lab(bug: StubBug, make: fn() -> TempWorld) -> Lab {
    Lab {
        candidate: Box::new(Stub { bug }),
        world: Box::new(move |_| Arc::new(make()) as Arc<dyn World>),
        scale: Scale::Small,
    }
}

pub fn property(name: &str) -> Property {
    let found = all().into_iter().find(|p| p.name == name);
    found.expect("the property is in the suite")
}
