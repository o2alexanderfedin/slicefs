//! One file per property.

mod batch_equivalence;
mod common;
mod epoch_replay;
mod fencing;
mod fsync_promise;
mod gc_pin;
mod head_cas_race;
mod list_pages;
mod removed_object_reads;
mod root_after_objects;
mod round_trip_dedup;

use crate::Property;

pub(crate) fn all() -> Vec<Property> {
    vec![
        round_trip_dedup::PROPERTY,
        root_after_objects::PROPERTY,
        fsync_promise::PROPERTY,
        head_cas_race::PROPERTY,
        epoch_replay::PROPERTY,
        gc_pin::PROPERTY,
        removed_object_reads::PROPERTY,
        list_pages::PROPERTY,
        batch_equivalence::PROPERTY,
        fencing::PROPERTY,
    ]
}
