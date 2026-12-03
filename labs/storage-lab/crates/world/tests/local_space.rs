//! The local files, the space limit and the damage. Each test runs with the
//! payload in RAM and on disk.

use lab_facade::*;
use lab_world::FaultWorld;
use std::sync::Arc;

fn worlds() -> [Arc<dyn World>; 2] {
    [false, true].map(|payload_on_disk| {
        let spec = WorldSpec {
            model: CrashModel::DirtyWindow,
            payload_on_disk,
            seed: 3,
        };
        FaultWorld::new(spec, None, None) as Arc<dyn World>
    })
}

#[track_caller]
fn fails<T: std::fmt::Debug>(r: Result<T>, kind: ErrorKind) {
    assert_eq!(r.unwrap_err().kind, kind);
}

fn next(w: &dyn World, space: Space, op: &'static str, fault: Fault) -> RuleId {
    let rule = FaultRule {
        space,
        op,
        fault,
        skip: 0,
        times: 1,
    };
    w.faults().unwrap().inject(rule).unwrap()
}

/// The whole file, or `None`.
fn file(w: &dyn World, name: &str) -> Option<Vec<u8>> {
    let l = w.local().unwrap();
    let len = match l.len(name) {
        Ok(n) => n as usize,
        Err(e) => {
            assert_eq!(e.kind, ErrorKind::NotFound);
            return None;
        }
    };
    let mut buf = vec![0xaa; len + 1];
    assert_eq!(l.read_at(name, 0, &mut buf).unwrap(), len);
    buf.truncate(len);
    Some(buf)
}

fn names_of(w: &dyn World) -> Vec<String> {
    let l = w.local().unwrap();
    let (mut all, mut after) = (Vec::new(), None);
    loop {
        let p = l.list("", after.as_deref(), 2).unwrap();
        all.extend(p.items);
        after = p.next;
        if after.is_none() {
            return all;
        }
    }
}

/// A file that a crash keeps.
fn make(w: &dyn World, name: &str, data: &[u8]) {
    let l = w.local().unwrap();
    l.create(name).unwrap();
    l.write_at(name, 0, data).unwrap();
    l.sync(name).unwrap();
    l.sync_dir().unwrap();
}

#[test]
fn a_new_name_needs_sync_dir() {
    for w in worlds() {
        let l = w.local().unwrap();
        l.create("a").unwrap();
        fails(l.create("a"), ErrorKind::AlreadyExists);
        l.write_at("a", 0, b"1").unwrap();
        l.sync("a").unwrap();
        w.crash();
        assert_eq!(file(&*w, "a"), None, "the bytes were synced, the name not");
        l.create("a").unwrap();
        l.write_at("a", 0, b"1").unwrap();
        l.sync_dir().unwrap();
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), b"", "the name was synced only");
    }
}

#[test]
fn bytes_since_the_last_sync_are_lost() {
    for w in worlds() {
        let l = w.local().unwrap();
        make(&*w, "a", b"0123456789");
        l.write_at("a", 3, b"xyz").unwrap();
        l.write_at("a", 12, b"end").unwrap();
        let now = b"012xyz6789\0\0end";
        assert_eq!(file(&*w, "a").unwrap(), now);
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), b"0123456789");
        l.write_at("a", 3, b"xyz").unwrap();
        l.write_at("a", 12, b"end").unwrap();
        l.sync("a").unwrap();
        l.write_at("a", 0, b"-").unwrap();
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), now);
    }
}

#[test]
fn a_failed_sync_marks_the_bytes_clean() {
    for w in worlds() {
        let l = w.local().unwrap();
        make(&*w, "a", b"0000000000");
        l.write_at("a", 0, b"lost").unwrap();
        l.write_at("a", 5, b"again").unwrap();
        let r = next(&*w, Space::Local, "sync", Fault::SyncFails);
        fails(l.sync("a"), ErrorKind::Io);
        assert_eq!(w.faults().unwrap().fired(r), 1);
        assert_eq!(file(&*w, "a").unwrap(), b"lost0again");
        l.write_at("a", 5, b"again").unwrap();
        l.sync("a").unwrap();
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), b"00000again");
        // The same for a name.
        l.create("n").unwrap();
        next(&*w, Space::Local, "sync_dir", Fault::SyncFails);
        fails(l.sync_dir(), ErrorKind::Io);
        l.sync_dir().unwrap();
        w.crash();
        assert_eq!(names_of(&*w), ["a"]);
    }
}

#[test]
fn a_removal_is_durable_at_once() {
    for w in worlds() {
        let l = w.local().unwrap();
        make(&*w, "a", b"1");
        l.remove("a").unwrap();
        fails(l.remove("a"), ErrorKind::NotFound);
        w.crash();
        assert_eq!(file(&*w, "a"), None);
        // A file of the same name that came later is a new file.
        make(&*w, "a", b"1");
        l.remove("a").unwrap();
        l.create("a").unwrap();
        l.write_at("a", 0, b"new").unwrap();
        l.sync("a").unwrap();
        w.crash();
        assert_eq!(file(&*w, "a"), None);
        // A renamed file that is removed does not come back.
        make(&*w, "a", b"1");
        l.rename("a", "b").unwrap();
        l.remove("b").unwrap();
        w.crash();
        assert!(names_of(&*w).is_empty());
    }
}

#[test]
fn a_rename_with_no_sync_dir_goes_back_whole() {
    for w in worlds() {
        let l = w.local().unwrap();
        make(&*w, "a", b"new");
        make(&*w, "b", b"old");
        l.rename("a", "b").unwrap();
        assert_eq!(names_of(&*w), ["b"]);
        assert_eq!(file(&*w, "b").unwrap(), b"new");
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), b"new");
        assert_eq!(file(&*w, "b").unwrap(), b"old");
        l.rename("a", "b").unwrap();
        l.sync_dir().unwrap();
        w.crash();
        assert_eq!(names_of(&*w), ["b"]);
        assert_eq!(file(&*w, "b").unwrap(), b"new");
        l.rename("b", "b").unwrap();
        assert_eq!(file(&*w, "b").unwrap(), b"new");
        fails(l.rename("a", "b"), ErrorKind::NotFound);
    }
}

#[test]
fn a_rename_chain_keeps_one_name_per_file() {
    for w in worlds() {
        let l = w.local().unwrap();
        make(&*w, "a", b"1");
        l.rename("a", "b").unwrap();
        l.create("a").unwrap();
        l.rename("b", "c").unwrap();
        l.sync_dir().unwrap();
        w.crash();
        assert_eq!(names_of(&*w), ["a", "c"]);
        assert_eq!(file(&*w, "c").unwrap(), b"1");
        assert_eq!(file(&*w, "a").unwrap(), b"");
    }
}

#[test]
fn a_punch_reads_as_zeros_and_keeps_the_length() {
    for w in worlds() {
        let l = w.local().unwrap();
        make(&*w, "a", b"0123456789");
        l.punch("a", 2, 3).unwrap();
        l.punch("a", 8, 100).unwrap();
        l.punch("a", 100, 1).unwrap();
        let now = b"01\0\0\x00567\0\0";
        assert_eq!(file(&*w, "a").unwrap(), now);
        assert_eq!(l.len("a").unwrap(), 10);
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), b"0123456789");
        l.punch("a", 2, 3).unwrap();
        l.punch("a", 8, 100).unwrap();
        l.sync("a").unwrap();
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), now);
    }
}

#[test]
fn a_cut_then_a_growth_reads_as_zeros() {
    for w in worlds() {
        let l = w.local().unwrap();
        make(&*w, "a", b"0123456789");
        l.set_len("a", 4).unwrap();
        l.set_len("a", 8).unwrap();
        assert_eq!(file(&*w, "a").unwrap(), b"0123\0\0\0\0");
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), b"0123456789");
        l.set_len("a", 4).unwrap();
        l.set_len("a", 8).unwrap();
        l.sync("a").unwrap();
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), b"0123\0\0\0\0");
        l.set_len("a", 1).unwrap();
        l.sync("a").unwrap();
        w.crash();
        assert_eq!(file(&*w, "a").unwrap(), b"0");
    }
}

#[test]
fn a_torn_write_shows_a_prefix_of_the_write() {
    for w in worlds() {
        let l = w.local().unwrap();
        make(&*w, "a", &[b'.'; 100]);
        let r = next(&*w, Space::Local, "write_at", Fault::TornWrite);
        l.write_at("a", 10, &[b'x'; 50]).unwrap();
        assert_eq!(w.faults().unwrap().fired(r), 1);
        assert_eq!(&file(&*w, "a").unwrap()[10..60], &[b'x'; 50]);
        w.crash();
        let got = file(&*w, "a").unwrap();
        let n = got.iter().filter(|b| **b == b'x').count();
        assert!(n < 50);
        let mut want = [b'.'; 100];
        want[10..10 + n].fill(b'x');
        assert_eq!(got, want);
    }
}

/// Many random changes give the same bytes as a plain vector, before and
/// after a crash.
#[test]
fn random_changes_agree_with_a_simple_model() {
    for w in worlds() {
        let l = w.local().unwrap();
        let mut rng = Rng::new(5);
        let (mut now, mut saved) = (Vec::new(), Vec::new());
        make(&*w, "a", b"");
        for i in 0..3000 {
            let off = rng.below(500) as usize;
            let mut data = vec![0; 1 + rng.below(60) as usize];
            match rng.below(20) {
                0 => {
                    l.set_len("a", off as u64).unwrap();
                    now.resize(off, 0);
                }
                1..4 => {
                    l.punch("a", off as u64, data.len() as u64).unwrap();
                    let end = (off + data.len()).min(now.len());
                    now[off.min(end)..end].fill(0);
                }
                4 => {
                    l.sync("a").unwrap();
                    saved = now.clone();
                }
                5 => {
                    w.crash();
                    now = saved.clone();
                }
                _ => {
                    rng.fill(&mut data);
                    l.write_at("a", off as u64, &data).unwrap();
                    now.resize(now.len().max(off + data.len()), 0);
                    now[off..off + data.len()].copy_from_slice(&data);
                }
            }
            assert_eq!(file(&*w, "a").unwrap(), now, "change {i}");
            let mut part = vec![0; data.len()];
            let n = l.read_at("a", off as u64, &mut part).unwrap();
            assert_eq!(part[..n], now[off.min(now.len())..][..n]);
        }
    }
}

#[test]
fn missing_files_and_far_ranges_are_errors() {
    for w in worlds() {
        let l = w.local().unwrap();
        fails(l.write_at("a", 0, b"1"), ErrorKind::NotFound);
        fails(l.read_at("a", 0, &mut [0]), ErrorKind::NotFound);
        fails(l.set_len("a", 0), ErrorKind::NotFound);
        fails(l.sync("a"), ErrorKind::NotFound);
        fails(l.punch("a", 0, 1), ErrorKind::NotFound);
        l.create("a").unwrap();
        fails(l.write_at("a", u64::MAX, b"12"), ErrorKind::Io);
        assert_eq!(l.read_at("a", u64::MAX, &mut [0; 2]).unwrap(), 0);
        let b = w.blobs().unwrap();
        b.put("b", b"1", PutCond::Always).unwrap();
        assert_eq!(b.get_range("b", u64::MAX, &mut [0; 2]).unwrap(), 0);
    }
}

#[test]
fn the_local_list_has_pages() {
    for w in worlds() {
        let l = w.local().unwrap();
        for n in ["b2", "a1", "a3", "a2"] {
            l.create(n).unwrap();
        }
        let p = l.list("a", None, 2).unwrap();
        assert_eq!(p.items, ["a1", "a2"]);
        l.remove("a2").unwrap();
        let p = l.list("a", p.next.as_deref(), 2).unwrap();
        assert_eq!((p.items, p.next), (vec!["a3".to_string()], None));
        w.faults().unwrap().set_list_page(1).unwrap();
        assert_eq!(l.list("", None, 9).unwrap().items, ["a1"]);
        assert_eq!(w.faults().unwrap().names(Space::Local), ["a1", "a3", "b2"]);
    }
}

#[test]
fn past_the_space_limit_nothing_is_written() {
    for w in worlds() {
        let (b, l, f) = (w.blobs().unwrap(), w.local().unwrap(), w.faults().unwrap());
        make(&*w, "a", b"0123456789");
        f.set_space_left(Some(5)).unwrap();
        fails(b.put("b", b"123456", PutCond::Always), ErrorKind::NoSpace);
        fails(
            w.refs().unwrap().cas("r", None, &[0; 6]),
            ErrorKind::NoSpace,
        );
        fails(w.log().unwrap().append(&[0; 6]), ErrorKind::NoSpace);
        fails(l.write_at("a", 8, b"12345678"), ErrorKind::NoSpace);
        fails(l.set_len("a", 16), ErrorKind::NoSpace);
        let u = b.upload_begin("u").unwrap();
        fails(b.upload_part(&u, 1, &[0; 6]), ErrorKind::NoSpace);
        assert!(b.head("b").unwrap().is_none());
        assert!(w.refs().unwrap().get("r").unwrap().is_none());
        assert_eq!(file(&*w, "a").unwrap(), b"0123456789");
        // Only a growth needs space.
        l.write_at("a", 0, b"abcdefghij").unwrap();
        l.write_at("a", 5, b"-----+++").unwrap();
        b.put("b", b"12", PutCond::Always).unwrap();
        fails(b.put("b", b"1", PutCond::Always), ErrorKind::NoSpace);
        b.put("b", b"", PutCond::Always).unwrap();
        f.set_space_left(None).unwrap();
        b.put("b", b"123456", PutCond::Always).unwrap();
        f.set_space_left(Some(0)).unwrap();
        fails(b.put("b", b"1", PutCond::Always), ErrorKind::NoSpace);
        f.clear();
        b.put("b", b"1", PutCond::Always).unwrap();
        // A put whose condition does not hold uses no space.
        f.set_space_left(Some(1)).unwrap();
        fails(
            b.put("b", b"1", PutCond::IfAbsent),
            ErrorKind::AlreadyExists,
        );
        b.put("c", b"1", PutCond::IfAbsent).unwrap();
    }
}

#[test]
fn damage_flips_one_byte_now_and_for_good() {
    for w in worlds() {
        let (b, r, l, f) = (
            w.blobs().unwrap(),
            w.refs().unwrap(),
            w.log().unwrap(),
            w.faults().unwrap(),
        );
        let data = [7u8; 20];
        b.put("a", &data, PutCond::Always).unwrap();
        r.cas("a", None, &data).unwrap();
        l.append(b"first").unwrap();
        l.append(&data).unwrap();
        make(&*w, "a", &data);
        b.sync().unwrap();
        r.sync().unwrap();
        l.sync().unwrap();
        // A copy of the blob does not change with it.
        let u = b.upload_begin("copy").unwrap();
        let v = b.upload_copy_part(&u, 1, "a", 0, 20).unwrap();
        b.upload_complete(&u, &[(1, v)], PutCond::Always).unwrap();

        let rec = f.names(Space::Log)[1].clone();
        f.damage(Space::Blob, "a", 5).unwrap();
        f.damage(Space::Ref, "a", 5).unwrap();
        f.damage(Space::Local, "a", 5).unwrap();
        f.damage(Space::Log, &rec, 5).unwrap();
        fails(f.damage(Space::Blob, "a", 20), ErrorKind::Io);
        fails(f.damage(Space::Blob, "none", 0), ErrorKind::NotFound);
        fails(f.damage(Space::Log, "9", 0), ErrorKind::NotFound);
        fails(f.damage(Space::Log, "x", 0), ErrorKind::NotFound);
        fails(f.damage(Space::Kv, "a", 0), ErrorKind::Unsupported);

        let mut bad = data;
        bad[5] ^= 0xff;
        let mut buf = [0; 20];
        b.get_range("copy", 0, &mut buf).unwrap();
        assert_eq!(buf, data);
        for _ in 0..2 {
            b.get_range("a", 0, &mut buf).unwrap();
            assert_eq!(buf, bad);
            assert_eq!(r.get("a").unwrap().unwrap().0, bad);
            assert_eq!(file(&*w, "a").unwrap(), bad);
            let mut recs = Vec::new();
            let mut sink = |_, d: &[u8]| {
                recs.push(d.to_vec());
                Ok(true)
            };
            l.read(Lsn(0), &mut sink).unwrap();
            assert_eq!(recs, [b"first".to_vec(), bad.to_vec()]);
            w.crash();
        }
    }
}

#[test]
fn one_crash_covers_the_four_spaces() {
    for w in worlds() {
        let (b, r, l) = (w.blobs().unwrap(), w.refs().unwrap(), w.log().unwrap());
        let fill = |tag: &str| {
            b.put(tag, b"1", PutCond::Always).unwrap();
            r.cas(tag, None, b"1").unwrap();
            l.append(tag.as_bytes()).unwrap();
            w.local().unwrap().create(tag).unwrap();
        };
        fill("kept");
        b.sync().unwrap();
        r.sync().unwrap();
        l.sync().unwrap();
        w.local().unwrap().sync_dir().unwrap();
        fill("lost");
        w.crash();
        let f = w.faults().unwrap();
        assert_eq!(f.names(Space::Blob), ["kept"]);
        assert_eq!(f.names(Space::Ref), ["kept"]);
        assert_eq!(f.names(Space::Local), ["kept"]);
        assert_eq!(f.names(Space::Log), ["00000000000000000000"]);
    }
}

#[test]
fn an_armed_crash_stops_the_local_calls_too() {
    for w in worlds() {
        let (l, f) = (w.local().unwrap(), w.faults().unwrap());
        l.create("a").unwrap();
        f.crash_at_step(Some(1));
        fails(l.write_at("a", 0, b"1"), ErrorKind::Crashed);
        fails(l.len("a"), ErrorKind::Crashed);
        fails(l.sync_dir(), ErrorKind::Crashed);
        w.crash();
        assert!(names_of(&*w).is_empty());
    }
}

#[test]
fn the_local_faults_give_their_kinds() {
    for w in worlds() {
        let l = w.local().unwrap();
        make(&*w, "a", &[1; 9]);
        next(&*w, Space::Local, "write_at", Fault::NoSpace);
        fails(l.write_at("a", 0, b"1"), ErrorKind::NoSpace);
        next(&*w, Space::Local, "remove", Fault::Transient);
        fails(l.remove("a"), ErrorKind::Transient);
        next(&*w, Space::Local, "punch", Fault::TimedOut);
        fails(l.punch("a", 0, 9), ErrorKind::TimedOut);
        next(&*w, Space::Local, "read_at", Fault::CorruptRead);
        let mut buf = [0; 9];
        l.read_at("a", 0, &mut buf).unwrap();
        assert_eq!(buf.iter().filter(|b| **b != 1).count(), 1);
        assert_eq!(file(&*w, "a").unwrap(), [1; 9]);
        let f = w.faults().unwrap();
        assert!(f.supports(Space::Local, Fault::TornWrite));
        assert!(!f.supports(Space::Local, Fault::LostResponse));
        let m = w.meter().snapshot();
        assert_eq!(m[names::WRITE_BYTES], 9);
        assert_eq!(m[names::SYNCS], 2);
    }
}
