// Integer work with a known answer: gpu.rs runs the same loop on the CPU.
@group(0) @binding(0) var<storage, read_write> out: array<u32>;

@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    var x = id.x + 1u;
    var y = 0x9E3779B9u;
    for (var i = 0u; i < 4096u; i++) {
        x = x * y + 0x85EBCA6Bu;
        y = (y ^ (x >> 15u)) * 0xC2B2AE35u;
    }
    out[id.x] = x ^ y;
}
