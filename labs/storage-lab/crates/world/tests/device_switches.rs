//! The steps, the crash, the faults and the holds of the world reach a
//! device that the world was given.

use lab_facade::*;
use lab_world::FaultWorld;
use std::sync::{Arc, Mutex};

/// A device with one zone and no program: the zone now and the durable one.
#[derive(Default)]
struct Dev(Mutex<[Vec<u8>; 2]>);

impl Device for Dev {
    fn info(&self) -> DeviceInfo {
        DeviceInfo {
            slm_bytes: 1,
            max_transfer_bytes: 99,
            max_ranges: 1,
            max_range_sets: 1,
            max_active: 1,
            max_param_bytes: 1,
            zones: 1,
            zone_bytes: 99,
        }
    }
    fn programs(&self) -> Vec<DevOp> {
        Vec::new()
    }
    fn activate(&self, _op: DevOp, _on: bool) -> Result<CmdStatus> {
        Ok(CmdStatus::Ok)
    }
    fn zone_append(&self, _zone: u32, data: &[u8]) -> Result<u64> {
        let z = &mut self.0.lock().unwrap()[0];
        z.extend_from_slice(data);
        Ok((z.len() - data.len()) as u64)
    }
    fn zone_read(&self, _zone: u32, off: u64, buf: &mut [u8]) -> Result<()> {
        buf.copy_from_slice(&self.0.lock().unwrap()[0][off as usize..][..buf.len()]);
        Ok(())
    }
    fn zone_reset(&self, _zone: u32) -> Result<()> {
        self.0.lock().unwrap()[0].clear();
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        let mut z = self.0.lock().unwrap();
        z[1] = z[0].clone();
        Ok(())
    }
    fn slm_write(&self, _off: u64, _data: &[u8]) -> Result<()> {
        Ok(())
    }
    fn slm_read(&self, _off: u64, _buf: &mut [u8]) -> Result<()> {
        Ok(())
    }
    fn copy_zone_to_slm(&self, _zone: u32, _off: u64, _to: SlmRange) -> Result<()> {
        Ok(())
    }
    fn copy_slm_to_zone(&self, _from: SlmRange, _zone: u32) -> Result<u64> {
        Ok(0)
    }
    fn make_range_set(&self, _ranges: &[SlmRange]) -> Result<RangeSet> {
        Ok(RangeSet(0))
    }
    fn drop_range_set(&self, _s: RangeSet) -> Result<CmdStatus> {
        Ok(CmdStatus::Ok)
    }
    fn submit(&self, _op: DevOp, _set: RangeSet, _params: &[u8]) -> Result<CmdId> {
        Ok(CmdId(1))
    }
    fn poll(&self) -> Option<Completion> {
        Some(Completion {
            id: CmdId(1),
            status: CmdStatus::Ok,
            result: 0,
        })
    }
    fn counters(&self) -> DeviceCounters {
        DeviceCounters::default()
    }
    fn set_knob(&self, _op: DevOp, _k: Knob) {}
    fn power_loss(&self) {
        let mut z = self.0.lock().unwrap();
        z[0] = z[1].clone();
    }
}

fn world() -> Arc<dyn World> {
    let spec = WorldSpec {
        model: CrashModel::AckDurable,
        payload_on_disk: false,
        seed: 1,
    };
    FaultWorld::new(spec, Some(Arc::new(Dev::default())), None)
}

#[track_caller]
fn fails<T: std::fmt::Debug>(r: Result<T>, kind: ErrorKind) {
    assert_eq!(r.unwrap_err().kind, kind);
}

#[test]
fn device_calls_are_steps_and_stop_at_a_crash() {
    let w = world();
    let (d, f) = (w.device().unwrap(), w.faults().unwrap());
    d.zone_append(0, b"kept").unwrap();
    d.flush().unwrap();
    d.zone_append(0, b"lost").unwrap();
    assert!(d.poll().is_some());
    assert_eq!(f.steps(), 3, "a poll is no step");
    assert_eq!(
        f.ops_seen(),
        [
            (Space::Device, "flush", 1),
            (Space::Device, "poll", 1),
            (Space::Device, "zone_append", 2),
        ]
    );
    assert_eq!(w.meter().snapshot()[names::SYNCS], 1);

    f.crash_at_step(Some(3));
    let range = SlmRange { off: 0, len: 1 };
    let (op, set) = (DevOp::Chunk, RangeSet(0));
    fails(d.zone_append(0, b"no"), ErrorKind::Crashed);
    fails(d.activate(op, true), ErrorKind::Crashed);
    fails(d.zone_read(0, 0, &mut [0]), ErrorKind::Crashed);
    fails(d.zone_reset(0), ErrorKind::Crashed);
    fails(d.flush(), ErrorKind::Crashed);
    fails(d.slm_write(0, b"1"), ErrorKind::Crashed);
    fails(d.slm_read(0, &mut [0]), ErrorKind::Crashed);
    fails(d.copy_zone_to_slm(0, 0, range), ErrorKind::Crashed);
    fails(d.copy_slm_to_zone(range, 0), ErrorKind::Crashed);
    fails(d.make_range_set(&[range]), ErrorKind::Crashed);
    fails(d.drop_range_set(set), ErrorKind::Crashed);
    fails(d.submit(op, set, &[]), ErrorKind::Crashed);
    assert!(d.poll().is_none());
    assert_eq!(f.steps(), 3);
    w.crash();
    let mut buf = [0; 4];
    d.zone_read(0, 0, &mut buf).unwrap();
    assert_eq!(&buf, b"kept");
    assert_eq!(d.zone_append(0, b"next").unwrap(), 4);
}

#[test]
fn rules_and_holds_reach_the_device() {
    let w = world();
    let (d, f) = (w.device().unwrap(), w.faults().unwrap());
    let next = |op, fault| {
        let rule = FaultRule {
            space: Space::Device,
            op,
            fault,
            skip: 0,
            times: 1,
        };
        f.inject(rule).unwrap()
    };
    let r = next("zone_append", Fault::NoSpace);
    fails(d.zone_append(0, b"1234"), ErrorKind::NoSpace);
    assert_eq!(f.fired(r), 1);
    assert_eq!(d.zone_append(0, b"1234").unwrap(), 0, "nothing was written");
    next("flush", Fault::Transient);
    fails(d.flush(), ErrorKind::Transient);
    next("submit", Fault::TimedOut);
    fails(
        d.submit(DevOp::Chunk, RangeSet(0), &[]),
        ErrorKind::TimedOut,
    );
    let r = next("zone_read", Fault::CorruptRead);
    let mut buf = [0; 4];
    d.zone_read(0, 0, &mut buf).unwrap();
    assert_eq!(buf.iter().zip(b"1234").filter(|(a, b)| a != b).count(), 1);
    assert_eq!(f.fired(r), 1);
    assert!(!f.supports(Space::Device, Fault::SyncFails));

    f.hold(Space::Device, "poll", true).unwrap();
    std::thread::scope(|t| {
        t.spawn(|| assert!(d.poll().is_some()));
        while f.parked(Space::Device, "poll") == 0 {
            std::thread::yield_now();
        }
        f.hold(Space::Device, "poll", false).unwrap();
    });
}
