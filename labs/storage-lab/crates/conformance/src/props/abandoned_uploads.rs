//! After a crash in the middle of an upload, the next open as Writer leaves no
//! abandoned upload behind.
//!
//! This looks at the uploads of the blob space, because an abandoned upload
//! costs space there and no session shows it. When no crash leaves an upload,
//! the property did not run.

use super::common::{Check, Say, Script, outcome_or_not_run, writer};
use super::workload::Work;
use crate::{ACK, Backend, Lab, Outcome, Property};
use crate::gate::View;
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

/// The scripted real-storage crashes occur between calls. A stream that
/// completes or aborts its multipart upload within one call therefore needs
/// a deterministic process cut *inside* that call, after parts have been sent
/// but before completion. The view denies subsequent cleanup requests by the
/// ended process; the real server remains alive and retains the upload.
fn crash_inside_real_upload(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    let world = lab.new_world(model);
    if model != CrashModel::AckDurable
        || world.crash_model(lab_facade::Space::Blob) != CrashModel::AckDurable
        || world.faults().is_some()
        || world.blobs().is_none()
    {
        return Ok(Some("no crash left an upload behind".into()));
    }
    let view = View::of(&world);
    let s = writer(lab, &view.world())?;
    let (stopped, ran) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            view.watch_ops(&["upload_complete"]);
            s.write_stream(&mut SeededSource::new(1, STREAM))?;
            // A candidate may retain an open pack until its barrier.
            s.barrier()
        });
        let stopped = view.wait(&|| worker.is_finished());
        if stopped {
            view.end();
        }
        worker.join().map(|ran| (stopped, ran))
            .map_err(|_| "upload worker panicked".to_string())
    })?;
    if !stopped {
        ran.say("the uninterrupted stream")?;
        return Ok(Some("no upload completion was reached to cut".into()));
    }
    if ran.is_ok() {
        return Err("the cut upload reported success".into());
    }
    drop(s);
    world.crash();
    let before = uploads(&*world)?;
    if before == 0 {
        return Err("cut before upload completion left no upload on the server".into());
    }
    let _s = writer(lab, &world)?;
    match uploads(&*world)? {
        0 => Ok(None),
        n => Err(format!("{n} of {before} uploads are there after the open")),
    }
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
        return crash_inside_real_upload(lab, model);
    }
    Ok(None)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model))
}
