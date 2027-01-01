// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The inspector panel: faces, meshes and entities.

use super::*;
use kerosene_toolui::theme::{self, colors, icons};
use kerosene_toolui::widgets;

impl ChiselApp {
    /// The dock on the right: the outliner above, the selection's
    /// properties below, split where it was last dragged.
    pub(super) fn inspector(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("inspector")
            .resizable(true)
            .default_size(340.0)
            .size_range(260.0..=640.0)
            .frame(egui::Frame::new().fill(colors::BG_PANEL))
            .show(ui, |ui| {
                egui::Panel::top("outliner")
                    .resizable(true)
                    .default_size(250.0)
                    .size_range(90.0..=ui.available_height() * 0.8)
                    .frame(
                        egui::Frame::new()
                            .fill(colors::BG_PANEL)
                            .inner_margin(egui::Margin::symmetric(8, 6)),
                    )
                    .show(ui, |ui| {
                        let mut tab = self.outliner_tab as usize;
                        widgets::tab_bar(
                            ui,
                            &[
                                (icons::TREE_STRUCTURE, "Outliner"),
                                (icons::EYE, "VisGroups"),
                            ],
                            &mut tab,
                        );
                        self.outliner_tab = if tab == 1 {
                            OutlinerTab::VisGroups
                        } else {
                            OutlinerTab::Outliner
                        };
                        match self.outliner_tab {
                            OutlinerTab::Outliner => self.outliner_tab(ui),
                            OutlinerTab::VisGroups => self.visgroups_tab(ui),
                        }
                    });
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(colors::BG_PANEL)
                            .inner_margin(egui::Margin::symmetric(8, 6)),
                    )
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                theme::icon(icons::SLIDERS_HORIZONTAL).color(colors::TEXT_MUTED),
                            );
                            ui.label(theme::section_title("properties"));
                        });
                        ui.add_space(2.0);
                        self.object_tab(ui);
                    });
            });
    }

    /// What is selected, and everything about it.
    pub(super) fn object_tab(&mut self, ui: &mut egui::Ui) {
        let targets = self.properties_targets();
        self.sync_properties(targets.clone());

        // A face selection is what you are looking at when you have one,
        // so it comes first, with the faces' own keys under it.
        if self.document.selected_face_count() > 0 {
            self.mesh_properties = None;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.face_panel(ui);
                    ui.add_space(6.0);
                    let title = format!("key values on {}", self.describe_targets(&targets));
                    widgets::section(ui, &title, |ui| {
                        self.property_rows(ui, false);
                    });
                });
            return;
        }

        // A mesh and an entity made of some are the same panel. What a mesh
        // *is* is a setting on it, not a separate ceremony that you have to
        // go through before its settings exist.
        if !self.document.selected_mesh_ids().is_empty() {
            self.mesh_panel(ui);
            return;
        }
        self.mesh_properties = None;

        if self.document.selection.is_empty() {
            self.mesh_panel(ui);
            return;
        }

        let Some(TargetId::Entity(id)) = targets.first().copied() else {
            return;
        };
        let Some(entity) = self.document.find_entity(id) else {
            return;
        };
        let classname = entity.classname().to_string();
        let multi = targets.len() > 1;
        let spec = self.schema.get(&classname).cloned();

        // The thing a Source mapper looks for by name: one panel that
        // shows and edits every key the object carries or the game reads
        // for its class, with a widget suited to each key's type.
        ui.horizontal(|ui| {
            let kind = crate::icons::Kind::of(&classname);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
            crate::icons::draw(ui.painter(), rect.center(), 6.0, kind, kind.colour());
            if multi {
                ui.label(
                    RichText::new(self.describe_targets(&targets))
                        .monospace()
                        .strong(),
                )
                .on_hover_text(
                    "Every key is shown for all of them. One they disagree on says so, \
                     and is left alone unless you type over it.",
                );
            } else {
                ui.label(RichText::new(&classname).monospace().strong());
            }
            if spec.is_none() && !multi {
                ui.label(theme::warn("(no definition)")).on_hover_text(
                    "No class definition describes this class, so only the keys it \
                     already carries can be shown.",
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                raw_toggle(ui, &mut self.raw_keys);
            });
        });
        if let Some(help) = spec
            .as_ref()
            .map(|s| s.help.as_str())
            .filter(|h| !h.is_empty() && !multi)
        {
            ui.label(theme::caption(help));
        }
        // What it will do once the map is running, next to the keys that
        // decide it -- and drawn in the 2D panes in the same colour.
        if let Some(motion) = crate::motion::of_selection(&self.document) {
            ui.label(
                RichText::new(motion.label)
                    .size(11.0)
                    .color(draw::colors::MOTION),
            )
            .on_hover_text(
                "Drawn in the 2D panes: the arrow is the travel, the outline is \
                 where it ends up.",
            );
        }
        ui.add_space(4.0);

        let tab = if multi {
            EntityTab::Properties
        } else {
            self.entity_tab_bar(ui, id)
        };
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match tab {
                EntityTab::Properties => self.property_rows(ui, false),
                EntityTab::Outputs => self.outputs_section(ui, id, spec.as_ref()),
                EntityTab::Inputs => self.inputs_list(ui, id),
            });
    }

    /// The inspector for meshes, whatever they are.
    ///
    /// One panel, because a mesh's type *is* one of its settings. It used to
    /// be two: a page headed "properties" that offered only a list of classes
    /// to "tie to", and then, once you had tied, a different page with the
    /// settings on it. That is a step and a mode change to reach something
    /// that was never anywhere else, and it left `detail` -- which has no
    /// settings at all, being a wall -- looking exactly as configurable as a
    /// door.
    pub(super) fn mesh_panel(&mut self, ui: &mut egui::Ui) {
        let Some(info) = crate::about::About::selection(&self.document) else {
            self.mesh_properties = None;
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                ui.label(theme::icon(icons::CURSOR).size(28.0).color(colors::BORDER));
                ui.label(theme::caption("nothing selected"));
                ui.label(theme::caption(
                    "Click a mesh or an entity in a pane. Right-click one for its object properties.",
                ));
            });
            // With nothing selected the world's own keys are what there is
            // to edit: the sky, and whatever else the game reads off it.
            ui.add_space(12.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    widgets::section(ui, "map properties", |ui| {
                        ui.horizontal(|ui| {
                            ui.label(theme::mono("worldspawn"));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| raw_toggle(ui, &mut self.raw_keys),
                            );
                        });
                        self.property_rows(ui, false);
                    });
                });
            return;
        };
        let current = self.document.selected_mesh_class();
        let spec = current
            .as_ref()
            .and_then(|(_, c)| self.schema.get(c).cloned());

        // The main buffer is on the entity when there is one and on the
        // meshes themselves when there is not; meshes picked out of an
        // entity get their own keys under the entity's.
        if current.is_some() {
            let meshes = self.mesh_targets();
            self.sync_mesh_properties(meshes);
        } else {
            self.mesh_properties = None;
        }

        let mut change: Option<Option<String>> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let size = info.bounds.size();
                ui.label(format!(
                    "{} {}, {} faces  {} x {} x {}",
                    info.meshes,
                    if info.meshes == 1 { "mesh" } else { "meshes" },
                    info.faces,
                    kerosene_math::units::length_short(size.x),
                    kerosene_math::units::length_short(size.y),
                    kerosene_math::units::length_short(size.z),
                ));

                // The type, first, because it decides everything below it.
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(theme::section_title("type"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        raw_toggle(ui, &mut self.raw_keys);
                    });
                });
                let label = current
                    .as_ref()
                    .map_or("part of the world", |(_, c)| c.as_str());
                egui::ComboBox::from_id_salt("mesh-type")
                    .selected_text(label)
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(current.is_none(), "part of the world")
                            .clicked()
                        {
                            change = Some(None);
                        }
                        for class in self.mesh_classes() {
                            let selected = current.as_ref().is_some_and(|(_, c)| *c == class);
                            let help = self
                                .schema
                                .get(&class)
                                .map(|s| s.help.clone())
                                .unwrap_or_default();
                            let item = ui.selectable_label(selected, &class);
                            let item = if help.is_empty() {
                                item
                            } else {
                                item.on_hover_text(help)
                            };
                            if item.clicked() {
                                change = Some(Some(class.clone()))
                            }
                        }
                    });
                if let Some(help) = spec
                    .as_ref()
                    .map(|s| s.help.as_str())
                    .filter(|h| !h.is_empty())
                {
                    ui.label(theme::caption(help));
                }

                ui.label(
                    RichText::new(&info.compiles_as)
                        .size(11.0)
                        .color(draw::colors::ENTITY_MESH),
                );
                ui.label(theme::caption(format!("collides {}", info.collides_as)))
                    .on_hover_text(
                        "A closed mesh without dents is solid all through, which is the \
                         cheapest thing to walk on and the safest to shut a door on. Any \
                         other collides as the faces it is made of.",
                    );
                if let Some(motion) = crate::motion::of_selection(&self.document) {
                    ui.label(
                        RichText::new(motion.label)
                            .size(11.0)
                            .color(draw::colors::MOTION),
                    )
                    .on_hover_text("Drawn in the 2D panes: the arrow is the travel.");
                }

                // Its settings, right here, with nothing to press first.
                ui.add_space(6.0);
                ui.separator();
                match (&current, &spec) {
                    (None, _) => {
                        ui.label(
                            RichText::new(
                                "Part of the world is a wall: the compiler builds it into the \
                             level itself. Give it a type above to make it a door, a trigger \
                             or a platform. Its own keys are for the compiler and for you: \
                             `section` puts it with everything else of that name, to be \
                             streamed in and out as one.",
                            )
                            .size(11.0)
                            .weak(),
                        );
                        ui.add_space(4.0);
                        ui.label(theme::section_title("key values"));
                        self.property_rows(ui, false);
                    }
                    (Some(_), None) => {
                        ui.label(
                            RichText::new("no definition for this class")
                                .weak()
                                .size(11.0),
                        );
                        self.property_rows(ui, false);
                    }
                    (Some(_), Some(spec)) if spec.keys.is_empty() && spec.outputs.is_empty() => {
                        ui.label(
                            RichText::new(
                                "Nothing to configure. This class is a way of marking meshes \
                             rather than something with settings.",
                            )
                            .size(11.0)
                            .weak(),
                        );
                        self.property_rows(ui, false);
                    }
                    (Some((id, _)), Some(spec)) => {
                        if self.properties.as_ref().is_some_and(|e| e.is_multi()) {
                            self.property_rows(ui, false);
                        } else {
                            match self.entity_tab_bar(ui, *id) {
                                EntityTab::Properties => self.property_rows(ui, false),
                                EntityTab::Outputs => self.outputs_section(ui, *id, Some(spec)),
                                EntityTab::Inputs => self.inputs_list(ui, *id),
                            }
                        }
                    }
                }
                if self.mesh_properties.is_some() {
                    ui.add_space(6.0);
                    egui::CollapsingHeader::new(theme::caption(format!(
                        "keys on the {} themselves",
                        if info.meshes == 1 { "mesh" } else { "meshes" }
                    )))
                    .id_salt("mesh-keys")
                    .show(ui, |ui| {
                        self.property_rows(ui, true);
                    });
                }

                // Materials last: they matter, but they are not what a mesh is.
                ui.add_space(6.0);
                ui.separator();
                ui.label(theme::section_title("materials"));
                for (material, meaning) in info.material_meanings() {
                    ui.label(RichText::new(material).monospace().size(11.0))
                        .on_hover_text(meaning);
                    ui.label(theme::caption(meaning));
                }
                if info.mixed_materials {
                    ui.label(
                        RichText::new(
                            "faces do not all wear the same material; the most specific one \
                         decides what the mesh is",
                        )
                        .size(10.0)
                        .color(colors::WARN),
                    );
                }
                for unknown in info.unknown_tools() {
                    ui.label(
                        RichText::new(format!(
                            "{unknown} is not a tool the compiler knows -- it will be an \
                         ordinary wall"
                        ))
                        .size(11.0)
                        .color(colors::ERR),
                    );
                }
            });

        if let Some(class) = change {
            let said = class.clone().unwrap_or_else(|| "part of the world".into());
            if self.document.set_mesh_class(class.as_deref()) {
                self.status = format!("now {said}");
                // The buffers are pointed at whatever the change produced.
                self.properties = None;
                self.mesh_properties = None;
                let now = self.properties_targets();
                self.sync_properties(now);
            }
        }
    }

    /// One widget per key the class defines, typed by the schema -- or, in
    /// raw mode, the keys the object carries as plain text. `meshes` picks
    /// the buffer for meshes picked out of an entity.
    pub(super) fn property_rows(&mut self, ui: &mut egui::Ui, meshes: bool) {
        let raw = self.raw_keys;
        let materials = &self.materials;
        let models = &self.models;
        let edit = if meshes {
            self.mesh_properties.as_mut()
        } else {
            self.properties.as_mut()
        };
        let Some(edit) = edit else {
            return;
        };
        let mut commit = false;
        let mut browse: Option<(usize, String)> = None;

        if raw {
            let salt = if meshes { "dock-meshes" } else { "dock" };
            commit |= property_grid(ui, salt, edit, true, materials, models).commit;
        } else if edit.rows.is_empty() {
            ui.label(RichText::new("no keys yet").weak());
        } else {
            for (index, row) in edit.rows.iter_mut().enumerate() {
                let response = property_widget(ui, index, row, materials, models);
                if response.browse {
                    browse = Some((index, row.text().to_string()));
                }
                if response.changed {
                    edit.dirty = true;
                }
                // Discrete widgets are done the moment they change; text and
                // number fields are done when they are left.
                if response.finished {
                    commit = true;
                }
            }
        }

        ui.add_space(4.0);
        if ui
            .small_button("+ add a key")
            .on_hover_text("Any key at all; the game reads the ones it knows and keeps the rest.")
            .clicked()
        {
            let name = format!("key{}", edit.rows.len());
            add_key(edit, &name, String::new());
            commit = true;
        }

        if edit.has_editor_data() {
            ui.add_space(6.0);
            let salt = if meshes { "dock-meshes" } else { "dock" };
            commit |= editor_data_rows(ui, salt, edit);
        }

        if let Some((row, current)) = browse {
            self.browsing = Some(Browsing::Model {
                row: Some(row),
                current,
            });
        }
        if commit {
            self.commit_properties();
        }
    }

    /// The wiring: what this entity does, and when.
    ///
    /// Grouped by event rather than shown as a flat list of connections,
    /// because the flat list is the storage format and not the thing anyone is
    /// building. What a designer means is "when this happens, do these things,
    /// in this order" -- and a column of rows with delays in them makes the
    /// order something you work out in your head.
    pub(super) fn outputs_section(
        &mut self,
        ui: &mut egui::Ui,
        id: u32,
        _spec: Option<&kerosene_entity::ClassSpec>,
    ) {
        let connections = self
            .properties
            .as_ref()
            .map(|edit| edit.connections.clone())
            .unwrap_or_default();
        let io = self.io_data(id, &connections);
        let Some(edit) = self.properties.as_mut() else {
            return;
        };
        let mut dirty = edit.dirty;
        let commit = super::io::outputs_editor(ui, "dock", &mut edit.connections, &io, &mut dirty);
        edit.dirty = dirty;
        if commit {
            self.commit_properties();
        }
    }

    /// The tabs over one entity's panel, with how many connections each
    /// way -- and how many of its outputs go nowhere, in red, so a broken
    /// wire is seen without opening the tab.
    pub(super) fn entity_tab_bar(&mut self, ui: &mut egui::Ui, id: u32) -> EntityTab {
        let Some(entity) = self.document.find_entity(id) else {
            return EntityTab::Properties;
        };
        let entities = &self.document.map.entities;
        let outputs = entity.connections.len();
        let inputs = crate::wiring::inputs_to(entities, entity).len();
        let broken = entity
            .connections
            .iter()
            .filter(|c| crate::wiring::validate(entity, c, entities, &self.schema).is_broken())
            .count();
        let outputs_label = if outputs == 0 {
            "Outputs".to_string()
        } else {
            format!("Outputs {outputs}")
        };
        let inputs_label = if inputs == 0 {
            "Inputs".to_string()
        } else {
            format!("Inputs {inputs}")
        };
        let mut tab = self.entity_tab as usize;
        ui.horizontal(|ui| {
            widgets::tab_bar(
                ui,
                &[
                    (icons::SLIDERS_HORIZONTAL, "Properties"),
                    (icons::SIGN_OUT, &outputs_label),
                    (icons::SIGN_IN, &inputs_label),
                ],
                &mut tab,
            );
            if broken > 0 {
                ui.label(theme::err(format!("{broken} broken")).size(11.0))
                    .on_hover_text("Outputs that fire at nothing, or at something without that input. The Outputs tab says which.");
            }
        });
        self.entity_tab = match tab {
            1 => EntityTab::Outputs,
            2 => EntityTab::Inputs,
            _ => EntityTab::Properties,
        };
        self.entity_tab
    }

    /// The face editor: how the texture sits on the selected faces.
    ///
    /// The arithmetic is in [`crate::faces`] and tested there; this is the
    /// dial in front of it. Every control acts on the whole selection at once,
    /// as one undo step.
    pub(super) fn face_panel(&mut self, ui: &mut egui::Ui) {
        use crate::faces::{self, Justify};

        let specs = self.document.selected_face_specs();
        let Some(first) = specs.first().cloned() else {
            return;
        };
        let count = specs.len();

        ui.horizontal(|ui| {
            ui.label(RichText::new("face").strong());
            ui.label(
                RichText::new(if count == 1 {
                    "1 face".to_string()
                } else {
                    format!("{count} faces")
                })
                .size(11.0)
                .weak(),
            );
        });

        // Which material, and the texture behind it.
        let materials: std::collections::BTreeSet<&str> =
            specs.iter().map(|f| f.face.material.as_str()).collect();
        let shown = match materials.len() {
            1 => first.face.material.clone(),
            n => format!("{n} different materials"),
        };
        ui.label(RichText::new(&shown).monospace().size(11.0));

        let size = self
            .textures
            .get(&self.vfs, &first.face.material)
            .map(|t| (t.width(), t.height()))
            // The content may not be built. 256 is what the dev set is, and a
            // fit against the wrong size is better than no fit at all.
            .unwrap_or((256, 256));
        ui.label(
            RichText::new(format!("{} x {} texels", size.0, size.1))
                .size(10.0)
                .weak(),
        );

        ui.horizontal(|ui| {
            let current = self.document.current_material.clone();
            if ui
                .button("apply current")
                .on_hover_text(format!("Put {current} on {count} face(s)"))
                .clicked()
            {
                let applied = self.document.apply_material();
                self.status = format!("{current} on {applied} faces");
            }
            if ui
                .button("pick up")
                .on_hover_text("Take this face's material")
                .clicked()
            {
                self.document.current_material = first.face.material.clone();
                self.status = format!("picked up {}", first.face.material);
            }
        });

        ui.separator();

        // How the selected faces take part in the NPC walkmap. Set per face
        // here; the compiler folds these rules into the walkmap.
        ui.label(theme::section_title("walkmap"));
        let rules: std::collections::BTreeSet<WalkmapRule> =
            specs.iter().map(|f| f.face.walkmap).collect();
        let current_rule = (rules.len() == 1).then(|| *rules.iter().next().unwrap());
        ui.horizontal(|ui| {
            for rule in WalkmapRule::all() {
                if ui
                    .selectable_label(current_rule == Some(rule), rule.as_str())
                    .on_hover_text(rule.describe())
                    .clicked()
                {
                    let changed = self.document.apply_walkmap(rule);
                    self.status = format!("walkmap {rule} on {changed} faces");
                }
            }
        });
        if rules.len() > 1 {
            ui.label(theme::caption("selected faces differ"));
        }

        ui.separator();

        // A value shared by every selected face, or None when they differ.
        // Showing one face's number for six is how you overwrite five of them
        // by accident.
        let shared = |get: fn(&crate::document::FaceSpec) -> f32| -> Option<f32> {
            let first = get(&specs[0]);
            specs
                .iter()
                .all(|f| (get(f) - first).abs() < 1e-4)
                .then_some(first)
        };

        let mut edit: Option<(&'static str, FaceEdit)> = None;

        ui.label(theme::section_title("scale (units per texel)"));
        ui.horizontal(|ui| {
            if let Some(value) = number(ui, "u", shared(|f| f.face.uaxis.scale), 0.01) {
                edit = Some(("scale", FaceEdit::ScaleU(value)));
            }
            if let Some(value) = number(ui, "v", shared(|f| f.face.vaxis.scale), 0.01) {
                edit = Some(("scale", FaceEdit::ScaleV(value)));
            }
        });

        ui.label(theme::section_title("shift (texels)"));
        ui.horizontal(|ui| {
            if let Some(value) = number(ui, "u", shared(|f| f.face.uaxis.offset), 1.0) {
                edit = Some(("shift", FaceEdit::ShiftU(value)));
            }
            if let Some(value) = number(ui, "v", shared(|f| f.face.vaxis.offset), 1.0) {
                edit = Some(("shift", FaceEdit::ShiftV(value)));
            }
        });

        ui.horizontal(|ui| {
            ui.label(theme::section_title("rotate"));
            for degrees in [-90.0f32, -15.0, 15.0, 90.0] {
                if ui.small_button(format!("{degrees:+.0}")).clicked() {
                    edit = Some(("rotate", FaceEdit::Rotate(degrees)));
                }
            }
        });

        ui.separator();
        ui.label(theme::section_title("alignment"));
        ui.horizontal(|ui| {
            if ui
                .button("world")
                .on_hover_text(
                    "The default projection. Adjacent faces of a wall share a \
                     continuous texture.",
                )
                .clicked()
            {
                edit = Some(("align to world", FaceEdit::AlignWorld));
            }
            if ui
                .button("face")
                .on_hover_text(
                    "Axes in the face's own plane. A texture on a slope stops \
                     being foreshortened, at the cost of no longer lining up \
                     with its neighbours.",
                )
                .clicked()
            {
                edit = Some(("align to face", FaceEdit::AlignFace));
            }
            if ui
                .button("fit")
                .on_hover_text("Scale so the texture spans the face exactly once")
                .clicked()
            {
                edit = Some(("fit", FaceEdit::Justify(Justify::Fit)));
            }
        });

        ui.label(theme::section_title("justify"));
        ui.horizontal(|ui| {
            for how in [
                Justify::Left,
                Justify::Right,
                Justify::Top,
                Justify::Bottom,
                Justify::Centre,
            ] {
                if ui.small_button(how.label()).clicked() {
                    edit = Some(("justify", FaceEdit::Justify(how)));
                }
            }
        });

        ui.separator();
        ui.horizontal(|ui| {
            ui.label(theme::section_title("lightmap"));
            if let Some(value) = number(ui, "ku/luxel", shared(|f| f.face.lightmap_scale), 0.5) {
                edit = Some(("lightmap scale", FaceEdit::Lightmap(value)));
            }
        });

        ui.separator();
        if ui.button("clear face selection").clicked() {
            self.document.selection.faces.clear();
        }

        if let Some((label, what)) = edit {
            let changed = self
                .document
                .edit_faces(label, move |face, plane, points| match what {
                    FaceEdit::ScaleU(v) => faces::set_scale(face, v, face.vaxis.scale),
                    FaceEdit::ScaleV(v) => faces::set_scale(face, face.uaxis.scale, v),
                    FaceEdit::ShiftU(v) => faces::set_shift(face, v, face.vaxis.offset),
                    FaceEdit::ShiftV(v) => faces::set_shift(face, face.uaxis.offset, v),
                    FaceEdit::Rotate(d) => faces::rotate_by(face, plane, points, d),
                    FaceEdit::AlignWorld => faces::align_to_world(face, plane),
                    FaceEdit::AlignFace => faces::align_to_face(face, plane),
                    FaceEdit::Justify(how) => faces::justify(face, points, how, size),
                    FaceEdit::Lightmap(v) => face.lightmap_scale = v.clamp(1.0, 128.0),
                });
            self.status = format!("{label} on {changed} faces");
        }
    }
}

/// One thing the face panel can ask for.
///
/// A value rather than a closure so the panel can decide *what* to do while
/// the UI is being drawn and apply it afterwards, without holding a borrow of
/// the document across the whole panel.
#[derive(Clone, Copy, Debug)]
pub(super) enum FaceEdit {
    ScaleU(f32),
    ScaleV(f32),
    ShiftU(f32),
    ShiftV(f32),
    Rotate(f32),
    AlignWorld,
    AlignFace,
    Justify(crate::faces::Justify),
    /// World units per luxel. Finer means a sharper shadow and a bigger
    /// lightmap, so it is a per-face choice rather than a map-wide one.
    Lightmap(f32),
}
