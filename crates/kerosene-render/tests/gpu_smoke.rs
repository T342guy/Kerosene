// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The renderer on a real device.
//!
//! The unit tests validate each shader with naga, which catches a typo but not
//! a pipeline that disagrees with its render pass: a sample count, a target
//! format, a texel format a lightmap is uploaded in. Those only fail when wgpu
//! is asked to build and run them, so this test does: one lit quad, drawn
//! through the HDR target with and without MSAA, tone-mapped, and read back.
//!
//! A machine with no adapter at all -- a CI runner without even a software
//! rasteriser -- skips rather than fails. Where there is one, a validation
//! error panics inside wgpu and fails the test, which is the point.
use kerosene_rhi::wgpu;

use kerosene_math::{Angles, Mat4, Pose, Vec3};
use kerosene_render::gpu::{
    CameraUniform, Display, GpuProbes, MapResources, ModelUniform, Renderer,
};
use kerosene_render::lights::{DynamicLight, LightFrame};
use kerosene_render::{Camera, View};
use kerosene_world::cubemaps::FACES;
use kerosene_world::{
    Chunk, Cubemaps, LightPage, Material, Model, NO_PAGE, NO_PROBE, Probe, Section, Vertex, World,
    encode_rgb9e5,
};

const SIZE: u32 = 64;
const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// One 64-unit floor quad facing +Z, lit to `light` (in 0..255 terms),
/// wearing `material`.
fn lit_quad(light: u8, material: &str) -> World {
    let mut world = World {
        materials: vec![Material {
            name: material.to_string(),
            size: (64, 64),
            reflectivity: [0.5; 3],
            flags: 0,
        }],
        sections: vec![Section::default()],
        models: vec![Model::default()],
        lightmaps: vec![LightPage {
            width: 5,
            height: 5,
            section: 0,
            texels: vec![encode_rgb9e5(Vec3::splat(f32::from(light) / 255.0)); 25],
        }],
        ..Default::default()
    };
    add_quad(&mut world, [(-32.0, -32.0), (32.0, 32.0)], 0.0, 0);
    world
}

/// Add a level quad between two corners at a height, facing up, or down if it
/// takes no light.
fn add_quad(world: &mut World, [low, high]: [(f32, f32); 2], z: f32, page: u32) {
    let up = if page == NO_PAGE { -1.0 } else { 1.0 };
    let mut corners = [low, (high.0, low.1), high, (low.0, high.1)];
    if up < 0.0 {
        corners.reverse();
    }
    let base = world.vertices.len() as u32;
    world.vertices.extend(corners.map(|(x, y)| Vertex {
        position: [x, y, z],
        normal: [0.0, 0.0, up],
        uv: [x / 64.0, -y / 64.0],
        lightmap_uv: [x / 64.0 + 0.5, y / 64.0 + 0.5],
        tangent: [1.0, 0.0, 0.0, -up],
        probe: NO_PROBE,
    }));
    world.chunks.push(Chunk {
        mins: [low.0, low.1, z],
        maxs: [high.0, high.1, z],
        page,
        first_index: world.indices.len() as u32,
        index_count: 6,
        ..Default::default()
    });
    world.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    world.sections[0].vertex_count = world.vertices.len() as u32;
    world.sections[0].index_count = world.indices.len() as u32;
    world.models[0].chunk_count = world.chunks.len() as u32;
}

/// The floor quad, and a 16-unit quad at z = 32 over its centre, facing down:
/// seen from above it is back-facing and culled, so it draws nothing -- but it
/// is still there to cast a shadow.
fn with_roof(light: u8, material: &str) -> World {
    let mut world = lit_quad(light, material);
    add_quad(&mut world, [(-8.0, -8.0), (8.0, 8.0)], 32.0, NO_PAGE);
    world
}

/// Everything the GPU needs of a world of one section.
fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &Renderer,
    world: &World,
    vfs: &kerosene_vfs::Vfs,
) -> MapResources {
    let probes = GpuProbes::upload(device, queue, world.cubemaps.as_ref());
    MapResources::upload(device, queue, renderer, world, 0, &probes, vfs)
}

/// Draw all of a world that is solid.
fn draw(renderer: &Renderer, pass: &mut wgpu::RenderPass, world: &World, gpu: &MapResources) {
    let drawn = renderer.draw_world(pass, world, gpu, &gpu.chunks, 0);
    assert_eq!(drawn.surfaces_drawn, gpu.chunks.len());
}

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(kerosene_rhi::gpu::offscreen())
}

/// Draw the quad from above and return the tone-mapped centre pixel.
fn render_centre(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut Renderer,
    world: &World,
    resources: &MapResources,
) -> [u8; 4] {
    let image = render(device, queue, renderer, world, resources, &[]);
    pixel(&image, SIZE / 2, SIZE / 2)
}

fn pixel(image: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y * SIZE + x) * 4) as usize;
    [image[at], image[at + 1], image[at + 2], image[at + 3]]
}

fn brightness(p: [u8; 4]) -> u32 {
    p[..3].iter().map(|&c| c as u32).sum()
}

/// Draw the scene from above, with `lights` and their shadows, and return
/// the tone-mapped image, four bytes a pixel.
fn render(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut Renderer,
    world: &World,
    resources: &MapResources,
    lights: &[DynamicLight],
) -> Vec<u8> {
    renderer.ensure_targets(device, SIZE, SIZE);

    let camera = Camera {
        position: Vec3::new(0.0, 0.0, 64.0),
        angles: Angles::new(89.0, 0.0, 0.0),
        aspect: 1.0,
        ..Default::default()
    };
    renderer.update_camera(queue, &CameraUniform::from_camera(&camera, 0.0));
    let light_frame = LightFrame::build(lights, &camera, SIZE, SIZE);
    renderer.update_lights(device, queue, &light_frame);
    // Every model slot at the identity, the world's included; an unwritten
    // buffer is a zero matrix, which draws everything at one point.
    renderer.update_models(device, queue, &[]);
    renderer.update_display(queue, &Display::default());

    shoot(
        device,
        queue,
        renderer,
        |encoder| {
            for (layer, (view, light)) in light_frame.shadow_views.iter().enumerate() {
                let frustum = kerosene_render::Frustum::from_view_projection(*view);
                let view = View::new(world, lights[*light].origin, frustum);
                let seen = view.chunks(world, &resources.chunks);
                let mut pass = renderer.begin_shadow_pass(encoder, layer);
                renderer.draw_world_shadow(&mut pass, layer, world, resources, &seen, 0);
            }
        },
        |pass| draw(renderer, pass, world, resources),
    )
}

/// One frame: what comes `before` the scene pass, the `scene` itself over
/// black, and the tone-mapping, read back four bytes a pixel.
fn shoot(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &Renderer,
    before: impl FnOnce(&mut wgpu::CommandEncoder),
    scene: impl FnOnce(&mut wgpu::RenderPass),
) -> Vec<u8> {
    let output = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("output"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OUTPUT_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    // 256 bytes a row is wgpu's copy alignment; 64 texels of four bytes is
    // exactly that.
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (SIZE * SIZE * 4) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    before(&mut encoder);
    scene(&mut renderer.begin_scene_pass(&mut encoder, wgpu::Color::BLACK));
    renderer.tonemap(&mut encoder, &output.create_view(&Default::default()));
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: Some(SIZE),
            },
        },
        output.size(),
    );
    queue.submit([encoder.finish()]);

    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("readback maps"));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device finishes");
    slice.get_mapped_range().unwrap().to_vec()
}

/// Looking straight down from `height`. World +Y is screen left.
fn camera_above(height: f32) -> Camera {
    Camera {
        position: Vec3::new(0.0, 0.0, height),
        angles: Angles::new(89.0, 0.0, 0.0),
        aspect: 1.0,
        ..Default::default()
    }
}

/// A content directory holding one model, [`cube_model`], as `test/cube`.
/// Removed when it goes.
struct CubeContent(std::path::PathBuf, kerosene_vfs::Vfs);

impl CubeContent {
    fn new(name: &str) -> CubeContent {
        let dir = std::env::temp_dir().join(format!("kerosene-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("models/test")).unwrap();
        std::fs::write(dir.join("models/test/cube.kmdl"), cube_model().to_bytes()).unwrap();
        let mut vfs = kerosene_vfs::Vfs::new();
        vfs.add_directory(&dir, "test");
        CubeContent(dir, vfs)
    }
}

impl Drop for CubeContent {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What the scene shaders bind for a world with nothing in it: a model is
/// drawn with a world's bind group whether or not any of the world is.
fn empty_frame(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &Renderer,
    vfs: &kerosene_vfs::Vfs,
) -> wgpu::BindGroup {
    upload(device, queue, renderer, &World::default(), vfs).unlit
}

/// Set up a frame seen by `camera`, with no lights and nothing posed.
fn begin(device: &wgpu::Device, queue: &wgpu::Queue, renderer: &mut Renderer, camera: &Camera) {
    renderer.ensure_targets(device, SIZE, SIZE);
    renderer.update_camera(queue, &CameraUniform::from_camera(camera, 0.0));
    renderer.update_models(device, queue, &[]);
    let lights = LightFrame::build(&[], camera, SIZE, SIZE);
    renderer.update_lights(device, queue, &lights);
    renderer.update_display(queue, &Display::default());
}

#[test]
fn a_lit_quad_draws_through_hdr_msaa_and_the_tonemap() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };

    let dim = lit_quad(40, "missing/on/purpose");
    let bright = lit_quad(255, "missing/on/purpose");
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let vfs = kerosene_vfs::Vfs::new();

    let mut centres = Vec::new();
    for world in [&dim, &bright] {
        let resources = upload(&device, &queue, &renderer, world, &vfs);

        for msaa in [1, 4] {
            assert_eq!(renderer.set_msaa(&device, msaa), msaa);
            let pixel = render_centre(&device, &queue, &mut renderer, world, &resources);
            centres.push(pixel);
        }
    }

    for pixel in &centres {
        // The material is missing on purpose, so the quad wears the
        // checkerboard; either of its colours is far from the black clear.
        let sum: u32 = pixel[..3].iter().map(|&c| c as u32).sum();
        assert!(sum > 0, "the quad was not drawn: {pixel:?}");
    }
    // MSAA must not change the colour of a pixel in the middle of a face.
    for pair in centres.chunks(2) {
        for c in 0..3 {
            assert!(
                (pair[0][c] as i32 - pair[1][c] as i32).abs() <= 2,
                "msaa changed an interior pixel: {pair:?}"
            );
        }
    }
    // And the lightmap carries its range through: six times the light reads
    // brighter, rather than both saturating in an 8-bit atlas.
    let dim: u32 = centres[0][..3].iter().map(|&c| c as u32).sum();
    let bright: u32 = centres[2][..3].iter().map(|&c| c as u32).sum();
    assert!(
        bright > dim,
        "brighter lightmap read no brighter: {centres:?}"
    );
}

#[test]
fn a_metal_floor_reflects_its_probe() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };

    // A material that is all metal and nothing else: no diffuse, so all the
    // light in the picture is the reflection.
    let dir = std::env::temp_dir().join(format!("kerosene-probe-smoke-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("materials/test")).unwrap();
    std::fs::write(
        dir.join("materials/test/chrome.kmat"),
        "lit { \"$metalness\" \"1\" }\n",
    )
    .unwrap();
    let mut vfs = kerosene_vfs::Vfs::new();
    vfs.add_directory(&dir, "test");

    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let centre_with_probe = |renderer: &mut Renderer, brightness: f32| {
        let mut world = lit_quad(128, "test/chrome");
        let size = 4u32;
        world.cubemaps = Some(Cubemaps {
            face_size: size,
            probes: vec![Probe {
                origin: Vec3::new(0.0, 0.0, 32.0),
                texels: vec![
                    encode_rgb9e5(Vec3::splat(brightness));
                    FACES * (size * size) as usize
                ],
            }],
        });
        let probe = world.probe_for(Vec3::new(0.0, 0.0, 2.0));
        assert_eq!(probe, 0, "the quad picks the only probe");
        for v in &mut world.vertices {
            v.probe = probe;
        }
        let resources = upload(&device, &queue, renderer, &world, &vfs);
        assert!(resources.missing_materials.is_empty());
        render_centre(&device, &queue, renderer, &world, &resources)
    };

    let dark = centre_with_probe(&mut renderer, 0.02);
    let bright = centre_with_probe(&mut renderer, 2.0);
    let _ = std::fs::remove_dir_all(&dir);

    let sum = |p: [u8; 4]| p[..3].iter().map(|&c| c as u32).sum::<u32>();
    assert!(
        sum(bright) > sum(dark) + 60,
        "a bright probe must make the metal brighter: {dark:?} vs {bright:?}"
    );
}

#[test]
fn a_dynamic_light_lights_the_floor_and_a_roof_shadows_it() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // A dim bake, so what the dynamic light adds is plain to see.
    let world = with_roof(10, "missing/on/purpose");
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let vfs = kerosene_vfs::Vfs::new();
    let resources = upload(&device, &queue, &renderer, &world, &vfs);

    let light = DynamicLight {
        brightness: 300.0,
        ..DynamicLight::point(Vec3::new(0.0, 0.0, 48.0))
    };
    let mut shoot = |lights: &[DynamicLight]| {
        render(&device, &queue, &mut renderer, &world, &resources, lights)
    };
    let dark = shoot(&[]);
    let unshadowed = shoot(&[light]);
    let shadowed = shoot(&[DynamicLight {
        shadows: true,
        ..light
    }]);

    // The floor under the roof, and floor well outside its shadow (which
    // reaches 24 units out; the floor 32, and this pixel is at about 28).
    let (under, beside) = ((SIZE / 2, SIZE / 2), (51, SIZE / 2));
    let at = |img: &[u8], (x, y): (u32, u32)| brightness(pixel(img, x, y));

    assert!(
        at(&unshadowed, under) > at(&dark, under) + 60,
        "the light must brighten the floor: {} vs {}",
        at(&unshadowed, under),
        at(&dark, under)
    );
    assert!(
        at(&shadowed, under) + 60 < at(&unshadowed, under),
        "the roof must shadow the floor under it: {} vs {}",
        at(&shadowed, under),
        at(&unshadowed, under)
    );
    assert!(
        at(&shadowed, beside) + 20 > at(&unshadowed, beside),
        "and leave the rest lit: {} vs {}",
        at(&shadowed, beside),
        at(&unshadowed, beside)
    );
}

/// A 32-unit cube `.kmdl`, wound counter-clockwise from outside, in a
/// material that will not load (so it draws as the checkerboard).
fn cube_model() -> kerosene_asset::Model {
    use kerosene_asset::{Mesh, Model, Vertex};
    let mut m = Model::new();
    let mat = m.intern("missing/on/purpose");
    let h = 16.0f32;
    for c in [
        [-h, -h, -h],
        [h, -h, -h],
        [h, h, -h],
        [-h, h, -h],
        [-h, -h, h],
        [h, -h, h],
        [h, h, h],
        [-h, h, h],
    ] {
        let pos = Vec3::from_array(c);
        m.vertices.push(Vertex::rigid(
            pos,
            (pos / h).normalize_or_zero(),
            [0.0, 0.0],
        ));
    }
    for t in [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [2, 3, 7],
        [2, 7, 6],
        [0, 4, 7],
        [0, 7, 3],
        [1, 2, 6],
        [1, 6, 5],
    ] {
        m.indices.extend(t.iter().map(|&i| i as u32));
    }
    m.meshes.push(Mesh {
        first_index: 0,
        index_count: 36,
        material_offset: mat,
        flags: 0,
    });
    m.recompute_bounds();
    m
}

#[test]
fn copies_of_a_model_draw_in_one_instanced_call() {
    use kerosene_render::gpu::{ModelInstance, load_model};

    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let content = CubeContent::new("instances");
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let frame = empty_frame(&device, &queue, &renderer, &content.1);
    let model = load_model(&device, &renderer.materials, &content.1, "test/cube").expect("loads");

    // Two cubes either side of the view's centre, a gap between them.
    let copies = [30.0, -30.0]
        .map(|y| ModelInstance::new(Pose::at(Vec3::new(0.0, y, 40.0)), &Default::default()));
    renderer.update_instances(&device, &queue, &copies);
    begin(&device, &queue, &mut renderer, &camera_above(120.0));

    let mut drawn = Default::default();
    let image = shoot(
        &device,
        &queue,
        &renderer,
        |_| {},
        |pass| drawn = renderer.draw_studio_instances(pass, &frame, &model, 0, 2),
    );
    assert_eq!(drawn.draw_calls, 1, "one mesh, one draw, two copies");
    assert_eq!(drawn.triangles, 24);
    let left = brightness(pixel(&image, 12, SIZE / 2));
    let right = brightness(pixel(&image, 52, SIZE / 2));
    let gap = brightness(pixel(&image, SIZE / 2, SIZE / 2));
    assert!(left > 0 && right > 0, "both copies drawn: {left} {right}");
    assert_eq!(gap, 0, "and nothing between them");
}

#[test]
fn a_bone_palette_moves_the_vertices_bound_to_it() {
    use kerosene_render::gpu::load_model;

    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let content = CubeContent::new("skin");
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let frame = empty_frame(&device, &queue, &renderer, &content.1);
    let model = load_model(&device, &renderer.materials, &content.1, "test/cube").unwrap();
    // More animated models than there is room for to begin with. The last has
    // bone 0 -- every vertex of the cube -- moved 30 along +Y.
    let mut palettes = vec![vec![Mat4::IDENTITY]; 99];
    palettes.push(vec![Mat4::from_translation(Vec3::new(0.0, 30.0, 0.0))]);
    renderer.update_palettes(&device, &queue, &palettes);
    begin(&device, &queue, &mut renderer, &camera_above(120.0));

    let draw = |bones: usize| {
        shoot(
            &device,
            &queue,
            &renderer,
            |_| {},
            |pass| {
                renderer.draw_studio_model(pass, &frame, &model, 0, bones);
            },
        )
    };
    let rest = draw(0);
    let moved = draw(100);

    let centre = (SIZE / 2, SIZE / 2);
    // About 12 pixels over.
    let left = (SIZE / 2 - 12, SIZE / 2);
    let at = |img: &[u8], (x, y): (u32, u32)| brightness(pixel(img, x, y));
    assert!(
        at(&rest, centre) > 0,
        "the identity palette draws it where it is"
    );
    assert_eq!(
        at(&moved, centre),
        0,
        "the palette took it away from the centre"
    );
    assert!(at(&moved, left) > 0, "and put it 30 units along +Y");
}

#[test]
fn the_six_hundredth_model_is_drawn_where_it_is() {
    use kerosene_render::gpu::load_model;

    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let content = CubeContent::new("many-models");
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let frame = empty_frame(&device, &queue, &renderer, &content.1);
    let model = load_model(&device, &renderer.materials, &content.1, "test/cube").unwrap();
    begin(&device, &queue, &mut renderer, &camera_above(120.0));

    let mut draw = |poses: &[Pose], slot: usize| {
        renderer.update_models(&device, &queue, poses);
        let image = shoot(
            &device,
            &queue,
            &renderer,
            |_| {},
            |pass| {
                renderer.draw_studio_model(pass, &frame, &model, slot, 0);
            },
        );
        let at = |x| brightness(pixel(&image, x, SIZE / 2));
        (at(SIZE / 2), at(SIZE / 2 - 12))
    };
    let mut poses = vec![Pose::IDENTITY; 600];
    poses[599] = Pose::at(Vec3::new(0.0, 30.0, 0.0));
    let (centre, left) = draw(&poses, 599);
    assert_eq!(centre, 0, "the last of 600 is not at the origin");
    assert!(left > 0, "it is 30 units along +Y");

    // A frame with fewer: nothing is posed there any more, and what is drawn
    // there is unmoved rather than where the last frame had it.
    let (centre, left) = draw(&poses[..1], 599);
    assert!(centre > 0, "an unposed model is at the origin");
    assert_eq!(left, 0);
}

#[test]
fn what_is_held_is_drawn_over_a_wall_it_is_behind() {
    use kerosene_render::gpu::load_model;

    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let content = CubeContent::new("held");
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let cube = load_model(&device, &renderer.materials, &content.1, "test/cube").unwrap();
    // A floor, and the cube underneath it.
    let world = lit_quad(0, "missing/on/purpose");
    let resources = upload(&device, &queue, &renderer, &world, &content.1);
    begin(&device, &queue, &mut renderer, &camera_above(100.0));
    let below = [Pose::IDENTITY, Pose::at(Vec3::new(0.0, 0.0, -40.0))];
    renderer.update_models(&device, &queue, &below);

    let centre = |cube_is: &str| {
        let image = shoot(
            &device,
            &queue,
            &renderer,
            |_| {},
            |pass| {
                match cube_is {
                    "held" => renderer.draw_view_model(pass, &resources.unlit, &cube, 1),
                    "there" => renderer.draw_studio_model(pass, &resources.unlit, &cube, 1, 0),
                    _ => Default::default(),
                };
                // Afterwards, and nearer, and as deep as ever: the depth range
                // was put back.
                draw(&renderer, pass, &world, &resources);
            },
        );
        brightness(pixel(&image, SIZE / 2, SIZE / 2))
    };
    let floor = centre("not drawn");
    assert_eq!(centre("there"), floor, "the floor hides it");
    assert_ne!(centre("held"), floor, "unless it is in the player's hands");
}

#[test]
fn a_glow_is_as_bright_as_its_material_says() {
    use kerosene_asset::texture::{PixelFormat, Texture, TextureFlags};

    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let content = CubeContent::new("glow");
    let dir = content.0.join("materials/test");
    std::fs::create_dir_all(&dir).unwrap();
    let grey = Texture::build(
        4,
        4,
        PixelFormat::Rgba8,
        TextureFlags::default(),
        vec![60; 64],
    );
    std::fs::write(dir.join("grey.ktex"), grey.unwrap().to_bytes()).unwrap();
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    // In the dark, so that all there is to see is the glow.
    let mut glowing = |scale: &str| {
        let text =
            format!(r#"lit {{ "$basetexture" "test/grey" "$selfillummask" "test/grey" {scale} }}"#);
        std::fs::write(dir.join("glow.kmat"), text).unwrap();
        renderer.materials.clear();
        let world = lit_quad(0, "test/glow");
        let resources = upload(&device, &queue, &renderer, &world, &content.1);
        begin(&device, &queue, &mut renderer, &camera_above(100.0));
        let image = shoot(
            &device,
            &queue,
            &renderer,
            |_| {},
            |pass| draw(&renderer, pass, &world, &resources),
        );
        brightness(pixel(&image, SIZE / 2, SIZE / 2))
    };
    let (off, plain) = (glowing(r#""$selfillumscale" "0""#), glowing(""));
    let bright = glowing(r#""$selfillumscale" "4""#);
    assert!(off < 10 && plain > off + 20, "{off}, {plain}");
    assert!(bright > plain + 40, "{plain}, {bright}");
}

#[test]
fn the_sky_has_no_line_where_its_picture_wraps() {
    use kerosene_asset::texture::{PixelFormat, Texture, TextureFlags};

    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // Black all around the bearing the picture's ends meet at, and white on
    // the other side: a line there is the small mips, which are grey.
    let content = CubeContent::new("sky");
    let dir = content.0.join("materials/test");
    std::fs::create_dir_all(&dir).unwrap();
    let pixels = (0..64 * 64).flat_map(|i| [[0, 0, 0, 255], [255; 4]][(i % 64 / 16 % 3).min(1)]);
    let sky = Texture::build(
        64,
        64,
        PixelFormat::Rgba8,
        TextureFlags::default(),
        pixels.collect(),
    );
    std::fs::write(dir.join("sky.ktex"), sky.unwrap().to_bytes()).unwrap();
    std::fs::write(dir.join("sky.kmat"), r#"sky { "$basetexture" "test/sky" }"#).unwrap();

    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let mut world = lit_quad(0, "test/sky");
    world.materials[0].flags |= kerosene_world::surf::SKY;
    let resources = upload(&device, &queue, &renderer, &world, &content.1);
    // Turned a little, or the line would fall between two of the pairs of
    // pixels a GPU measures with, and not be drawn.
    let mut camera = camera_above(100.0);
    camera.angles.yaw += 8.0;
    begin(&device, &queue, &mut renderer, &camera);
    let image = shoot(
        &device,
        &queue,
        &renderer,
        |_| {},
        |pass| draw(&renderer, pass, &world, &resources),
    );
    // Walk round the middle, near the floor's edge. Half of it is white, and
    // in from black to white and out again is all there is to cross.
    let ring: Vec<bool> = (0..720)
        .map(|i| {
            let (sin, cos) = (i as f32 / 2.0).to_radians().sin_cos();
            let at = |v: f32| (SIZE as f32 / 2.0 + v * 12.0) as u32;
            brightness(pixel(&image, at(cos), at(sin))) > 8
        })
        .collect();
    let white = ring.iter().filter(|w| **w).count();
    assert!((240..480).contains(&white), "{white} of 720");
    let edges = (0..720).filter(|i| ring[*i] != ring[(i + 1) % 720]).count();
    assert_eq!(edges, 2, "{ring:?}");
}

#[test]
fn bloom_spreads_a_bright_floor_past_its_edge() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let vfs = kerosene_vfs::Vfs::new();
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let world = lit_quad(255, "missing/on/purpose");
    let resources = upload(&device, &queue, &renderer, &world, &vfs);
    begin(&device, &queue, &mut renderer, &camera_above(100.0));

    let mut draw = |bloom: f32| {
        let display = Display {
            bloom,
            ..Default::default()
        };
        renderer.update_display(&queue, &display);
        shoot(
            &device,
            &queue,
            &renderer,
            |_| {},
            |pass| draw(&renderer, pass, &world, &resources),
        )
    };
    let without = draw(0.0);
    let with = draw(0.3);
    let after = draw(0.0);

    let rim = (4, SIZE / 2);
    let at = |image: &[u8], (x, y)| brightness(pixel(image, x, y));
    assert_eq!(at(&without, rim), 0, "nothing is drawn beside the floor");
    assert!(at(&with, rim) > 0, "until the floor glows over it");
    // The glow on the left is the glow on the right, so nothing in the chain
    // is off by a pixel or upside down.
    for (a, b) in [
        ((4, SIZE / 2), (SIZE - 5, SIZE / 2)),
        ((SIZE / 2, 4), (SIZE / 2, SIZE - 5)),
    ] {
        let (a, b) = (at(&with, a) as i32, at(&with, b) as i32);
        assert!((a - b).abs() <= 12, "lopsided: {a} and {b}");
    }
    // Spread, not added: what lights the surroundings left the floor.
    let middle = (SIZE / 2, SIZE / 2);
    assert!(
        at(&with, middle) <= at(&without, middle) + 3,
        "bloom brightened the floor itself: {} from {}",
        at(&with, middle),
        at(&without, middle)
    );
    assert!(after == without, "and off is off");
}

#[test]
fn fog_hides_what_is_far_and_leaves_what_is_near() {
    use kerosene_render::Fog;
    use kerosene_render::gpu::load_model;
    use kerosene_render::ui::{PanelQuad, UiRenderer};
    use kerosene_scene::{DisplayList, DrawItem, Quad};

    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let content = CubeContent::new("fog");
    std::fs::create_dir_all(content.0.join("materials/test")).unwrap();
    std::fs::write(
        content.0.join("materials/test/white.ktex"),
        white_texture(255),
    )
    .unwrap();
    for shader in ["lit", "unlit", "sky"] {
        std::fs::write(
            content.0.join(format!("materials/test/{shader}.kmat")),
            format!("{shader} {{ \"$basetexture\" \"test/white\" }}\n"),
        )
        .unwrap();
    }

    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let mut ui = UiRenderer::new(&device, &queue);
    let camera = camera_above(100.0);
    begin(&device, &queue, &mut renderer, &camera);
    let middle = |image: &[u8]| pixel(image, SIZE / 2, SIZE / 2);

    // Red, so fog is told from anything lit, which here is always grey.
    let red = Vec3::new(255.0, 0.0, 0.0);
    let clear = None;
    let thick = Some(Fog::new(red, 10.0, 50.0, 1.0));
    let half = Some(Fog::new(red, 10.0, 50.0, 0.5));
    let beyond = Some(Fog::new(red, 500.0, 900.0, 1.0));
    let is_fog = |p: [u8; 4]| p[0] > 150 && p[1] < 5 && p[2] < 5;

    // `draw` shows one thing filling the middle of the view, 100 units off.
    let check = |what: &str, draw: &mut dyn FnMut(&CameraUniform) -> [u8; 4]| {
        let mut seen = |fog| {
            let mut uniform = CameraUniform::from_camera(&camera, 0.0);
            uniform.set_fog(fog);
            draw(&uniform)
        };
        let plain = seen(clear);
        assert!(
            brightness(plain) > 60 && !is_fog(plain),
            "{what}: {plain:?}"
        );
        let fogged = seen(thick);
        assert!(is_fog(fogged), "{what} is hidden: {fogged:?}");
        let hazy = seen(half);
        assert!(
            hazy[1] > 0 && hazy[1] < plain[1] && hazy[0] > hazy[1],
            "{what} is half hidden: {hazy:?} from {plain:?}"
        );
        // The sky has no distance: the fog is always between it and the eye.
        if what != "sky" {
            assert_eq!(seen(beyond), plain, "{what} is nearer than the fog");
        }
    };

    for material in ["lit", "unlit", "sky"] {
        let world = lit_quad(255, &format!("test/{material}"));
        let resources = upload(&device, &queue, &renderer, &world, &content.1);
        assert!(resources.missing_materials.is_empty());
        check(material, &mut |uniform| {
            renderer.update_camera(&queue, uniform);
            middle(&shoot(
                &device,
                &queue,
                &renderer,
                |_| {},
                |pass| draw(&renderer, pass, &world, &resources),
            ))
        });
    }

    let frame = empty_frame(&device, &queue, &renderer, &content.1);
    let model = load_model(&device, &renderer.materials, &content.1, "test/cube").unwrap();
    check("a model", &mut |uniform| {
        renderer.update_camera(&queue, uniform);
        middle(&shoot(
            &device,
            &queue,
            &renderer,
            |_| {},
            |pass| {
                renderer.draw_studio_model(pass, &frame, &model, 0, 0);
            },
        ))
    });

    // A white screen standing in the level.
    let list = DisplayList {
        size: (16, 16),
        items: vec![DrawItem::Quad(Quad {
            rect: [0.0, 0.0, 16.0, 16.0],
            ..Default::default()
        })],
    };
    let quad = PanelQuad {
        name: "screen".into(),
        corners: [
            Vec3::new(40.0, 40.0, 0.0),
            Vec3::new(40.0, -40.0, 0.0),
            Vec3::new(-40.0, 40.0, 0.0),
            Vec3::new(-40.0, -40.0, 0.0),
        ],
        brightness: 1.0,
    };
    check("a world panel", &mut |uniform| {
        let mut encoder = device.create_command_encoder(&Default::default());
        ui.render_panel(&device, &queue, &mut encoder, "screen", &list, 1);
        queue.submit([encoder.finish()]);
        ui.prepare_world_panels(&device, &queue, uniform, 1, std::slice::from_ref(&quad));
        middle(&shoot(
            &device,
            &queue,
            &renderer,
            |_| {},
            |pass| ui.draw_world_panels(pass),
        ))
    });
}

/// A 4x4 white texture with this much alpha, as a compiled file.
fn white_texture(alpha: u8) -> Vec<u8> {
    use kerosene_asset::texture::{Mip, PixelFormat, Texture, TextureFlags};
    Texture {
        format: PixelFormat::Rgba8,
        flags: TextureFlags::TRANSLUCENT,
        reflectivity: Vec3::ONE,
        mips: vec![Mip {
            width: 4,
            height: 4,
            pixels: [255, 255, 255, alpha].repeat(16),
        }],
    }
    .to_bytes()
}

#[test]
fn an_alpha_tested_surface_is_cut_out_and_an_opaque_one_is_not() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // The same see-through texture twice: once on a material that says
    // `$alphatest`, which cuts it away, and once on one that says nothing,
    // which draws it solid whatever the texture's alpha.
    let dir = std::env::temp_dir().join(format!("kerosene-alpha-smoke-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("materials/test")).unwrap();
    std::fs::write(dir.join("materials/test/clear.ktex"), white_texture(0)).unwrap();
    for (name, keys) in [("fence", r#""$alphatest" "1""#), ("wall", "")] {
        std::fs::write(
            dir.join(format!("materials/test/{name}.kmat")),
            format!("unlit {{ \"$basetexture\" \"test/clear\" {keys} }}\n"),
        )
        .unwrap();
    }
    let mut vfs = kerosene_vfs::Vfs::new();
    vfs.add_directory(&dir, "test");

    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let mut centre = |material: &str| {
        let world = lit_quad(255, material);
        let resources = upload(&device, &queue, &renderer, &world, &vfs);
        assert!(resources.missing_materials.is_empty());
        render_centre(&device, &queue, &mut renderer, &world, &resources)
    };
    let fence = centre("test/fence");
    let wall = centre("test/wall");
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        brightness(fence),
        0,
        "cut out, so the black clear shows: {fence:?}"
    );
    assert!(brightness(wall) > 300, "drawn solid white: {wall:?}");
}

#[test]
fn a_prefab_is_lit_like_a_prop_and_an_unlit_level_is_not() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let vfs = kerosene_vfs::Vfs::new();
    let mut centre = |prefab: bool, facing: f32| {
        let mut world = lit_quad(0, "missing/on/purpose");
        world.lightmaps.clear();
        world.chunks[0].page = NO_PAGE;
        world.vertices.iter_mut().for_each(|v| v.normal[2] = facing);
        if !prefab {
            world.cells.clusters.push(Default::default());
        }
        assert_eq!(world.is_prefab(), prefab);
        let gpu = upload(&device, &queue, &renderer, &world, &vfs);
        brightness(render_centre(&device, &queue, &mut renderer, &world, &gpu))
    };
    let (up, down) = (centre(true, 1.0), centre(true, -1.0));
    assert!(up > down && down > 0, "lit from above: {up}, {down}");
    let level = centre(false, 1.0);
    assert_eq!(level, centre(false, -1.0), "at full brightness");
    assert!(level > up);
}

#[test]
fn what_is_just_behind_something_far_away_stays_behind_it() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let vfs = kerosene_vfs::Vfs::new();
    let [near, far] = [255, 0].map(|light| lit_quad(light, "missing/on/purpose"));
    let gpu = [&near, &far].map(|w| upload(&device, &queue, &renderer, w, &vfs));
    // A kilometre and a half up, through a telescope.
    let camera = Camera {
        fov: 1.0,
        angles: Angles::new(90.0, 0.0, 0.0),
        ..camera_above(60_000.0)
    };
    begin(&device, &queue, &mut renderer, &camera);
    let behind = Pose::at(Vec3::new(0.0, 0.0, -1.0));
    let wide = Mat4::from_scale(Vec3::new(40.0, 40.0, 1.0));
    let stretched = ModelUniform::from(behind.to_mat4() * wide);
    let near_one = ModelUniform::from(wide);
    renderer.update_model_uniforms(&device, &queue, &[near_one, stretched]);
    // What is behind is drawn last, when only its depth can hide it.
    let image = shoot(
        &device,
        &queue,
        &renderer,
        |_| {},
        |pass| {
            renderer.draw_world(pass, &near, &gpu[0], &gpu[0].chunks, 0);
            renderer.draw_world(pass, &far, &gpu[1], &gpu[1].chunks, 1);
        },
    );
    for (x, y) in [(8, 8), (20, 50), (32, 32), (55, 12)] {
        let seen = brightness(pixel(&image, x, y));
        assert!(seen > 100, "the far one shows through at {x}, {y}: {seen}");
    }
}

#[test]
fn what_is_not_part_of_the_level_is_lit_by_the_light_around_it() {
    use kerosene_math::light::Around;
    use kerosene_render::gpu::{ModelInstance, Surroundings, ToneMapOperator, load_model};

    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // White, so that the picture is the light: what the cube wears is not
    // missing here.
    let content = CubeContent::new("around");
    let materials = content.0.join("materials/missing/on");
    std::fs::create_dir_all(&materials).unwrap();
    std::fs::write(materials.join("purpose.kmat"), "lit { }").unwrap();
    std::fs::write(materials.join("purpose.ktex"), white_texture(255)).unwrap();
    let mut renderer = Renderer::new(&device, &queue, OUTPUT_FORMAT);
    let frame = empty_frame(&device, &queue, &renderer, &content.1);
    let model = load_model(&device, &renderer.materials, &content.1, "test/cube").unwrap();
    let mut prefab = lit_quad(0, "missing/on/purpose");
    prefab.chunks[0].page = NO_PAGE;
    prefab.lightmaps.clear();
    assert!(prefab.is_prefab());
    let resources = upload(&device, &queue, &renderer, &prefab, &content.1);

    let even = Around::even(Vec3::new(0.1, 0.1, 0.3));
    let above = Around::from_one(Vec3::Z, Vec3::new(0.5, 0.1, 0.0));
    let aside = Around::from_one(Vec3::new(0.8, 0.0, 0.6), Vec3::new(0.0, 0.6, 0.0));
    let mut all = Vec::new();
    for light in [even, even + above, above + aside, even + aside] {
        let lit = Surroundings {
            light,
            probe: NO_PROBE,
        };
        begin(&device, &queue, &mut renderer, &camera_above(120.0));
        renderer.update_display(
            &queue,
            &Display {
                curve: ToneMapOperator::None,
                ..Default::default()
            },
        );
        let here = Pose::IDENTITY.to_mat4();
        renderer.update_model_uniforms(&device, &queue, &[ModelUniform::new(here, &lit)]);
        let instances = [ModelInstance::new(Pose::IDENTITY, &lit)];
        renderer.update_instances(&device, &queue, &instances);
        let centre = |draw: &dyn Fn(&mut wgpu::RenderPass)| {
            let image = shoot(&device, &queue, &renderer, |_| {}, |pass| draw(pass));
            // Out of sRGB, which the picture is in.
            let [r, g, b, _] = pixel(&image, SIZE / 2, SIZE / 2);
            Vec3::from([r, g, b].map(|c| match f32::from(c) / 255.0 {
                c if c <= 0.04045 => c / 12.92,
                c => ((c + 0.055) / 1.055).powf(2.4),
            }))
        };
        let pictures = [
            centre(&|pass| _ = renderer.draw_studio_model(pass, &frame, &model, 0, 0)),
            centre(&|pass| _ = renderer.draw_studio_instances(pass, &frame, &model, 0, 1)),
            centre(&|pass| {
                _ = renderer.draw_world(pass, &prefab, &resources, &resources.chunks, 0)
            }),
        ];
        all.push((light.on(Vec3::Z), pictures));
    }
    // Whatever colour a surface with no texture is, the picture is that much
    // of the light the reference says there is.
    for surface in 0..3 {
        let colour = all[0].1[surface] / all[0].0;
        assert!(colour.min_element() > 0.9, "{colour}");
        for (light, pictures) in &all {
            let want = light.max(Vec3::splat(0.06)) * colour;
            let got = pictures[surface];
            assert!(
                (got - want).abs().max_element() < 0.02,
                "surface {surface} is {got}, not {want}"
            );
        }
    }
}
