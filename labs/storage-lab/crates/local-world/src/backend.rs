//! The backend `local` of the bench.

use crate::LocalWorld;
use lab_bench::cli::{Backend, WorldArgs};
use lab_facade::{CrashModel, World};
use std::path::PathBuf;
use std::sync::Arc;

/// The backend on a real directory. The only option of `--backend-opt` is
/// `dir`, the directory of the world. It must be new for each run.
///
/// - The world is always [`LocalWorld::open`], so every sync is real. The
///   unsynced open is not reachable from here.
/// - The world has its own crash model, so the run needs `--model dirty`.
/// - The same directory gives the same store: W5 makes the world again after
///   each kill.
pub fn local_backend() -> Backend {
    Backend {
        name: "local",
        make: Box::new(|args| {
            let dir = settings(args)?;
            let world: Arc<dyn World> = LocalWorld::open(&dir).map_err(|e| e.to_string())?;
            Ok(world)
        }),
    }
}

fn settings(args: &WorldArgs) -> Result<PathBuf, String> {
    if args.model != CrashModel::DirtyWindow {
        return Err("the backend local needs --model dirty".into());
    }
    if args.payload_on_disk {
        return Err("the backend local has no --payload-on-disk".into());
    }
    let mut opts = args.opts.clone();
    let dir = opts
        .remove("dir")
        .ok_or("the backend local needs --backend-opt dir=PATH")?;
    if let Some(key) = opts.keys().next() {
        return Err(format!("the backend local has no option {key}"));
    }
    Ok(dir.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_facade::{ErrorKind, Space};

    fn args(opts: &[(&str, &str)]) -> WorldArgs {
        let own = |(k, v): &(&str, &str)| (k.to_string(), v.to_string());
        WorldArgs {
            model: CrashModel::DirtyWindow,
            seed: 1,
            payload_on_disk: false,
            opts: opts.iter().map(own).collect(),
        }
    }

    fn make(a: &WorldArgs) -> Result<Arc<dyn World>, String> {
        (local_backend().make)(a)
    }

    #[test]
    fn the_name_is_local() {
        assert_eq!(local_backend().name, "local");
    }

    #[test]
    fn the_option_dir_is_the_directory() {
        let got = settings(&args(&[("dir", "d")])).unwrap();
        assert_eq!(got, PathBuf::from("d"));
    }

    #[test]
    fn wrong_settings_are_refused() {
        assert!(settings(&args(&[])).is_err());
        let why = settings(&args(&[("dir", "d"), ("latency", "1")])).unwrap_err();
        assert!(why.contains("latency"), "{why}");
        let mut a = args(&[("dir", "d")]);
        a.model = CrashModel::AckDurable;
        assert!(settings(&a).unwrap_err().contains("--model dirty"));
        let mut a = args(&[("dir", "d")]);
        a.payload_on_disk = true;
        assert!(settings(&a).is_err());
    }

    #[test]
    fn the_world_is_a_real_directory_and_its_syncs_are_real() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("store");
        let a = args(&[("dir", dir.to_str().unwrap())]);
        let world = make(&a).unwrap();
        assert!(dir.join("spaces").is_dir());
        assert_eq!(world.crash_model(Space::Blob), CrashModel::DirtyWindow);
        // The same directory gives the same store, as W5 needs.
        let again = make(&a).unwrap();
        // A handle of the other kind on the same directory is refused, so
        // the backend did not open the directory unsynced.
        let e = LocalWorld::open_unsynced(&dir).err().unwrap();
        assert_eq!(e.kind, ErrorKind::Io);
        drop((world, again));
    }
}
