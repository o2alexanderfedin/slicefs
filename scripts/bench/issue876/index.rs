use super::{PageCache, PAGE};
use std::sync::Arc;
#[path = "issue876_measure.rs"]
mod measure;

#[test]
fn issue876_index_reclaim() {
    for n in [64usize, 4096, 32_768] {
        let page: Arc<[u8]> = Arc::from(vec![3; PAGE]);
        let label = format!("index_remove_run_{n}");
        measure::measure(&label, 30, 1, |_| {
            let c = PageCache::new(n * PAGE);
            for i in 0..n {
                c.with(((i % 2) as u64, i as u64), || Ok(page.clone()), |_| ()).unwrap();
            }
            c
        }, |c, _| c.remove_run(0), |c| assert_eq!(c.bytes(), n / 2 * PAGE));
    }
}
