// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! A window with egui in it, and nothing else.
//!
//! The toolset is one GUI application, and every part of it that draws is an
//! [`App`] shown in this same window. A compiler you have to remember the
//! flags for is a compiler most people will not open, and "most people" here
//! includes anyone on Windows for whom a terminal is a foreign object. So the
//! tools that benefit from being *seen* -- a texture with its mips, a sound
//! with its waveform, an editor's four viewports -- draw in the window, while
//! the same stages remain headless subcommands for scripts and build servers.
//!
//! That window is the same window every time, which is the reason this crate
//! exists. Winit's application handler, a wgpu surface, an egui integration
//! and the frame loop that drives them are three hundred lines that have
//! nothing to do with any particular tool, and a second copy of them is a
//! second place for a resize bug to live.
//!
//! It is also where the toolset's look lives: [`theme`] is the palette, the
//! spacing and the icon font every tool draws with, [`widgets`] the handful
//! of controls they share, [`output`] the panel their jobs log into, and
//! [`palette`] the searchable list of everything a host can do. A tool that
//! draws with these looks like the others without trying to.
//!
//! Implement [`App`], call [`run`]:
//!
//! ```no_run
//! struct Hello;
//! impl kerosene_toolui::App for Hello {
//!     fn ui(&mut self, ui: &mut egui::Ui) {
//!         egui::CentralPanel::default().show(ui, |ui| ui.label("hello"));
//!     }
//! }
//! kerosene_toolui::run("Hello", (1024, 768), Hello).unwrap();
//! ```
use kerosene_rhi::wgpu;

pub mod output;
pub mod palette;
pub mod theme;
pub mod widgets;

use anyhow::Result;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

/// What a tool has to provide to get a window.
pub trait App {
    /// Build one frame of interface. `ui` is the whole window: panels go in
    /// it, and windows and dialogs float over it from its
    /// [`ctx`](egui::Ui::ctx).
    fn ui(&mut self, ui: &mut egui::Ui);

    /// What the title bar says, asked once a frame.
    ///
    /// Set from the host rather than by the app, because egui's viewport
    /// commands are only carried out by an integration that processes them,
    /// and this one draws egui itself. An app that returned a title through
    /// `ViewportCommand::Title` would find it silently ignored.
    fn window_title(&self) -> String {
        String::new()
    }

    /// Whether to draw again immediately rather than waiting for an event.
    ///
    /// False by default, and that default matters: a tool sitting idle should
    /// not spin a core the way a game loop does. Return true only while
    /// something is genuinely moving -- a meter during playback, a progress
    /// bar during a build.
    fn wants_continuous_redraw(&self) -> bool {
        false
    }

    /// The window's close button was pressed. Return `true` to let it close.
    ///
    /// An app with unsaved work answers `false` and puts up its question;
    /// when the answer comes back it sets [`App::wants_to_quit`] instead.
    /// Without this hook the close button was the one way out of the editor
    /// that never asked, on the one occasion asking matters most.
    fn close_requested(&mut self) -> bool {
        true
    }

    /// Whether the app has decided, on its own, that the window should close.
    /// Polled after every frame.
    fn wants_to_quit(&self) -> bool {
        false
    }

    /// The window has a GPU, and egui renders into `target`.
    ///
    /// Called once, before the first frame. An app that draws with the
    /// device itself -- through an [`egui_wgpu::Callback`], which this host
    /// runs -- needs the format its pipelines must write, and to know that
    /// the callbacks will run at all: without this call they never do, and
    /// an app should keep drawing the way it would with no GPU.
    fn gpu_ready(&mut self, target: wgpu::TextureFormat) {
        let _ = target;
    }
}

/// Lay out one frame that nobody will draw, for a test.
///
/// egui expects every texture it hands out to be uploaded, and panics in a
/// debug build when one is dropped instead. A test has nowhere to upload it.
pub fn run_undrawn(
    ctx: &egui::Context,
    input: egui::RawInput,
    ui: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut output = ctx.run_ui(input, ui);
    output.textures_delta.clear();
    output
}

/// Open a window and run `app` in it until it is closed.
pub fn run(title: &str, size: (u32, u32), app: impl App + 'static) -> Result<()> {
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut host = Host {
        app: Box::new(app),
        gfx: None,
        title: title.to_string(),
        initial_title: title.to_string(),
        size,
        wake: None,
    };
    event_loop.run_app(&mut host)?;
    Ok(())
}

struct Gfx {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
}

struct Host {
    app: Box<dyn App>,
    gfx: Option<Gfx>,
    /// The title the window is currently wearing.
    ///
    /// Kept so it is only set when it changes: `set_title` is a call into the
    /// window manager, and making it sixty times a second to say the same
    /// thing is work nobody asked for.
    title: String,
    initial_title: String,
    size: (u32, u32),
    /// When to draw again even if nothing happens before then: a tooltip's
    /// delay running out, or an autosave coming due.
    wake: Option<Instant>,
}

impl ApplicationHandler for Host {
    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.wake = None;
            if let Some(gfx) = &self.gfx {
                gfx.window.request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(match self.wake {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        match pollster::block_on(create_gfx(event_loop, &self.initial_title, self.size)) {
            Ok(gfx) => {
                self.app.gpu_ready(gfx.config.format);
                self.gfx = Some(gfx);
            }
            Err(e) => {
                log::error!("could not open a window: {e}");
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(gfx) = &mut self.gfx else { return };

        // egui gets first refusal on every event. It answers a redraw by
        // asking for a repaint, which the draw below is: passed on, every
        // frame would ask for the next and an idle window never rest.
        let response = gfx.egui_state.on_window_event(&gfx.window, &event);
        if response.repaint && event != WindowEvent::RedrawRequested {
            gfx.window.request_redraw();
        }

        match event {
            WindowEvent::CloseRequested => {
                if self.app.close_requested() {
                    event_loop.exit();
                } else {
                    // The app has a question to draw.
                    gfx.window.request_redraw();
                }
            }
            WindowEvent::Resized(size) => {
                gfx.config.width = size.width.max(1);
                gfx.config.height = size.height.max(1);
                gfx.surface.configure(&gfx.device, &gfx.config);
                gfx.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.draw() {
                    log::warn!("frame skipped: {e}");
                }
                if self.app.wants_to_quit() {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }
}

impl Host {
    fn draw(&mut self) -> Result<()> {
        let Some(gfx) = &mut self.gfx else {
            return Ok(());
        };

        let Some(frame) = kerosene_rhi::acquire(&gfx.surface, &gfx.device, &gfx.config) else {
            return Ok(());
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let raw_input = gfx.egui_state.take_egui_input(&gfx.window);
        let context = gfx.egui_state.egui_ctx().clone();
        let mut output = context.run_ui(raw_input, |ui| self.app.ui(ui));

        let Some(gfx) = &mut self.gfx else {
            return Ok(());
        };
        gfx.egui_state
            .handle_platform_output(&gfx.window, output.platform_output);

        let title = self.app.window_title();
        if !title.is_empty() && title != self.title {
            gfx.window.set_title(&title);
            self.title = title;
        }

        let jobs = context.tessellate(output.shapes, output.pixels_per_point);
        let descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [gfx.config.width, gfx.config.height],
            pixels_per_point: output.pixels_per_point,
        };

        let mut encoder = gfx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ui") });

        // Taken out rather than read: egui panics in a debug build over an
        // update still in the list when it is dropped.
        for (id, deltas) in output.textures_delta.set.drain() {
            for delta in &deltas {
                gfx.egui_renderer
                    .update_texture(&gfx.device, &gfx.queue, id, delta);
            }
        }
        gfx.egui_renderer
            .update_buffers(&gfx.device, &gfx.queue, &mut encoder, &jobs, &descriptor);

        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_colour()),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut pass = pass.forget_lifetime();
            gfx.egui_renderer.render(&mut pass, &jobs, &descriptor);
        }

        for id in output.textures_delta.free.drain() {
            gfx.egui_renderer.free_texture(&id);
        }

        gfx.queue.submit(std::iter::once(encoder.finish()));
        gfx.queue.present(frame);

        // Only redraw when something asks to, or when the app says it is in
        // the middle of something worth watching.
        let now = Instant::now();
        let delays = output.viewport_output.values().map(|v| v.repaint_delay);
        self.wake = next_frame(delays, now);
        if self.wake.is_some_and(|at| at <= now) || self.app.wants_continuous_redraw() {
            self.wake = None;
            gfx.window.request_redraw();
        }
        Ok(())
    }
}

/// When the next frame is due, from how long each viewport can go without
/// one. `None` is not until something happens, which egui spells as a delay
/// no clock can reach.
fn next_frame(delays: impl Iterator<Item = Duration>, now: Instant) -> Option<Instant> {
    now.checked_add(delays.min()?)
}

/// What shows before egui has drawn anything: the canvas colour, so a
/// resize never flashes a colour the theme does not have.
fn clear_colour() -> wgpu::Color {
    let [r, g, b, _] = egui::Rgba::from(theme::colors::BG_APP).to_array();
    wgpu::Color {
        r: f64::from(r),
        g: f64::from(g),
        b: f64::from(b),
        a: 1.0,
    }
}

async fn create_gfx(event_loop: &ActiveEventLoop, title: &str, size: (u32, u32)) -> Result<Gfx> {
    let attributes = Window::default_attributes()
        .with_title(title)
        .with_window_icon(kerosene_config::icon::window_icon().and_then(|icon| {
            winit::window::Icon::from_rgba(icon.rgba, icon.width, icon.height).ok()
        }))
        .with_inner_size(winit::dpi::LogicalSize::new(size.0, size.1));
    // Wayland ignores an icon set on the window: the compositor shows the
    // icon of the .desktop file whose name matches the app id. Naming the
    // window "kerosene" is what makes a `kerosene.desktop` apply, and on X11
    // the same string is the WM_CLASS.
    #[cfg(target_os = "linux")]
    let attributes = {
        // Both traits have a `with_name`; each applies to its own backend
        // and is a no-op on the other, so both are set.
        winit::platform::wayland::WindowAttributesExtWayland::with_name(
            winit::platform::x11::WindowAttributesExtX11::with_name(
                attributes, "kerosene", "kerosene",
            ),
            "kerosene",
            "kerosene",
        )
    };
    let window = Arc::new(event_loop.create_window(attributes)?);

    // Tools share the engine's renderer default (Vulkan), falling back to
    // whatever is there when it is not. The integrated GPU is preferred:
    // a tool window is egui and nothing else.
    let gpu = kerosene_rhi::gpu::open(
        kerosene_config::Renderer::default(),
        wgpu::PowerPreference::LowPower,
        &window,
    )
    .await
    .ok_or_else(|| anyhow::anyhow!("no suitable GPU adapter"))?;
    let surface = gpu.surface;
    let adapter = gpu.adapter;

    let (device, queue) = kerosene_rhi::request_device(&adapter).await?;
    let size = window.inner_size();
    let config = kerosene_rhi::surface_config(&surface, &adapter, size.width, size.height, true);
    let format = config.format;
    surface.configure(&device, &config);

    let context = egui::Context::default();
    theme::install(&context);
    let egui_state = egui_winit::State::new(
        context,
        egui::ViewportId::ROOT,
        &window,
        Some(window.scale_factor() as f32),
        None,
        None,
    );
    let egui_renderer = egui_wgpu::Renderer::new(&device, format, Default::default());

    Ok(Gfx {
        window,
        surface,
        device,
        queue,
        config,
        egui_state,
        egui_renderer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When egui wants the frame after one that ran `content`, once it has
    /// settled: a first frame always asks for another.
    fn after(now: Instant, content: impl Fn(&egui::Context)) -> Option<Instant> {
        let ctx = egui::Context::default();
        let mut delays = Vec::new();
        for _ in 0..5 {
            let output = run_undrawn(&ctx, egui::RawInput::default(), |ui| content(ui.ctx()));
            delays = output
                .viewport_output
                .values()
                .map(|v| v.repaint_delay)
                .collect();
        }
        next_frame(delays.into_iter(), now)
    }

    #[test]
    fn a_frame_asked_for_later_comes_later() {
        let now = Instant::now();
        let minute = Duration::from_secs(60);
        let due = after(now, |ctx| ctx.request_repaint_after(minute)).expect("one is due");
        let wait = due - now;
        assert!(
            wait > minute / 2 && wait <= minute,
            "due in {wait:?}, not {minute:?}"
        );
    }

    #[test]
    fn a_frame_nobody_asked_for_never_comes() {
        assert_eq!(after(Instant::now(), |_| {}), None);
    }

    #[test]
    fn a_frame_asked_for_now_is_due_at_once() {
        let now = Instant::now();
        assert_eq!(after(now, |ctx| ctx.request_repaint()), Some(now));
    }
}
