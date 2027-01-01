// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! One frame: what the host draws, in order.
use kerosene_rhi::wgpu;

use super::*;

/// What one frame draws, gathered before any pass starts.
struct FrameScene {
    camera: Camera,
    /// Brush entities: model index and the pose blended between ticks.
    brush_models: Vec<(usize, Pose)>,
    props: Vec<Prop>,
    /// What the player is holding, and its model slot.
    held: Option<(String, usize)>,
    /// The static props in the camera's view, and then in each shadow layer's.
    statics: Vec<Vec<StaticRange>>,
    lights: Vec<DynamicLight>,
    light_frame: LightFrame,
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

        let mut uniform = CameraUniform::from_camera(&camera, self.engine.time);
        uniform.set_lightmaps(self.engine.console.bool("r_lightmap"));
        uniform.set_fullbright(self.engine.console.bool("r_fullbright"));
        uniform.set_bumpmap(self.engine.console.float("r_bumpmap"));
        uniform.set_specular(self.engine.console.float("r_specular"));
        if let Some(level) = &self.engine.level {
            uniform.set_sky_color(level.sky_color);
            uniform.set_fog(level.fog.filter(|_| self.engine.console.bool("r_fog")));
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
        let (brush_models, props, held) = self.gather_models(gfx, &camera, alpha);
        let statics = self.gather_statics(gfx, &camera, &light_frame);
        let scene = FrameScene {
            camera,
            brush_models,
            props,
            held,
            statics,
            lights,
            light_frame,
        };
        let (line_buffer, line_count) = self.debug_lines(gfx);

        let mut encoder = gfx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });

        if let Some(timer) = &mut gfx.timer {
            timer.begin(&mut encoder);
        }
        self.prepare_ui(gfx, &mut encoder, &uniform);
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

    /// Load any model this frame draws and no frame before it has. A failed
    /// load is cached as `None` so the warning is not repeated every frame.
    fn load_models(&mut self, gfx: &Gfx) {
        let entities = &self.engine.entities;
        let wanted: Vec<String> = entities
            .iter()
            .filter(|e| entities.registry.model_role(&e.classname).is_some())
            .filter_map(|e| e.fields.text("model"))
            .chain(self.engine.view_model().map(|held| (&*held.model).into()))
            .filter(|name| !self.model_cache.contains_key(&**name))
            .map(|name| name.into_owned())
            .collect();
        for name in wanted {
            if self.model_cache.contains_key(&name) {
                continue;
            }
            let vfs = &self.engine.vfs;
            let model = load_model(&gfx.device, &gfx.queue, &gfx.renderer, vfs, &name);
            if model.is_none() {
                self.engine.console.warn(format!("missing model: {name}"));
            }
            self.model_cache.insert(name, model);
        }
    }

    /// Brush and prop poses and bone palettes for this frame, uploaded.
    /// Returns the brush models and the props to draw, and what the player is
    /// holding.
    #[allow(clippy::type_complexity)]
    fn gather_models(
        &mut self,
        gfx: &mut Gfx,
        camera: &Camera,
        alpha: f32,
    ) -> (Vec<(usize, Pose)>, Vec<Prop>, Option<(String, usize)>) {
        // Where each brush entity has got to, blended between the last two
        // ticks so a door or rotating brush sweeps smoothly instead of
        // snapping into place each time it thinks. Collision still traces
        // against the raw current-tick pose; only the drawn position lags by
        // up to one tick's worth of motion, same as the camera does.
        let brush_models = self.engine.interpolated_brush_model_poses(alpha);
        // A brush model's slot is its number, and the props follow them.
        let slots = brush_models.iter().map(|(model, _)| model + 1).max();
        let mut poses = vec![ModelUniform::default(); slots.unwrap_or(1)];
        for (model, pose) in &brush_models {
            poses[*model] = ModelUniform::from(*pose);
        }

        let now = self.engine.render_time(alpha);
        let mut palettes = Vec::new();
        let mut props: Vec<Prop> = Vec::new();
        let engine = &mut self.engine;
        for entity in engine.entities.iter() {
            let role = engine.entities.registry.model_role(&entity.classname);
            let pose = match role {
                // Physics props draw where their body is, blended from where
                // it was last tick so motion stays smooth between the 64Hz
                // simulation and a faster display.
                Some(ModelRole::Physics) => {
                    let (origin, angles) = engine
                        .physics
                        .previous_pose(entity.id)
                        .unwrap_or((entity.origin, entity.angles));
                    Pose::new(
                        origin.lerp(entity.origin, alpha),
                        angles.slerp(entity.angles, alpha),
                    )
                }
                Some(ModelRole::Animated) => Pose::new(entity.origin, entity.angles),
                Some(ModelRole::Drawn) => engine.drawn_pose(entity, alpha),
                _ => continue,
            };
            let Some(name) = entity.fields.text("model") else {
                continue;
            };
            let Some(model) = self.model_cache.get(&*name).and_then(Option::as_ref) else {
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
            // The probe it reflects is the nearest one its centre can see,
            // chosen the way a world face chooses: by line of sight first.
            let probe = match &engine.level {
                Some(level) => self.probes.get(entity.id, pose.origin, |at| {
                    kerosene_render::probe_for(&level.bsp, at)
                }),
                None => kerosene_render::NO_PROBE,
            };
            props.push(Prop {
                slot: poses.len(),
                model: name.into_owned(),
                bones,
                bounds: pose.bounds_of(bounds),
            });
            poses.push(ModelUniform::with_probe(pose, probe));
        }
        let held = engine.view_model_drawn(alpha).map(|held| {
            let fov = engine.console.float("cl_viewmodel_fov");
            let transform = held_transform(camera, held.offset, held.angles, fov);
            // It reflects what the player is standing in.
            let probe = match (&engine.level, engine.player.entity) {
                (Some(level), Some(player)) => self.probes.get(player, camera.position, |at| {
                    kerosene_render::probe_for(&level.bsp, at)
                }),
                _ => kerosene_render::NO_PROBE,
            };
            poses.push(ModelUniform::with_transform(transform, probe));
            (held.model, poses.len() - 1)
        });
        gfx.renderer
            .update_palettes(&gfx.device, &gfx.queue, &palettes);
        gfx.renderer
            .update_model_uniforms(&gfx.device, &gfx.queue, &poses);
        (brush_models, props, held)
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
    ) -> Vec<Vec<StaticRange>> {
        let mut groups: Vec<StaticGroup> = Vec::new();
        if let Some(level) = &self.engine.level {
            let entities = &self.engine.entities;
            for entity in entities.iter() {
                if entities.registry.model_role(&entity.classname) != Some(ModelRole::Static) {
                    continue;
                }
                let Some(name) = entity.fields.text("model") else {
                    continue;
                };
                let Some(model) = self.model_cache.get(&*name).and_then(Option::as_ref) else {
                    continue;
                };
                let probe = self.probes.get(entity.id, entity.origin, |at| {
                    kerosene_render::probe_for(&level.bsp, at)
                });
                let copy = (Pose::new(entity.origin, entity.angles), probe);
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
            .chain(layers.map(|(view, _)| Some(Frustum::from_view_projection(*view))))
            .collect();
        let (instances, ranges) = cull_statics(&groups, &views);
        gfx.renderer
            .update_instances(&gfx.device, &gfx.queue, &instances);
        self.static_props = groups.iter().map(|g| g.copies.len()).sum();
        ranges
    }

    /// The frame's dynamic lights, binned into clusters with shadow layers.
    fn gather_lights(&self, gfx: &mut Gfx, camera: &Camera) -> (Vec<DynamicLight>, LightFrame) {
        // Dynamic lights: the switched-on light_dynamics, and the flashlight
        // from where the camera is -- the interpolated eye, so it does not
        // lag the view -- binned into clusters and given shadow layers.
        let mut lights = Vec::new();
        if self.engine.console.bool("r_dynamic") && self.engine.level.is_some() {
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
        let light_frame = LightFrame::build(&lights, camera, gfx.config.width, gfx.config.height);
        gfx.renderer
            .update_lights(&gfx.device, &gfx.queue, &light_frame);
        (lights, light_frame)
    }

    /// Debug overlays as a vertex buffer: the prop boxes when `phys_debug` is
    /// on, and the acoustic rooms and occlusion traces when
    /// `snd_acoustics_debug` is 2.
    fn debug_lines(&mut self, gfx: &mut Gfx) -> (Option<wgpu::Buffer>, u32) {
        let now = self.engine.time;
        let mut debug_lines = self.engine.debug_draw.take(now);
        if self.engine.console.int("phys_debug") >= 1 {
            debug_lines.extend(self.engine.physics.debug_lines());
        }
        if self.engine.console.int("r_stream_debug") >= 1
            && let Some(level) = &self.engine.level
        {
            debug_lines.extend(section_debug_lines(&level.streaming));
        }
        if self.engine.console.int("snd_acoustics_debug") >= 2
            && let Some(level) = &self.engine.level
        {
            debug_lines.extend(crate::acoustics::debug_lines(
                &level.bsp,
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
                            position: l.a.to_array(),
                            color: l.color,
                        },
                        LineVertex {
                            position: l.b.to_array(),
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
                    corners: p.corners,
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
        if let Some(map) = &self.map {
            cut_decals(&mut self.decal_cache, map, &ui.decals);
            let mut draws = Vec::new();
            for decal in &ui.decals.list {
                for (section, vertices) in self.decal_cache.cut.get(&decal.id).into_iter().flatten()
                {
                    draws.push(DecalDraw {
                        section: *section,
                        material: &decal.material,
                        vertices,
                    });
                }
            }
            let revision = ui.decals.revision.wrapping_add(map.generation << 32);
            gfx.decals.prepare(
                &gfx.device,
                &gfx.queue,
                &gfx.renderer,
                &self.engine.vfs,
                revision,
                &draws,
            );
            for missing in std::mem::take(&mut gfx.decals.missing) {
                self.engine
                    .console
                    .warn(format!("decal material {missing} would not load"));
            }
        }
    }

    /// Shadow maps: each layer is the world from one light's point of view,
    /// culled by that light's own PVS and frustum -- the same leaf walk the
    /// camera uses, from somewhere else.
    fn shadow_passes(&self, gfx: &mut Gfx, encoder: &mut wgpu::CommandEncoder, scene: &FrameScene) {
        let FrameScene {
            brush_models,
            props,
            statics,
            lights,
            light_frame,
            ..
        } = scene;
        if let (Some(map), Some(level), Some(world)) = (
            &self.map,
            &self.engine.level,
            self.map.as_ref().and_then(LoadedMap::world),
        ) && self.engine.console.bool("r_drawworld")
        {
            for (layer, (view, light)) in light_frame.shadow_views.iter().enumerate() {
                let frustum = Frustum::from_view_projection(*view);
                let origin = lights[*light].origin;
                let mut pass = gfx.renderer.begin_shadow_pass(encoder, layer);
                for (_, section) in map.loaded() {
                    let surfaces = section.mesh.visible_surfaces(&level.bsp, origin, &frustum);
                    gfx.renderer.draw_world_shadow(
                        &mut pass,
                        layer,
                        &section.resources,
                        &section.mesh,
                        &surfaces,
                        0,
                    );
                }
                for (model, pose) in brush_models {
                    if !world.mesh.model_is_visible(*model, *pose, &frustum) {
                        continue;
                    }
                    if let Some(surfaces) = world.mesh.model_surfaces.get(*model) {
                        gfx.renderer.draw_world_shadow(
                            &mut pass,
                            layer,
                            &world.resources,
                            &world.mesh,
                            surfaces,
                            *model,
                        );
                    }
                }
                for prop in props {
                    if in_view(Some(&frustum), &prop.bounds)
                        && let Some(model) = self.model(&prop.model)
                    {
                        gfx.renderer
                            .draw_studio_shadow(&mut pass, layer, model, prop.slot, prop.bones);
                    }
                }
                // The camera's are first.
                for run in &statics[layer + 1] {
                    if let Some(model) = self.model(&run.model) {
                        gfx.renderer.draw_studio_shadow_instances(
                            &mut pass, layer, model, run.first, run.count,
                        );
                    }
                }
            }
        }
    }

    /// The HDR scene pass: world, decals, brush models, props, translucent
    /// surfaces, world panels and debug lines.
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
            brush_models,
            props,
            held,
            statics,
            ..
        } = scene;
        {
            let mut pass = gfx.renderer.begin_scene_pass(
                encoder,
                wgpu::Color {
                    r: 0.02,
                    g: 0.02,
                    b: 0.04,
                    a: 1.0,
                },
            );

            if let (Some(map), Some(level), Some(world)) = (
                &self.map,
                &self.engine.level,
                self.map.as_ref().and_then(LoadedMap::world),
            ) && self.engine.console.bool("r_drawworld")
            {
                let novis = self.engine.console.bool("r_novis");
                let frustum = camera.frustum();
                // Every resident section, each with its own lightmap atlas
                // and so its own frame bind group.
                self.stats = FrameStats::default();
                // Named groups so a RenderDoc capture reads as the frame's
                // structure rather than a list of anonymous draws.
                pass.push_debug_group("world");
                // Kept for the translucent pass, after everything solid.
                let mut section_visible = Vec::new();
                for (_, section) in map.loaded() {
                    let visible = if novis {
                        // Every surface, models included: `r_novis` means
                        // "cull nothing", and the models are drawn below.
                        section.mesh.world_surfaces()
                    } else {
                        section
                            .mesh
                            .visible_surfaces(&level.bsp, camera.position, &frustum)
                    };
                    let drawn = gfx.renderer.draw_world(
                        &mut pass,
                        &section.frame_bind_group,
                        &section.resources,
                        &section.mesh,
                        &visible,
                    );
                    self.stats.draw_calls += drawn.draw_calls;
                    self.stats.triangles += drawn.triangles;
                    self.stats.surfaces_drawn += drawn.surfaces_drawn;
                    self.stats.surfaces_total += drawn.surfaces_total;
                    self.stats.cluster = drawn.cluster;
                    section_visible.push(visible);
                }
                pass.pop_debug_group();

                // Decals, on the surfaces they were cut from, with each
                // section's own lightmap.
                pass.push_debug_group("decals");
                for (index, section) in map.loaded() {
                    let drawn = gfx.decals.draw_section(
                        &gfx.renderer,
                        &mut pass,
                        &section.frame_bind_group,
                        index,
                    );
                    self.stats.draw_calls += drawn.draw_calls;
                    self.stats.triangles += drawn.triangles;
                }
                pass.pop_debug_group();

                // Then the brush entities, each where it has got to.
                // They are not in the world's PVS -- their leaves are
                // their own -- so a leaf walk cannot find them, which is
                // why every door in every map used to be invisible.
                pass.push_debug_group("brush models");
                for (model, pose) in brush_models {
                    if !novis && !world.mesh.model_is_visible(*model, *pose, &frustum) {
                        continue;
                    }
                    let drawn = gfx.renderer.draw_model(
                        &mut pass,
                        &world.frame_bind_group,
                        &world.resources,
                        &world.mesh,
                        *model,
                    );
                    self.stats.draw_calls += drawn.draw_calls;
                    self.stats.triangles += drawn.triangles;
                    self.stats.surfaces_drawn += drawn.surfaces_drawn;
                }
                pass.pop_debug_group();

                // Physics props, at the pose in their model slot.
                pass.push_debug_group("props");
                self.stats.props_total = props.len() + self.static_props;
                let seen = (!novis).then_some(&frustum);
                for prop in props {
                    let Some(model) = self.model_cache.get(&prop.model).and_then(Option::as_ref)
                    else {
                        continue;
                    };
                    if !in_view(seen, &prop.bounds) {
                        continue;
                    }
                    let drawn = gfx.renderer.draw_studio_model(
                        &mut pass,
                        &world.frame_bind_group,
                        model,
                        prop.slot,
                        prop.bones,
                    );
                    self.stats.props_drawn += 1;
                    self.stats.draw_calls += drawn.draw_calls;
                    self.stats.triangles += drawn.triangles;
                }
                pass.pop_debug_group();

                // Static props, one instanced draw per model.
                pass.push_debug_group("static props");
                for run in &statics[0] {
                    if let Some(model) = self.model_cache.get(&run.model).and_then(Option::as_ref) {
                        let drawn = gfx.renderer.draw_studio_instances(
                            &mut pass,
                            &world.frame_bind_group,
                            model,
                            run.first,
                            run.count,
                        );
                        self.stats.props_drawn += run.count as usize;
                        self.stats.draw_calls += drawn.draw_calls;
                        self.stats.triangles += drawn.triangles;
                    }
                }
                pass.pop_debug_group();

                // What the player is holding, over all of it.
                if let Some((name, slot)) = held
                    && let Some(model) = self.model_cache.get(name).and_then(Option::as_ref)
                {
                    pass.push_debug_group("view model");
                    let drawn = gfx.renderer.draw_view_model(
                        &mut pass,
                        &world.frame_bind_group,
                        model,
                        *slot,
                    );
                    self.stats.draw_calls += drawn.draw_calls;
                    self.stats.triangles += drawn.triangles;
                    pass.pop_debug_group();
                }

                // Glass, water and the rest of `$translucent`, over everything
                // solid and back to front, so what is behind it shows.
                pass.push_debug_group("translucent");
                for ((_, section), visible) in map.loaded().zip(&section_visible) {
                    let drawn = gfx.renderer.draw_world_translucent(
                        &mut pass,
                        &section.frame_bind_group,
                        &section.resources,
                        &section.mesh,
                        visible,
                        camera.position,
                    );
                    self.stats.draw_calls += drawn.draw_calls;
                    self.stats.triangles += drawn.triangles;
                }
                for (model, pose) in brush_models {
                    if !novis && !world.mesh.model_is_visible(*model, *pose, &frustum) {
                        continue;
                    }
                    let drawn = gfx.renderer.draw_model_translucent(
                        &mut pass,
                        &world.frame_bind_group,
                        &world.resources,
                        &world.mesh,
                        *model,
                        camera.position,
                    );
                    self.stats.draw_calls += drawn.draw_calls;
                    self.stats.triangles += drawn.triangles;
                }
                pass.pop_debug_group();

                pass.push_debug_group("world panels");
                gfx.ui_renderer.draw_world_panels(&mut pass);
                pass.pop_debug_group();

                // The physics debug overlay, drawn last so it sits on top.
                if let Some(buffer) = &line_buffer {
                    pass.push_debug_group("debug lines");
                    gfx.renderer
                        .draw_lines(&mut pass, &world.frame_bind_group, buffer, line_count);
                    pass.pop_debug_group();
                }

                self.stats.cluster = level.bsp.point_cluster(camera.position);
            }
        }
    }

    /// An uploaded model, if it is one that loaded.
    fn model(&self, name: &str) -> Option<&GpuModel> {
        self.model_cache.get(name)?.as_ref()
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
            "{:.0} fps | cpu {:.2} ms, gpu {:.2} ms | {}/{} surfaces ({:.0}% culled) | {}/{} props | {} tris | {} draws | {} lights, {} shadow views | cluster {}",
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
            s.cluster
        );
        self.engine.console.print(message);
    }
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
