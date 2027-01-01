// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
// Bloom: what a lens does with light too bright for it.
//
// The HDR scene is halved again and again, each step a little blurrier, and
// then added back up the same chain. A glow a hundred pixels wide costs a few
// small passes that way, where blurring the full picture that far would cost
// more than drawing it did. `crates/kerosene-render/src/gpu/bloom.rs` runs the
// chain; the tone-map pass mixes the result into the scene.
//
// Nothing is thresholded. Light is spread, not added: a dim wall gives away
// about what it gets back and looks the same, and a lamp forty times brighter
// than the wall beside it lights the wall. A threshold would instead have the
// glow snap on as a surface crossed it.

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VertexOut {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.clip_position = vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
    // Clip space is y-up, and a texture's rows go down.
    out.uv = vec2<f32>(corner.x, 1.0 - corner.y);
    return out;
}

fn tap(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(source, source_sampler, uv, 0.0).rgb;
}

// The scene is the one source that can hold anything. One pixel that is not a
// number would otherwise be spread across a third of the screen.
fn scene_tap(uv: vec2<f32>) -> vec3<f32> {
    return clamp(tap(uv), vec3<f32>(0.0), vec3<f32>(1000.0));
}

// How much one block of the first step counts. A single very bright pixel, a
// highlight on a bumpy floor, would otherwise own its block and flicker as the
// view moves it from one to the next.
fn block_weight(c: vec3<f32>) -> f32 {
    return 1.0 / (1.0 + dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)));
}

// Thirteen taps, as five overlapping blocks of four: Jimenez's filter, which
// stays still while the camera moves where a plain 2x2 average shimmers.
@fragment
fn fs_first(input: VertexOut) -> @location(0) vec4<f32> {
    let t = 1.0 / vec2<f32>(textureDimensions(source));
    let uv = input.uv;
    let a = scene_tap(uv + t * vec2<f32>(-2.0, -2.0));
    let b = scene_tap(uv + t * vec2<f32>(0.0, -2.0));
    let c = scene_tap(uv + t * vec2<f32>(2.0, -2.0));
    let d = scene_tap(uv + t * vec2<f32>(-2.0, 0.0));
    let e = scene_tap(uv);
    let f = scene_tap(uv + t * vec2<f32>(2.0, 0.0));
    let g = scene_tap(uv + t * vec2<f32>(-2.0, 2.0));
    let h = scene_tap(uv + t * vec2<f32>(0.0, 2.0));
    let i = scene_tap(uv + t * vec2<f32>(2.0, 2.0));
    let j = scene_tap(uv + t * vec2<f32>(-1.0, -1.0));
    let k = scene_tap(uv + t * vec2<f32>(1.0, -1.0));
    let l = scene_tap(uv + t * vec2<f32>(-1.0, 1.0));
    let m = scene_tap(uv + t * vec2<f32>(1.0, 1.0));

    let blocks = array<vec3<f32>, 5>(
        (j + k + l + m) * 0.25,
        (a + b + d + e) * 0.25,
        (b + c + e + f) * 0.25,
        (d + e + g + h) * 0.25,
        (e + f + h + i) * 0.25,
    );
    var sum = vec3<f32>(0.0);
    var total = 0.0;
    for (var n = 0; n < 5; n++) {
        let weight = select(0.125, 0.5, n == 0) * block_weight(blocks[n]);
        sum += blocks[n] * weight;
        total += weight;
    }
    return vec4<f32>(sum / total, 1.0);
}

@fragment
fn fs_down(input: VertexOut) -> @location(0) vec4<f32> {
    let t = 1.0 / vec2<f32>(textureDimensions(source));
    let uv = input.uv;
    var sum = tap(uv) * 0.125;
    sum += (tap(uv + t * vec2<f32>(-1.0, -1.0)) + tap(uv + t * vec2<f32>(1.0, -1.0))
        + tap(uv + t * vec2<f32>(-1.0, 1.0)) + tap(uv + t * vec2<f32>(1.0, 1.0))) * 0.125;
    sum += (tap(uv + t * vec2<f32>(0.0, -2.0)) + tap(uv + t * vec2<f32>(-2.0, 0.0))
        + tap(uv + t * vec2<f32>(2.0, 0.0)) + tap(uv + t * vec2<f32>(0.0, 2.0))) * 0.0625;
    sum += (tap(uv + t * vec2<f32>(-2.0, -2.0)) + tap(uv + t * vec2<f32>(2.0, -2.0))
        + tap(uv + t * vec2<f32>(-2.0, 2.0)) + tap(uv + t * vec2<f32>(2.0, 2.0))) * 0.03125;
    return vec4<f32>(sum, 1.0);
}

// How much of each level is the wider glow from the level below it. The blend
// keeps the rest, so the levels always add up to one picture's worth of light.
const SPREAD: f32 = 0.7;

@fragment
fn fs_up(input: VertexOut) -> @location(0) vec4<f32> {
    let t = 1.0 / vec2<f32>(textureDimensions(source));
    let uv = input.uv;
    var sum = tap(uv) * 4.0;
    sum += (tap(uv + vec2<f32>(0.0, -t.y)) + tap(uv + vec2<f32>(-t.x, 0.0))
        + tap(uv + vec2<f32>(t.x, 0.0)) + tap(uv + vec2<f32>(0.0, t.y))) * 2.0;
    sum += tap(uv - t) + tap(uv + vec2<f32>(t.x, -t.y)) + tap(uv + vec2<f32>(-t.x, t.y)) + tap(uv + t);
    return vec4<f32>(sum / 16.0, SPREAD);
}
