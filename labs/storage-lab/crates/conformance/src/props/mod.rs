//! One file per property.

mod abandoned_uploads;
mod ambiguous_outcome;
mod batch_equivalence;
mod common;
mod epoch_replay;
mod fault_matrix;
mod fencing;
mod fsync_promise;
mod gc_parked_writer;
mod gc_pin;
mod head_cas_race;
mod list_pages;
mod removed_object_reads;
mod root_after_objects;
mod round_trip_dedup;
mod sweep_tolerance;
mod torn_writes;
mod workload;

use crate::Property;

pub(crate) fn all() -> Vec<Property> {
    vec![
        round_trip_dedup::PROPERTY,
        root_after_objects::PROPERTY,
        torn_writes::PROPERTY,
        fsync_promise::PROPERTY,
        head_cas_race::PROPERTY,
        ambiguous_outcome::PROPERTY,
        epoch_replay::PROPERTY,
        gc_pin::PROPERTY,
        gc_parked_writer::PROPERTY,
        removed_object_reads::PROPERTY,
        list_pages::PROPERTY,
        fault_matrix::PROPERTY,
        batch_equivalence::PROPERTY,
        sweep_tolerance::PROPERTY,
        fencing::PROPERTY,
        abandoned_uploads::PROPERTY,
    ]
}
