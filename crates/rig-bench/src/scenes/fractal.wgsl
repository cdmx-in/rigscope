// Ray marched folded-box fractal with soft shadows and ambient occlusion.
const SCALE = -1.8;
const FOLDS = 12;
const STEPS = 128;

struct Field {
    dist: f32,
    trap: vec2<f32>, // smallest radius and axis distance seen while folding
}

fn field(p: vec3<f32>) -> Field {
    var z = p;
    var dr = 1.0;
    var trap = vec2<f32>(100.0);
    for (var i = 0; i < FOLDS; i++) {
        z = clamp(z, vec3<f32>(-1.0), vec3<f32>(1.0)) * 2.0 - z; // box fold
        let r2 = dot(z, z);
        let k = clamp(1.0 / max(r2, 0.0001), 1.0, 4.0); // sphere fold
        z = z * (k * SCALE) + p;
        dr = dr * k * abs(SCALE) + 1.0;
        if (i < 5) {
            trap = min(trap, vec2<f32>(r2, abs(z.y)));
        }
    }
    let dist = (length(z) - (abs(SCALE) - 1.0)) / dr - pow(abs(SCALE), f32(1 - FOLDS));
    return Field(dist, trap);
}

fn normal(p: vec3<f32>, e: f32) -> vec3<f32> {
    let k = vec2<f32>(1.0, -1.0);
    return normalize(k.xyy * field(p + k.xyy * e).dist + k.yyx * field(p + k.yyx * e).dist
        + k.yxy * field(p + k.yxy * e).dist + k.xxx * field(p + k.xxx * e).dist);
}

fn soft_shadow(ro: vec3<f32>, rd: vec3<f32>) -> f32 {
    var light = 1.0;
    var t = 0.02;
    for (var i = 0; i < 32; i++) {
        let d = field(ro + rd * t).dist;
        light = min(light, 9.0 * d / t);
        t += clamp(d, 0.012, 0.35);
        if (light < 0.01 || t > 5.0) {
            break;
        }
    }
    return clamp(light, 0.0, 1.0);
}

fn occlusion(p: vec3<f32>, n: vec3<f32>) -> f32 {
    var occ = 0.0;
    var weight = 1.0;
    for (var i = 1; i <= 5; i++) {
        let h = 0.035 * f32(i);
        occ += (h - field(p + n * h).dist) * weight;
        weight *= 0.72;
    }
    return clamp(1.0 - 4.5 * occ, 0.0, 1.0);
}

fn sky(rd: vec3<f32>) -> vec3<f32> {
    return mix(vec3<f32>(0.09, 0.045, 0.07), vec3<f32>(0.015, 0.03, 0.085), clamp(rd.y * 1.3 + 0.5, 0.0, 1.0));
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let q = view_coords(pos);
    let turn = 0.72 + 0.4 * sin(g.time * LOOP_RATE);
    let radius = 4.25 + 0.35 * cos(g.time * LOOP_RATE);
    let ro = vec3<f32>(sin(turn) * radius, radius * 0.5, cos(turn) * radius);
    let forward = normalize(vec3<f32>(0.0, 0.15, 0.0) - ro);
    let right = normalize(cross(forward, vec3<f32>(0.0, 1.0, 0.0)));
    let up = cross(right, forward);
    let rd = normalize(forward * 2.3 + right * q.x + up * q.y);
    let sun = normalize(vec3<f32>(0.72, 0.56, 0.38));

    var t = 0.0;
    var hit = false;
    var steps = 0;
    var trap = vec2<f32>(0.0);
    let pixel = 1.0 / (2.3 * g.size.y);
    for (var i = 0; i < STEPS; i++) {
        steps = i;
        let f = field(ro + rd * t);
        if (f.dist < max(pixel * t, 0.0004)) {
            hit = true;
            trap = f.trap;
            break;
        }
        t += f.dist;
        if (t > 16.0) {
            break;
        }
    }
    let glow = f32(steps) / f32(STEPS);
    var colour = sky(rd);
    if (hit) {
        let p = ro + rd * t;
        let n = normal(p, max(pixel * t, 0.0005));
        var albedo = mix(vec3<f32>(0.62, 0.13, 0.025), vec3<f32>(0.015, 0.17, 0.23), smoothstep(0.1, 0.85, trap.x));
        albedo = mix(albedo, vec3<f32>(0.62, 0.45, 0.2), smoothstep(0.5, 1.5, trap.y) * 0.8);
        let diffuse = max(dot(n, sun), 0.0);
        let shadow = soft_shadow(p + n * 0.004, sun);
        let ao = occlusion(p, n);
        let bounce = max(dot(n, -sun), 0.0);
        let spec = pow(max(dot(reflect(rd, n), sun), 0.0), 28.0) * shadow;
        colour = albedo * (vec3<f32>(2.3, 1.8, 1.25) * diffuse * shadow
            + vec3<f32>(0.22, 0.34, 0.65) * (0.55 + 0.45 * n.y) * ao * ao
            + vec3<f32>(0.3, 0.12, 0.1) * bounce * ao
            + vec3<f32>(0.3, 0.24, 0.35) * max(dot(n, -rd), 0.0) * ao);
        colour += vec3<f32>(1.0, 0.85, 0.6) * spec * 0.7;
        colour = mix(colour, sky(rd), 1.0 - exp(-0.0022 * max(t - 4.0, 0.0) * max(t - 4.0, 0.0)));
    }
    colour += vec3<f32>(0.3, 0.16, 0.5) * glow * glow * 0.55;
    colour = colour / (1.0 + colour * 0.35);
    return vec4<f32>(pow(colour, vec3<f32>(1.0 / 2.2)) * (1.0 - 0.1 * dot(q, q)), 1.0);
}
