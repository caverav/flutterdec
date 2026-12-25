use std::sync::atomic::{AtomicUsize, Ordering};

/// How many workers [`parallel_map`] should get when nothing else decides it.
pub fn default_workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Maps `items` on up to `workers` threads and returns the results in item order,
/// so nothing downstream depends on scheduling.
///
/// Items are handed out one at a time because function sizes differ by orders of
/// magnitude, and equal chunks would leave workers idle behind the largest. Each
/// worker builds its own `state`, for values that cannot be shared across threads.
pub fn parallel_map<T: Sync, R: Send, S>(
    items: &[T],
    workers: usize,
    state: impl Fn() -> S + Sync,
    map: impl Fn(&mut S, &T) -> R + Sync,
) -> Vec<R> {
    let workers = workers.min(items.len());
    if workers <= 1 {
        let mut state = state();
        return items.iter().map(|item| map(&mut state, item)).collect();
    }
    let next = AtomicUsize::new(0);
    let work = || {
        let mut state = state();
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(index) else {
                return done;
            };
            done.push((index, map(&mut state, item)));
        }
    };
    let mut mapped = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
        let mut mapped = Vec::with_capacity(items.len());
        for handle in handles {
            mapped.extend(
                handle
                    .join()
                    .unwrap_or_else(|payload| std::panic::resume_unwind(payload)),
            );
        }
        mapped
    });
    mapped.sort_unstable_by_key(|(index, _)| *index);
    mapped.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::parallel_map;

    #[test]
    fn results_keep_item_order_at_every_width() {
        let items: Vec<usize> = (0..1000).collect();
        let want: Vec<usize> = items.iter().map(|n| n * 2).collect();
        for workers in [0, 1, 4, 2000] {
            assert_eq!(
                parallel_map(&items, workers, || (), |_, n| n * 2),
                want,
                "{workers} workers"
            );
        }
        assert!(parallel_map(&[0usize; 0], 4, || (), |_, n| *n).is_empty());
    }
}
