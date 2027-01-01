// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! One frame: what the host draws, in order.
use kerosene_rhi::wgpu;

use super::*;
use kerosene_entity::SceneId;
use kerosene_math::{Mat4, Vec3};

/// What one frame draws, gathered before any pass starts.
///
/// All of it is where it is in the world, and the GPU is told where each thing
/// is from the eye: see [`from_eye`].
struct FrameScene {
    camera: Camera,
    /// The loaded scenes, and then every entity that is made of one's
    /// geometry. Where each comes is its model slot.
    placed: Vec<Placed>,
    props: Vec<Prop>,
    /// What the player is holding, and its model slot.
    held: Option<(String, usize)>,
    /// The static props in the camera's view, and then in each shadow layer's.
    statics: Vec<Vec<StaticRange>>,
    lights: Vec<DynamicLight>,
    light_frame: LightFrame,
}

/// Part of a loaded scene, and where it is between the last two ticks.
struct Placed {
    scene: SceneId,
    /// Which of the [`LoadedWorlds`] it is drawn from.
    world: usize,
    /// Which of its models: 0 is the scene itself.
    model: usize,
    pose: Pose,
}

impl App {
    /// Draw a frame that began at `started`.
    pub(super) fn draw(&mut self, started: Instant) {
        // Taken out for the frame, so the passes below can borrow the rest of
        // the app while they use the GPU.
        let Some(mut gfx) = self.gfx.take() else {
            return;
        };
        self.render_frame(&mut gfx, started);
        self.gfx = Some(gfx);
    }

    fn render_frame(&mut self, gfx: &mut Gfx, started: Instant) {
        self.apply_display_settings(gfx);
        // Where a frame waits for the display, and so not work.
        let waiting = Instant::now();
        let Some(frame) = kerosene_rhi::acquire(&gfx.surface, &gfx.device, &gfx.config) else {
            return;
        };
        let waited = waiting.elapsed();
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        // Before the targets: a change of sample count drops them, and this
        // is where they get remade at the new one.
        gfx.renderer
            .set_msaa(&gfx.device, self.engine.console.int("r_msaa").max(0) as u32);
        gfx.renderer
            .ensure_targets(&gfx.device, gfx.config.width, gfx.config.height);
        // Interpolate between the last two simulation states, so the view is
        // smooth on a display refreshing faster than the tick rate. The
        // angles come straight from the input rather than from the last tick
        // for the same reason: a mouse is read every frame, and looking
        // around at the tick rate is the stutter people notice first.
        let alpha = self.engine.interpolation_alpha();
        let (position, angles, fov) = self.engine.view_camera(alpha);
        let camera = Camera {
            position,
            angles,
            fov,
            aspect: gfx.config.width as f32 / gfx.config.height.max(1) as f32,
            ..Default::default()
        };

        // Everything is given to the GPU as it is from the eye, which so is
        // at the origin: see `Renderer::update_models`.
        let from_eye = Camera {
            position: Vec3::ZERO,
            ..camera
        };
        let mut uniform = CameraUniform::from_camera(&from_eye, self.engine.time);
        uniform.set_lightmaps(self.engine.console.bool("r_lightmap"));
        uniform.set_fullbright(self.engine.console.bool("r_fullbright"));
        uniform.set_bumpmap(self.engine.console.float("r_bumpmap"));
        uniform.set_specular(self.engine.console.float("r_specular"));
        if self.engine.has_scene() {
            uniform.set_sky_color(self.engine.sky_color);
            let fog = self.engine.fog;
            uniform.set_fog(fog.filter(|_| self.engine.console.bool("r_fog")));
        }
        gfx.renderer.update_camera(&gfx.queue, &uniform);
        let console = &self.engine.console;
        gfx.renderer.update_display(
            &gfx.queue,
            &Display {
                exposure: console.float("mat_exposure"),
                curve: ToneMapOperator::from_index(console.int("mat_tonemap")),
                gamma: console.float("mat_gamma"),
                bloom: if console.bool("r_bloom") {
                    console.float("r_bloom_intensity")
                } else {
                    0.0
                },
            },
        );

        // The lights first: each shadow layer is a view that props are culled
        // against, as the camera's is.
        let (lights, light_frame) = self.gather_lights(gfx, &camera);
        self.load_models(gfx);
        let (placed, props, held) = self.gather_models(gfx, &camera, alpha);
        let statics = self.gather_statics(gfx, &camera, &light_frame, alpha);
        let scene = FrameScene {
            camera,
            placed,
            props,
            held,
            statics,
            lights,
            light_frame,
        };
        let (line_buffer, line_count) = self.debug_lines(gfx, camera.position);

        let mut encoder = gfx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });

        if let Some(timer) = &mut gfx.timer {
            timer.begin(&mut encoder);
        }
        self.prepare_ui(gfx, &mut encoder, &uniform, camera.position);
        self.shadow_passes(gfx, &mut encoder, &scene);
        self.scene_pass(gfx, &mut encoder, &scene, &line_buffer, line_count);
        self.stats.lights = scene.light_frame.drawn.len();
        self.stats.shadow_views = scene.light_frame.shadow_views.len();

        // HDR scene to the swapchain. The UI draws after, over the result,
        // so it is never tone-mapped: a console should be the colour it is.
        gfx.renderer.tonemap(&mut encoder, &view);

        // The game UI over the scene, and the console (egui) over that.
        let list = self.engine.ui.system.display_list();
        if !list.is_empty() {
            gfx.ui_renderer.draw(
                &gfx.device,
                &gfx.queue,
                &mut encoder,
                &view,
                gfx.config.format,
                "screen",
                list,
                false,
            );
        }

        if self.console_ui.open || self.engine.game().is_some_and(|g| g.wants_ui()) {
            draw_ui(
                gfx,
                &mut encoder,
                &view,
                &mut self.console_ui,
                &mut self.engine,
            );
        }

        // What `screenshot` sees is this frame, console and all, copied out
        // before it is handed to the display.
        let shot = std::mem::take(&mut self.screenshot)
            .then(|| Screenshot::copy(gfx, &mut encoder, &frame.texture))
            .flatten();
        if let Some(timer) = &mut gfx.timer {
            timer.end(&mut encoder);
        }
        gfx.queue.submit(std::iter::once(encoder.finish()));
        if let Some(timer) = &mut gfx.timer {
            timer.submitted();
        }
        self.cost.cpu = bench::ms(started.elapsed().saturating_sub(waited));
        if let Some(shot) = shot {
            match shot.save(gfx, &self.engine) {
                Ok(path) => self
                    .engine
                    .console
                    .print(format!("wrote {}", path.display())),
                Err(e) => self.engine.console.error(format!("screenshot: {e}")),
            }
        }
        gfx.queue.present(frame);
    }

    /// `r_fullscreen` and `r_vsync`, applied the frame they change.
    fn apply_display_settings(&self, gfx: &mut Gfx) {
        // `r_fullscreen`, the same way.
        let fullscreen = self.engine.console.int("r_fullscreen").clamp(0, 2);
        if gfx.fullscreen != Some(fullscreen) {
            gfx.fullscreen = Some(fullscreen);
            gfx.window
                .set_fullscreen(fullscreen_mode(&gfx.window, fullscreen));
        }

        // `r_vsync`, applied the frame it changes: an options menu's switch
        // takes effect without a restart.
        let present_mode = kerosene_rhi::present_mode(self.engine.console.bool("r_vsync"));
        if gfx.config.present_mode != present_mode {
            gfx.config.present_mode = present_mode;
            gfx.surface.configure(&gfx.device, &gfx.config);
        }
    }

    /// Have any model this frame draws and no frame before it has loaded.
    fn load_models(&mut self, gfx: &Gfx) {
        let entities = &self.engine.entities;
        let wanted: Vec<String> = entities
            .iter()
            .filter(|e| entities.registry.model_role(&e.classname).is_some())
            .filter_map(|e| e.fields.text("model"))
            .chain(self.engine.view_model().map(|held| (&*held.model).into()))
            .filter(|name| !self.models.has(name))
            .map(|name| name.into_owned())
            .collect();
        for missing in self.models.want(wanted, gfx, &self.engine) {
            let said = format!("missing model: {missing}");
            self.engine.console.warn(said);
        }
    }

    /// The poses and bone palettes for this frame, uploaded. Returns what is
    /// made of a scene's geometry, the props to draw, and what the player is
    /// holding.
    #[allow(clippy::type_complexity)]
    fn gather_models(
        &mut self,
        gfx: &mut Gfx,
        camera: &Camera,
        alpha: f32,
    ) -> (Vec<Placed>, Vec<Prop>, Option<(String, usize)>) {
        let eye = camera.position;
        self.surroundings.begin(self.engine.render_time(alpha));
        // Less the scenes that are not on the GPU yet.
        let placed = self.engine.drawn_geometry(alpha).into_iter();
        let placed = placed.filter_map(|(scene, model, pose)| {
            let world = self.worlds.of(self.engine.scenes.get(scene)?)?;
            Some(Placed {
                scene,
                world,
                model,
                pose,
            })
        });
        let placed: Vec<Placed> = placed.collect();
        let mut poses = Vec::with_capacity(placed.len());
        for p in &placed {
            let transform = from_eye(&p.pose, eye);
            let world = &self.worlds.list[p.world].world;
            // Only a prefab has no light of its own.
            let model = world.models.get(p.model).filter(|_| world.is_prefab());
            poses.push(match model {
                Some(model) => {
                    let middle = p.pose.to_world(model.bounds().center());
                    let thing = Thing::Piece(p.scene, p.model);
                    let lit = self.surroundings.of(thing, middle, &self.engine);
                    ModelUniform::new(transform.to_mat4(), &lit)
                }
                None => transform.into(),
            });
        }

        let now = self.engine.render_time(alpha);
        let mut palettes = Vec::new();
        let mut props: Vec<Prop> = Vec::new();
        let engine = &mut self.engine;
        for entity in engine.entities.iter() {
            let role = engine.entities.registry.model_role(&entity.classname);
            let (Some(ModelRole::Physics | ModelRole::Animated | ModelRole::Drawn), pose) =
                (role, engine.drawn_pose(entity, alpha))
            else {
                continue;
            };
            let Some(name) = entity.fields.text("model") else {
                continue;
            };
            let Some(model) = self.models.get(&name) else {
                continue;
            };
            // An animated prop has a palette too: its pose at the moment
            // being drawn, between ticks like everything else.
            let mut bounds = model.bounds;
            let mut bones = 0;
            if role == Some(ModelRole::Animated)
                && let Some(palette) =
                    engine
                        .animations
                        .palette(&engine.vfs, &engine.entities, entity.id, now)
            {
                bounds = posed_bounds(bounds, &palette);
                palettes.push(palette);
                bones = palettes.len();
            }
            // By its middle as it was made, which an animation does not move.
            let middle = pose.to_world(model.bounds.center());
            let lit = self
                .surroundings
                .of(Thing::Entity(entity.id), middle, engine);
            props.push(Prop {
                slot: poses.len(),
                model: name.into_owned(),
                bones,
                bounds: pose.bounds_of(bounds),
            });
            poses.push(ModelUniform::new(from_eye(&pose, eye).to_mat4(), &lit));
        }
        let held = engine.view_model_drawn(alpha).map(|held| {
            let fov = engine.console.float("cl_viewmodel_fov");
            let here = Camera {
                position: Vec3::ZERO,
                ..*camera
            };
            let transform = held_transform(&here, held.offset, held.angles, fov);
            // It is lit by what the player is standing in.
            let lit = match engine.player.entity {
                Some(player) => self.surroundings.of(Thing::Entity(player), eye, engine),
                None => Surroundings::default(),
            };
            poses.push(ModelUniform::new(transform, &lit));
            (held.model, poses.len() - 1)
        });
        gfx.renderer
            .update_palettes(&gfx.device, &gfx.queue, &palettes);
        gfx.renderer
            .update_model_uniforms(&gfx.device, &gfx.queue, &poses);
        (placed, props, held)
    }

    /// The static props each view can see, uploaded: the camera's first, then
    /// each shadow layer's.
    ///
    /// Grouped by model so every copy of one draws in a single instanced
    /// call: a room of forty identical crates is one draw per mesh, not forty.
    fn gather_statics(
        &mut self,
        gfx: &mut Gfx,
        camera: &Camera,
        light_frame: &LightFrame,
        alpha: f32,
    ) -> Vec<Vec<StaticRange>> {
        let mut groups: Vec<StaticGroup> = Vec::new();
        if self.engine.has_scene() {
            let entities = &self.engine.entities;
            for entity in entities.iter() {
                if entities.registry.model_role(&entity.classname) != Some(ModelRole::Static) {
                    continue;
                }
                let Some(name) = entity.fields.text("model") else {
                    continue;
                };
                let Some(model) = self.models.get(&name) else {
                    continue;
                };
                // One that hangs from something goes where that does.
                let pose = self.engine.drawn_pose(entity, alpha);
                let middle = pose.to_world(model.bounds.center());
                let thing = Thing::Entity(entity.id);
                let copy = (pose, self.surroundings.of(thing, middle, &self.engine));
                match groups.iter_mut().find(|g| g.model == name) {
                    Some(group) => group.copies.push(copy),
                    None => groups.push(StaticGroup {
                        model: name.into_owned(),
                        bounds: model.bounds,
                        copies: vec![copy],
                    }),
                }
            }
        }
        let seen = (!self.engine.console.bool("r_novis")).then(|| camera.frustum());
        let layers = light_frame.shadow_views.iter();
        let views: Vec<Option<Frustum>> = std::iter::once(seen)
            .chain(layers.map(|(view, _)| Some(shadow_frustum(*view, camera.position))))
            .collect();
        let (instances, ranges) = cull_statics(&groups, &views, camera.position);
        gfx.renderer
            .update_instances(&gfx.device, &gfx.queue, &instances);
        self.static_props = groups.iter().map(|g| g.copies.len()).sum();
        ranges
    }

    /// The frame's dynamic lights, where they are, and the same binned into
    /// clusters with shadow layers as they are from the eye.
    fn gather_lights(&self, gfx: &mut Gfx, camera: &Camera) -> (Vec<DynamicLight>, LightFrame) {
        // Dynamic lights: the switched-on light_dynamics, and the flashlight
        // from where the camera is -- the interpolated eye, so it does not
        // lag the view -- binned into clusters and given shadow layers.
        let mut lights = Vec::new();
        if self.engine.console.bool("r_dynamic") && self.engine.has_scene() {
            lights = crate::lights::entity_lights(&self.engine.entities);
            if self.engine.console.bool("cl_flashlight") {
                lights.push(crate::lights::flashlight(camera.position, camera.angles));
            }
            if !self.engine.console.bool("r_shadows") {
                for light in &mut lights {
                    light.shadows = false;
                }
            }
        }
        let mut from_eye = lights.clone();
        for light in &mut from_eye {
            light.origin -= camera.position;
        }
        let here = Camera {
            position: Vec3::ZERO,
            ..*camera
        };
        let (width, height) = (gfx.config.width, gfx.config.height);
        let light_frame = LightFrame::build(&from_eye, &here, width, height);
        gfx.renderer
            .update_lights(&gfx.device, &gfx.queue, &light_frame);
        (lights, light_frame)
    }

    /// Debug overlays as a vertex buffer: the prop boxes when `phys_debug` is
    /// on, and the acoustic rooms and occlusion traces when
    /// `snd_acoustics_debug` is 2.
    fn debug_lines(&mut self, gfx: &mut Gfx, eye: Vec3) -> (Option<wgpu::Buffer>, u32) {
        let now = self.engine.time;
        let mut debug_lines = self.engine.debug_draw.take(now);
        if self.engine.console.int("phys_debug") >= 1 {
            debug_lines.extend(self.engine.physics.debug_lines());
        }
        if self.engine.console.int("r_stream_debug") >= 1 {
            for scene in self.engine.scenes() {
                let pose = scene.pose(&self.engine.entities);
                debug_lines.extend(section_debug_lines(&scene.streaming, pose));
            }
        }
        if self.engine.console.int("snd_acoustics_debug") >= 2
            && let Some(level) = self.engine.scenes.main()
        {
            debug_lines.extend(crate::acoustics::debug_lines(
                &level.world,
                self.engine.player.movement.eye_position(),
                self.engine.audio.tracked_voices(),
            ));
        }
        let line_vertices: Vec<LineVertex> = if !debug_lines.is_empty() {
            debug_lines
                .iter()
                .flat_map(|l| {
                    [
                        LineVertex {
                            position: (l.a - eye).to_array(),
                            color: l.color,
                        },
                        LineVertex {
                            position: (l.b - eye).to_array(),
                            color: l.color,
                        },
                    ]
                })
                .collect()
        } else {
            Vec::new()
        };
        let line_count = line_vertices.len() as u32;
        let line_buffer = (!line_vertices.is_empty()).then(|| {
            gfx.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("debug lines"),
                    contents: bytemuck::cast_slice(&line_vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });
        (line_buffer, line_count)
    }

    /// The UI's side of the frame, before any pass that uses it: glyphs
    /// and images it asked for, world panels drawn into their textures,
    /// and decals cut out of whatever geometry is loaded.
    fn prepare_ui(
        &mut self,
        gfx: &mut Gfx,
        encoder: &mut wgpu::CommandEncoder,
        camera: &CameraUniform,
        eye: Vec3,
    ) {
        let ui = &mut self.engine.ui;
        let atlas = &mut ui.system.fonts.atlas;
        if std::mem::take(&mut atlas.dirty) {
            gfx.ui_renderer.upload_atlas(&gfx.queue, &atlas.pixels);
        }
        if std::mem::take(&mut ui.images_stale) {
            gfx.ui_renderer.forget_images();
        }
        gfx.ui_renderer.sync_images(
            &gfx.device,
            &gfx.queue,
            &self.engine.vfs,
            &mut ui.system.images,
        );
        let mut panel_quads = Vec::new();
        for p in &ui.panels {
            if let Some((list, revision)) = ui.system.panel_display(&p.name) {
                gfx.ui_renderer.render_panel(
                    &gfx.device,
                    &gfx.queue,
                    encoder,
                    &p.name,
                    list,
                    revision,
                );
                panel_quads.push(PanelQuad {
                    name: p.name.clone(),
                    corners: p.corners.map(|c| c - eye),
                    brightness: p.brightness,
                });
            }
        }
        gfx.ui_renderer
            .retain_panels(|name| ui.panels.iter().any(|p| p.name == name));
        gfx.ui_renderer.prepare_world_panels(
            &gfx.device,
            &gfx.queue,
            camera,
            gfx.renderer.msaa_samples(),
            &panel_quads,
        );
        let decals = &self.engine.ui.decals;
        self.decal_cache.update(&self.engine, &self.worlds, decals);
        let mut draws = Vec::new();
        for decal in &decals.list {
            let pieces = self.decal_cache.cut.get(&decal.id);
            for (on, cut) in pieces.into_iter().flatten() {
                draws.push(DecalDraw {
                    on: *on,
                    material: &decal.material,
                    vertices: &cut.vertices,
                });
            }
        }
        gfx.decals.prepare(
            &gfx.device,
            &gfx.queue,
            &gfx.renderer,
            &self.engine.vfs,
            self.decal_cache.revision,
            &draws,
        );
        for missing in std::mem::take(&mut gfx.decals.missing) {
            let said = format!("decal material {missing} would not load");
            self.engine.console.warn(said);
        }
    }

    /// Whether there is a scene to draw, and it is wanted.
    fn draws_world(&self) -> bool {
        let main = self.worlds.list.first().and_then(LoadedWorld::base);
        main.is_some() && self.engine.console.bool("r_drawworld")
    }

    /// The chunks each scene shows a view from `eye`, section by section, and
    /// the entities made of scenes' geometry that are in it, all of their
    /// chunks. Each with its model slot.
    fn in_sight<'a>(
        &'a self,
        placed: &[Placed],
        eye: Vec3,
        frustum: Option<&Frustum>,
    ) -> Vec<InSight<'a>> {
        let mut out = Vec::new();
        for (slot, p) in placed.iter().enumerate() {
            let loaded = &self.worlds.list[p.world];
            let world = &*loaded.world;
            let Some(model) = world.models.get(p.model) else {
                continue;
            };
            let bounds = p.pose.bounds_of(model.bounds());
            if model.chunk_count == 0 || !in_view(frustum, &bounds) {
                continue;
            }
            let here = |section, resources, chunks| InSight {
                scene: p.scene,
                section,
                whole: p.model == 0,
                world,
                resources,
                chunks,
                slot,
                eye: p.pose.to_local(eye),
            };
            if p.model != 0 {
                // By the frustum only. There are a handful of them and they
                // are what the player walks up to and presses buttons on: to
                // leave one out wrongly costs far more than to draw it.
                let base = loaded.base().into_iter();
                out.extend(base.map(|r| here(0, r, model_chunks(world, p.model))));
                continue;
            }
            // Asked in the scene's own space, which is where its cells are.
            let view = match frustum {
                Some(f) => View::new(world, p.pose.to_local(eye), f.seen_from(&p.pose)),
                None => View::everything(),
            };
            for (section, resources) in loaded.loaded() {
                let chunks = view.chunks(world, &resources.chunks);
                out.push(here(section, resources, chunks));
            }
        }
        out
    }

    /// Shadow maps: each layer is the world from one light's point of view,
    /// with what that light cannot see left out the way it is for the camera.
    fn shadow_passes(&self, gfx: &mut Gfx, encoder: &mut wgpu::CommandEncoder, scene: &FrameScene) {
        let FrameScene {
            camera,
            placed,
            props,
            statics,
            lights,
            light_frame,
            ..
        } = scene;
        if !self.draws_world() {
            return;
        }
        for (layer, (view, light)) in light_frame.shadow_views.iter().enumerate() {
            let frustum = shadow_frustum(*view, camera.position);
            let seen = self.in_sight(placed, lights[*light].origin, Some(&frustum));
            let mut pass = gfx.renderer.begin_shadow_pass(encoder, layer);
            for s in &seen {
                gfx.renderer.draw_world_shadow(
                    &mut pass,
                    layer,
                    s.world,
                    s.resources,
                    &s.chunks,
                    s.slot,
                );
            }
            for prop in props {
                if in_view(Some(&frustum), &prop.bounds)
                    && let Some(model) = self.models.get(&prop.model)
                {
                    gfx.renderer
                        .draw_studio_shadow(&mut pass, layer, model, prop.slot, prop.bones);
                }
            }
            // The camera's are first.
            for run in &statics[layer + 1] {
                if let Some(model) = self.models.get(&run.model) {
                    gfx.renderer.draw_studio_shadow_instances(
                        &mut pass, layer, model, run.first, run.count,
                    );
                }
            }
        }
    }

    /// The HDR scene pass: scenes, decals, what moves in them, props,
    /// translucent surfaces, world panels and debug lines.
    fn scene_pass(
        &mut self,
        gfx: &mut Gfx,
        encoder: &mut wgpu::CommandEncoder,
        scene: &FrameScene,
        line_buffer: &Option<wgpu::Buffer>,
        line_count: u32,
    ) {
        let FrameScene {
            camera,
            placed,
            props,
            held,
            statics,
            ..
        } = scene;
        let mut pass = gfx.renderer.begin_scene_pass(
            encoder,
            wgpu::Color {
                r: 0.02,
                g: 0.02,
                b: 0.04,
                a: 1.0,
            },
        );
        let Some(unlit) = self.worlds.list.first().and_then(LoadedWorld::base) else {
            return;
        };
        if !self.draws_world() {
            return;
        }
        let unlit = &unlit.unlit;
        let novis = self.engine.console.bool("r_novis");
        let frustum = camera.frustum();
        let frustum = (!novis).then_some(&frustum);
        let seen = self.in_sight(placed, camera.position, frustum);
        let mut stats = FrameStats {
            cluster: self.worlds.list[0].world.cluster_at(camera.position),
            ..Default::default()
        };
        // Named groups so a RenderDoc capture reads as the frame's structure
        // rather than a list of anonymous draws.
        pass.push_debug_group("world");
        for s in seen.iter().filter(|s| s.whole) {
            stats.surfaces_total += s.resources.chunks.len();
            stats += gfx
                .renderer
                .draw_world(&mut pass, s.world, s.resources, &s.chunks, s.slot);
        }
        pass.pop_debug_group();

        // Decals, lit as what they were cut from is.
        pass.push_debug_group("decals");
        for s in seen.iter().filter(|s| s.whole) {
            let on = (s.scene.0, s.section);
            stats += gfx
                .decals
                .draw_section(&gfx.renderer, &mut pass, s.resources, on, s.slot);
        }
        pass.pop_debug_group();

        // Then doors and their like, each where it has got to.
        pass.push_debug_group("movers");
        for s in seen.iter().filter(|s| !s.whole) {
            stats += gfx
                .renderer
                .draw_world(&mut pass, s.world, s.resources, &s.chunks, s.slot);
        }
        pass.pop_debug_group();

        // Physics props, at the pose in their model slot.
        pass.push_debug_group("props");
        stats.props_total = props.len() + self.static_props;
        for prop in props {
            let Some(model) = self.models.get(&prop.model) else {
                continue;
            };
            if !in_view(frustum, &prop.bounds) {
                continue;
            }
            stats.props_drawn += 1;
            stats += gfx
                .renderer
                .draw_studio_model(&mut pass, unlit, model, prop.slot, prop.bones);
        }
        pass.pop_debug_group();

        // Static props, one instanced draw per model.
        pass.push_debug_group("static props");
        for run in &statics[0] {
            if let Some(model) = self.models.get(&run.model) {
                stats.props_drawn += run.count as usize;
                stats += gfx
                    .renderer
                    .draw_studio_instances(&mut pass, unlit, model, run.first, run.count);
            }
        }
        pass.pop_debug_group();

        // What the player is holding, over all of it.
        if let Some((name, slot)) = held
            && let Some(model) = self.models.get(name)
        {
            pass.push_debug_group("view model");
            stats += gfx.renderer.draw_view_model(&mut pass, unlit, model, *slot);
            pass.pop_debug_group();
        }

        // Glass, water and the rest of `$translucent`, over everything solid
        // and back to front, so what is behind it shows.
        pass.push_debug_group("translucent");
        for s in &seen {
            stats += gfx.renderer.draw_world_translucent(
                &mut pass,
                s.world,
                s.resources,
                &s.chunks,
                s.slot,
                s.eye,
            );
        }
        pass.pop_debug_group();

        pass.push_debug_group("world panels");
        gfx.ui_renderer.draw_world_panels(&mut pass);
        pass.pop_debug_group();

        // The physics debug overlay, drawn last so it sits on top.
        if let Some(buffer) = &line_buffer {
            pass.push_debug_group("debug lines");
            gfx.renderer
                .draw_lines(&mut pass, unlit, buffer, line_count);
            pass.pop_debug_group();
        }
        drop(pass);
        self.stats = stats;
    }

    /// Periodic `r_speeds` output.
    pub(super) fn report_speeds(&mut self, real_dt: f32) {
        if !self.engine.console.bool("r_speeds") {
            return;
        }
        self.since_report += real_dt;
        if self.since_report < 1.0 {
            return;
        }
        self.since_report = 0.0;

        let s = self.stats;
        let message = format!(
            "{:.0} fps | cpu {:.2} ms, gpu {:.2} ms | {}/{} surfaces ({:.0}% culled) | {}/{} props | {} tris | {} draws | {} lights, {} shadow views | cell {}",
            1.0 / real_dt.max(1e-6),
            self.cost.cpu,
            self.cost.gpu,
            s.surfaces_drawn,
            s.surfaces_total,
            s.culled_fraction() * 100.0,
            s.props_drawn,
            s.props_total,
            s.triangles,
            s.draw_calls,
            s.lights,
            s.shadow_views,
            s.cluster.map_or("none".to_string(), |c| c.to_string())
        );
        self.engine.console.print(message);
    }
}

/// Part of what a view can see.
struct InSight<'a> {
    scene: SceneId,
    section: usize,
    /// Whether it is a scene, and not something in one.
    whole: bool,
    world: &'a World,
    resources: &'a MapResources,
    chunks: Vec<u32>,
    /// Where its pose is in the model uniforms.
    slot: usize,
    /// Where it is seen from, in its own space.
    eye: Vec3,
}

/// What a shadow layer covers, in the world. The view itself is from the eye,
/// as everything that is drawn is.
fn shadow_frustum(view: Mat4, eye: Vec3) -> Frustum {
    Frustum::from_view_projection(view).seen_from(&Pose::at(-eye))
}

/// The UI layer: the game's, then the console over it.
///
/// One egui frame for both, so the console can still be dropped over a
/// game menu and the two never fight for the pointer.
pub(super) fn draw_ui(
    gfx: &mut Gfx,
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    console_ui: &mut ConsoleUi,
    engine: &mut Engine,
) {
    let input = gfx.egui_state.take_egui_input(&gfx.window);
    let mut output = gfx.egui.run_ui(input, |ui| {
        engine.with_game_mut(|game, engine| {
            if game.wants_ui() {
                game.ui(engine, ui);
            }
        });
        if console_ui.open {
            crate::console_ui::draw(ui, console_ui, &mut engine.console);
        }
    });
    gfx.egui_state
        .handle_platform_output(&gfx.window, output.platform_output);

    let triangles = gfx.egui.tessellate(output.shapes, output.pixels_per_point);
    // Taken out rather than read: egui panics in a debug build over an update
    // still in the list when it is dropped.
    for (id, deltas) in output.textures_delta.set.drain() {
        for delta in &deltas {
            gfx.egui_renderer
                .update_texture(&gfx.device, &gfx.queue, id, delta);
        }
    }
    let descriptor = egui_wgpu::ScreenDescriptor {
        size_in_pixels: [gfx.config.width, gfx.config.height],
        pixels_per_point: output.pixels_per_point,
    };
    gfx.egui_renderer
        .update_buffers(&gfx.device, &gfx.queue, encoder, &triangles, &descriptor);

    {
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    // Load, not clear: the game is behind it.
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime();
        gfx.egui_renderer.render(&mut pass, &triangles, &descriptor);
    }

    for id in output.textures_delta.free.drain() {
        gfx.egui_renderer.free_texture(&id);
    }
}
