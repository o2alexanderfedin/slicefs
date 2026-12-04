//! The in-memory shared backend: the conformance run and its fault switches.

use std::sync::Arc;
use storage::conformance::shared;
use storage::mem_shared::MemShared;

#[test]
fn mem_shared_passes_the_shared_conformance() {
    // One store, many handles, as the conformance run wants.
    let m = Arc::new(MemShared::new());
    shared(&|| (m.clone(), m.clone()), true);
}
