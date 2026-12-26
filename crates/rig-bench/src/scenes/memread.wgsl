// Video memory read bandwidth: every invocation sums 256 vectors.
@group(0) @binding(0) var<storage, read> data: array<vec4<u32>>;
@group(0) @binding(1) var<storage, read_write> out: array<vec4<u32>>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    var sum = vec4<u32>(0u);
    let base = id.x * 256u;
    for (var i = 0u; i < 256u; i++) {
        sum += data[base + i];
    }
    out[id.x] = sum;
}
