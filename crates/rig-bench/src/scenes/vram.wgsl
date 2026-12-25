// Video memory test: fill a buffer with a hash of the position, or check that it still holds it.
struct Params {
    seed: u32,
    invert: u32, // 0 or all ones
    check: u32,
    pad: u32,
}
struct Found {
    wrong: atomic<u32>,
    first: atomic<u32>, // lowest wrong word
}
@group(0) @binding(0) var<storage, read_write> data: array<vec4<u32>>;
@group(0) @binding(1) var<uniform> p: Params;
@group(0) @binding(2) var<storage, read_write> found: Found;

fn pattern(i: u32) -> vec4<u32> {
    var x = (vec4<u32>(i * 4u) + vec4<u32>(0u, 1u, 2u, 3u)) ^ vec4<u32>(p.seed);
    x = x * vec4<u32>(0x9E3779B9u) + vec4<u32>(0x7F4A7C15u);
    x = (x ^ (x >> vec4<u32>(16u))) * vec4<u32>(0x85EBCA6Bu);
    return x ^ (x >> vec4<u32>(13u)) ^ vec4<u32>(p.invert);
}

@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= arrayLength(&data)) {
        return;
    }
    if (p.check == 0u) {
        data[i] = pattern(i);
        return;
    }
    let diff = data[i] ^ pattern(i);
    for (var k = 0u; k < 4u; k++) {
        if (diff[k] != 0u) {
            atomicAdd(&found.wrong, 1u);
            atomicMin(&found.first, i * 4u + k);
        }
    }
}
