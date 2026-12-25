//! Integer and floating point benchmarks, and the kernels the stress test reuses.
use crate::run::{prng, thread_count, throughput};
use crate::{bench, sys, Bench, Group, Measured, Options};
use aes::cipher::{BlockCipherEncrypt, KeyInit};
use pulp::{Arch, Scalar, Simd, WithSimd};
use sha3::{Digest, Sha3_512};
use std::hint::black_box;
use std::sync::atomic::AtomicBool;

pub(crate) const BENCHES: &[Bench] = &[
    bench("cpu-queens", "CPU Queens", Group::Cpu, "boards/s"),
    bench("cpu-photo", "CPU photo processing", Group::Cpu, "Mpixel/s"),
    bench("cpu-zlib", "CPU zlib compression", Group::Cpu, "MB/s"),
    bench("cpu-aes", "CPU AES-256 encryption", Group::Cpu, "GB/s"),
    bench("cpu-sha3", "CPU SHA3-512 hashing", Group::Cpu, "MB/s"),
    bench("fpu-flops32", "FPU FP32 peak", Group::Fpu, "GFLOPS"),
    bench("fpu-flops64", "FPU FP64 peak", Group::Fpu, "GFLOPS"),
    bench("fpu-julia32", "FPU FP32 Julia", Group::Fpu, "Mpixel/s"),
    bench(
        "fpu-mandel64",
        "FPU FP64 Mandelbrot",
        Group::Fpu,
        "Mpixel/s",
    ),
    bench("fpu-sinjulia", "FPU FP64 SinJulia", Group::Fpu, "Mpixel/s"),
    bench("fpu-ray32", "FPU FP32 ray trace", Group::Fpu, "Mray/s"),
    bench("fpu-ray64", "FPU FP64 ray trace", Group::Fpu, "Mray/s"),
];

struct Lanes;
impl WithSimd for Lanes {
    type Output = usize;
    #[inline(always)]
    fn with_simd<S: Simd>(self, _: S) -> usize {
        S::F64_LANES
    }
}

/// The instruction set the SIMD kernels run on here.
pub(crate) fn simd_level() -> &'static str {
    match Arch::new().dispatch(Lanes) {
        8 => "AVX-512",
        4 => "AVX2",
        2 => "NEON",
        _ => "scalar",
    }
}

fn check(ok: bool) -> Result<(), String> {
    ok.then_some(())
        .ok_or_else(|| "wrong result: unstable CPU?".into())
}

/// SIMD against scalar, within 1 %: fused and unfused paths round differently, and at the edge
/// of a fractal a last bit changes a pixel's iteration count (0.3 % on the Julia test image).
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-2 * b.abs()
}

pub(crate) fn run(id: &str, o: &Options, cancel: &AtomicBool) -> Measured {
    let n = thread_count(o.threads);
    let mut detail = format!("{n} threads");
    let simd = format!("{}, {n} threads", simd_level());
    let value = match id {
        "cpu-queens" => {
            check(queens(black_box(12)) == 14200)?;
            throughput(
                o,
                cancel,
                vec![12u32; n],
                |_| {},
                |size| {
                    black_box(queens(black_box(*size)));
                    1.0
                },
            )?
        }
        "cpu-photo" => {
            let source: Vec<u32> = (0..PHOTO * PHOTO).map(|i| prng(i as u64) as u32).collect();
            let (mut turned, mut back) = (source.clone(), source.clone());
            rotate_180(&source, &mut turned);
            rotate_180(&turned, &mut back);
            check(back == source && turned != source)?;
            if avx2() {
                detail = format!("AVX2, {detail}");
            }
            let states = (0..n)
                .map(|i| (vec![0; PHOTO * PHOTO], vec![0; PHOTO * PHOTO], i as u64))
                .collect();
            throughput(
                o,
                cancel,
                states,
                |_| {},
                |(a, b, seed): &mut (Vec<u32>, Vec<u32>, u64)| {
                    *seed += 1;
                    black_box(photo(a, b, *seed));
                    black_box(a);
                    (5 * PHOTO * PHOTO) as f64 / 1e6
                },
            )?
        }
        "cpu-zlib" => {
            let text = corpus(256 << 10);
            check(deflate_round_trip(&text) == text)?;
            throughput(
                o,
                cancel,
                vec![text; n],
                |text| {
                    black_box(text);
                },
                |text| {
                    black_box(miniz_oxide::deflate::compress_to_vec_zlib(
                        black_box(text),
                        6,
                    ));
                    text.len() as f64 / 1e6
                },
            )?
        }
        "cpu-aes" => {
            check(aes_vector_ok())?;
            let states = vec![(aes_cipher(), vec![aes::Block::default(); 4096]); n];
            throughput(
                o,
                cancel,
                states,
                |_| {},
                |(cipher, blocks)| {
                    for _ in 0..16 {
                        cipher.encrypt_blocks(blocks);
                        black_box(&mut *blocks);
                    }
                    (16 * blocks.len() * 16) as f64 / 1e9
                },
            )?
        }
        "cpu-sha3" => {
            check(Sha3_512::digest(b"abc")[..4] == [0xb7, 0x51, 0x85, 0x0b])?;
            throughput(
                o,
                cancel,
                vec![vec![0u8; 8192]; n],
                |block| {
                    black_box(block);
                },
                |block| {
                    for _ in 0..16 {
                        let digest = Sha3_512::digest(&block);
                        block[..64].copy_from_slice(&digest);
                    }
                    (16 * block.len()) as f64 / 1e6
                },
            )?
        }
        "fpu-flops32" | "fpu-flops64" => {
            detail = simd;
            let wide = id == "fpu-flops64";
            let step = move |k: &mut (f64, f64)| {
                let (a, b) = black_box(k);
                let (mean, lanes) = if wide {
                    Arch::new().dispatch(Flops64 { a: *a, b: *b })
                } else {
                    Arch::new().dispatch(Flops32 {
                        a: *a as f32,
                        b: *b as f32,
                    })
                };
                black_box(mean);
                (12 * lanes * 2 * ROUNDS) as f64 / 1e9
            };
            let (a, b) = (0.999999, 1e-6);
            check(if wide {
                close(
                    Arch::new().dispatch(Flops64 { a, b }).0,
                    Flops64 { a, b }.with_simd(Scalar).0,
                )
            } else {
                let (a, b) = (a as f32, b as f32);
                close(
                    Arch::new().dispatch(Flops32 { a, b }).0,
                    Flops32 { a, b }.with_simd(Scalar).0,
                )
            })?;
            throughput(o, cancel, vec![(a, b); n], |_| {}, step)?
        }
        "fpu-julia32" => {
            detail = simd;
            check(close(
                Arch::new().dispatch(julia(32)),
                julia(32).with_simd(Scalar),
            ))?;
            frames(o, cancel, n, 512, 1.0, |size| {
                Arch::new().dispatch(julia(size))
            })?
        }
        "fpu-mandel64" => {
            detail = simd;
            check(close(
                Arch::new().dispatch(mandel(32)),
                mandel(32).with_simd(Scalar),
            ))?;
            frames(o, cancel, n, 512, 1.0, |size| {
                Arch::new().dispatch(mandel(size))
            })?
        }
        "fpu-sinjulia" => {
            check(sinjulia(32) == SINJULIA_32)?;
            frames(o, cancel, n, 128, 1.0, |size| sinjulia(size) as f64)?
        }
        // Primary, shadow and mirror ray for every pixel.
        "fpu-ray32" => {
            detail = simd;
            let kernel = |size| ray32::Kernel::new(size);
            check(close(
                Arch::new().dispatch(kernel(32)),
                kernel(32).with_simd(Scalar),
            ))?;
            frames(o, cancel, n, 256, 3.0, |size| {
                Arch::new().dispatch(kernel(size))
            })?
        }
        "fpu-ray64" => {
            detail = simd;
            let kernel = |size| ray64::Kernel::new(size);
            check(close(
                Arch::new().dispatch(kernel(32)),
                kernel(32).with_simd(Scalar),
            ))?;
            frames(o, cancel, n, 256, 3.0, |size| {
                Arch::new().dispatch(kernel(size))
            })?
        }
        _ => return Err(format!("unknown benchmark: {id}")),
    };
    Ok((value, sys::cpu_name(), detail))
}

/// Millions of pixels (times `per_pixel`) per second for a square picture drawn by `draw(size)`.
fn frames(
    o: &Options,
    cancel: &AtomicBool,
    threads: usize,
    size: usize,
    per_pixel: f64,
    draw: impl Fn(usize) -> f64 + Sync,
) -> Result<f64, String> {
    throughput(
        o,
        cancel,
        vec![size; threads],
        |_| {},
        |size| {
            // Opaque on every step, or the compiler draws once and reuses the answer.
            black_box(draw(black_box(*size)));
            per_pixel * (*size * *size) as f64 / 1e6
        },
    )
}

// --- integer kernels ---

/// All solutions of the n-queens problem.
pub(crate) fn queens(n: u32) -> u64 {
    fn go(all: u32, columns: u32, left: u32, right: u32) -> u64 {
        if columns == all {
            return 1;
        }
        let mut free = all & !(columns | left | right);
        let mut count = 0;
        while free != 0 {
            let bit = free & free.wrapping_neg();
            free -= bit;
            count += go(all, columns | bit, (left | bit) << 1, (right | bit) >> 1);
        }
        count
    }
    go((1 << n) - 1, 0, 0, 0)
}

const PHOTO: usize = 1024;

#[inline(always)]
fn rotate_180(source: &[u32], target: &mut [u32]) {
    for (t, s) in target.iter_mut().zip(source.iter().rev()) {
        *t = *s;
    }
}

/// Five passes over a 1024x1024 RGBA picture: fill, rotate 90, rotate 180, difference, grey.
#[inline(always)]
fn photo_body(a: &mut [u32], b: &mut [u32], seed: u64) -> u32 {
    for (i, p) in a.iter_mut().enumerate() {
        *p = prng((seed << 32) | i as u64) as u32;
    }
    for block_y in (0..PHOTO).step_by(32) {
        for block_x in (0..PHOTO).step_by(32) {
            for y in block_y..block_y + 32 {
                for x in block_x..block_x + 32 {
                    b[x * PHOTO + (PHOTO - 1 - y)] = a[y * PHOTO + x];
                }
            }
        }
    }
    rotate_180(b, a);
    for (p, q) in a.iter_mut().zip(b.iter()) {
        let (mut x, y) = (p.to_le_bytes(), q.to_le_bytes());
        for c in 0..4 {
            x[c] = x[c].abs_diff(y[c]);
        }
        *p = u32::from_le_bytes(x);
    }
    let mut sum = 0u32;
    for p in a.iter_mut() {
        let [r, g, bl, _] = p.to_le_bytes();
        *p = (77 * r as u32 + 150 * g as u32 + 29 * bl as u32) >> 8;
        sum = sum.wrapping_add(*p);
    }
    sum
}

fn avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    return is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

fn photo(a: &mut [u32], b: &mut [u32], seed: u64) -> u32 {
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx2")]
        unsafe fn wide(a: &mut [u32], b: &mut [u32], seed: u64) -> u32 {
            photo_body(a, b, seed)
        }
        if avx2() {
            // SAFETY: the CPU was just checked for AVX2.
            return unsafe { wide(a, b, seed) };
        }
    }
    photo_body(a, b, seed)
}

/// Compressible text: words from a fixed list in a repeatable order.
pub(crate) fn corpus(len: usize) -> Vec<u8> {
    let words: Vec<&str> = "the of and to in is it you that he was for on are with as his they \
        at be this have from or one had by word but not what all were we when your can said \
        there use an each which she do how their if will up other about out many then them \
        these so some her"
        .split_whitespace()
        .collect();
    let mut out = Vec::with_capacity(len + 16);
    for i in 0.. {
        if out.len() >= len {
            break;
        }
        out.extend_from_slice(words[(prng(i) % words.len() as u64) as usize].as_bytes());
        out.push(b' ');
    }
    out.truncate(len);
    out
}

/// Compressed at level 6 and inflated again; empty if the stream is broken.
pub(crate) fn deflate_round_trip(data: &[u8]) -> Vec<u8> {
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(data, 6);
    miniz_oxide::inflate::decompress_to_vec_zlib(&packed).unwrap_or_default()
}

/// The AES-256 key of FIPS-197 appendix C.3.
pub(crate) fn aes_cipher() -> aes::Aes256 {
    aes::Aes256::new(&std::array::from_fn::<u8, 32, _>(|i| i as u8).into())
}

pub(crate) fn aes_vector_ok() -> bool {
    let mut block = aes::Block::from(std::array::from_fn::<u8, 16, _>(|i| i as u8 * 0x11));
    aes_cipher().encrypt_block(&mut block);
    block[..] == 0x8ea2_b7ca_5167_45bf_eafc_4990_4b49_6089_u128.to_be_bytes()
}

// --- floating point kernels ---

const ROUNDS: usize = 4096;

/// Twelve independent registers of fused multiply-add: the peak rate. Returns (mean, lanes).
macro_rules! flops {
    ($name:ident, $t:ty, $lanes:ident, $splat:ident, $add:ident, $fma:ident, $sum:ident) => {
        #[derive(Clone, Copy)]
        struct $name {
            a: $t,
            b: $t,
        }
        impl WithSimd for $name {
            type Output = (f64, usize);
            #[inline(always)]
            fn with_simd<S: Simd>(self, s: S) -> (f64, usize) {
                let (a, b) = (s.$splat(self.a), s.$splat(self.b));
                let mut x = [s.$splat(1.0); 12];
                // Distinct starting values, so no two chains can be merged.
                for (i, v) in x.iter_mut().enumerate() {
                    *v = s.$splat(1.0 + i as $t * 1e-3);
                }
                for _ in 0..ROUNDS {
                    for v in &mut x {
                        *v = s.$fma(*v, a, b);
                    }
                }
                let mut total = s.$splat(0.0);
                for v in x {
                    total = s.$add(total, v);
                }
                (s.$sum(total) as f64 / (12 * S::$lanes) as f64, S::$lanes)
            }
        }
    };
}
flops!(
    Flops32,
    f32,
    F32_LANES,
    splat_f32s,
    add_f32s,
    mul_add_e_f32s,
    reduce_sum_f32s
);
flops!(
    Flops64,
    f64,
    F64_LANES,
    splat_f64s,
    add_f64s,
    mul_add_e_f64s,
    reduce_sum_f64s
);

/// Escape-time fractal, 256 iterations. `julia` is the constant c; None draws the Mandelbrot
/// set. Returns the summed iteration count.
macro_rules! escape {
    ($name:ident, $t:ty, $lanes:ident, $splat:ident, $load:ident, $add:ident, $sub:ident,
     $mul:ident, $fma:ident, $le:ident, $first:ident, $select:ident, $sum:ident) => {
        #[derive(Clone, Copy)]
        struct $name {
            size: usize,
            julia: Option<($t, $t)>,
            x0: $t,
            y0: $t,
            side: $t,
        }
        impl WithSimd for $name {
            type Output = f64;
            #[inline(always)]
            fn with_simd<S: Simd>(self, s: S) -> f64 {
                let lanes = S::$lanes;
                let (zero, one, four) = (s.$splat(0.0), s.$splat(1.0), s.$splat(4.0));
                let pixel = self.side / self.size as $t;
                let mut total = 0.0;
                for row in 0..self.size {
                    for column in (0..self.size).step_by(lanes) {
                        let mut xs = [0.0; 16];
                        for (k, v) in xs.iter_mut().enumerate().take(lanes) {
                            *v = self.x0 + (column + k) as $t * pixel;
                        }
                        let px = s.$load(&xs[..lanes]);
                        let py = s.$splat(self.y0 + row as $t * pixel);
                        let (mut x, mut y, cx, cy) = match self.julia {
                            Some((a, b)) => (px, py, s.$splat(a), s.$splat(b)),
                            None => (zero, zero, px, py),
                        };
                        let mut count = zero;
                        for _ in 0..256 {
                            let (xx, yy) = (s.$mul(x, x), s.$mul(y, y));
                            let inside = s.$le(s.$add(xx, yy), four);
                            if s.$first(inside) >= lanes {
                                break;
                            }
                            count = s.$add(count, s.$select(inside, one, zero));
                            y = s.$fma(s.$add(x, x), y, cy);
                            x = s.$add(s.$sub(xx, yy), cx);
                        }
                        total += s.$sum(count) as f64;
                    }
                }
                total
            }
        }
    };
}
escape!(
    Escape32,
    f32,
    F32_LANES,
    splat_f32s,
    partial_load_f32s,
    add_f32s,
    sub_f32s,
    mul_f32s,
    mul_add_e_f32s,
    less_than_or_equal_f32s,
    first_true_m32s,
    select_f32s,
    reduce_sum_f32s
);
escape!(
    Escape64,
    f64,
    F64_LANES,
    splat_f64s,
    partial_load_f64s,
    add_f64s,
    sub_f64s,
    mul_f64s,
    mul_add_e_f64s,
    less_than_or_equal_f64s,
    first_true_m64s,
    select_f64s,
    reduce_sum_f64s
);

fn julia(size: usize) -> Escape32 {
    Escape32 {
        size,
        julia: Some((-0.8, 0.156)),
        x0: -1.5,
        y0: -1.5,
        side: 3.0,
    }
}

fn mandel(size: usize) -> Escape64 {
    Escape64 {
        size,
        julia: None,
        x0: -2.0,
        y0: -1.3,
        side: 2.6,
    }
}

/// Iterations of z = c*sin(z) over a 32x32 picture. libm gives the same bits on every system.
const SINJULIA_32: u32 = 13971;

fn sinjulia(size: usize) -> u32 {
    let (cx, cy) = (1.0, 0.3);
    let mut total = 0;
    for row in 0..size {
        for column in 0..size {
            let mut x = (column as f64 / size as f64 - 0.5) * 6.0;
            let mut y = (row as f64 / size as f64 - 0.5) * 6.0;
            for _ in 0..32 {
                if y.abs() > 50.0 {
                    break;
                }
                let (re, im) = (libm::sin(x) * libm::cosh(y), libm::cos(x) * libm::sinh(y));
                (x, y) = (cx * re - cy * im, cx * im + cy * re);
                total += 1;
            }
        }
    }
    total
}

/// Ray tracer: 32 spheres on a plane; per pixel a primary, a shadow and one mirror ray,
/// one vector of rays at a time. Returns the summed brightness.
macro_rules! ray {
    ($module:ident, $t:ty, $vec:ident, $mask:ident, $lanes:ident, $splat:ident, $load:ident,
     $add:ident, $sub:ident, $mul:ident, $div:ident, $fma:ident, $sqrt:ident, $max:ident,
     $lt:ident, $gt:ident, $and:ident, $or:ident, $select:ident, $sum:ident) => {
        mod $module {
            use pulp::{Simd, WithSimd};

            const FAR: $t = <$t>::INFINITY;

            #[derive(Clone, Copy)]
            pub(super) struct Kernel {
                size: usize,
                /// x, y, z, radius, brightness
                spheres: [[$t; 5]; 32],
            }

            impl Kernel {
                pub fn new(size: usize) -> Self {
                    let spheres = std::array::from_fn(|i| {
                        let (column, row) = ((i % 8) as $t, (i / 8) as $t);
                        let radius = 0.35 + 0.12 * (i * 5 % 4) as $t;
                        [
                            (column - 3.5) * 1.5 + 0.3 * (i / 8 % 2) as $t,
                            radius + 0.25 * (i * 3 % 3) as $t,
                            5.0 + row * 2.2,
                            radius,
                            0.3 + 0.1 * (i * 3 % 7) as $t,
                        ]
                    });
                    Self { size, spheres }
                }
            }

            #[inline(always)]
            fn dot<S: Simd>(s: S, a: [S::$vec; 3], b: [S::$vec; 3]) -> S::$vec {
                s.$fma(a[0], b[0], s.$fma(a[1], b[1], s.$mul(a[2], b[2])))
            }

            /// Distance to the nearest hit (infinite for none), surface normal, brightness.
            #[inline(always)]
            fn trace<S: Simd>(
                s: S,
                spheres: &[[$t; 5]; 32],
                o: [S::$vec; 3],
                d: [S::$vec; 3],
            ) -> (S::$vec, [S::$vec; 3], S::$vec) {
                let (zero, one, near) = (s.$splat(0.0), s.$splat(1.0), s.$splat(1e-3));
                let mut best = s.$splat(FAR);
                let mut centre = [zero; 3];
                let (mut inverse, mut albedo) = (zero, zero);
                for sphere in spheres {
                    let c = [
                        s.$splat(sphere[0]),
                        s.$splat(sphere[1]),
                        s.$splat(sphere[2]),
                    ];
                    let oc = [s.$sub(o[0], c[0]), s.$sub(o[1], c[1]), s.$sub(o[2], c[2])];
                    let b = dot(s, oc, d);
                    let cc = s.$sub(dot(s, oc, oc), s.$splat(sphere[3] * sphere[3]));
                    // A miss gives NaN, which fails both comparisons.
                    let t = s.$sub(s.$sub(zero, b), s.$sqrt(s.$sub(s.$mul(b, b), cc)));
                    let hit: S::$mask = s.$and(s.$gt(t, near), s.$lt(t, best));
                    best = s.$select(hit, t, best);
                    for k in 0..3 {
                        centre[k] = s.$select(hit, c[k], centre[k]);
                    }
                    inverse = s.$select(hit, s.$splat(1.0 / sphere[3]), inverse);
                    albedo = s.$select(hit, s.$splat(sphere[4]), albedo);
                }
                let t = s.$div(s.$sub(zero, o[1]), d[1]);
                let ground = s.$and(s.$gt(t, near), s.$lt(t, best));
                best = s.$select(ground, t, best);
                albedo = s.$select(ground, s.$splat(0.5), albedo);
                let mut n = [zero; 3];
                for k in 0..3 {
                    let p = s.$fma(d[k], best, o[k]);
                    let up = if k == 1 { one } else { zero };
                    n[k] = s.$select(ground, up, s.$mul(s.$sub(p, centre[k]), inverse));
                }
                (best, n, albedo)
            }

            impl WithSimd for Kernel {
                type Output = f64;
                #[inline(always)]
                fn with_simd<S: Simd>(self, s: S) -> f64 {
                    let lanes = S::$lanes;
                    let (zero, one, two) = (s.$splat(0.0), s.$splat(1.0), s.$splat(2.0));
                    let (near, far) = (s.$splat(1e-3), s.$splat(FAR));
                    let (ambient, sky) = (s.$splat(0.15), s.$splat(0.7));
                    let light = [s.$splat(0.3578), s.$splat(0.8944), s.$splat(-0.2683)];
                    let eye = [zero, s.$splat(2.5), s.$splat(-1.0)];
                    let pixel = 1.6 / self.size as $t;
                    let mut total = 0.0;
                    for row in 0..self.size {
                        for column in (0..self.size).step_by(lanes) {
                            let mut us = [0.0; 16];
                            for (k, v) in us.iter_mut().enumerate().take(lanes) {
                                *v = (column + k) as $t * pixel - 0.8;
                            }
                            let v = s.$splat(0.55 - row as $t * pixel);
                            let mut d = [s.$load(&us[..lanes]), v, one];
                            let scale = s.$div(one, s.$sqrt(dot(s, d, d)));
                            for k in 0..3 {
                                d[k] = s.$mul(d[k], scale);
                            }

                            let (t, n, albedo) = trace(s, &self.spheres, eye, d);
                            let mut p = [zero; 3];
                            for k in 0..3 {
                                p[k] = s.$fma(d[k], t, eye[k]);
                            }
                            let mut shadow: S::$mask = s.$gt(zero, one);
                            for sphere in &self.spheres {
                                let oc = [
                                    s.$sub(p[0], s.$splat(sphere[0])),
                                    s.$sub(p[1], s.$splat(sphere[1])),
                                    s.$sub(p[2], s.$splat(sphere[2])),
                                ];
                                let b = dot(s, oc, light);
                                let cc = s.$sub(dot(s, oc, oc), s.$splat(sphere[3] * sphere[3]));
                                let hit =
                                    s.$sub(s.$sub(zero, b), s.$sqrt(s.$sub(s.$mul(b, b), cc)));
                                shadow = s.$or(shadow, s.$gt(hit, near));
                            }
                            let diffuse = s.$select(shadow, zero, s.$max(dot(s, n, light), zero));
                            let first = s.$mul(albedo, s.$add(ambient, diffuse));

                            let twice = s.$mul(two, dot(s, d, n));
                            let mut r = [zero; 3];
                            for k in 0..3 {
                                r[k] = s.$sub(d[k], s.$mul(twice, n[k]));
                            }
                            let (t2, n2, albedo2) = trace(s, &self.spheres, p, r);
                            let diffuse2 = s.$max(dot(s, n2, light), zero);
                            let second = s.$select(
                                s.$lt(t2, far),
                                s.$mul(albedo2, s.$add(ambient, diffuse2)),
                                sky,
                            );

                            let mixed = s.$fma(first, s.$splat(0.7), s.$mul(second, s.$splat(0.3)));
                            total += s.$sum(s.$select(s.$lt(t, far), mixed, sky)) as f64;
                        }
                    }
                    total
                }
            }
        }
    };
}
ray!(
    ray32,
    f32,
    f32s,
    m32s,
    F32_LANES,
    splat_f32s,
    partial_load_f32s,
    add_f32s,
    sub_f32s,
    mul_f32s,
    div_f32s,
    mul_add_e_f32s,
    sqrt_f32s,
    max_f32s,
    less_than_f32s,
    greater_than_f32s,
    and_m32s,
    or_m32s,
    select_f32s,
    reduce_sum_f32s
);
ray!(
    ray64,
    f64,
    f64s,
    m64s,
    F64_LANES,
    splat_f64s,
    partial_load_f64s,
    add_f64s,
    sub_f64s,
    mul_f64s,
    div_f64s,
    mul_add_e_f64s,
    sqrt_f64s,
    max_f64s,
    less_than_f64s,
    greater_than_f64s,
    and_m64s,
    or_m64s,
    select_f64s,
    reduce_sum_f64s
);

// --- stress kernel ---

/// The logistic map in its chaotic range: a single flipped bit grows until the result differs.
struct Chaos;

impl WithSimd for Chaos {
    type Output = ([u64; 12], bool);
    #[inline(always)]
    fn with_simd<S: Simd>(self, s: S) -> ([u64; 12], bool) {
        let r = s.splat_f64s(black_box(3.9999));
        let mut x = [s.splat_f64s(0.0); 12];
        for (c, v) in x.iter_mut().enumerate() {
            *v = s.splat_f64s(0.1 + c as f64 * 0.0625);
        }
        for _ in 0..65536 {
            for v in &mut x {
                let t = s.mul_f64s(r, *v);
                // t - t * x, exactly fused on every instruction set
                *v = s.negate_mul_add_f64s(t, *v, t);
            }
        }
        let mut out = [0; 12];
        let mut same = true;
        for (bits, v) in out.iter_mut().zip(&x) {
            let lanes: &[u64] = bytemuck::cast_slice(std::slice::from_ref(v));
            *bits = lanes[0];
            for &lane in lanes {
                same &= lane == lanes[0];
            }
        }
        (out, same)
    }
}

/// What `chaos` must return on any machine.
pub(crate) const CHAOS_EXPECTED: [u64; 12] = [
    0x3f449f371c8a4098,
    0x3fecd4684371af2a,
    0x3fae3893404e1c7e,
    0x3fe811af3551c433,
    0x3feab52c62926dd4,
    0x3fd5669663ea31af,
    0x3fee0679be0d91e4,
    0x3fafab1fcd19d1f5,
    0x3febbc7f8e792cb7,
    0x3fee914e50a7b4cc,
    0x3fc3a0f1972f17bd,
    0x3fe471d816eb9c20,
];

/// Twelve results and whether all vector lanes agreed.
pub(crate) fn chaos() -> ([u64; 12], bool) {
    Arch::new().dispatch(Chaos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_answers() {
        assert_eq!(queens(12), 14200);
        assert!(aes_vector_ok());
        let text = corpus(64 << 10);
        assert_eq!(text.len(), 64 << 10);
        assert_eq!(deflate_round_trip(&text), text);
        assert_eq!(chaos(), (CHAOS_EXPECTED, true));
        assert_eq!(Chaos.with_simd(Scalar), (CHAOS_EXPECTED, true));
        assert_eq!(sinjulia(32), SINJULIA_32);
    }

    #[test]
    fn simd_pictures_match_scalar() {
        for (simd, scalar) in [
            (Arch::new().dispatch(julia(32)), julia(32).with_simd(Scalar)),
            (
                Arch::new().dispatch(mandel(32)),
                mandel(32).with_simd(Scalar),
            ),
            (
                Arch::new().dispatch(ray32::Kernel::new(32)),
                ray32::Kernel::new(32).with_simd(Scalar),
            ),
            (
                Arch::new().dispatch(ray64::Kernel::new(32)),
                ray64::Kernel::new(32).with_simd(Scalar),
            ),
        ] {
            println!("simd {simd} scalar {scalar}");
            assert!(simd > 0.0 && close(simd, scalar));
        }
    }
}
