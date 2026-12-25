// Prepended to every scene shader.
struct Globals {
    size: vec2<f32>,
    time: f32, // seconds, repeats every 10 s
    pad: f32,
}
@group(0) @binding(0) var<uniform> g: Globals;

const TAU = 6.2831853;
// One cycle per animation loop.
const LOOP_RATE = 0.62831853;

// One triangle that covers the screen.
@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

// Pixel position to view coordinates: y up, -1..1 over the height.
fn view_coords(pos: vec4<f32>) -> vec2<f32> {
    return vec2<f32>(pos.x * 2.0 - g.size.x, g.size.y - pos.y * 2.0) / g.size.y;
}
