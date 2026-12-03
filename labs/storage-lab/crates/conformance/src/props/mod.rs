//! One file per property.

mod abandoned_uploads;
mod ambiguous_outcome;
mod batch_equivalence;
mod bounded_memory;
mod calls_at_once;
mod common;
mod damaged_more;
mod damaged_store;
mod epoch_replay;
mod failed_more;
mod failed_sync;
mod fault_matrix;
mod fencing;
mod fsync_promise;
mod gc_parked_writer;
mod gc_pin;
mod head_cas_race;
mod killed_process;
mod list_pages;
mod offload;
mod offload_equivalence;
mod offload_refusal;
mod old_writer;
mod removed_object_reads;
mod root_after_objects;
mod round_trip_dedup;
mod stale_reads;
mod sweep_tolerance;
mod torn_writes;
mod two_hosts;
mod two_openers;
mod workload;

use crate::Property;

pub(crate) fn all() -> Vec<Property> {
    vec![
        // The first one: the peak RSS that it reads never goes down.
        bounded_memory::PROPERTY,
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
        offload_equivalence::PROPERTY,
        offload_refusal::PROPERTY,
        fencing::PROPERTY,
        abandoned_uploads::PROPERTY,
        old_writer::PROPERTY,
        two_openers::PROPERTY,
        two_hosts::PROPERTY,
        killed_process::PROPERTY,
        failed_sync::PROPERTY,
        calls_at_once::PROPERTY,
        damaged_store::PROPERTY,
        stale_reads::PROPERTY,
        fault_matrix::CONDITIONS,
    ]
}
