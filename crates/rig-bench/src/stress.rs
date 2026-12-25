//! Stability test: loads every requested component and verifies what it computes.
use crate::cpu::{self, CHAOS_EXPECTED};
use crate::disk::{queue, TempFile};
use crate::mem::stream_write;
use crate::run::{prng, shuffle, thread_count, AlignedBuf, MIB};
use crate::{gpu, sys, StressConfig, StressStatus};
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt};
use sha3::{Digest, Sha3_512};
use std::hint::black_box;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Component {
    Cpu,
    Fpu,
    Cache,
    Memory,
    Disk,
    Gpu,
    VideoMemory,
}

const LOG_LINES: usize = 200;

struct Shared {
    start: Instant,
    stop: AtomicBool,
    running: AtomicBool,
    errors: AtomicU64,
    gpu_errors: AtomicU64,
    /// Verified checks per component, indexed by `Component`.
    passes: [AtomicU64; 7],
    incomplete: AtomicBool,
    gpu_fps: Mutex<Option<f64>>,
    ended: Mutex<Option<Duration>>,
    /// (is a problem, line)
    log: Mutex<Vec<(bool, String)>>,
    /// Fault injection for the tests: flip one bit of this component's data, once.
    inject: Mutex<Option<Component>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Shared {
    fn new(inject: Option<Component>) -> Self {
        Self {
            start: Instant::now(),
            stop: AtomicBool::new(false),
            running: AtomicBool::new(true),
            errors: AtomicU64::new(0),
            gpu_errors: AtomicU64::new(0),
            passes: Default::default(),
            incomplete: AtomicBool::new(false),
            gpu_fps: Mutex::new(None),
            ended: Mutex::new(None),
            log: Mutex::new(Vec::new()),
            inject: Mutex::new(inject),
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(SeqCst)
    }

    /// When the log is full, information makes room for problems; the first 200 problems stay.
    fn note(&self, problem: bool, message: &str) {
        let line = format!("[{:7.1}s] {message}", self.start.elapsed().as_secs_f64());
        let mut log = lock(&self.log);
        if log.len() >= LOG_LINES {
            match log.iter().position(|l| !l.0) {
                Some(i) => drop(log.remove(i)),
                None => return,
            }
        }
        log.push((problem, line));
    }

    fn fail(&self, message: &str) {
        self.errors.fetch_add(1, SeqCst);
        self.note(true, message);
    }

    fn unfinished(&self, reason: &str) {
        self.incomplete.store(true, SeqCst);
        self.note(true, reason);
    }

    fn pass(&self, component: Component) {
        self.passes[component as usize].fetch_add(1, SeqCst);
    }

    /// Counts a finished check as a pass or as an error.
    fn check(&self, component: Component, result: Result<(), String>, place: &str) {
        match result {
            Ok(()) => self.pass(component),
            Err(message) => self.fail(&format!("{place}: {message}")),
        }
    }

    /// A requested component without a single verified check was not tested, so the run must
    /// not count as passed: it was stopped too early, or starved by the others.
    fn flag_untested(&self, config: &StressConfig) {
        let video_memory = config.gpu && config.vram_mib > 0;
        for (requested, component, name) in [
            (config.cpu, Component::Cpu, "CPU"),
            (config.fpu, Component::Fpu, "FPU"),
            (config.cache, Component::Cache, "cache"),
            (config.memory_mib > 0, Component::Memory, "memory"),
            (config.disk_dir.is_some(), Component::Disk, "disk"),
            (config.gpu, Component::Gpu, "GPU"),
            (video_memory, Component::VideoMemory, "video memory"),
        ] {
            if requested && self.passes[component as usize].load(SeqCst) == 0 {
                self.unfinished(&format!(
                    "{name}: no check was completed, so it was not tested"
                ));
            }
        }
    }

    fn flip(&self, component: Component) -> bool {
        let mut inject = lock(&self.inject);
        let hit = *inject == Some(component);
        if hit {
            *inject = None;
        }
        hit
    }
}

impl gpu::Report for Shared {
    fn error(&self, count: u64, message: String) {
        self.errors.fetch_add(count, SeqCst);
        self.gpu_errors.fetch_add(count, SeqCst);
        self.note(true, &message);
    }
    fn log(&self, message: String) {
        self.note(false, &message);
    }
    fn pass(&self) {
        Shared::pass(self, Component::Gpu);
    }
    fn vram_pass(&self) {
        Shared::pass(self, Component::VideoMemory);
    }
    fn fps(&self, fps: f64) {
        *lock(&self.gpu_fps) = Some(fps);
    }
    fn incomplete(&self, reason: String) {
        self.unfinished(&reason);
    }
}

/// A running stress test. Dropping it stops it.
pub struct Stress {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Stress {
    /// Fails, rather than leaving something out, if any requested test cannot run.
    pub fn start(config: StressConfig) -> Result<Self, String> {
        Self::start_with(config, None)
    }

    pub(crate) fn start_with(
        config: StressConfig,
        inject: Option<Component>,
    ) -> Result<Self, String> {
        let compute = config.cpu || config.fpu || config.cache;
        if !compute && config.memory_mib == 0 && config.disk_dir.is_none() && !config.gpu {
            return Err("nothing to test".into());
        }
        let memory = match config.memory_mib {
            0 => None,
            mib => {
                let bytes = mib.saturating_mul(MIB);
                let free = sys::free_memory();
                if (bytes as u64).saturating_add(512 * MIB as u64) > free {
                    return Err(format!(
                        "the memory test needs {mib} MiB and 512 MiB to spare, {} MiB are free",
                        free / MIB as u64
                    ));
                }
                Some(AlignedBuf::new(bytes)?)
            }
        };
        let disk = match &config.disk_dir {
            Some(dir) => Some(TempFile::create(dir, config.disk_mib)?),
            None => None,
        };
        if config.gpu {
            gpu::check_stress(&config)?;
        }
        let shared = Arc::new(Shared::new(inject));
        let theirs = shared.clone();
        let thread = std::thread::spawn(move || coordinate(&config, memory, disk, &theirs));
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    pub fn status(&self) -> StressStatus {
        let s = &self.shared;
        // Read first: once it is false, everything below is final.
        let running = s.running.load(SeqCst);
        let ended = *lock(&s.ended);
        StressStatus {
            elapsed: ended.unwrap_or_else(|| s.start.elapsed()),
            running,
            errors: s.errors.load(SeqCst),
            gpu_fps: *lock(&s.gpu_fps),
            gpu_errors: s.gpu_errors.load(SeqCst),
            passes: s.passes.iter().map(|p| p.load(SeqCst)).sum(),
            incomplete: s.incomplete.load(SeqCst),
            log: lock(&s.log).iter().map(|l| l.1.clone()).collect(),
        }
    }

    /// Returns at once; `status().running` turns false when the workers have ended.
    pub fn stop(&mut self) {
        self.shared.stop.store(true, SeqCst);
    }
}

impl Drop for Stress {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            // A failed join has nothing left to report to.
            let _ = thread.join();
        }
    }
}

fn coordinate(
    config: &StressConfig,
    memory: Option<AlignedBuf>,
    disk: Option<TempFile>,
    shared: &Shared,
) {
    sys::keep_awake();
    let threads = thread_count(config.threads);
    let kernels: Vec<Component> = [
        (config.cpu, Component::Cpu),
        (config.fpu, Component::Fpu),
        (config.cache, Component::Cache),
    ]
    .into_iter()
    .filter_map(|(on, c)| on.then_some(c))
    .collect();
    std::thread::scope(|scope| {
        let mut workers = Vec::new();
        if !kernels.is_empty() {
            for cpu in 0..threads {
                let kernels = &kernels;
                workers.push(("CPU", scope.spawn(move || compute(shared, cpu, kernels))));
            }
        }
        if let Some(mut buffer) = memory {
            let n = if kernels.is_empty() {
                threads
            } else {
                (threads / 4).max(1)
            };
            let worker = scope.spawn(move || memory_test(shared, &mut buffer, n));
            workers.push(("memory", worker));
        }
        if let Some(file) = disk {
            workers.push(("disk", scope.spawn(move || disk_test(shared, &file))));
        }
        if config.gpu {
            let worker = scope.spawn(move || {
                gpu::stress(config, &shared.stop, shared);
                *lock(&shared.gpu_fps) = None;
                // Ending early without saying why must not look like a pass.
                if !shared.stopped()
                    && shared.gpu_errors.load(SeqCst) == 0
                    && !shared.incomplete.load(SeqCst)
                {
                    shared.unfinished("GPU test ended early");
                }
            });
            workers.push(("GPU", worker));
        }
        while !shared.stopped() && !workers.iter().all(|w| w.1.is_finished()) {
            if config.duration.is_some_and(|d| shared.start.elapsed() >= d) {
                shared.stop.store(true, SeqCst);
            } else {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        for (name, worker) in workers {
            if worker.join().is_err() {
                shared.fail(&format!("the {name} worker crashed"));
            }
        }
    });
    shared.flag_untested(config);
    *lock(&shared.ended) = Some(shared.start.elapsed());
    shared.running.store(false, SeqCst);
}

// --- CPU, FPU, cache: one worker per logical processor ---

fn compute(shared: &Shared, cpu: usize, kernels: &[Component]) {
    sys::pin(cpu);
    sys::low_priority();
    // Own share of L2 and L3.
    let [_, l2, l3] = sys::caches();
    let share = l2.bytes / l2.shared_by + l3.bytes / l3.shared_by;
    let mut buffer = match AlignedBuf::new(share) {
        Ok(buffer) => buffer,
        Err(e) => return shared.unfinished(&format!("CPU {cpu}: {e}")),
    };
    let text = cpu::corpus(64 << 10);
    let place = format!("CPU {cpu}");
    let (mut integer, mut pass) = (0, 0);
    // A different kernel every 250 ms also steps the load, which shows weak power delivery.
    for &kernel in kernels.iter().cycle() {
        let slice = Instant::now();
        loop {
            if shared.stopped() {
                return;
            }
            let flip = shared.flip(kernel);
            let result = match kernel {
                Component::Cpu => {
                    integer += 1;
                    integer_check((integer - 1) % 4, &text, flip)
                }
                Component::Fpu => fpu_check(flip),
                _ => {
                    pass += 1;
                    cache_check(&mut buffer, prng(((cpu as u64) << 32) | pass), flip)
                }
            };
            shared.check(kernel, result, &place);
            if slice.elapsed() >= Duration::from_millis(250) {
                break;
            }
        }
    }
}

/// SHA3-512 applied 1000 times to 64 zero bytes.
const SHA3_CHAIN: &str = "b112cc21f9b0a180de604c35307ad587834ec7e4bb50e2fb404c0961e3f712cc\
    484489f1d449160b78ad66bf882c555e519b1ca835259bb85a600ad0b3872dac";

fn integer_check(which: u32, text: &[u8], flip: bool) -> Result<(), String> {
    match which {
        0 => {
            let mut digest: [u8; 64] = black_box([0; 64]);
            for _ in 0..1000 {
                digest = Sha3_512::digest(digest).into();
            }
            digest[0] ^= u8::from(flip);
            let got: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            if got != SHA3_CHAIN {
                return Err(format!("SHA3 chain: expected {SHA3_CHAIN}, got {got}"));
            }
        }
        1 => {
            let got = cpu::queens(black_box(12)) ^ u64::from(flip);
            if got != 14200 {
                return Err(format!("12 queens: expected 14200 solutions, got {got}"));
            }
        }
        2 => {
            let plain: Vec<aes::Block> = (0..4096)
                .map(|i| {
                    let word = u128::from(prng(i)) << 64 | u128::from(prng(!i));
                    aes::Block::from(word.to_le_bytes())
                })
                .collect();
            let cipher = cpu::aes_cipher();
            let mut blocks = plain.clone();
            cipher.encrypt_blocks(&mut blocks);
            cipher.decrypt_blocks(black_box(&mut blocks));
            blocks[0][0] ^= u8::from(flip);
            if let Some(i) = blocks.iter().zip(&plain).position(|(a, b)| a != b) {
                return Err(format!(
                    "AES round trip at byte {}: expected {:02x?}, got {:02x?}",
                    i * 16,
                    &plain[i][..],
                    &blocks[i][..]
                ));
            }
        }
        _ => {
            let mut back = cpu::deflate_round_trip(black_box(text));
            if let Some(first) = back.first_mut() {
                *first ^= u8::from(flip);
            }
            if back != text {
                let at = back.iter().zip(text).position(|(a, b)| a != b);
                return Err(format!(
                    "deflate round trip: expected {} bytes, got {}, first difference {at:?}",
                    text.len(),
                    back.len()
                ));
            }
        }
    }
    Ok(())
}

fn fpu_check(flip: bool) -> Result<(), String> {
    let (mut got, same) = cpu::chaos();
    got[0] ^= u64::from(flip);
    if !same {
        return Err("FPU chain: vector lanes disagree".into());
    }
    match (0..12).find(|&i| got[i] != CHAOS_EXPECTED[i]) {
        Some(i) => Err(format!(
            "FPU chain {i}: expected {:016x}, got {:016x}",
            CHAOS_EXPECTED[i], got[i]
        )),
        None => Ok(()),
    }
}

/// ORs the differences of 512 words before looking for the bad one, so the loop stays fast.
/// Calls `wrong(word index, expected)` for each bad word and `wrong(start, None)` for a block
/// that differed once and reads correctly now.
fn compare(
    data: &[u64],
    expected: impl Fn(usize) -> u64,
    mut wrong: impl FnMut(usize, Option<u64>),
) {
    for (n, block) in data.chunks(512).enumerate() {
        let start = n * 512;
        let mut differ = 0;
        for (i, &word) in block.iter().enumerate() {
            differ |= word ^ expected(start + i);
        }
        if differ == 0 {
            continue;
        }
        let mut found = false;
        for (i, word) in block.iter().enumerate() {
            // SAFETY: a valid reference; volatile forces a second look at memory.
            if unsafe { std::ptr::read_volatile(word) } != expected(start + i) {
                wrong(start + i, Some(expected(start + i)));
                found = true;
            }
        }
        if !found {
            wrong(start, None);
        }
    }
}

fn first_wrong(data: &[u64], expected: impl Fn(usize) -> u64) -> Result<(), String> {
    let mut first = None;
    compare(data, expected, |i, want| {
        first.get_or_insert_with(|| match want {
            Some(want) => format!(
                "cache word {i:#x}: expected {want:016x}, got {:016x}",
                data[i]
            ),
            None => format!("cache: one wrong read near word {i:#x}"),
        });
    });
    first.map_or(Ok(()), Err)
}

/// Fill half the buffer, copy it, check the copy, invert the first half, check that too.
fn cache_check(buffer: &mut [u64], seed: u64, flip: bool) -> Result<(), String> {
    let (a, b) = buffer.split_at_mut(buffer.len() / 2);
    let value = |i: usize| prng(seed.wrapping_add(i as u64));
    for (i, word) in a.iter_mut().enumerate() {
        *word = value(i);
    }
    b.copy_from_slice(black_box(a));
    b[0] ^= u64::from(flip);
    first_wrong(black_box(b), value)?;
    for word in a.iter_mut() {
        *word = !*word;
    }
    first_wrong(black_box(a), |i| !b[i])
}

// --- memory ---

/// Words written or verified between two looks at the stop flag.
const SEGMENT: usize = MIB / 8;

fn pattern(pass: u64, word: u64) -> u64 {
    let cycle = pass / 5;
    let seed = (cycle << 40) + word;
    match pass % 5 {
        0 => prng(seed),
        1 => !prng(seed),
        2 => word,
        3 => 0x5555_5555_5555_5555 << ((word + cycle) & 1),
        _ => 1 << (word % 64),
    }
}

/// Makes the next read come from memory, not from a cache.
fn flush(word: &u64) {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_clflush, _mm_mfence};
        // SAFETY: a valid address; flushing changes no data.
        unsafe {
            _mm_clflush(std::ptr::from_ref(word).cast());
            _mm_mfence();
        }
    }
}

/// Writes the whole region, then verifies it: each thread checks what its neighbour wrote,
/// so the data also crosses cores.
fn memory_test(shared: &Shared, buffer: &mut [u64], threads: usize) {
    // Whole cache lines per thread, as the streaming stores need.
    let chunk = (buffer.len() / threads / 8 * 8).max(8);
    let used = (chunk * threads).min(buffer.len());
    let words = &mut buffer[..used];
    for pass in 0.. {
        std::thread::scope(|scope| {
            for (t, part) in words.chunks_mut(chunk).enumerate() {
                scope.spawn(move || {
                    sys::pin(t);
                    sys::low_priority();
                    for (n, segment) in part.chunks_mut(SEGMENT).enumerate() {
                        if shared.stopped() {
                            return;
                        }
                        let start = t * chunk + n * SEGMENT;
                        stream_write(segment, |i| pattern(pass, (start + i) as u64));
                    }
                });
            }
        });
        if shared.stopped() {
            return;
        }
        if shared.flip(Component::Memory) {
            words[words.len() / 2] ^= 1;
        }
        std::thread::scope(|scope| {
            let words = &*words;
            let parts = words.len().div_ceil(chunk);
            for t in 0..parts {
                scope.spawn(move || {
                    sys::pin(t);
                    sys::low_priority();
                    let other = (t + 1) % parts;
                    let part = words.chunks(chunk).nth(other).unwrap_or_default();
                    for (n, segment) in part.chunks(SEGMENT).enumerate() {
                        if shared.stopped() {
                            return;
                        }
                        verify_memory(shared, segment, other * chunk + n * SEGMENT, pass);
                    }
                });
            }
        });
        if shared.stopped() {
            return;
        }
        shared.pass(Component::Memory);
    }
}

fn verify_memory(shared: &Shared, segment: &[u64], start: usize, pass: u64) {
    let expected = |i: usize| pattern(pass, (start + i) as u64);
    compare(segment, expected, |i, want| {
        let offset = (start + i) * 8;
        let Some(want) = want else {
            return shared.fail(&format!("memory near offset {offset:#x}: one wrong read"));
        };
        let word = &segment[i];
        // SAFETY: valid references; volatile so both reads happen.
        let got = unsafe { std::ptr::read_volatile(word) };
        flush(word);
        let again = unsafe { std::ptr::read_volatile(word) };
        let cause = if again == want {
            "right after a cache flush: read fault"
        } else {
            "still wrong after a cache flush: write or cell fault"
        };
        shared.fail(&format!(
            "memory offset {offset:#x}: expected {want:016x}, got {got:016x}, {cause}"
        ));
    });
}

// --- disk ---

/// Queue depth of the disk test.
const DEPTH: usize = 8;

/// Writes the file, then verifies it in order and twice at random, over and over.
fn disk_test(shared: &Shared, file: &TempFile) {
    sys::low_priority();
    let blocks = file.bytes / MIB as u64;
    let (mut failures, mut written) = (0, 0);
    for cycle in 0u64.. {
        for round in 0..4 {
            let write = round == 0;
            let mut order: Vec<u64> = (0..blocks).collect();
            if round > 1 {
                shuffle(&mut order, cycle * 4 + round);
            }
            if !disk_pass(shared, file, &order, cycle, write, &mut failures) {
                return;
            }
            if write {
                if let Err(e) = file.file.sync_all() {
                    shared.fail(&format!("disk: flush failed: {e}"));
                }
                written += blocks;
                shared.note(
                    false,
                    &format!("disk: cycle {} written, {written} MiB in total", cycle + 1),
                );
            } else {
                shared.pass(Component::Disk);
            }
        }
    }
}

/// One pass over the blocks in `order`. False: the disk test is over.
fn disk_pass(
    shared: &Shared,
    file: &TempFile,
    order: &[u64],
    cycle: u64,
    write: bool,
    failures: &mut u32,
) -> bool {
    // Every word names its place and cycle: stale, misplaced and corrupted data all show.
    let word = move |offset: u64, i: usize| prng((offset + i as u64 * 8) ^ (cycle << 48));
    let mut rest = order.iter();
    let mut next = |buffer: &mut [u64]| {
        if shared.stopped() {
            return None;
        }
        let offset = rest.next()? * MIB as u64;
        if write {
            for (i, w) in buffer.iter_mut().enumerate() {
                *w = word(offset, i);
            }
        }
        Some(offset)
    };
    let mut gave_up = false;
    let mut done = |offset: u64, result: io::Result<&mut [u64]>| {
        match result {
            Ok(data) if !write => {
                data[0] ^= u64::from(shared.flip(Component::Disk));
                let mut bad = 0;
                let mut first = None;
                compare(
                    data,
                    |i| word(offset, i),
                    |i, want| {
                        bad += 1;
                        first.get_or_insert((i, want, data[i]));
                    },
                );
                if let Some((i, want, got)) = first {
                    let at = offset + i as u64 * 8;
                    shared.fail(&match want {
                        Some(want) => format!(
                            "disk offset {at:#x}: expected {want:016x}, got {got:016x} ({bad} words of this block wrong)"
                        ),
                        None => format!("disk near offset {at:#x}: one wrong read of the buffer"),
                    });
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::StorageFull => {
                gave_up = true;
                shared.unfinished("disk: no space left");
                return Err(e);
            }
            Err(e) => {
                let what = if write { "write" } else { "read" };
                shared.fail(&format!("disk offset {offset:#x}: {what} failed: {e}"));
                *failures += 1;
                if *failures >= 100 {
                    gave_up = true;
                    shared.note(true, "disk: stopped after 100 I/O errors");
                    return Err(e);
                }
            }
        }
        Ok(())
    };
    match queue(&file.file, DEPTH, MIB, write, &mut next, &mut done) {
        Ok(_) => !shared.stopped(),
        Err(e) => {
            if !gave_up {
                // The queue itself failed. A missing resource is not the drive's fault.
                let message = format!("disk: I/O stopped: {e}");
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Unsupported
                ) {
                    shared.unfinished(&message);
                } else {
                    shared.fail(&message);
                }
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_errors_count_in_both_totals_and_problems_stay_in_the_log() {
        let shared = Shared::new(None);
        shared.fail("cpu");
        gpu::Report::error(&shared, 5, "artifact".into());
        assert_eq!(shared.errors.load(SeqCst), 6);
        assert_eq!(shared.gpu_errors.load(SeqCst), 5);
        for _ in 0..2 * LOG_LINES {
            shared.note(false, "information");
        }
        let log = lock(&shared.log);
        assert_eq!(log.len(), LOG_LINES);
        assert!(log[0].1.ends_with("cpu") && log[1].1.ends_with("artifact"));
    }

    #[test]
    fn a_requested_component_that_verified_nothing_is_flagged() {
        let config = StressConfig {
            cpu: true,
            fpu: true,
            cache: true,
            memory_mib: 1,
            disk_dir: Some("unused".into()),
            gpu: true,
            vram_mib: 1,
            ..StressConfig::default()
        };
        let flagged = |shared: &Shared| {
            shared.flag_untested(&config);
            let log: Vec<String> = lock(&shared.log).iter().map(|l| l.1.clone()).collect();
            assert_eq!(shared.incomplete.load(SeqCst), !log.is_empty());
            log
        };
        let names = [
            "CPU",
            "FPU",
            "cache",
            "memory",
            "disk",
            "GPU",
            "video memory",
        ];

        // Nothing verified: every component is named.
        let log = flagged(&Shared::new(None));
        assert_eq!(log.len(), names.len());
        for (line, name) in log.iter().zip(names) {
            assert!(line.contains(&format!("] {name}: no check")), "{line}");
        }

        // All verified, the last two the way the GPU module reports them.
        let all = || {
            let shared = Shared::new(None);
            for done in [
                Component::Cpu,
                Component::Fpu,
                Component::Cache,
                Component::Memory,
                Component::Disk,
            ] {
                shared.pass(done);
            }
            shared
        };
        let shared = all();
        gpu::Report::pass(&shared);
        gpu::Report::vram_pass(&shared);
        assert!(flagged(&shared).is_empty());

        // Render and hash checks do not stand in for the video memory.
        let shared = all();
        for _ in 0..20 {
            gpu::Report::pass(&shared);
        }
        let log = flagged(&shared);
        assert!(log.len() == 1 && log[0].contains("video memory"), "{log:?}");
    }

    #[test]
    fn sha3_chain_known_answer() {
        assert_eq!(integer_check(0, &[], false), Ok(()));
        assert!(integer_check(0, &[], true).is_err());
    }
}
