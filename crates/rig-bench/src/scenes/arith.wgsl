// Multiply-add chains. gpu.rs prepends `alias V`, `const ROUNDS`, `fn mad` and `fn start`.
// Each round is 32 multiply-adds on 4 lanes, so 256 operations per invocation.
@group(0) @binding(0) var<storage, read_write> out: array<V>;
@group(0) @binding(1) var<uniform> seed: vec4<f32>;

@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    var x = start(id.x, seed);
    var y = start(id.x + 7u, seed);
    for (var i = 0u; i < ROUNDS; i++) {
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
        x = mad(y, x, y); y = mad(x, y, x);
    }
    out[id.x % arrayLength(&out)] = x + y;
}
