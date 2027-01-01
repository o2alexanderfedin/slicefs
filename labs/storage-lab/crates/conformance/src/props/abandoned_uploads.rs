//! After a crash in the middle of an upload, the next open as Writer leaves no
//! abandoned upload behind.
//!
//! This looks at the uploads of the blob space, because an abandoned upload
//! costs space there and no session shows it. When no crash leaves an upload,
//! the property did not run.

use super::common::{
    Check, Say, Script, all_there, feed, head_number, ids, next_head, objects, outcome_or_not_run,
    put, writer,
};
use super::workload::Work;
use crate::{ACK, Backend, Lab, Outcome, Property};
use crate::gate::View;
use lab_facade::{CrashModel, Exec, Result, SeededSource, Session, World};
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

/// End a process immediately before it finishes a multipart upload. A
/// successful uninterrupted call means that this workload used no multipart
/// upload, so try the candidate's other write path rather than count a pass.
fn cut_upload(view: &View, call: impl FnOnce() -> Result<()> + Send) -> Check<bool> {
    let (stopped, ran) = std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            view.watch_ops(&["upload_complete"]);
            call()
        });
        let stopped = view.wait(&|| worker.is_finished());
        if stopped {
            view.end();
        }
        worker
            .join()
            .map(|ran| (stopped, ran))
            .map_err(|_| "upload worker panicked".to_string())
    })?;
    if !stopped {
        ran.say("the uninterrupted call")?;
        return Ok(false);
    }
    if ran.is_ok() {
        return Err("the cut upload reported success".into());
    }
    Ok(true)
}

/// The scripted real-storage crashes occur between calls. An upload that
/// completes within one call needs a cut inside that call. Some candidates
/// use multipart only for GC copies, rather than for normal stream writes.
/// In both paths the storage survives and the ended view denies cleanup.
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
    let stream_cut = cut_upload(&view, || {
        s.write_stream(&mut SeededSource::new(1, STREAM))?;
        // A candidate may retain an open pack until its barrier.
        s.barrier()
    })?;
    let live = if stream_cut {
        None
    } else {
        // Seed a single small pack with distinct random live/dead objects.
        // Three quarters of its payload is dead, above the GC copy threshold.
        // Committing before GC removes put pins and makes the live set durable.
        let live = objects(101, 4, 16 << 10);
        let mut mixed = live.clone();
        mixed.extend(objects(102, 12, 16 << 10));
        put(&*s, &mixed)?;
        next_head(&*s, 1)?;
        let ticket = s.gc_begin().say("gc_begin")?;
        feed(&*s, ticket, &ids(&live)).say("gc_feed")?;
        if !cut_upload(&view, || s.gc_finish(ticket, Exec::Host).map(drop))? {
            return Ok(Some("neither stream nor GC reached upload completion".into()));
        }
        Some(live)
    };
    drop(s);
    world.crash();
    let before = uploads(&*world)?;
    if before == 0 {
        return Err("cut before upload completion left no upload on the server".into());
    }
    let s = writer(lab, &world)?;
    let remaining = uploads(&*world)?;
    if remaining != 0 {
        return Err(format!("{remaining} of {before} uploads are there after the open"));
    }
    if let Some(live) = live {
        if head_number(&*s)?.0 != 1 {
            return Err("the committed head changed across the GC crash".into());
        }
        all_there(&*s, &live, "live objects after the GC upload crash")?;
    }
    Ok(None)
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
