// Video memory read bandwidth: every invocation sums 256 vectors, each vector exactly once.
// A workgroup walks one block of 64 x 256 vectors together: neighbouring invocations read neighbouring
// vectors, so the GPU can fetch them as one wide access. A run of 256 per invocation put them 4 KiB apart.
@group(0) @binding(0) var<storage, read> data: array<vec4<u32>>;
@group(0) @binding(1) var<storage, read_write> out: array<vec4<u32>>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    var sum = vec4<u32>(0u);
    let base = (id.x / 64u) * (64u * 256u) + id.x % 64u;
    for (var i = 0u; i < 256u; i++) {
        sum += data[base + i * 64u];
    }
    out[id.x] = sum;
}
