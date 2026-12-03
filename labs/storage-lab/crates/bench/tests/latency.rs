//! The world with an injected latency, and a candidate that does not offer a
//! call.

use lab_bench::cli;
use lab_bench::latency::LatencyWorld;
use lab_facade::{
    Candidate, CrashModel, ErrorKind, Lsn, OpenMode, PutCond, Result, Session, StoreError, World,
    WorldSpec,
};
use lab_stub::Stub;
use lab_world::FaultWorld;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn mem() -> Arc<dyn World> {
    let spec = WorldSpec {
        model: CrashModel::AckDurable,
        payload_on_disk: false,
        seed: 1,
    };
    let world: Arc<dyn World> = FaultWorld::new(spec, None, None);
    world
}

/// Ten requests.
fn requests(w: &dyn World) {
    let (blobs, refs) = (w.blobs().unwrap(), w.refs().unwrap());
    for key in ["a", "b", "c"] {
        blobs.put(key, b"data", PutCond::Always).unwrap();
    }
    blobs.head("a").unwrap();
    blobs.get_range("a", 0, &mut [0; 2]).unwrap();
    blobs.list("", None, 10).unwrap();
    blobs.delete(&["a", "b"]).unwrap();
    refs.cas("r", None, b"1").unwrap();
    refs.get("r").unwrap();
    refs.get("s").unwrap();
}

#[test]
fn latency_is_added_to_each_request_and_changes_no_counter() {
    let plain = mem();
    requests(&*plain);
    let slow = LatencyWorld::new(mem(), Duration::from_millis(2));
    let start = Instant::now();
    requests(&*slow);
    assert!(start.elapsed() >= Duration::from_millis(20));
    assert_eq!(slow.waits(), 10);
    assert_eq!(slow.meter().snapshot(), plain.meter().snapshot());
}

#[test]
fn latency_is_not_added_to_log_calls_and_syncs() {
    // A wait here would hold the test for a long time.
    let w = LatencyWorld::new(mem(), Duration::from_secs(3600));
    let log = w.log().unwrap();
    log.append(b"rec").unwrap();
    log.sync().unwrap();
    log.read(Lsn(0), &mut |_, _| Ok(true)).unwrap();
    w.blobs().unwrap().limits();
    w.blobs().unwrap().sync().unwrap();
    w.refs().unwrap().sync().unwrap();
    assert!(w.faults().unwrap().steps() > 0);
    w.crash();
    assert_eq!(w.waits(), 0);
}

#[test]
fn latency_passes_uploads_on() {
    let w = LatencyWorld::new(mem(), Duration::ZERO);
    let begin = |w: &dyn World| {
        let got = w.blobs().unwrap().upload_begin("k");
        got.map_err(|e| e.kind).err()
    };
    assert_eq!(begin(&*w), begin(&*mem()));
    assert_eq!(w.waits(), 1);
}

/// A candidate with no Writer.
struct NoWriter;

impl Candidate for NoWriter {
    fn name(&self) -> &'static str {
        "no-writer"
    }

    fn open(&self, world: &Arc<dyn World>, mode: OpenMode) -> Result<Arc<dyn Session>> {
        match mode {
            OpenMode::Reader => Stub::default().open(world, mode),
            OpenMode::Writer => Err(StoreError::new(ErrorKind::Unsupported, "no-writer.open")),
        }
    }
}

#[test]
fn a_workload_that_meets_unsupported_says_so() {
    for workload in ["w1", "w2", "w3", "w4-full", "w4-online", "n1", "d3", "w5"] {
        let line = format!(
            "lab-bench run --candidate no-writer --backend mem --model ack --scale smoke --workload {workload}"
        );
        let mut out = Vec::new();
        let code = cli::run_from(
            line.split(' ').map(Into::into).collect(),
            &[Box::new(NoWriter)],
            &[cli::mem_world()],
            &mut out,
        );
        assert_eq!(code, 3, "{workload}");
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.lines().last(), Some("status=unsupported"), "{text}");
    }
}
