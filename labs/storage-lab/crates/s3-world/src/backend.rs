//! The backend `s3` of the bench.

use crate::{REGION, S3World};
use lab_bench::cli::{Backend, WorldArgs};
use lab_facade::{CrashModel, S3Target, World};
use std::path::PathBuf;
use std::sync::Arc;

/// The S3 backend. The options of `--backend-opt` are:
///
/// - `prefix` and `local`, a directory for the log. Both must be new for each
///   run.
/// - `endpoint`, else the variable `S3_LANE_ENDPOINT`.
/// - `bucket`, else `s3-lane`.
///
/// The keys come from `S3_LANE_ACCESS_KEY` and `S3_LANE_SECRET_KEY`.
pub fn s3_backend() -> Backend {
    Backend {
        name: "s3",
        make: Box::new(|args| {
            let (target, local) = settings(args, &|name| std::env::var(name).ok())?;
            let world: Arc<dyn World> = S3World::new(target, &local).map_err(|e| e.to_string())?;
            Ok(world)
        }),
    }
}

fn settings(
    args: &WorldArgs,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<(S3Target, PathBuf), String> {
    if args.model != CrashModel::AckDurable {
        return Err("the backend s3 needs --model ack".into());
    }
    if args.payload_on_disk {
        return Err("the backend s3 has no --payload-on-disk".into());
    }
    let mut opts = args.opts.clone();
    let endpoint = opts.remove("endpoint");
    let bucket = opts.remove("bucket");
    let mut need = |name: &str| {
        opts.remove(name)
            .ok_or(format!("the backend s3 needs --backend-opt {name}=VALUE"))
    };
    let (prefix, local) = (need("prefix")?, need("local")?);
    if let Some(key) = opts.keys().next() {
        return Err(format!("the backend s3 has no option {key}"));
    }
    let var = |name: &str| env(name).ok_or(format!("the variable {name} is not set"));
    let target = S3Target {
        endpoint: match endpoint {
            Some(url) => url,
            None => var("S3_LANE_ENDPOINT")?,
        },
        bucket: bucket.unwrap_or_else(|| "s3-lane".into()),
        prefix,
        region: REGION.into(),
        access_key: var("S3_LANE_ACCESS_KEY")?,
        secret_key: var("S3_LANE_SECRET_KEY")?,
        latency: None,
    };
    Ok((target, local.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(opts: &[(&str, &str)]) -> WorldArgs {
        let own = |(k, v): &(&str, &str)| (k.to_string(), v.to_string());
        WorldArgs {
            model: CrashModel::AckDurable,
            seed: 1,
            payload_on_disk: false,
            opts: opts.iter().map(own).collect(),
        }
    }

    const GOOD: [(&str, &str); 2] = [("prefix", "p"), ("local", "l")];

    #[test]
    fn the_options_and_the_variables_make_the_target() {
        let env = |name: &str| Some(format!("<{name}>"));
        let (t, local) = settings(&args(&GOOD), &env).unwrap();
        assert_eq!(t.endpoint, "<S3_LANE_ENDPOINT>");
        assert_eq!((t.bucket.as_str(), t.prefix.as_str()), ("s3-lane", "p"));
        assert_eq!(t.access_key, "<S3_LANE_ACCESS_KEY>");
        assert_eq!(t.secret_key, "<S3_LANE_SECRET_KEY>");
        assert_eq!(local, PathBuf::from("l"));
        let more = [GOOD[0], GOOD[1], ("endpoint", "e"), ("bucket", "b")];
        let (t, _) = settings(&args(&more), &env).unwrap();
        assert_eq!((t.endpoint.as_str(), t.bucket.as_str()), ("e", "b"));
    }

    #[test]
    fn wrong_settings_are_refused() {
        let env = |_: &str| Some("x".into());
        assert!(settings(&args(&GOOD[..1]), &env).is_err());
        assert!(settings(&args(&GOOD[1..]), &env).is_err());
        let more = [GOOD[0], GOOD[1], ("latency", "1")];
        let why = settings(&args(&more), &env).unwrap_err();
        assert!(why.contains("latency"), "{why}");
        assert!(settings(&args(&GOOD), &|_| None).is_err());
        let mut a = args(&GOOD);
        a.model = CrashModel::DirtyWindow;
        assert!(settings(&a, &env).is_err());
        let mut a = args(&GOOD);
        a.payload_on_disk = true;
        assert!(settings(&a, &env).is_err());
    }
}
