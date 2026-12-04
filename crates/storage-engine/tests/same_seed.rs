//! A seed gives the same run again, so a red run can be looked at.

use storage_engine::conformance::model::{Rates, random_run};

#[test]
fn the_same_seed_gives_the_same_calls() {
    let rates = Rates {
        transient: 100,
        lost: 100,
        late: 100,
        kill: 250,
        stall: 100,
    };
    let one = || random_run(3, rates).1.trace();
    assert!(one() == one());
}
