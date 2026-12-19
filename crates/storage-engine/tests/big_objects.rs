//! Objects up to 16 MiB, in packs of up to 64 MiB: the sizes that follow the
//! chunk profile (owner order of 2026-12-04).

use object_core::hash::{Blake3_256, ObjectHasher, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant};
use storage::SharedDir;
use storage::mem_shared::MemShared;
use storage_engine::conformance::{TestRefs, node, read_all};
use storage_engine::{CollectOptions, Error, ObjectId, Reader, Store, Tuning, Writer, collect};

const MIB: usize = 1 << 20;

/// `len` bytes that depend on `n`. An even `n` gives bytes that do not
/// compress, an odd `n` gives bytes that do (their stored size is small).
fn big(n: u64, len: usize) -> Vec<u8> {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = vec![0u8; len];
    if n % 2 == 1 {
        for (i, b) in out.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        out[..8].copy_from_slice(&n.to_le_bytes());
        return out;
    }
    for chunk in out.chunks_mut(8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        chunk.copy_from_slice(&x.to_le_bytes()[..chunk.len()]);
    }
    out
}

fn store(m: &Arc<MemShared>, t: Tuning, hasher: &'static dyn ObjectHasher) -> Store {
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    s.t = t;
    s.hasher = hasher;
    s
}

/// The tuning for chunks of 16 MiB, with no object in a pack of its own
/// (`large_object_min` above each object): these tests are about big objects
/// in a pack that they share. `tiers.rs` tests the packs of one object.
fn shared_packs() -> Tuning {
    Tuning {
        large_object_min: Tuning::MAX_OBJECT_LIMIT + 1,
        ..Tuning::for_chunk_max(16 << 20)
    }
}

/// Waits until the test backend has `n` parked pack writes.
fn wait_held(m: &MemShared, n: usize) {
    let end = Instant::now() + Duration::from_secs(30);
    while m.held_writes() != n {
        assert!(Instant::now() < end, "held writes: {}", m.held_writes());
        // real time: event poll: the held count of the test backend (no event; storage is out of Phase 45 scope)
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Four objects of 16 MiB that do not compress fill a pack of 64 MiB (three
/// fit, with the table and the tail), a fifth and a sixth (that does compress)
/// are in the next pack. Each one reads from the open
/// pack, from a pack that waits for its upload, from the backend and from a
/// reader that opens later.
fn round_trip(hasher: &'static dyn ObjectHasher) {
    let m = Arc::new(MemShared::new());
    let t = shared_packs();
    assert_eq!((t.max_object, t.pack_bytes), (16 * MIB, 64 * MIB));
    let s = store(&m, t, hasher);
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let data: Vec<Vec<u8>> = [0, 2, 4, 6, 8, 1].map(|n| big(n, 16 * MIB)).to_vec();
    let mut ids: Vec<ObjectId> = Vec::new();
    m.hold_writes(true);
    std::thread::scope(|sc| {
        // The fourth object fills the first pack, and its upload waits.
        let a = sc.spawn(|| {
            data[..4]
                .iter()
                .map(|d| w.put(d).unwrap())
                .collect::<Vec<_>>()
        });
        wait_held(&m, 1);
        let fifth = w.put(&data[4]).unwrap();
        let sixth = w.put(&data[5]).unwrap();
        // The first three are in the pack that waits, the last three in the open one.
        for (d, id) in data[3..].iter().zip([s.object_id(&data[3]), fifth, sixth]) {
            assert_eq!(&w.get(&id).unwrap(), d, "from the open pack");
        }
        for d in &data[..3] {
            let id = s.object_id(d);
            assert_eq!(&w.get(&id).unwrap(), d, "from the pack that waits");
        }
        let got = w
            .get_many(&data.iter().map(|d| s.object_id(d)).collect::<Vec<_>>())
            .unwrap();
        assert!(got == data, "all six in one call");
        m.hold_writes(false);
        ids.extend(a.join().unwrap());
        ids.extend([fifth, sixth]);
    });
    for (d, id) in data.iter().zip(&ids) {
        assert_eq!(id.tag(), hasher.tag());
        assert_eq!(*id, hasher.id(d));
    }
    w.flush().unwrap();
    for (d, id) in data.iter().zip(&ids) {
        assert_eq!(&w.get(id).unwrap(), d, "after the flush");
    }
    let refs: Vec<_> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.commit(root, 1, b"").unwrap();
    w.close().unwrap();
    let r = Reader::open_branch(&s, "b", false).unwrap();
    for (d, id) in data.iter().zip(&ids) {
        assert_eq!(&r.get(id).unwrap(), d, "from a reader");
    }
    assert_eq!(read_all(&r).unwrap(), 7);
}

#[test]
fn a_16mib_object_round_trip() {
    round_trip(&Blake3_256);
}

#[test]
fn a_16mib_object_round_trip_sha256() {
    round_trip(&Sha256);
}

/// The first put of a writer refuses a Tuning that cannot hold its objects.
#[test]
fn a_tuning_that_cannot_hold_its_object_is_refused() {
    let cases = [
        (
            "above the limit",
            Tuning {
                max_object: 17 * MIB,
                pack_bytes: 64 * MIB,
                ..Tuning::default()
            },
            "17825792",
        ),
        (
            "a pack above the backend",
            Tuning {
                max_object: 16 * MIB,
                pack_bytes: 128 * MIB,
                ..Tuning::default()
            },
            "134217728",
        ),
        (
            "an object that does not fit its pack",
            Tuning {
                max_object: 16 * MIB,
                pack_bytes: 8 * MIB,
                ..Tuning::default()
            },
            "8388608",
        ),
    ];
    for (what, t, number) in cases {
        let m = Arc::new(MemShared::new());
        let s = store(&m, t, &Blake3_256);
        let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
        for data in [&b"small"[..], &big(0, 2 * MIB)] {
            match w.put(data) {
                Err(Error::BadInput(text)) => {
                    assert!(text.contains(number), "{what}: {text}");
                }
                other => panic!("{what}: {other:?}"),
            }
        }
        assert!(matches!(w.put_node(b"x", &[]), Err(Error::BadInput(_))));
    }
    // The edges are no error: 16 MiB in a pack of 64 MiB, and the least pack
    // that holds one object of 1 MiB with its table entry and its tail.
    for t in [
        Tuning::for_chunk_max(16 << 20),
        Tuning {
            pack_bytes: MIB + 1024,
            ..Tuning::default()
        },
    ] {
        let m = Arc::new(MemShared::new());
        let w = Writer::open_branch(&store(&m, t, &Blake3_256), "b", &mut |_, _| Ok(())).unwrap();
        let data = big(0, MIB);
        let id = w.put(&data).unwrap();
        assert_eq!(w.get(&id).unwrap(), data);
    }
}

/// The large slots of a writer come from the 32 MiB budget and the max
/// object (owner answer of 2026-12-19, #709): `max(2, budget / max_object)`.
/// An explicit `large_seals_in_flight` wins.
#[test]
fn large_slots_follow_the_byte_budget() {
    assert_eq!(Tuning::default().large_seal_bytes_in_flight, 32 * MIB);
    assert_eq!(Tuning::default().large_seals_in_flight, None);
    // The default sizes: max_object 1 MiB.
    assert_eq!(Tuning::default().large_slots(), 32);
    for (chunk, slots) in [(64 << 10, 32), (MIB, 32), (4 * MIB, 8), (12 * MIB, 2), (16 * MIB, 2)] {
        let t = Tuning::for_chunk_max(chunk as u32);
        assert_eq!(t.large_slots(), slots, "max chunk {chunk}");
        // The object bytes of the slots stay in the budget.
        assert!(t.large_slots() * t.max_object <= t.large_seal_bytes_in_flight, "max chunk {chunk}");
    }
    // The override wins, also when it is the old default 2 or above the budget.
    for n in [1, 2, 3, 64] {
        let t = Tuning { large_seals_in_flight: Some(n), ..Tuning::for_chunk_max(4 << 20) };
        assert_eq!(t.large_slots(), n);
    }
    // A bigger budget gives more slots; a budget below two objects gives 2.
    let more = Tuning { large_seal_bytes_in_flight: 64 * MIB, ..Tuning::for_chunk_max(4 << 20) };
    assert_eq!(more.large_slots(), 16);
    let less = Tuning { large_seal_bytes_in_flight: MIB, ..Tuning::for_chunk_max(4 << 20) };
    assert_eq!(less.large_slots(), 2);
}

/// What `for_chunk_max` gives.
#[test]
fn for_chunk_max_follows_the_chunk() {
    let small = Tuning::for_chunk_max(64 << 10);
    assert_eq!((small.max_object, small.pack_bytes), (MIB, 32 * MIB));
    let mid = Tuning::for_chunk_max(12 << 20);
    assert_eq!((mid.max_object, mid.pack_bytes), (12 * MIB, 48 * MIB));
    let big = Tuning::for_chunk_max(16 << 20);
    assert_eq!((big.max_object, big.pack_bytes), (16 * MIB, 64 * MIB));
    assert_eq!(big.seals_in_flight, 2);
    assert_eq!(big.large_seals_in_flight, None, "no override by default");
    assert_eq!(big.large_slots(), 2, "32 MiB / 16 MiB");
    assert!(big.background_uploads, "on by default (plan 57-07, #709)");
    assert_eq!(small.large_slots(), Tuning::default().large_slots());
    assert_eq!(Tuning::MAX_OBJECT_LIMIT, 16 * MIB);
    // A chunk above the limit gives a Tuning that the first put refuses.
    let over = Tuning::for_chunk_max(u32::MAX);
    assert_eq!(over.pack_bytes, 64 * MIB);
    let m = Arc::new(MemShared::new());
    let w = Writer::open_branch(&store(&m, over, &Blake3_256), "b", &mut |_, _| Ok(())).unwrap();
    assert!(matches!(w.put(b"x"), Err(Error::BadInput(_))));
}

/// A read of one object that is bigger than `read_bytes` is one read of that
/// object. A read of many objects groups the small ones.
#[test]
fn an_object_larger_than_read_bytes_reads_whole() {
    let m = Arc::new(MemShared::new());
    let t = Tuning::for_chunk_max(16 << 20);
    assert!(t.read_bytes < (16 * MIB) as u64);
    let s = store(&m, t, &Blake3_256);
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let huge = big(0, 16 * MIB);
    let smalls: Vec<Vec<u8>> = (10..14).map(|n| big(n * 2, 4096)).collect();
    let mut ids = vec![w.put(&smalls[0]).unwrap(), w.put(&huge).unwrap()];
    for d in &smalls[1..] {
        ids.push(w.put(d).unwrap());
    }
    let tail_huge = big(2, 12 * MIB + 5);
    ids.push(w.put(&tail_huge).unwrap());
    let want: Vec<&[u8]> = vec![
        &smalls[0], &huge, &smalls[1], &smalls[2], &smalls[3], &tail_huge,
    ];
    let refs: Vec<_> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.commit(root, 1, b"").unwrap();
    w.close().unwrap();
    let r = Reader::open_branch(&s, "b", false).unwrap();
    // Alone.
    assert!(r.get(&ids[1]).unwrap() == huge);
    // With small objects, in the order of the ids and in another order.
    for order in [[0, 1, 2, 3, 4, 5], [5, 4, 3, 2, 1, 0], [1, 5, 0, 4, 2, 3]] {
        let asked: Vec<ObjectId> = order.iter().map(|i| ids[*i]).collect();
        let got = r.get_many(&asked).unwrap();
        for (g, i) in got.iter().zip(order) {
            assert!(g == want[i], "object {i}");
        }
    }
}

/// The collector copies the live objects of a pack, big ones too.
#[test]
fn a_collect_copies_big_objects() {
    let m = Arc::new(MemShared::new());
    let s = store(&m, shared_packs(), &Blake3_256);
    let w = Writer::open(&s).unwrap();
    // One pack: a dead object, two live ones (one compresses) and the node.
    let dead = big(100, 16 * MIB);
    let live = [big(102, 16 * MIB), big(103, 16 * MIB)];
    w.put(&dead).unwrap();
    let ids: Vec<_> = live.iter().map(|d| w.put(d).unwrap()).collect();
    let refs: Vec<_> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.publish("t", root, 1, b"").unwrap();
    w.close().unwrap();
    let o = CollectOptions {
        dead_one_of: u64::MAX,
        ..CollectOptions::default()
    };
    let mut copied = 0;
    for _ in 0..4 {
        copied += collect(&s, &TestRefs, &o).unwrap().copied;
    }
    assert!(copied >= 16 * MIB as u64, "copied {copied}");
    let r = Reader::open_tag(&s, "t", false).unwrap();
    for (d, id) in live.iter().zip(&ids) {
        assert!(&r.get(id).unwrap() == d, "a live object after the collect");
    }
    assert_eq!(read_all(&r).unwrap(), 3);
    // The dead one went with its old pack.
    let gone = r.get(&s.object_id(&dead));
    // A reader says Corrupt for an id that no pack of its index has.
    assert!(
        matches!(gone, Err(Error::Corrupt(_) | Error::Missing(_))),
        "the dead object is still there: {:?}",
        gone.map(|d| d.len())
    );
}

/// The resident memory of this process in bytes: on Linux its peak, else its
/// size now.
fn resident() -> u64 {
    let kib = if cfg!(target_os = "linux") {
        let text = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = text.lines().find_map(|l| l.strip_prefix("VmHWM:"));
        line.unwrap().trim().trim_end_matches(" kB").to_string()
    } else {
        let pid = std::process::id().to_string();
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &pid])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    kib.trim().parse::<u64>().unwrap() * 1024
}

/// Fills `buf` with bytes that depend on `n` and do not compress.
fn fill(n: u64, buf: &mut [u8]) {
    let mut x = n.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for chunk in buf.chunks_mut(8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        chunk.copy_from_slice(&x.to_le_bytes()[..chunk.len()]);
    }
}

/// Streams `total_mib` MiB of distinct objects of `chunk_mib` MiB through one
/// writer on a directory (one thread: at most one pack uploads while the next
/// one fills; each object is a large one-entry pack),
/// reads a quarter back in a random order, and checks the growth of
/// the memory of the process. The check is on Linux only. The process must
/// have no other test: use `in_own_process`. `background` sets
/// `Tuning::background_uploads` (on by default): the bound is the same both
/// ways, because a sealed large pack holds its slot until it is durable.
fn stream_and_read(chunk_mib: usize, total_mib: usize, background: bool) {
    let count = total_mib / chunk_mib;
    let dir = tempfile::tempdir().unwrap();
    let d = Arc::new(SharedDir::open(&dir.path().join("store")).unwrap());
    let mut s = Store::new(d.clone(), d, dir.path().join("scratch"));
    s.t = Tuning { background_uploads: background, ..Tuning::for_chunk_max((chunk_mib * MIB) as u32) };
    let (seals, large, pack, object) = (s.t.seals_in_flight, s.t.large_slots(), s.t.pack_bytes, s.t.max_object);
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    // The two buffers of the test are in the base, and so are the first
    // buffers of the writer.
    let (mut obj, mut want) = (vec![0u8; chunk_mib * MIB], vec![0u8; chunk_mib * MIB]);
    fill(u64::MAX, &mut obj);
    fill(u64::MAX, &mut want);
    let before = resident();
    let mut peak = before;
    let mut ids = Vec::with_capacity(count);
    for n in 0..count {
        fill(n as u64, &mut obj);
        ids.push(w.put(&obj).unwrap());
        peak = peak.max(resident());
    }
    w.flush().unwrap();
    peak = peak.max(resident());
    // A quarter of the objects, in an order that a seeded generator gives.
    let mut order: Vec<usize> = (0..count).collect();
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    for i in (1..order.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        order.swap(i, (x % (i as u64 + 1)) as usize);
    }
    for n in order.into_iter().take(count.div_ceil(4)) {
        fill(n as u64, &mut want);
        let got = w.get(&ids[n]).unwrap();
        assert!(got == want, "object {n}");
        drop(got);
        peak = peak.max(resident());
    }
    let grew = peak.saturating_sub(before);
    let (total, grew_mib) = (total_mib, grew >> 20);
    println!("BIGMEM total_mib={total} grew_mib={grew_mib}");
    if cfg!(target_os = "linux") {
        // The open pack, the packs of many objects that upload, the large
        // one-entry packs that upload (`large_slots()` buffers of
        // `max_object + ENTRY + TAIL` bytes), and one more pack for the
        // buffer that a read or a seal makes.
        let most = ((1 + seals) * pack + large * (object + 102) + pack) as u64;
        assert!(
            grew < most,
            "grew {grew_mib} MiB, the bound is {} MiB",
            most >> 20
        );
        // The owner's limit is on the whole process.
        assert!(
            peak < 512 << 20,
            "peak {} MiB, the owner's limit is 512",
            peak >> 20
        );
    }
    w.close().unwrap();
}

/// Runs the test again in a process of its own, so that the peak of memory
/// that the other tests make does not count. In the child it runs `f`.
fn in_own_process(name: &str, f: impl FnOnce()) {
    if std::env::var_os("BIGMEM_CHILD").is_some() {
        return f();
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--include-ignored"])
        .env("BIGMEM_CHILD", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let line = text.lines().find(|l| l.starts_with("BIGMEM"));
    println!("{}", line.expect("a BIGMEM line"));
}

/// The gate: 256 MiB of 16 MiB objects.
#[test]
fn big_objects_memory_256mib() {
    in_own_process("big_objects_memory_256mib", || stream_and_read(16, 256, Tuning::default().background_uploads));
}

/// The same bound for a profile with 4 MiB chunks (no 16 MiB chunks): 256 MiB
/// of 4 MiB objects.
#[test]
fn big_objects_memory_256mib_of_4mib_chunks() {
    in_own_process("big_objects_memory_256mib_of_4mib_chunks", || stream_and_read(4, 256, Tuning::default().background_uploads));
}

/// The bound of 4 MiB chunks with the upload threads of large packs on
/// (#709): the sealed packs in RAM stay at most `large_slots()`. The
/// default is on; this test keeps it on also if the default changes.
#[test]
fn big_objects_memory_256mib_of_4mib_chunks_background() {
    in_own_process("big_objects_memory_256mib_of_4mib_chunks_background", || stream_and_read(4, 256, true));
}

/// The same bound with the upload on the thread of the put (switch off).
#[test]
fn big_objects_memory_256mib_of_4mib_chunks_upload_on_put() {
    in_own_process("big_objects_memory_256mib_of_4mib_chunks_upload_on_put", || stream_and_read(4, 256, false));
}

/// The long run: 1 GiB of 16 MiB objects, 256 MiB read back.
#[test]
#[ignore = "long: see LONG-TESTS.md"]
fn big_objects_memory_1gib() {
    in_own_process("big_objects_memory_1gib", || stream_and_read(16, 1024, Tuning::default().background_uploads));
}
