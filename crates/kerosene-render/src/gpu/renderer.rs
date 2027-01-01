// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The [`Renderer`]: its GPU state, and how it is built.
use kerosene_rhi::wgpu;

use super::*;

/// How many brush models one map may have on screen.
///
/// Generous: a map with more moving brush entities than this has other
/// problems. Anything past it is drawn unmoved rather than not at all, which
/// is the failure that leaves a door in the wrong place rather than the one
/// that makes it vanish.
pub const MAX_MODELS: usize = 512;

/// GPU resources that outlive any one map.
pub struct Renderer {
    /// Everything that draws into the HDR scene target, keyed by pass. Built
    /// for one sample count and rebuilt when `r_msaa` changes it.
    pub(super) pipelines: HashMap<PipelineKey, wgpu::RenderPipeline>,
    /// What the scene pipelines are built from, kept so a change of sample
    /// count can rebuild them without recompiling a shader.
    pub(super) scene: SceneShaders,
    pub frame_layout: wgpu::BindGroupLayout,
    /// The layout and sampler every material binds through.
    pub materials: MaterialBindings,
    pub(super) camera_buffer: wgpu::Buffer,
    /// One [`ModelUniform`] per thing posed: brush models, then props. Slot 0
    /// is the world, which never moves. A model past [`MAX_MODELS`] is drawn
    /// at slot 0 too, which is what "drawn unmoved" means.
    pub(super) models: Slots,
    /// Where the poses are laid out before upload, kept so it is not
    /// reallocated every frame. A mutex only because `update_models` takes
    /// `&self`; it is never contended.
    pub(super) model_staging: std::sync::Mutex<Vec<u8>>,
    /// Bone palettes: slot 0 the identity, which every model that is not
    /// animated binds, then one per animated model.
    pub(super) bones: Slots,
    pub(super) lightmap_sampler: wgpu::Sampler,
    /// Trilinear and clamped: the mip level is how blurry a reflection is,
    /// and a face must not wrap round to its own far edge.
    pub(super) probe_sampler: wgpu::Sampler,
    /// Samples per pixel in the scene target: 1, or [`MSAA_SAMPLES`].
    pub(super) samples: u32,
    /// The scene's colour and depth, sized to the window. `None` until the
    /// first [`Renderer::ensure_targets`] and after a change of sample count.
    pub(super) targets: Option<Targets>,
    pub(super) tone_map: ToneMap,
    /// The swapchain's format: what the tone-map pass writes.
    pub(super) format: wgpu::TextureFormat,
    /// This frame's dynamic lights, and which cluster each can reach.
    pub(super) lights_buffer: wgpu::Buffer,
    pub(super) clusters_buffer: wgpu::Buffer,
    pub(super) shadows: Shadows,
    /// Every static prop's [`ModelInstance`] this frame, grown as needed.
    pub(super) instance_buffer: Option<wgpu::Buffer>,
}

/// The scene shaders and layouts, everything a pipeline needs except a
/// sample count.
pub(super) struct SceneShaders {
    pub(super) world: wgpu::ShaderModule,
    pub(super) model: wgpu::ShaderModule,
    pub(super) line: wgpu::ShaderModule,
    pub(super) layout: wgpu::PipelineLayout,
    /// The world's layout plus the bone palettes, for studio models.
    pub(super) model_layout: wgpu::PipelineLayout,
    pub(super) line_layout: wgpu::PipelineLayout,
}

impl SceneShaders {
    fn new(
        device: &wgpu::Device,
        frame: &wgpu::BindGroupLayout,
        material: &wgpu::BindGroupLayout,
        models: &wgpu::BindGroupLayout,
        bones: &wgpu::BindGroupLayout,
    ) -> SceneShaders {
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        SceneShaders {
            world: module("world", include_str!("../shaders/world.wgsl")),
            model: module("model", include_str!("../shaders/model.wgsl")),
            line: module("line", include_str!("../shaders/line.wgsl")),
            layout: layout("world", &[Some(frame), Some(material), Some(models)]),
            model_layout: layout(
                "model",
                &[Some(frame), Some(material), Some(models), Some(bones)],
            ),
            // Debug lines are a colour straight through: only the camera.
            line_layout: layout("line", &[Some(frame)]),
        }
    }
}

/// The render targets a frame is drawn into before tone-mapping.
pub(super) struct Targets {
    pub(super) width: u32,
    pub(super) height: u32,
    /// The multisampled colour target, when there is one. Resolved into
    /// `resolved` at the end of the scene pass, and never read otherwise.
    pub(super) multisampled: Option<wgpu::TextureView>,
    /// The single-sampled HDR colour the tone-map pass reads.
    pub(super) resolved: wgpu::TextureView,
    pub(super) depth: wgpu::TextureView,
    pub(super) tonemap_bind_group: wgpu::BindGroup,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct PipelineKey(u8);

impl From<Pass> for PipelineKey {
    fn from(p: Pass) -> Self {
        PipelineKey(p as u8)
    }
}

impl Renderer {
    /// `format` is the swapchain's. The scene itself is drawn in
    /// [`HDR_FORMAT`] and reaches `format` only through [`Renderer::tonemap`].
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Renderer {
        let frame_layout = frame_layout(device);
        let materials = MaterialBindings::new(device);
        let models = Slots::new(
            device,
            "models",
            MAX_MODELS,
            bytemuck::bytes_of(&ModelUniform::default()),
        );
        let bones = Slots::new(
            device,
            "bone palettes",
            MAX_SKINNED + 1,
            bytemuck::bytes_of(&[Mat4::IDENTITY.to_cols_array_2d(); kerosene_asset::MAX_BONES]),
        );
        let scene = SceneShaders::new(
            device,
            &frame_layout,
            &materials.layout,
            &models.layout,
            &bones.layout,
        );
        let samples = 1;
        let linear = wgpu::MipmapFilterMode::Linear;
        let nearest = wgpu::MipmapFilterMode::Nearest;

        Renderer {
            pipelines: scene_pipelines(device, &scene, samples),
            scene,
            camera_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("camera"),
                size: std::mem::size_of::<CameraUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            lightmap_sampler: clamped_sampler(device, "lightmap", nearest, None),
            probe_sampler: clamped_sampler(device, "probes", linear, None),
            samples,
            targets: None,
            tone_map: ToneMap::new(device, format),
            format,
            lights_buffer: uniform_buffer(device, "dynamic lights", &LightsUniform::default()),
            clusters_buffer: uniform_buffer(device, "light clusters", &ClusterMasks::default()),
            shadows: Shadows::new(device, &models.layout, &bones.layout),
            instance_buffer: None,
            model_staging: std::sync::Mutex::new(Vec::new()),
            frame_layout,
            materials,
            models,
            bones,
        }
    }
}
