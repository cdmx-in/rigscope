//! Cache and memory bandwidth and latency, and the streaming stores the stress test shares.
use crate::cpu::simd_level;
use crate::run::{prng, shuffle, thread_count, throughput, AlignedBuf, MIB};
use crate::{bench, sys, Bench, Group, Measured, Options};
use pulp::{Arch, Simd, WithSimd};
use std::hint::black_box;
use std::sync::atomic::AtomicBool;

const fn latency(id: &'static str, name: &'static str) -> Bench {
    Bench {
        higher_is_better: false,
        ..bench(id, name, Group::Memory, "ns")
    }
}

const fn speed(id: &'static str, name: &'static str) -> Bench {
    bench(id, name, Group::Memory, "GB/s")
}

pub(crate) const BENCHES: &[Bench] = &[
    speed("l1-read", "L1 cache read"),
    speed("l1-write", "L1 cache write"),
    speed("l1-copy", "L1 cache copy"),
    latency("l1-latency", "L1 cache latency"),
    speed("l2-read", "L2 cache read"),
    speed("l2-write", "L2 cache write"),
    speed("l2-copy", "L2 cache copy"),
    latency("l2-latency", "L2 cache latency"),
    speed("l3-read", "L3 cache read"),
    speed("l3-write", "L3 cache write"),
    speed("l3-copy", "L3 cache copy"),
    latency("l3-latency", "L3 cache latency"),
    speed("ram-read", "Memory read"),
    speed("ram-write", "Memory write"),
    speed("ram-copy", "Memory copy"),
    latency("ram-latency", "Memory latency"),
];

pub(crate) fn run(id: &str, o: &Options, cancel: &AtomicBool) -> Measured {
    measure(id, o, cancel, true)
}

/// `full` applies the sizes that keep the L3 cache from serving a "memory" test; only the
/// unit tests turn it off, to stay small.
pub(crate) fn measure(id: &str, o: &Options, cancel: &AtomicBool, full: bool) -> Measured {
    let unknown = || format!("unknown benchmark: {id}");
    let (level, op) = id.split_once('-').ok_or_else(unknown)?;
    let [l1, l2, l3] = sys::caches();
    let mut threads = if op == "latency" {
        1
    } else {
        thread_count(o.threads)
    };
    let block = match level {
        "l1" => l1.bytes / l1.shared_by / 2,
        "l2" => l2.bytes / l2.shared_by / 2,
        "l3" => {
            let block = l2.bytes * 3 / 2;
            // ponytail: one L3 domain; per-CCD totals later.
            threads = threads.min((l3.bytes / 4 * 3 / block).max(1));
            block
        }
        "ram" => {
            let asked = o.memory_mib.saturating_mul(MIB);
            let total = if full {
                let asked = if op == "latency" { 0 } else { asked };
                ram_region(asked, l3.bytes, sys::cpu_count().div_ceil(l3.shared_by))
            } else {
                asked
            };
            let free = sys::free_memory();
            if (total as u64).saturating_add(512 * MIB as u64) > free {
                return Err(format!(
                    "the memory test needs {} MiB and 512 MiB to spare, {} MiB are free",
                    total / MIB,
                    free / MIB as u64
                ));
            }
            total / threads
        }
        _ => return Err(unknown()),
    };
    // A multiple of 1 KiB, so both halves of a copy hold whole rounds of eight vectors.
    let block = (block / 1024 * 1024).max(4096);
    let size = if block < 4 * MIB {
        format!("{} KiB", block / 1024)
    } else {
        format!("{} MiB", block / MIB)
    };
    let buffers = (0..threads)
        .map(|_| AlignedBuf::new(block))
        .collect::<Result<Vec<_>, _>>()?;

    if op == "latency" {
        let states = buffers.into_iter().map(|data| (data, 0)).collect();
        let hops = throughput(
            o,
            cancel,
            states,
            |(data, _)| build_ring(&mut data[..block / 8]),
            |(data, position)| chase(data, position),
        )?;
        return Ok((1e9 / hops, sys::cpu_name(), format!("{size}, 1 thread")));
    }

    let ram = level == "ram";
    let kernel: fn(&mut [u64], bool) = match op {
        "read" => |data, _| {
            black_box(Arch::new().dispatch(Read(data)));
        },
        "write" => |data, ram| {
            let value = black_box(0x0123_4567_89ab_cdef);
            if ram {
                stream_write(data, |_| value);
            } else {
                Arch::new().dispatch(Write(data, value));
            }
        },
        "copy" => |data, ram| {
            let (source, target) = data.split_at_mut(data.len() / 2);
            if ram {
                stream_copy(target, source);
            } else {
                Arch::new().dispatch(Copy(source, target));
            }
        },
        _ => return Err(unknown()),
    };
    // Small blocks are passed over until a step has moved about 1 MiB.
    let passes = (MIB / block).max(1);
    let bytes = throughput(
        o,
        cancel,
        buffers,
        |data| {
            for (i, word) in data.iter_mut().enumerate() {
                *word = prng(i as u64);
            }
        },
        |data| {
            for _ in 0..passes {
                kernel(black_box(&mut data[..block / 8]), ram);
            }
            (passes * block) as f64
        },
    )?;
    let detail = format!("{size} per thread, {threads} threads, {}", simd_level());
    Ok((bytes / 1e9, sys::cpu_name(), detail))
}

/// Bytes for a "memory" test: 16 times all the L3 caches together. 4 times is not enough: an
/// L3 keeps serving hits when other load on the machine leaves few of our threads running.
fn ram_region(asked: usize, l3: usize, l3_count: usize) -> usize {
    let all = l3.saturating_mul(l3_count);
    // ponytail: 2 GiB ceiling, so a server with hundreds of MiB of L3 gets 4 times, not 16.
    asked
        .max(256 * MIB)
        .max(all.saturating_mul(16).min(2048 * MIB))
        .max(all.saturating_mul(4))
}

struct Read<'a>(&'a [u64]);

impl WithSimd for Read<'_> {
    type Output = u64;
    #[inline(always)]
    fn with_simd<S: Simd>(self, s: S) -> u64 {
        let data: &[S::u64s] = bytemuck::cast_slice(self.0);
        let mut sums = [s.splat_u64s(0); 8];
        for round in data.as_chunks::<8>().0 {
            for (sum, v) in sums.iter_mut().zip(round) {
                *sum = s.add_u64s(*sum, *v);
            }
        }
        let mut total = s.splat_u64s(0);
        for sum in sums {
            total = s.add_u64s(total, sum);
        }
        let lanes: &[u64] = bytemuck::cast_slice(std::slice::from_ref(&total));
        let mut out = 0u64;
        for &lane in lanes {
            out = out.wrapping_add(lane);
        }
        out
    }
}

// Volatile keeps the compiler from turning the loops into memset and memcpy, whose speed
// depends on the C library.
struct Write<'a>(&'a mut [u64], u64);

impl WithSimd for Write<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, s: S) {
        let value = s.splat_u64s(self.1);
        let data: &mut [S::u64s] = bytemuck::cast_slice_mut(self.0);
        for round in data.as_chunks_mut::<8>().0 {
            for v in round {
                // SAFETY: v is a valid, exclusive reference.
                unsafe { std::ptr::write_volatile(v, value) };
            }
        }
    }
}

struct Copy<'a>(&'a [u64], &'a mut [u64]);

impl WithSimd for Copy<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, _: S) {
        let source: &[S::u64s] = bytemuck::cast_slice(self.0);
        let target: &mut [S::u64s] = bytemuck::cast_slice_mut(self.1);
        for (to, from) in target
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(source.as_chunks::<8>().0)
        {
            for (t, f) in to.iter_mut().zip(from) {
                // SAFETY: t is a valid, exclusive reference.
                unsafe { std::ptr::write_volatile(t, *f) };
            }
        }
    }
}

/// Writes `value(i)` to word i past the caches. Without streaming stores every write to
/// memory also reads the line first. `data` is 16-byte aligned, a multiple of 8 words long.
pub(crate) fn stream_write(data: &mut [u64], value: impl Fn(usize) -> u64) {
    assert!(data.as_ptr().addr().is_multiple_of(16) && data.len().is_multiple_of(8));
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_set_epi64x, _mm_sfence, _mm_stream_si128};
        for (i, line) in data.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            for k in 0..4 {
                let word = i * 8 + 2 * k;
                // SAFETY: SSE2 is baseline; the pair is inside the line and 16-byte aligned.
                unsafe {
                    let v = _mm_set_epi64x(value(word + 1) as i64, value(word) as i64);
                    _mm_stream_si128(line.as_mut_ptr().add(2 * k).cast(), v);
                }
            }
        }
        // SAFETY: SSE is baseline on x86_64.
        unsafe { _mm_sfence() };
    }
    #[cfg(not(target_arch = "x86_64"))]
    for (i, word) in data.iter_mut().enumerate() {
        // SAFETY: word is a valid, exclusive reference.
        unsafe { std::ptr::write_volatile(word, value(i)) };
    }
}

fn stream_copy(target: &mut [u64], source: &[u64]) {
    assert!(target.as_ptr().addr().is_multiple_of(16) && source.as_ptr().addr().is_multiple_of(16));
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_load_si128, _mm_sfence, _mm_stream_si128};
        for (to, from) in target
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(source.as_chunks::<8>().0)
        {
            for k in 0..4 {
                // SAFETY: SSE2 is baseline; both pairs are inside their line and aligned.
                unsafe {
                    let v = _mm_load_si128(from.as_ptr().add(2 * k).cast());
                    _mm_stream_si128(to.as_mut_ptr().add(2 * k).cast(), v);
                }
            }
        }
        // SAFETY: SSE is baseline on x86_64.
        unsafe { _mm_sfence() };
    }
    #[cfg(not(target_arch = "x86_64"))]
    for (to, from) in target.iter_mut().zip(source) {
        // SAFETY: to is a valid, exclusive reference.
        unsafe { std::ptr::write_volatile(to, *from) };
    }
}

/// Words per node: 128 bytes, so the adjacent line prefetcher cannot hide misses.
const NODE: usize = 16;
/// Nodes per window: 256 KiB, so page table walks stay out of the figure.
const WINDOW: usize = 2048;

/// Links the nodes into one ring of pointers: random inside a window, windows in random order.
fn build_ring(data: &mut [u64]) {
    let nodes = data.len() / NODE;
    let base = data.as_mut_ptr();
    let mut order: Vec<usize> = (0..nodes.div_ceil(WINDOW)).collect();
    shuffle(&mut order, 1);
    let mut ring = Vec::with_capacity(WINDOW);
    let (mut first, mut last) = (std::ptr::null_mut::<u64>(), std::ptr::null_mut::<u64>());
    for window in order {
        ring.clear();
        ring.extend(window * WINDOW..((window + 1) * WINDOW).min(nodes));
        shuffle(&mut ring, 2 + window as u64);
        for &node in &ring {
            // SAFETY: node < nodes, so the pointer and the write stay inside `data`.
            unsafe {
                let here = base.add(node * NODE);
                if last.is_null() {
                    first = here;
                } else {
                    last.cast::<*mut u64>().write(here);
                }
                last = here;
            }
        }
    }
    if !last.is_null() {
        // SAFETY: last and first are nodes of `data`.
        unsafe { last.cast::<*mut u64>().write(first) };
    }
}

/// 65536 dependent loads from the ring made by `build_ring`; returns that count.
fn chase(data: &mut [u64], position: &mut usize) -> f64 {
    let base = black_box(data.as_mut_ptr());
    // SAFETY: position is a node of the ring and every node holds a pointer to another node.
    unsafe {
        let mut p = base.add(*position);
        for _ in 0..4096 {
            for _ in 0..16 {
                p = std::ptr::read_volatile(p.cast::<*mut u64>());
            }
        }
        *position = black_box(p).offset_from(base) as usize;
    }
    65536.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_region_dwarfs_every_l3_together() {
        // 7950X: two 32 MiB domains.
        assert_eq!(ram_region(256 * MIB, 32 * MIB, 2), 1024 * MIB);
        assert_eq!(ram_region(0, 8 * MIB, 1), 256 * MIB);
        assert_eq!(ram_region(3072 * MIB, 32 * MIB, 2), 3072 * MIB);
        assert_eq!(ram_region(0, 96 * MIB, 12), 4608 * MIB);
    }

    #[test]
    fn latency_ring_visits_every_node_once() {
        let mut data = AlignedBuf::new(3 * WINDOW * NODE * 8 + 4096).unwrap();
        build_ring(&mut data);
        let nodes = data.len() / NODE;
        let base = data.as_ptr().addr();
        let mut seen = vec![false; nodes];
        let mut at = 0;
        for _ in 0..nodes {
            assert!(!std::mem::replace(&mut seen[at / NODE], true));
            at = (data[at] as usize - base) / 8;
        }
        assert_eq!(at, 0);
    }
}
