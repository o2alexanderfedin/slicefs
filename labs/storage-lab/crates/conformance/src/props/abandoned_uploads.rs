//! After a crash in the middle of an upload, the next open as Writer leaves no
//! abandoned upload behind.
//!
//! This looks at the uploads of the blob space, because an abandoned upload
//! costs space there and no session shows it. When no crash leaves an upload,
//! the property did not run.

use super::common::{Check, Say, Script, outcome_or_not_run, writer};
use super::workload::Work;
use crate::{ACK, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, Result, SeededSource, Session, World};
use std::cell::Cell;

pub(crate) const PROPERTY: Property = Property {
    name: "abandoned_uploads",
    rule: "After a crash in the middle of an upload, the next open as Writer leaves no abandoned upload behind",
    backends: &[Backend::FaultWorld, Backend::S3],
    models: ACK,
    run,
};

/// The calls: the workload, then one stream.
const CALLS: usize = super::workload::SCRIPT.len() + 1;
const STREAM: u64 = 300_000;

fn uploads(world: &dyn World) -> Check<usize> {
    let Some(blobs) = world.blobs() else {
        return Ok(0);
    };
    let mut n = 0;
    let mut after: Option<Vec<u8>> = None;
    loop {
        let page = blobs.uploads(after.as_deref(), 100).say("uploads")?;
        n += page.items.len();
        match page.next {
            Some(t) => after = Some(t),
            None => return Ok(n),
        }
    }
}

fn script(s: &dyn Session, calls: usize, _: &mut ()) -> Result<()> {
    let mut work = Work::new(1);
    for call in 0..calls {
        if call + 1 == CALLS {
            s.write_stream(&mut SeededSource::new(1, STREAM))?;
        } else if let Ok(r) = work.step(s) {
            // Other properties check the answers.
            r?;
        }
    }
    Ok(())
}

fn check(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    let left = Cell::new(0);
    let script = Script {
        calls: CALLS,
        between: true,
        run: &script,
        check: &|world, ()| {
            let before = uploads(&**world)?;
            left.set(left.get() + before);
            let _s = writer(lab, world)?;
            match uploads(&**world)? {
                0 => Ok(()),
                n => Err(format!("{n} of {before} uploads are there after the open")),
            }
        },
    };
    script.crash_everywhere(lab, model)?;
    if left.get() == 0 {
        return Ok(Some("no crash left an upload behind".into()));
    }
    Ok(None)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model))
}
