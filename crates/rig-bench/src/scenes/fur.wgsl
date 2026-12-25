// Furry torus. A ray is sphere traced to the outer fur shell and then walks through the hair layer.
const MAJOR = 1.0;
const MINOR = 0.44;
const FUR = 0.25;
const CELLS_U = 230; // hair cells around the ring
const CELLS_V = 96;  // hair cells around the tube
const FUR_STEPS = 48;
const STEP = 0.0115;

fn hash2(p: vec2<i32>, period: vec2<i32>) -> vec4<f32> {
    let w = vec2<u32>((p % period + period) % period);
    var h = w.x * 0x8da6b343u ^ w.y * 0xd8163841u;
    h = (h ^ (h >> 13u)) * 0x5bd1e995u;
    h = (h ^ (h >> 15u)) * 0x27d4eb2du;
    return unpack4x8unorm(h ^ (h >> 16u));
}

// Value noise that wraps after `period` cells.
fn noise(x: vec2<f32>, period: vec2<i32>) -> f32 {
    let c = vec2<i32>(floor(x));
    let f = fract(x);
    let s = f * f * (3.0 - 2.0 * f);
    let a = hash2(c, period).x;
    let b = hash2(c + vec2<i32>(1, 0), period).x;
    let d = hash2(c + vec2<i32>(0, 1), period).x;
    let e = hash2(c + vec2<i32>(1, 1), period).x;
    return mix(mix(a, b, s.x), mix(d, e, s.x), s.y);
}

fn torus(p: vec3<f32>) -> f32 {
    return length(vec2<f32>(length(p.xz) - MAJOR, p.y)) - MINOR;
}

// World direction into the slowly tumbling object.
fn to_object(v: vec3<f32>) -> vec3<f32> {
    let tilt = 0.95 + 0.3 * sin(g.time * LOOP_RATE);
    let spin = g.time * LOOP_RATE;
    let c1 = cos(tilt);
    let s1 = sin(tilt);
    let a = vec3<f32>(v.x, c1 * v.y + s1 * v.z, c1 * v.z - s1 * v.y);
    let c2 = cos(spin);
    let s2 = sin(spin);
    return vec3<f32>(c2 * a.x - s2 * a.z, a.y, s2 * a.x + c2 * a.z);
}

struct Strand {
    density: f32,
    tone: f32,
    height: f32, // 0 at the skin, 1 at the longest tip
    uv: vec2<f32>,
}

fn strand(p: vec3<f32>, down: vec3<f32>) -> Strand {
    let h = clamp(torus(p) / FUR, 0.0, 1.0);
    // Gravity and a breeze bend the hair, so look for the root against the bend.
    let phase = g.time * LOOP_RATE * 2.0;
    let wind = vec3<f32>(
        sin(5.0 * p.y + 3.0 * p.z + phase),
        sin(4.0 * p.z + 3.0 * p.x - phase),
        sin(5.0 * p.x + 3.0 * p.y + phase),
    ) * 0.045;
    let root = p - (down * 0.13 + wind) * h * h;
    let uv = vec2<f32>(atan2(root.z, root.x), atan2(root.y, length(root.xz) - MAJOR)) / TAU;
    let c = uv * vec2<f32>(f32(CELLS_U), f32(CELLS_V));
    let first = floor(c - 0.5);
    var best = 0.0;
    var tone = 0.5;
    for (var j = 0; j < 2; j++) {
        for (var i = 0; i < 2; i++) {
            let cell = first + vec2<f32>(f32(i), f32(j));
            let r = hash2(vec2<i32>(cell), vec2<i32>(CELLS_U, CELLS_V));
            let reach = 0.5 + 0.5 * r.z; // strand length
            if (h < reach) {
                let centre = cell + 0.5 + (r.xy - 0.5) * 0.8;
                let radius = 0.66 * (1.0 - 0.75 * h / reach);
                let cover = clamp((radius - length(c - centre)) / 0.24, 0.0, 1.0);
                if (cover > best) {
                    best = cover;
                    tone = r.w;
                }
            }
        }
    }
    return Strand(best, tone, h, uv);
}

// Coat pattern: ginger with dark rings and a cream inner side.
fn coat(uv: vec2<f32>) -> vec3<f32> {
    let wobble = noise(uv * vec2<f32>(24.0, 12.0), vec2<i32>(24, 12));
    let fine = noise(uv * vec2<f32>(96.0, 40.0), vec2<i32>(96, 40));
    let ring = smoothstep(-0.1, 0.55, sin(TAU * (uv.x * 11.0 + 0.55 * wobble + 0.08 * sin(TAU * uv.y * 3.0))));
    var c = mix(vec3<f32>(0.86, 0.33, 0.045), vec3<f32>(0.13, 0.035, 0.015), ring);
    let belly = smoothstep(0.25, 0.42, abs(uv.y) + 0.07 * (wobble - 0.5));
    c = mix(c, vec3<f32>(0.85, 0.68, 0.45), belly * 0.85);
    return c * (0.75 + 0.5 * fine);
}

fn backdrop(q: vec2<f32>) -> vec3<f32> {
    let r = length(q - vec2<f32>(-0.25, 0.3));
    var c = mix(vec3<f32>(0.055, 0.075, 0.15), vec3<f32>(0.004, 0.004, 0.012), smoothstep(0.0, 2.0, r));
    let floor_shadow = length((q - vec2<f32>(0.1, -0.9)) * vec2<f32>(0.55, 2.6));
    c *= 0.35 + 0.65 * smoothstep(0.1, 0.9, floor_shadow);
    return c;
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let q = view_coords(pos);
    let ro = to_object(vec3<f32>(0.0, 0.0, 3.95));
    let rd = to_object(normalize(vec3<f32>(q, -2.3)));
    let down = to_object(vec3<f32>(0.0, -1.0, 0.0));
    let light = to_object(normalize(vec3<f32>(-0.55, 0.65, 0.52)));

    var colour = vec3<f32>(0.0);
    var opacity = 0.0;
    let outer = MAJOR + MINOR + FUR;
    let b = dot(ro, rd);
    let disc = b * b - dot(ro, ro) + outer * outer;
    if (disc > 0.0) {
        let far = -b + sqrt(disc);
        var t = max(-b - sqrt(disc), 0.0);
        // Sphere trace to the outside of the fur.
        for (var i = 0; i < 80; i++) {
            let d = torus(ro + rd * t) - FUR;
            if (d < 0.002 || t > far) {
                break;
            }
            t += d;
        }
        for (var i = 0; i < FUR_STEPS; i++) {
            if (t > far || opacity > 0.98) {
                break;
            }
            let p = ro + rd * t;
            let d = torus(p);
            if (d > FUR + 0.003) {
                t += d - FUR + 0.003; // left the fur: jump to the next patch
                continue;
            }
            let axis = vec3<f32>(p.x, 0.0, p.z) * (MAJOR / max(length(p.xz), 0.0001));
            let n = normalize(p - axis);
            if (d < 0.0) {
                let uv = vec2<f32>(atan2(p.z, p.x), atan2(p.y, length(p.xz) - MAJOR)) / TAU;
                colour += (1.0 - opacity) * coat(uv) * 0.12 * (0.4 + max(dot(n, light), 0.0));
                opacity = 1.0;
                break;
            }
            let s = strand(p, down);
            if (s.density > 0.01) {
                // Hair lighting: brightness follows the angle to the strand, not to a surface.
                let tangent = normalize(n + down * 0.8 * s.height + vec3<f32>(s.tone - 0.5) * 0.45);
                let tl = dot(tangent, light);
                let facing = clamp(dot(n, light) * 0.75 + 0.35, 0.0, 1.0);
                let diffuse = sqrt(max(1.0 - tl * tl, 0.0)) * facing;
                let th = dot(tangent, normalize(light - rd));
                let shine = pow(max(1.0 - th * th, 0.0), 60.0) * facing;
                var shade = 0.0;
                for (var k = 1; k <= 4; k++) {
                    shade += strand(p + light * (0.03 * f32(k)), down).density;
                }
                let lit = exp(-0.85 * shade);
                let depth = 0.1 + 0.9 * s.height * s.height;
                let rim = pow(1.0 - abs(dot(n, rd)), 3.0);
                var albedo = coat(s.uv) * (0.65 + 0.7 * s.tone);
                albedo = mix(albedo, albedo + vec3<f32>(0.25, 0.2, 0.13), smoothstep(0.55, 1.0, s.height) * 0.45);
                var c = albedo * (vec3<f32>(0.22, 0.24, 0.38) * depth + vec3<f32>(2.1, 1.8, 1.45) * diffuse * lit * (0.3 + 0.7 * depth));
                c += vec3<f32>(1.0, 0.85, 0.65) * shine * lit * s.height * 0.55;
                c += vec3<f32>(0.16, 0.32, 0.9) * rim * s.height * s.height * 0.5;
                let a = s.density * 0.75;
                colour += (1.0 - opacity) * a * c;
                opacity += (1.0 - opacity) * a;
            }
            t += STEP;
        }
    }
    colour += (1.0 - opacity) * backdrop(q);
    colour *= 1.0 - 0.12 * dot(q, q) * 0.5;
    return vec4<f32>(pow(colour / (1.0 + colour * 0.18), vec3<f32>(1.0 / 2.2)), 1.0);
}
