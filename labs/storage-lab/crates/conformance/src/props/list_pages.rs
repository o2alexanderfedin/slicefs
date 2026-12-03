//! Pages give each id once, at every page size from 1 to 7, and show an
//! object at once after its put.

use super::common::{Check, Say, head, ids, objects, outcome, put, restart, scan, sorted, writer};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, Session};

pub(crate) const PROPERTY: Property = Property {
    name: "list_pages",
    rule: "Pages give each id once, at every page size from 1 to 7, and show an object at once after its put",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

/// Not a multiple of a page size.
const N: usize = 23;

/// The pages must give exactly these objects, each one once.
fn listed(s: &dyn Session, limit: usize, objects: &[Vec<u8>]) -> Check {
    let got = sorted(scan(s, limit)?);
    if got != sorted(ids(objects)) {
        return Err(format!(
            "pages of {limit}: {} ids for {} objects, or wrong ids",
            got.len(),
            objects.len()
        ));
    }
    Ok(())
}

fn check(lab: &Lab, model: CrashModel) -> Check {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    listed(&*s, 3, &[])?;
    let all = objects(1, N, 300);
    for i in 0..N {
        put(&*s, &all[i..=i])?;
        listed(&*s, 1 + i % 7, &all[..=i]).map_err(|e| format!("after put {i}: {e}"))?;
    }
    // A second put gives no second id.
    put(&*s, &all[..5])?;
    for limit in 1..=7 {
        listed(&*s, limit, &all)?;
    }
    s.commit(None, &head(1)).say("commit")?;
    drop(s);
    let s = restart(lab, &world)?;
    for limit in 1..=7 {
        listed(&*s, limit, &all).map_err(|e| format!("after a crash: {e}"))?;
    }
    Ok(())
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome(check(lab, model))
}
