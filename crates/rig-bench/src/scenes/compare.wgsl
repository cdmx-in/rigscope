// Counts pixels where a frame differs from its reference by more than `tolerance` in any channel.
@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var reference: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> wrong: atomic<u32>;
override tolerance: f32;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(frame);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let diff = abs(textureLoad(frame, id.xy, 0) - textureLoad(reference, id.xy, 0));
    if (any(diff > vec4<f32>(tolerance))) {
        atomicAdd(&wrong, 1u);
    }
}
