//! Work on many files, on half of the machine: somebody works on it.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Calls `work` once for each item, several at a time, in no order.
pub(super) fn each<T: Sync>(items: &[T], work: impl Fn(&T) + Sync) {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = (cores / 2).clamp(1, items.len().div_ceil(4).max(1));
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    work(item);
                }
            });
        }
    });
}
