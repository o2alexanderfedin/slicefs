//! The stub passes the whole suite in the fault world with both device mocks.
//!
//! This file has one long-running test, so the peak RSS that bounded_memory
//! reads is the one of this suite. `all()` gives bounded_memory first.

pub mod common;

use common::lab;
use lab_conformance::{Backend, Outcome, all};
use lab_devices::{DEVICE_INFO, KV_INFO};
use lab_facade::{CrashModel, WorldSpec};
use lab_stub::StubBug;

/// Prints one line per property and crash model. A line that is not Pass
/// fails, so a NotRun is never a pass.
#[test]
fn whole_suite() {
    let lab = lab(StubBug::None);
    let mut bad = Vec::new();
    let mut lines = 0;
    for p in all() {
        for model in lab.models(&p) {
            let got = (p.run)(&lab, model);
            let line = format!("{} FaultWorld {model:?} {got:?}", p.name);
            println!("{line}");
            lines += 1;
            if got != Outcome::Pass {
                bad.push(line);
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    let wanted: usize = all().iter().map(|p| p.models.len()).sum();
    assert_eq!(lines, wanted);
}

#[test]
fn the_world_of_the_tests_has_both_mocks() {
    let spec = WorldSpec {
        model: CrashModel::DirtyWindow,
        payload_on_disk: false,
        seed: 1,
    };
    let world = (lab(StubBug::None).world)(&spec);
    // DeviceMock and KvLowerMock, behind the world.
    assert_eq!(
        world.device().unwrap().info().slm_bytes,
        DEVICE_INFO.slm_bytes
    );
    assert_eq!(
        world.kv().unwrap().info().max_key_bytes,
        KV_INFO.max_key_bytes
    );
}

#[test]
fn there_are_28_properties_for_the_fault_world() {
    assert_eq!(all().len(), 28);
    assert!(
        all()
            .iter()
            .all(|p| p.backends.contains(&Backend::FaultWorld) && !p.models.is_empty())
    );
}

/// `PROPERTIES.md` has one row per property, with its rule and where it
/// applies.
#[test]
fn properties_md_has_the_same_names_rules_and_backends() {
    let text = include_str!("../PROPERTIES.md");
    let mut rows: Vec<Vec<&str>> = text
        .lines()
        .filter(|l| l.starts_with("| ") && l.contains('`'))
        .map(|l| l.split('|').map(str::trim).collect())
        .collect();
    let backend = |b: &Backend| match b {
        Backend::FaultWorld => "F",
        Backend::LocalFs => "L",
        Backend::S3 => "S",
    };
    for p in all() {
        let name = format!("`{}`", p.name);
        let Some(at) = rows.iter().position(|r| r[2] == name) else {
            panic!("no row for {name}");
        };
        let row = rows.remove(at);
        assert_eq!(row[3], p.rule, "{name}");
        let where_: Vec<&str> = p.backends.iter().map(backend).collect();
        assert_eq!(row[4], where_.join(" "), "{name}");
    }
    assert!(rows.is_empty(), "{rows:?}");
}
