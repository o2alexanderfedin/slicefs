//! A reader that was open before the removal gives right bytes or a clean
//! NotFound, as info() says; a get of a live object during a GC that moves it
//! always works.

use super::common::{
    Check, Say, all_go, all_there, data, gc, get, head, ids, next_head, objects, outcome, put,
    writer,
};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, ErrorKind, Exec, ObjReader, Session};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(crate) const PROPERTY: Property = Property {
    name: "removed_object_reads",
    rule: "A reader that was open before the removal gives right bytes or a clean NotFound, as info() says; a get of a live object during a GC that moves it always works",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

const N: usize = 16;
const LEN: usize = 6000;

type Reader = Box<dyn ObjReader>;

fn open(s: &dyn Session, objects: &[Vec<u8>]) -> Check<Vec<Reader>> {
    let mut out = Vec::new();
    for id in ids(objects) {
        let r = s.open_reader(&id).say("open_reader")?;
        out.push(r.ok_or("open_reader does not find an object")?);
    }
    Ok(out)
}

/// Reads all objects by their readers. `removed` allows NotFound.
fn read(readers: &mut [Reader], objects: &[Vec<u8>], removed: bool, what: &str) -> Check {
    for (i, (r, want)) in readers.iter_mut().zip(objects).enumerate() {
        for (off, len) in [(0, want.len()), (want.len() / 3, want.len() / 2)] {
            let mut buf = vec![0xAA; len];
            match r.read_at(off as u64, &mut buf) {
                Ok(()) if buf == want[off..off + len] => {}
                Ok(()) => return Err(format!("{what}: reader {i} gave wrong bytes")),
                Err(e) if removed && e.kind == ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{what}: reader {i}: {e}")),
            }
        }
        if r.len() != want.len() as u64 {
            return Err(format!("{what}: reader {i} gave a wrong length"));
        }
    }
    Ok(())
}

fn open_readers(lab: &Lab, model: CrashModel) -> Check {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    let live = objects(1, N, LEN);
    let dead = objects(2, N, LEN);
    // The dead objects are between the live ones.
    for (a, b) in live.chunks(1).zip(dead.chunks(1)) {
        put(&*s, a)?;
        put(&*s, b)?;
    }
    s.commit(None, &head(1)).say("commit")?;
    let mut live_readers = open(&*s, &live)?;
    let mut dead_readers = open(&*s, &dead)?;
    // Half of them have read before.
    read(&mut live_readers[..N / 2], &live, false, "live")?;
    read(&mut dead_readers[..N / 2], &dead, false, "before")?;
    gc(&*s, &ids(&live))?;
    let removed = !s.info().reads_survive_removal;
    read(&mut dead_readers, &dead, removed, "removed")?;
    read(&mut live_readers, &live, false, "live after the GC")?;
    all_go(&*s, &ids(&live), &dead, "dead")?;
    // New objects of the same size can take the free space.
    let new = objects(3, N, LEN);
    put(&*s, &new)?;
    s.barrier().say("barrier")?;
    read(&mut dead_readers, &dead, removed, "removed, then new data")?;
    read(&mut live_readers, &live, false, "live, then new data")?;
    all_there(&*s, &new, "new")
}

/// Reads the live objects until `stop`.
fn read_on(s: &dyn Session, live: &[Vec<u8>], stop: &AtomicBool, rounds: &AtomicUsize) -> Check {
    let wanted = ids(live);
    let mut readers = open(s, live)?;
    while !stop.load(Ordering::SeqCst) {
        for (i, d) in get(s, &wanted, Exec::Auto)?.iter().enumerate() {
            if d.as_ref() != Some(&live[i]) {
                return Err(format!(
                    "during a GC: get of live object {i} gave wrong bytes or nothing"
                ));
            }
        }
        read(&mut readers, live, false, "live, during a GC")?;
        readers = open(s, live)?;
        rounds.fetch_add(1, Ordering::SeqCst);
    }
    Ok(())
}

fn during_a_gc(lab: &Lab, model: CrashModel) -> Check {
    let want = match lab.scale {
        Scale::Small => 10,
        Scale::Full => 200,
    };
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    let live = objects(4, N, LEN);
    for (i, d) in live.iter().enumerate() {
        put(&*s, &[d.clone(), data(90_000 + i as u64, LEN)])?;
    }
    s.commit(None, &head(1)).say("commit")?;
    let stop = AtomicBool::new(false);
    let rounds = AtomicUsize::new(0);
    std::thread::scope(|sc| {
        let reader = sc.spawn(|| read_on(&*s, &live, &stop, &rounds));
        let gcs = || {
            let mut n = 0;
            // That many rounds of reads must end while the GCs run.
            while n < want || (rounds.load(Ordering::SeqCst) < want && !reader.is_finished()) {
                put(&*s, &objects(100 + n as u64, 4, LEN))?;
                // A commit ends the pins of the puts, so they can go.
                next_head(&*s, n + 2)?;
                gc(&*s, &ids(&live))?;
                n += 1;
            }
            Ok(())
        };
        let gcs = gcs();
        stop.store(true, Ordering::SeqCst);
        reader.join().expect("the reader ends").and(gcs)
    })
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome(open_readers(lab, model).and_then(|()| during_a_gc(lab, model)))
}
