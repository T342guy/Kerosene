// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The asset browser: materials and models, as pictures.

use super::*;
use kerosene_toolui::theme::{self, colors, icons};
use kerosene_toolui::widgets;

/// How many swatches fit side by side: each is its picture with a button's
/// padding around it, and there is a gap between two.
fn swatches_per_row(available: f32, cell: f32, spacing: &egui::Spacing) -> usize {
    let gap = spacing.item_spacing.x;
    let swatch = cell + 2.0 * spacing.button_padding.x;
    ((available + gap) / (swatch + gap)).floor().max(1.0) as usize
}

impl ChiselApp {
    /// The asset browser: a window with room to look in.
    ///
    /// The picker used to be a two-column strip of unlabelled 48-pixel
    /// swatches in a 120-point panel. That is not a browser, it is a
    /// keyhole -- and with the swatches drawn from a 2x2 mip, every one of
    /// them was the same grey square. Here there is space, names, folders,
    /// and a search. The same grid is the inspector's *Materials* tab; this
    /// window is for when a property field needs a model, or when the tab is
    /// not enough room.
    pub(super) fn browser_window(&mut self, ctx: &Context) {
        let Some(browsing) = self.browsing.clone() else {
            return;
        };

        let (title, all): (&str, Vec<String>) = match browsing {
            Browsing::Material => ("materials", self.materials.clone()),
            Browsing::Model { .. } => ("models", self.models.clone()),
        };

        let mut open = true;
        let mut picked: Option<String> = None;
        egui::Window::new(title)
            .open(&mut open)
            .default_width(560.0)
            .default_height(520.0)
            .resizable(true)
            .show(ctx, |ui| {
                picked = self.browse_grid(ui, &browsing, &all);
            });

        if let Some(item) = picked {
            self.apply_browsed(&browsing, &item);
            open = false;
        }
        if !open {
            self.browsing = None;
        }
    }

    /// The search box, the size slider and the grid of swatches by folder.
    /// Returns what was clicked, if anything.
    pub(super) fn browse_grid(
        &mut self,
        ui: &mut egui::Ui,
        browsing: &Browsing,
        all: &[String],
    ) -> Option<String> {
        let mut picked = None;
        ui.horizontal(|ui| {
            ui.label(theme::icon(icons::MAGNIFYING_GLASS).color(colors::TEXT_MUTED));
            // From the right, so the search box takes what the rest leaves.
            // Told a width of its own it pushed the row past the panel's edge.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(theme::caption("size"));
                ui.add(egui::Slider::new(&mut self.browse_size, 48.0..=160.0).show_value(false));
                if !self.browse_filter.is_empty()
                    && widgets::icon_button(ui, icons::X, "clear the search").clicked()
                {
                    self.browse_filter.clear();
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.browse_filter)
                        .desired_width(f32::INFINITY)
                        .hint_text("any words, any order"),
                );
            });
        });
        ui.add_space(4.0);

        let matching = crate::browse::filtered(all, &self.browse_filter);
        if matching.is_empty() {
            ui.label(theme::caption(if all.is_empty() {
                "nothing here. Has the content been built?"
            } else {
                "nothing matches"
            }));
            return None;
        }

        let cell = self.browse_size;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for folder in crate::browse::folders(&matching) {
                    let name = if folder.name.is_empty() {
                        "(loose)"
                    } else {
                        &folder.name
                    };
                    ui.horizontal(|ui| {
                        ui.label(theme::icon(icons::FOLDER).color(colors::TEXT_MUTED));
                        ui.label(theme::mono(format!("{name}/")).color(colors::TEXT));
                        ui.label(theme::caption(folder.items.len().to_string()));
                    });

                    // Wrapped by hand rather than with a Grid, so a
                    // resized panel reflows instead of clipping.
                    let per_row = swatches_per_row(ui.available_width(), cell, ui.spacing());
                    for chunk in folder.items.chunks(per_row) {
                        ui.horizontal(|ui| {
                            for item in chunk {
                                if self.browse_cell(ui, browsing, item, cell) {
                                    picked = Some(item.clone());
                                }
                            }
                        });
                    }
                    ui.add_space(8.0);
                }
            });
        picked
    }

    /// The asset browser, docked along the bottom: materials to paint with,
    /// models to place.
    pub(super) fn assets_dock(&mut self, ui: &mut egui::Ui) {
        if !self.show_assets {
            return;
        }
        egui::Panel::bottom("assets")
            .resizable(true)
            .default_size(230.0)
            .size_range(120.0..=640.0)
            .frame(
                egui::Frame::new()
                    .fill(colors::BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(8, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut tab = self.assets_tab as usize;
                    widgets::tab_bar(
                        ui,
                        &[(icons::PAINT_BUCKET, "Materials"), (icons::CUBE, "Models")],
                        &mut tab,
                    );
                    self.assets_tab = if tab == 1 {
                        AssetsTab::Models
                    } else {
                        AssetsTab::Materials
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::icon_button(ui, icons::X, "close the asset browser  (M)")
                            .clicked()
                        {
                            self.show_assets = false;
                        }
                        if widgets::icon_button(
                            ui,
                            icons::ARROW_CLOCKWISE,
                            "look again for new textures and models",
                        )
                        .clicked()
                        {
                            self.reload_textures();
                            self.models = scan_models(&self.content_root);
                        }
                        let hint = match self.assets_tab {
                            AssetsTab::Materials => {
                                "click: paint the selection, and wear it on what you make next"
                            }
                            AssetsTab::Models => {
                                "click: place it -- the next click in a view puts one there"
                            }
                        };
                        ui.label(theme::caption(hint));
                    });
                });
                match self.assets_tab {
                    AssetsTab::Materials => self.materials_tab(ui),
                    AssetsTab::Models => {
                        let all = self.models.clone();
                        let browsing = Browsing::Model {
                            row: None,
                            current: self
                                .tool
                                .entity_keys
                                .iter()
                                .find(|(k, _)| k == "model")
                                .map(|(_, v)| v.clone())
                                .unwrap_or_default(),
                        };
                        if let Some(item) = self.browse_grid(ui, &browsing, &all) {
                            self.apply_browsed(&browsing, &item);
                        }
                    }
                }
            });
    }

    /// The inspector's Materials tab: the browser, docked, applying to the
    /// selection on a click.
    pub(super) fn materials_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(theme::caption("current"));
            ui.label(theme::mono(&self.document.current_material).color(colors::ACCENT))
                .on_hover_text(
                    "What the block tool draws with, and what a click here puts on the selection.",
                );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, icons::ARROW_SQUARE_OUT, "open in a window").clicked() {
                    self.browsing = Some(Browsing::Material);
                }
            });
        });
        ui.add_space(2.0);
        let all = self.materials.clone();
        if let Some(item) = self.browse_grid(ui, &Browsing::Material, &all) {
            self.apply_browsed(&Browsing::Material, &item);
        }
    }

    /// Forget every decoded texture and look again, so a build done outside
    /// shows up without a restart.
    pub(super) fn reload_textures(&mut self) {
        self.forget_content();
        self.thumbnails.clear();
        self.materials = scan_materials(&self.content_root);
        self.status = "textures reloaded".into();
    }

    /// One swatch, with its name under it. Returns whether it was clicked.
    pub(super) fn browse_cell(
        &mut self,
        ui: &mut egui::Ui,
        browsing: &Browsing,
        item: &str,
        cell: f32,
    ) -> bool {
        let current = match browsing {
            Browsing::Material => self.document.current_material.clone(),
            Browsing::Model { current, .. } => current.clone(),
        };

        let mut clicked = false;
        ui.vertical(|ui| {
            ui.set_width(cell);
            let handle = match browsing {
                Browsing::Material => self.thumbnail(ui.ctx(), item),
                Browsing::Model { .. } => self.model_thumbnail(ui.ctx(), item),
            };
            let image = egui::Image::new(&handle)
                .fit_to_exact_size(egui::vec2(cell, cell))
                .corner_radius(3.0);
            let response = ui
                .add(egui::Button::image(image).selected(item == current))
                .on_hover_text(self.browse_hover(browsing, item));
            clicked = response.clicked();

            // The name, under it, always. Hovering twenty tooltips to find a
            // texture is the thing this replaces.
            ui.label(
                RichText::new(crate::browse::leaf(item))
                    .monospace()
                    .size(10.0)
                    .color(if item == current {
                        colors::ACCENT
                    } else {
                        colors::TEXT_MUTED
                    }),
            );
        });
        clicked
    }

    /// What to say about an asset on hover.
    pub(super) fn browse_hover(&self, browsing: &Browsing, item: &str) -> String {
        match browsing {
            Browsing::Material => {
                let meaning = cleave::material::describe(item);
                match self.textures.problem(item) {
                    Some(problem) => format!("{item}\n{meaning}\n\n{problem}"),
                    None => format!("{item}\n{meaning}"),
                }
            }
            Browsing::Model { .. } => item.to_string(),
        }
    }

    /// Act on a picked asset.
    pub(super) fn apply_browsed(&mut self, browsing: &Browsing, item: &str) {
        match browsing {
            Browsing::Material => {
                self.document.current_material = item.to_string();
                if !self.document.selection.is_empty() {
                    let faces = self.document.apply_material();
                    self.status = format!("{item} on {faces} faces");
                } else {
                    self.status = item.to_string();
                }
            }
            Browsing::Model { row: Some(row), .. } => {
                if let Some(edit) = self.properties.as_mut()
                    && let Some(row) = edit.rows.get_mut(*row)
                {
                    row.value = Some(item.to_string());
                    edit.dirty = true;
                }
                self.commit_properties();
                self.status = format!("model {item}");
            }
            // Picked with nothing to set: arm the entity tool with it, so
            // the next click in a view places one -- Hammer 5's way of
            // dragging a model out of the browser into the world.
            Browsing::Model { row: None, .. } => {
                let takes_a_model = self
                    .schema
                    .get(&self.tool.entity_class)
                    .and_then(|s| s.key("model"))
                    .is_some_and(|k| k.kind == KeyKind::Model);
                if !takes_a_model {
                    self.tool.entity_class = "prop_static".to_string();
                }
                self.tool.entity_keys.retain(|(k, _)| k != "model");
                self.tool
                    .entity_keys
                    .push(("model".to_string(), item.to_string()));
                self.tool.set_kind(ToolKind::Entity);
                self.status = format!(
                    "placing {item} as a {}: click in a view",
                    self.tool.entity_class
                );
            }
        }
    }

    /// An egui texture showing a model, rendered once.
    pub(super) fn model_thumbnail(&mut self, ctx: &Context, name: &str) -> egui::TextureHandle {
        if let Some(handle) = self.model_previews.get(name) {
            return handle.clone();
        }

        const SIZE: usize = 128;
        let image = match self.load_model(name) {
            Some(model) => crate::preview::model(&model, SIZE, 35.0, -20.0),
            // A blank rather than nothing, so a model that will not load is
            // still something to click and still says its name.
            None => crate::raster::Image::new(SIZE, SIZE, crate::preview::BACKGROUND),
        };
        let colour = egui::ColorImage::new(
            [image.width, image.height],
            image
                .pixels
                .iter()
                .map(|p| egui::Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]))
                .collect(),
        );
        let handle = ctx.load_texture(format!("mdl-{name}"), colour, egui::TextureOptions::LINEAR);
        self.model_previews.insert(name.to_string(), handle.clone());
        handle
    }

    /// Read a model out of the content tree.
    pub(super) fn load_model(&self, name: &str) -> Option<kerosene_asset::Model> {
        let bytes = self.vfs.read(&format!("models/{name}.kmdl")).ok()?;
        kerosene_asset::Model::from_bytes(&bytes).ok()
    }

    /// An egui texture for a material, built once.
    ///
    /// From the smallest mip that is still bigger than the swatch, so it is
    /// scaled down rather than up and reads as the texture rather than as
    /// aliasing. Choosing by position in the mip chain instead is what made
    /// every swatch a flat smudge: two from the end of a 256-pixel texture is
    /// a 2x2 image, and no two materials looked any different.
    pub(super) fn thumbnail(&mut self, ctx: &Context, material: &str) -> egui::TextureHandle {
        if let Some(handle) = self.thumbnails.get(material) {
            return handle.clone();
        }

        let image = match self.textures.get(&self.vfs, material) {
            Some(texture) => {
                let level = texture.level_for_size(THUMBNAIL);
                egui::ColorImage::new(
                    [level.width as usize, level.height as usize],
                    level
                        .pixels
                        .iter()
                        .map(|p| egui::Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]))
                        .collect(),
                )
            }
            None => {
                // A flat swatch of the fallback colour, so a material with no
                // texture behind it is still a distinct thing to click.
                let [r, g, b] = TextureCache::fallback_colour(material);
                egui::ColorImage::filled([2, 2], egui::Color32::from_rgb(r, g, b))
            }
        };

        let handle = ctx.load_texture(
            format!("mat-{material}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        self.thumbnails.insert(material.to_string(), handle.clone());
        handle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_row_of_swatches_is_no_wider_than_the_panel() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let _ = kerosene_toolui::run_undrawn(&ctx, egui::RawInput::default(), |ui| {
            for available in [260.0, 733.0, 1204.0] {
                for cell in [48.0, 96.0, 160.0] {
                    let count = swatches_per_row(available, cell, ui.spacing());
                    let image =
                        egui::Image::new((egui::TextureId::default(), egui::vec2(cell, cell)));
                    let row = ui.horizontal(|ui| {
                        for _ in 0..count {
                            ui.add(egui::Button::image(image.clone()));
                        }
                    });
                    let wide = row.response.rect.width();
                    assert!(
                        wide <= available,
                        "{count} swatches of {cell} came to {wide}, over {available}"
                    );
                }
            }
        });
    }
}
