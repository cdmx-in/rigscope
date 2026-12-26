// 64 full screen alpha blended layers of one procedural texture: fill rate.
// Each layer lights up one ring, small and cool far away, large and warm close by: a tunnel of clouds.
const LAYERS = 64.0;

@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;

struct Layer {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) tint: vec3<f32>,
    @location(2) screen: vec2<f32>,
    @location(3) @interpolate(flat) radius2: f32,
}

@vertex
fn vs(@builtin(vertex_index) i: u32, @builtin(instance_index) layer: u32) -> Layer {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    let near = f32(layer) / (LAYERS - 1.0); // layers are drawn back to front
    let drift = vec2<f32>(cos(g.time * LOOP_RATE + near * 2.5), sin(g.time * LOOP_RATE * 2.0 + near * 3.5)) * (0.3 - 0.27 * near);
    let screen = p * vec2<f32>(g.size.x / g.size.y, 1.0) - drift;
    let turn = f32(layer) * 2.399 + sin(g.time * LOOP_RATE + f32(layer)) * 0.25;
    let c = cos(turn);
    let s = sin(turn);
    let radius = 0.1 + 1.75 * near * near;
    let uv = mat2x2<f32>(c, s, -s, c) * screen * (0.22 / (radius + 0.12)) + vec2<f32>(f32(layer) * 0.3771, f32(layer) * 0.6113);
    // Blue and violet in the distance, through magenta to amber up close.
    let hue = mix(vec3<f32>(0.1, 0.45, 1.0), vec3<f32>(0.75, 0.12, 0.85), smoothstep(0.15, 0.55, near));
    let tint = mix(hue, vec3<f32>(1.0, 0.5, 0.12), smoothstep(0.55, 0.95, near));
    return Layer(vec4<f32>(p, 0.0, 1.0), uv, tint, screen, radius * radius);
}

@fragment
fn fs(in: Layer) -> @location(0) vec4<f32> {
    let t = textureSample(picture, smooth_sampler, in.uv);
    let x = (dot(in.screen, in.screen) - in.radius2) / (in.radius2 * 0.75 + 0.02);
    let ring = max(1.0 - x * x, 0.0);
    let colour = in.tint * (0.1 + 1.5 * t.r * t.r) + vec3<f32>(t.g * t.g * 1.4);
    return vec4<f32>(colour, t.a * (ring * 0.42 + 0.006));
}
