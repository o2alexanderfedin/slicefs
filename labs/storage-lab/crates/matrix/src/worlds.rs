//! The worlds. Each one goes to the candidate as its crate makes it.

use crate::candidate;
use clap::ValueEnum;
use lab_conformance::{Backend, Lab, Property, Scale, WorldFactory};
use lab_devices::{DEVICE_INFO, DeviceMock, KV_INFO, KvLowerMock};
use lab_facade::{CrashModel, S3Target, World, WorldSpec};
use lab_local_world::LocalWorld;
use lab_s3_world::{REGION, S3World};
use lab_world::FaultWorld;
use std::env;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Which world a run is on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, ValueEnum)]
pub enum Place {
    /// The fault world in memory, with both device mocks.
    Fault,
    /// A real directory. Nothing is synced.
    LocalNoSync,
    /// A real directory, with real syncs.
    Local,
    /// The S3 server of `S3_LANE_ENDPOINT`.
    S3,
}

impl Place {
    /// The backend whose properties count here.
    pub fn backend(self) -> Backend {
        match self {
            Place::Fault => Backend::FaultWorld,
            Place::LocalNoSync | Place::Local => Backend::LocalFs,
            Place::S3 => Backend::S3,
        }
    }

    /// The name in the table.
    pub fn name(self) -> &'static str {
        match self {
            Place::Fault => "fault world",
            Place::LocalNoSync => "directory, no syncs",
            Place::Local => "directory, real syncs",
            Place::S3 => "S3",
        }
    }

    /// The crash models of a property here. Each row checks its own against
    /// [`Lab::models`].
    pub fn models(self, p: &Property) -> Vec<CrashModel> {
        match self {
            Place::Fault => p.models.to_vec(),
            Place::LocalNoSync | Place::Local => vec![CrashModel::DirtyWindow],
            Place::S3 => vec![CrashModel::AckDurable],
        }
    }

    fn make(self, dir: &Path, spec: &WorldSpec) -> Result<Arc<dyn World>, String> {
        Ok(match self {
            Place::Fault => {
                let device = DeviceMock::new(DEVICE_INFO, spec.seed);
                let kv = KvLowerMock::new(KV_INFO, spec.seed);
                FaultWorld::new(spec.clone(), Some(Arc::new(device)), Some(Arc::new(kv)))
            }
            Place::LocalNoSync => LocalWorld::open_unsynced(dir).map_err(|e| e.to_string())?,
            Place::Local => LocalWorld::open(dir).map_err(|e| e.to_string())?,
            Place::S3 => S3World::new(s3_target()?, dir).map_err(|e| e.to_string())?,
        })
    }
}

/// A target with a prefix that no earlier world used.
pub(crate) fn s3_target() -> Result<S3Target, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let var = |name: &str| env::var(name).map_err(|_| format!("{name} is not set"));
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_err(|e| e.to_string())?.as_nanos();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    Ok(S3Target {
        endpoint: var("S3_LANE_ENDPOINT")?,
        bucket: "lab-matrix".into(),
        prefix: format!("m-{now}-{}-{n}", std::process::id()),
        region: REGION.into(),
        access_key: var("S3_LANE_ACCESS_KEY")?,
        secret_key: var("S3_LANE_SECRET_KEY")?,
        latency: None,
    })
}

/// The lab of a row. Each world has a directory of its own below the temporary
/// directory owned by this lab; the runner also removes its per-row parent.
///
/// `no_world` is called when a world cannot be made. That is no result of the
/// candidate, so it must end the process.
pub(crate) fn lab(
    place: Place,
    name: &str,
    scale: Scale,
    no_world: fn(String) -> !,
) -> Option<Lab> {
    // Direct `cell` invocations may share TMPDIR. The counter starts at zero
    // for every lab, so give each lab its own owned scratch root, even when
    // the caller did not supply the matrix runner's per-row directory.
    let root = tempfile::tempdir().unwrap_or_else(|e| no_world(e.to_string()));
    let next = AtomicU64::new(0);
    let world: Box<WorldFactory> = Box::new(move |spec| {
        let n = next.fetch_add(1, Ordering::Relaxed);
        let dir = root.path().join(format!("world-{n}"));
        match place.make(&dir, spec) {
            Ok(w) => w,
            Err(why) => no_world(why),
        }
    });
    Some(Lab {
        candidate: candidate(name)?,
        world,
        scale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_facade::Location;

    fn no_world(why: String) -> ! {
        panic!("could not make a world: {why}")
    }

    #[test]
    fn independent_labs_do_not_reopen_each_others_world_zero() {
        let spec = WorldSpec {
            model: CrashModel::DirtyWindow,
            payload_on_disk: false,
            seed: 38,
        };
        // The same process and TMPDIR, but different candidates and labs.
        let a = lab(Place::LocalNoSync, "proto-b", Scale::Small, no_world).unwrap();
        let b = lab(Place::LocalNoSync, "proto-c", Scale::Small, no_world).unwrap();
        let wa = (a.world)(&spec);
        let wb = (b.world)(&spec);
        let Location::Dir(pa) = wa.location() else { panic!("expected local world") };
        let Location::Dir(pb) = wb.location() else { panic!("expected local world") };
        assert_ne!(pa, pb);
        assert_ne!(pa.parent(), pb.parent());
        assert_eq!(pa.file_name(), pb.file_name());
        wa.refs().unwrap().cas("head", None, b"candidate-b").unwrap();
        assert!(wb.refs().unwrap().get("head").unwrap().is_none());
        assert_eq!(wa.refs().unwrap().get("head").unwrap().unwrap().0, b"candidate-b");
        drop((wa, wb, a, b));
        assert!(!pa.exists());
        assert!(!pb.exists());
    }
}
