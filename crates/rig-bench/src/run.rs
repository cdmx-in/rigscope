//! Aligned memory, a repeatable random sequence and the threaded throughput driver.
use crate::{sys, Options};
use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::hint::black_box;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::Barrier;
use std::time::{Duration, Instant};

pub(crate) const MIB: usize = 1 << 20;

/// Zeroed, 4096-aligned words: what direct disk I/O and SIMD both accept. Pages are only
/// placed when first written, so the thread that writes them first owns them.
pub(crate) struct AlignedBuf {
    ptr: NonNull<u64>,
    layout: Layout,
}

// SAFETY: the buffer owns its memory and hands it out only through the usual borrows.
unsafe impl Send for AlignedBuf {}
unsafe impl Sync for AlignedBuf {}

impl AlignedBuf {
    /// `bytes` is rounded up to a multiple of 4096.
    pub fn new(bytes: usize) -> Result<Self, String> {
        let fail = || format!("cannot allocate {} MiB", bytes / MIB);
        let size = bytes
            .max(1)
            .checked_next_multiple_of(4096)
            .ok_or_else(fail)?;
        let layout = Layout::from_size_align(size, 4096).map_err(|_| fail())?;
        // SAFETY: the layout has a non-zero size.
        let ptr = NonNull::new(unsafe { alloc_zeroed(layout) }.cast()).ok_or_else(fail)?;
        Ok(Self { ptr, layout })
    }
}

impl std::ops::Deref for AlignedBuf {
    type Target = [u64];
    fn deref(&self) -> &[u64] {
        // SAFETY: ptr covers layout.size() initialised bytes.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.layout.size() / 8) }
    }
}

impl std::ops::DerefMut for AlignedBuf {
    fn deref_mut(&mut self) -> &mut [u64] {
        // SAFETY: as above, and &mut self makes the access unique.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.layout.size() / 8) }
    }
}

impl Drop for AlignedBuf {
    fn drop(&mut self) {
        // SAFETY: allocated with this layout.
        unsafe { dealloc(self.ptr.as_ptr().cast(), self.layout) }
    }
}

/// splitmix64 of an index, so a verifier can recompute any word.
#[inline]
pub(crate) fn prng(i: u64) -> u64 {
    let mut z = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Fisher-Yates with the repeatable sequence above.
pub(crate) fn shuffle<T>(items: &mut [T], seed: u64) {
    for i in (1..items.len()).rev() {
        items.swap(i, (prng((seed << 32) | i as u64) % (i as u64 + 1)) as usize);
    }
}

pub(crate) fn thread_count(requested: usize) -> usize {
    match requested {
        0 => sys::cpu_count(),
        n => n.min(sys::cpu_count()),
    }
}

/// Adds one on drop, so a thread that panics still counts and no other waits for it.
struct Arrive<'a>(&'a AtomicUsize);

impl Drop for Arrive<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Relaxed);
    }
}

/// One pinned thread per state: `setup` once, warm up, then `step` for `o.seconds`.
/// The score is the sum of every thread's units per second, and all of them keep stepping
/// while any is still measuring. `setup` must not panic (the other
/// threads wait for it), so allocate before calling. A step should take under 50 ms.
pub(crate) fn throughput<S: Send>(
    o: &Options,
    cancel: &AtomicBool,
    states: Vec<S>,
    setup: impl Fn(&mut S) + Sync,
    step: impl Fn(&mut S) -> f64 + Sync,
) -> Result<f64, String> {
    let run = Duration::from_secs_f64(o.seconds);
    // Clocks ramp up: not counted.
    let warm = (run / 10).min(Duration::from_millis(300));
    let count = states.len();
    let barrier = Barrier::new(count);
    let (warmed, measured) = (&AtomicUsize::new(0), &AtomicUsize::new(0));
    let (barrier, setup, step) = (&barrier, &setup, &step);
    let score = std::thread::scope(|scope| {
        let threads: Vec<_> = states
            .into_iter()
            .enumerate()
            .map(|(i, mut state)| {
                scope.spawn(move || {
                    sys::pin(i);
                    setup(&mut state);
                    let (warming, measuring) = (Arrive(warmed), Arrive(measured));
                    barrier.wait();
                    let start = Instant::now();
                    while start.elapsed() < warm && !cancel.load(Relaxed) {
                        black_box(step(&mut state));
                    }
                    drop(warming);
                    // A busy machine wakes some threads late. A window that does not have all
                    // the others loading the machine would add up to more than the hardware did.
                    while warmed.load(Relaxed) < count && !cancel.load(Relaxed) {
                        black_box(step(&mut state));
                    }
                    let start = Instant::now();
                    let mut units = 0.0;
                    while !cancel.load(Relaxed) {
                        units += black_box(step(&mut state));
                        if start.elapsed() >= run {
                            break;
                        }
                    }
                    let rate = units / start.elapsed().as_secs_f64();
                    drop(measuring);
                    while measured.load(Relaxed) < count && !cancel.load(Relaxed) {
                        black_box(step(&mut state));
                    }
                    rate
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| {
                t.join()
                    .map_err(|_| "a benchmark thread failed".to_string())
            })
            .sum::<Result<f64, String>>()
    });
    if cancel.load(Relaxed) {
        return Err("cancelled".into());
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    #[test]
    fn a_thread_that_wakes_late_still_measures_against_the_others() {
        let o = Options {
            seconds: 0.05,
            ..Options::default()
        };
        let began = Instant::now();
        let last = [AtomicU64::new(0), AtomicU64::new(0)];
        let states = vec![(0, 0), (1, 200)];
        throughput(
            &o,
            &AtomicBool::new(false),
            states,
            |_| {},
            |(thread, delay)| {
                std::thread::sleep(Duration::from_millis(std::mem::take(delay) + 1));
                last[*thread].store(began.elapsed().as_millis() as u64, Relaxed);
                1.0
            },
        )
        .unwrap();
        assert!(
            last[0].load(Relaxed) >= 240,
            "the early thread stopped alone"
        );
    }
}
