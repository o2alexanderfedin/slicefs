//! A deleted tag or branch leaves a tombstone. The collector removes it when
//! (a) each writer that lived when it first saw it has ended, and (b) the grace
//! time has passed on its own clock. Then the name is free again.

use std::sync::Arc;
use std::time::Duration;
use storage_engine::conformance::model::{Shared, check_end, options, store};
use storage_engine::conformance::sim::{Fate, Host, Sim};
use storage_engine::conformance::{TestRefs, blob};
use storage_engine::{CollectOptions, Error, Reader, Store, Writer, collect};

const S: Duration = Duration::from_secs(1);

fn grace() -> CollectOptions {
    CollectOptions {
        tombstone_grace: 100 * S,
        ..options()
    }
}

/// Collects again and again for so long.
fn collect_for(s: &Store, seconds: u32) {
    let start = s.clock.now();
    while s.clock.now() - start < seconds * S {
        match collect(s, &TestRefs, &grace()) {
            Ok(_) | Err(Error::CollectorBusy) => {}
            Err(e) => panic!("{e}"),
        }
        s.clock.sleep(5 * S);
    }
}

fn publish(s: &Store, name: &str, n: u64) -> storage_engine::Result<()> {
    let w = Writer::open(s)?;
    let root = w.put(&blob(n))?;
    let done = w.publish(name, root, 0, b"");
    w.close()?;
    done.map(drop)
}

fn reads(s: &Store, name: &str, n: u64) {
    let r = Reader::open_tag(s, name, false).unwrap();
    assert_eq!(r.get(&r.commit().root).unwrap(), blob(n), "{name}");
}

/// After the grace a deleted tag and a deleted branch can be made again.
#[test]
fn a_deleted_name_is_free_after_the_grace() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    let s = store(&sim.outside());
    publish(&s, "t", 1).unwrap();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    w.commit(w.put(&blob(2)).unwrap(), 0, b"").unwrap();
    w.close().unwrap();
    s.delete_tag("t").unwrap();
    s.delete_branch("b").unwrap();
    sim.run(vec![Box::new(|h: Arc<Host>| collect_for(&store(&h), 200))]);
    publish(&s, "t", 3).unwrap();
    reads(&s, "t", 3);
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    assert!(w.head().is_none());
    w.close().unwrap();
    assert!(check_end(&sim, &Shared::default()).is_empty());
}

/// Before the grace the name stays taken.
#[test]
fn a_deleted_name_stays_taken_before_the_grace() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    let s = store(&sim.outside());
    publish(&s, "t", 1).unwrap();
    s.delete_tag("t").unwrap();
    sim.run(vec![Box::new(|h: Arc<Host>| collect_for(&store(&h), 50))]);
    assert!(matches!(publish(&s, "t", 3), Err(Error::NameTaken)));
}

/// A live writer made the tag with its second try, and its first try is still
/// on its way. The tag is deleted. The tombstone stays while that writer lives,
/// so the late first try cannot bring the old tag back (condition a).
#[test]
fn a_late_create_of_a_live_writer() {
    let mut first = true;
    let sim = Sim::new(1, move |c, _| match (c.actor, c.op, c.key) {
        (0, "swap", "name/t") if std::mem::take(&mut first) => Fate::Late(300 * S),
        _ => Fate::Go,
    });
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open(&s).unwrap();
            let root = w.put(&blob(1)).unwrap();
            w.publish("t", root, 0, b"").unwrap();
            for _ in 0..400 {
                s.clock.sleep(S);
                w.renew().unwrap();
            }
            w.close().unwrap();
        }),
        Box::new(|h| {
            let s = store(&h);
            s.clock.sleep(10 * S);
            s.delete_tag("t").unwrap();
            collect_for(&s, 450);
        }),
    ]);
    let s = store(&sim.outside());
    assert!(matches!(s.tag("t"), Err(Error::NotFound)));
    assert!(check_end(&sim, &Shared::default()).is_empty());
}

/// The same with a writer that is dead: its late create can land after the
/// grace and bring the tag back with no data. This is the risk that the grace
/// bounds, see the doc.
#[test]
fn a_late_create_after_the_grace_is_the_known_risk() {
    let mut first = true;
    let sim = Sim::new(1, move |c, _| match (c.actor, c.op, c.key) {
        (0, "swap", "name/t") if std::mem::take(&mut first) => Fate::KillLate(400 * S),
        _ => Fate::Go,
    });
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open(&s).unwrap();
            let root = w.put(&blob(1)).unwrap();
            w.publish("t", root, 0, b"").unwrap_err();
        }),
        Box::new(|h| {
            let s = store(&h);
            // The collector makes the tag for the dead writer.
            collect_for(&s, 80);
            s.delete_tag("t").unwrap();
            collect_for(&s, 200);
            assert!(matches!(s.tag("t"), Err(Error::NotFound)));
            // Before the late request lands the name is free.
            publish(&s, "u", 5).unwrap();
            s.clock.sleep(200 * S);
        }),
    ]);
    let s = store(&sim.outside());
    assert!(s.tag("t").is_ok(), "the late create landed");
    // The pack list of the commit is gone too (D-10): the open or the read
    // is damage.
    match Reader::open_tag(&s, "t", false) {
        Ok(r) => assert!(matches!(r.get(&r.commit().root), Err(Error::Corrupt(_)))),
        Err(e) => assert!(matches!(e, Error::Corrupt(_)), "{e:?}"),
    }
}

/// A writer stalls before it starts to publish a tag of a name that is deleted.
/// The collector ends it, removes the tombstone, and another writer makes the
/// name. The stalled one wakes and publishes nothing.
#[test]
fn a_stalled_writer_from_before_the_delete() {
    let sim = Sim::new(1, |c, _| match (c.actor, c.op) {
        (0, "swap") if c.key.starts_with("lease/") && c.number > 3 => Fate::Stall(400 * S),
        _ => Fate::Go,
    });
    let s = store(&sim.outside());
    publish(&s, "t", 1).unwrap();
    s.delete_tag("t").unwrap();
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open(&s).unwrap();
            let root = w.put(&blob(2)).unwrap();
            assert!(matches!(
                w.publish("t", root, 0, b""),
                Err(Error::LeaseLost)
            ));
        }),
        Box::new(|h| {
            let s = store(&h);
            collect_for(&s, 300);
            publish(&s, "t", 3).unwrap();
        }),
    ]);
    let s = store(&sim.outside());
    reads(&s, "t", 3);
    assert!(check_end(&sim, &Shared::default()).is_empty());
}

/// A collector stalls just before it removes a tombstone. Another one removes
/// it, and the name is made again. The first one wakes up: its removal is of an
/// old version and changes nothing.
#[test]
fn a_removal_that_comes_late() {
    let mut first = true;
    let sim = Sim::new(1, move |c, _| match (c.actor, c.op, c.key) {
        (0, "remove", "name/t") if std::mem::take(&mut first) => Fate::Stall(400 * S),
        _ => Fate::Go,
    });
    let s = store(&sim.outside());
    publish(&s, "t", 1).unwrap();
    s.delete_tag("t").unwrap();
    sim.run(vec![
        Box::new(|h: Arc<Host>| collect_for(&store(&h), 150)),
        Box::new(|h| {
            let s = store(&h);
            s.clock.sleep(110 * S);
            // This collector counts the grace again on its own clock. It makes
            // the name again before the stalled removal lands.
            let start = s.clock.now();
            while matches!(publish(&s, "t", 3), Err(Error::NameTaken)) {
                assert!(s.clock.now() - start < 350 * S, "never free");
                collect_for(&s, 10);
            }
            assert!(s.clock.now() < 450 * S, "the removal landed first");
            s.clock.sleep(200 * S);
        }),
    ]);
    let s = store(&sim.outside());
    reads(&s, "t", 3);
}
