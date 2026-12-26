// A tunnel of 128 rings x 32 instanced torus knots, lit by 16 moving point lights.
// Vertices are computed from the index: ring = index / SIDES, side = index % SIDES.
const RINGS = 128.0;
const SIDES = 8u;
const LIGHTS = 16;
const PER_RING = 32u;
const TUNNEL_RINGS = 128.0;
const GAP = 1.25; // between rings of knots
const WALL = 7.5; // tunnel radius
const NEAR = 0.2;
const FAR = 200.0;
const FOCAL = 1.25;

struct Vertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) @interpolate(flat) colour: vec3<f32>,
}

struct Camera {
    eye: vec3<f32>,
    right: vec3<f32>,
    up: vec3<f32>,
    forward: vec3<f32>,
}

// The tunnel winds, and the camera follows it.
fn path(z: f32) -> vec2<f32> {
    let a = z * 0.045;
    return vec2<f32>(sin(a) * 4.0, sin(a * 1.7) * 2.5);
}

fn camera() -> Camera {
    let t = g.time * LOOP_RATE;
    let eye = vec3<f32>(path(0.0) + vec2<f32>(sin(t), cos(t)) * 1.6, -2.0);
    let forward = normalize(vec3<f32>(path(22.0), 22.0) - eye);
    let roll = sin(t) * 0.25;
    let right = normalize(cross(forward, vec3<f32>(sin(roll), cos(roll), 0.0)));
    return Camera(eye, right, cross(right, forward), forward);
}

fn hash3(i: u32) -> vec3<f32> {
    var h = i * 0x8da6b343u + 0x3c6ef372u;
    h = (h ^ (h >> 13u)) * 0x5bd1e995u;
    h = (h ^ (h >> 15u)) * 0x27d4eb2du;
    return unpack4x8unorm(h ^ (h >> 16u)).xyz;
}

// A (2,3) torus knot.
fn knot(a: f32) -> vec3<f32> {
    let r = 2.0 + cos(3.0 * a);
    return vec3<f32>(r * cos(2.0 * a), r * sin(2.0 * a), sin(3.0 * a)) * 0.27;
}

// Rotate v around the unit axis k.
fn spin(v: vec3<f32>, k: vec3<f32>, angle: f32) -> vec3<f32> {
    let c = cos(angle);
    return v * c + cross(k, v) * sin(angle) + k * dot(k, v) * (1.0 - c);
}

@vertex
fn vs(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Vertex {
    let a = f32(index / SIDES) / RINGS * TAU;
    let side = f32(index % SIDES) / f32(SIDES) * TAU;
    let centre = knot(a);
    let tangent = normalize(knot(a + 0.01) - knot(a - 0.01));
    let binormal = normalize(cross(tangent, centre));
    let across = cross(binormal, tangent);
    let n = across * cos(side) + binormal * sin(side);
    let local = centre + n * 0.17;

    let r = hash3(instance);
    let axis = normalize(r - 0.5 + vec3<f32>(0.001, 0.002, 0.003));
    // A whole number of turns per loop, so the animation has no seam.
    let angle = r.x * TAU + g.time * LOOP_RATE * (1.0 + floor(r.y * 2.99));
    let ring = instance / PER_RING;
    // The rings fly towards the camera, 8 per loop, and come back at the far end.
    let length = TUNNEL_RINGS * GAP;
    let z = (f32(ring) * GAP - g.time * 0.8 * GAP + length) % length;
    let around = (f32(instance % PER_RING) + 0.5 * f32(ring % 2u)) / f32(PER_RING) * TAU + z * 0.02;
    let wall = WALL + (r.z - 0.5) * 1.8;
    let place = vec3<f32>(path(z) + vec2<f32>(cos(around), sin(around)) * wall, z + (r.x - 0.5) * 0.6);
    let world = spin(local, axis, angle) * (0.8 + 0.4 * r.y) + place;

    let cam = camera();
    let v = world - cam.eye;
    let view = vec3<f32>(dot(v, cam.right), dot(v, cam.up), dot(v, cam.forward));
    let clip = vec4<f32>(
        view.x * FOCAL * g.size.y / g.size.x,
        view.y * FOCAL,
        (view.z - NEAR) * FAR / (FAR - NEAR),
        view.z,
    );
    // Neutral metal, so that the coloured lamps show, with a few gold knots.
    var colour = vec3<f32>(0.3, 0.33, 0.4) + vec3<f32>(0.4) * r.z * r.z;
    if (r.y > 0.92) {
        colour = vec3<f32>(0.95, 0.62, 0.18);
    }
    return Vertex(clip, world, spin(n, axis, angle), colour);
}

@fragment
fn fs(in: Vertex) -> @location(0) vec4<f32> {
    let cam = camera();
    let n = normalize(in.normal);
    let to_eye = normalize(cam.eye - in.world);
    let headlight = max(dot(n, to_eye), 0.0);
    var colour = in.colour * (0.012 + 0.05 * headlight);
    for (var i = 0; i < LIGHTS; i++) {
        let fi = f32(i);
        let turn = g.time * LOOP_RATE * (1.0 + f32(i % 3)) + fi * 2.399;
        let z = 4.0 + fi * 5.5 + 2.5 * sin(g.time * LOOP_RATE + fi);
        let lamp = vec3<f32>(path(z) + vec2<f32>(cos(turn), sin(turn)) * 4.5, z);
        let d = lamp - in.world;
        let d2 = dot(d, d);
        let l = d * inverseSqrt(d2);
        let power = 130.0 / (5.0 + d2 + d2 * d2 * 0.02);
        let tone = pow(0.5 + 0.5 * cos(TAU * (vec3<f32>(0.0, 0.33, 0.67) + fi * 0.19)), vec3<f32>(2.5));
        let diffuse = max(dot(n, l), 0.0);
        let spec = pow(max(dot(n, normalize(l + to_eye)), 0.0), 48.0);
        colour += tone * power * (in.colour * diffuse + vec3<f32>(spec) * 0.7);
    }
    let fog = exp(-max(distance(cam.eye, in.world) - 20.0, 0.0) * 0.022);
    colour = mix(vec3<f32>(0.01, 0.014, 0.04), colour, fog);
    colour = colour / (1.0 + colour * 0.8);
    return vec4<f32>(pow(colour, vec3<f32>(1.0 / 2.2)), 1.0);
}
