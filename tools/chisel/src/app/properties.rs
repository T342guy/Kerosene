// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Property editing: the buffers behind the inspector and the
//! Hammer-style Object Properties popup, and the right-click menu.

use super::*;
use kerosene_toolui::theme;

/// What egui files the popup's size and place under.
pub(super) fn property_window_id() -> egui::Id {
    egui::Id::unique("object-properties")
}

impl ChiselApp {
    pub(super) fn commit_properties(&mut self) {
        if let Some(edit) = self.properties.as_mut() {
            edit.commit(&mut self.document, "edit properties");
        }
        if let Some(edit) = self.mesh_properties.as_mut() {
            edit.commit(&mut self.document, "edit mesh keys");
        }
    }

    // ---- what gets edited -----------------------------------------------

    /// What the key-value editors edit, given the selection.
    ///
    /// Faces when any are selected; otherwise entities -- the selected ones
    /// and those the selected meshes belong to; otherwise the selected
    /// meshes themselves; and with nothing selected, the world,
    /// which is where the skybox and the like live.
    pub(super) fn properties_targets(&self) -> Vec<TargetId> {
        let selection = &self.document.selection;
        if !selection.faces.is_empty() {
            let mut faces: Vec<(u32, u32)> = selection.faces.iter().copied().collect();
            faces.sort_unstable();
            return faces
                .into_iter()
                .map(|(mesh, face)| TargetId::Face(mesh, face))
                .collect();
        }
        let mut entities: Vec<u32> = selection.entities.iter().copied().collect();
        for &mesh in &selection.meshes {
            if let Some(owner) = self.document.map.owner_of(mesh)
                && !entities.contains(&owner.id)
            {
                entities.push(owner.id);
            }
        }
        if !entities.is_empty() {
            entities.sort_unstable();
            return entities.into_iter().map(TargetId::Entity).collect();
        }
        if !selection.meshes.is_empty() {
            return self.mesh_targets();
        }
        vec![TargetId::Entity(self.document.map.world.id)]
    }

    /// The selected meshes, for their own keys, when the main editor is on
    /// the entity they belong to.
    pub(super) fn mesh_targets(&self) -> Vec<TargetId> {
        let mut meshes: Vec<u32> = self.document.selection.meshes.iter().copied().collect();
        meshes.sort_unstable();
        meshes.into_iter().map(TargetId::Mesh).collect()
    }

    /// A short description of a target list for a heading: `door`,
    /// `3 entities`, `2 meshes`, `1 face`.
    pub(super) fn describe_targets(&self, targets: &[TargetId]) -> String {
        let plural = |n: usize, one: &str, many: &str| {
            if n == 1 {
                format!("1 {one}")
            } else {
                format!("{n} {many}")
            }
        };
        match targets {
            [] => "nothing".to_string(),
            [TargetId::Entity(id)] => self
                .document
                .find_entity(*id)
                .map(|e| e.classname().to_string())
                .unwrap_or_default(),
            [TargetId::Mesh(_)] => "mesh".to_string(),
            [TargetId::Face(..)] => "face".to_string(),
            many => match many[0] {
                TargetId::Entity(_) => plural(many.len(), "entity", "entities"),
                TargetId::Mesh(_) => plural(many.len(), "mesh", "meshes"),
                TargetId::Face(..) => plural(many.len(), "face", "faces"),
            },
        }
    }

    // ---- the object properties popup ------------------------------------

    /// Open the popup on the current selection.
    pub(super) fn open_property_window(&mut self) {
        let targets = self.properties_targets();
        self.property_window = Some(PropertyWindow {
            edit: PropertyEdit::build(&self.document, &self.schema, targets),
            new_key: String::new(),
            new_value: String::new(),
            #[cfg(test)]
            narrowest_value: f32::INFINITY,
        });
    }

    /// Keep the popup's buffer in step with the document: refresh after an
    /// undo or an edit made elsewhere, and close when its object disappears.
    pub(super) fn sync_property_window(&mut self) {
        let Some(window) = self.property_window.as_ref() else {
            return;
        };
        let revision = self.document.revision();
        if window.edit.revision == revision || window.edit.dirty || window.edit.editor_dirty {
            return;
        }
        if !window.edit.still_valid(&self.document, &self.schema) {
            self.property_window = None;
            return;
        }
        let targets = window.edit.targets.clone();
        let edit = PropertyEdit::build(&self.document, &self.schema, targets);
        if let Some(window) = self.property_window.as_mut() {
            window.edit = edit;
        }
    }

    /// Write the popup's buffer back into the map.
    pub(super) fn commit_property_window(&mut self) {
        if let Some(window) = self.property_window.as_mut() {
            window
                .edit
                .commit(&mut self.document, "edit object properties");
        }
    }

    /// The popup itself: a grid of key/value rows, Hammer's "Object
    /// Properties" dialog.
    pub(super) fn property_window_ui(&mut self, ctx: &Context) {
        self.sync_property_window();
        if self.property_window.is_none() {
            return;
        }

        let mut open = true;
        let mut commit = false;
        egui::Window::new("Object Properties")
            .id(property_window_id())
            .open(&mut open)
            .resizable(true)
            .default_width(520.0)
            .default_height(420.0)
            .show(ctx, |ui| {
                let (title, classname, help) = {
                    let window = self.property_window.as_ref().expect("checked above");
                    let title = self.describe_targets(&window.edit.targets);
                    let classname = window
                        .edit
                        .single_entity()
                        .and_then(|id| self.document.find_entity(id))
                        .map(|e| e.classname().to_string())
                        .unwrap_or_default();
                    let help = self
                        .schema
                        .get(&classname)
                        .map(|s| s.help.clone())
                        .unwrap_or_default();
                    (title, classname, help)
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&title).monospace().strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        raw_toggle(ui, &mut self.raw_keys);
                    });
                });
                if !help.is_empty() {
                    ui.label(theme::caption(&help));
                }
                ui.separator();

                // Panels rather than a plain column, because the split has to
                // be decided before the rows are laid out.
                //
                // egui grows a window to fit its contents, and a scroll area
                // told to fill the space it is offered reports back everything
                // it was given. Put the footer after such a scroll area in a
                // plain column and the window's contents measure taller than
                // the window every frame, so it walks off the screen a row at a
                // time. Giving the footer a panel takes its height out of the
                // reckoning first and leaves the body a definite height to
                // fill, which is also what makes the resize handle work: the
                // body follows the window instead of the window following the
                // body.
                egui::Panel::bottom("object-properties-footer").show(ui, |ui| {
                    commit |= self.property_window_footer(ui);
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    commit |= self.property_window_body(ui, &classname);
                });
            });

        // Whatever is in the fields goes into the map before the window
        // goes: a value typed and then dismissed with the close button was
        // otherwise lost, with no undo step to bring it back.
        if commit || !open {
            self.commit_property_window();
        }
        if !open {
            self.property_window = None;
        }
    }

    /// The scrolling half of the popup: every key, then the wiring.
    pub(super) fn property_window_body(&mut self, ui: &mut egui::Ui, classname: &str) -> bool {
        let mut commit = false;

        // Worked out before the buffer is borrowed: what a target accepts is a
        // question about the whole map, not about this entity.
        let _ = classname;
        let io = self.property_window.as_ref().and_then(|window| {
            let id = window.edit.single_entity()?;
            Some((id, self.io_data(id, &window.edit.connections)))
        });
        let raw = self.raw_keys;

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let window = self.property_window.as_mut().expect("checked above");
                let grid = property_grid(
                    ui,
                    "object-properties",
                    &mut window.edit,
                    raw,
                    &self.materials,
                    &self.models,
                );
                commit |= grid.commit;
                #[cfg(test)]
                {
                    window.narrowest_value = grid.narrowest;
                }

                if window.edit.has_editor_data() {
                    ui.add_space(6.0);
                    commit |= editor_data_rows(ui, "popup", &mut window.edit);
                }

                // The other half of Hammer's dialog. Keyvalues say what an
                // entity is; outputs say what it does, and an editor that only
                // shows the first half means reaching for the docked panel to
                // finish every job the popup started.
                if let Some((_, io)) = &io {
                    ui.add_space(8.0);
                    ui.label(theme::section_title("outputs"));
                    let mut dirty = window.edit.dirty;
                    if super::io::outputs_editor(
                        ui,
                        "popup",
                        &mut window.edit.connections,
                        io,
                        &mut dirty,
                    ) {
                        commit = true;
                    }
                    window.edit.dirty = dirty;
                }
                if let Some((id, _)) = io {
                    ui.add_space(8.0);
                    ui.label(theme::section_title("inputs"));
                    self.inputs_list(ui, id);
                }
            });

        commit
    }

    /// The add-a-key row: any keyvalue, on any mesh, face or entity.
    pub(super) fn property_window_footer(&mut self, ui: &mut egui::Ui) -> bool {
        let mut commit = false;
        ui.horizontal(|ui| {
            ui.label(theme::caption("add"));
            let window = self.property_window.as_mut().expect("checked above");
            let key = ui.add(
                egui::TextEdit::singleline(&mut window.new_key)
                    .desired_width(150.0)
                    .hint_text("key, e.g. playercollision"),
            );
            let value = ui.add(
                egui::TextEdit::singleline(&mut window.new_value)
                    .desired_width(120.0)
                    .hint_text("value"),
            );
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.small_button("add").clicked() || (enter && (key.has_focus() || value.has_focus()))
            {
                let name = window.new_key.trim().to_string();
                if !name.is_empty() {
                    let value = window.new_value.clone();
                    add_key(&mut window.edit, &name, value);
                    window.new_key.clear();
                    window.new_value.clear();
                    commit = true;
                }
            }
        });
        commit
    }

    /// Point the main edit buffer at whatever is selected now.
    pub(super) fn sync_properties(&mut self, targets: Vec<TargetId>) {
        let revision = self.document.revision();
        if let Some(edit) = self.properties.as_ref() {
            // Same targets, and nothing has changed underneath a buffer that
            // is not mid-edit: leave it alone. Rebuilding every frame would
            // throw away what is being typed.
            if edit.targets == targets
                && (edit.dirty || edit.editor_dirty || edit.revision == revision)
            {
                return;
            }
        }
        // Moving on commits what was in flight; an edit is not lost by
        // clicking somewhere else, which is what a person expects.
        if let Some(edit) = self.properties.as_mut() {
            edit.commit(&mut self.document, "edit properties");
        }
        self.properties = (!targets.is_empty())
            .then(|| PropertyEdit::build(&self.document, &self.schema, targets));
    }

    /// The same, for meshes picked out of an entity.
    pub(super) fn sync_mesh_properties(&mut self, targets: Vec<TargetId>) {
        let revision = self.document.revision();
        if let Some(edit) = self.mesh_properties.as_ref()
            && edit.targets == targets
            && (edit.dirty || edit.editor_dirty || edit.revision == revision)
        {
            return;
        }
        if let Some(edit) = self.mesh_properties.as_mut() {
            edit.commit(&mut self.document, "edit mesh keys");
        }
        self.mesh_properties = (!targets.is_empty())
            .then(|| PropertyEdit::build(&self.document, &self.schema, targets));
    }

    /// Select whatever is at a pane point, or with `add` put it with what is
    /// selected already -- or take it out, if it is.
    pub(super) fn select_at(&mut self, index: usize, x: f32, y: f32, add: bool) {
        let viewport = self.viewports[index].clone();
        if viewport.kind.is_2d() {
            let point = viewport.screen_to_world(x, y, 0.0);
            draw::apply_action(
                &mut self.document,
                &viewport,
                crate::tools::ToolAction::PickAt(point, add),
            );
            return;
        }
        if !add {
            self.document.selection.clear();
        }
        let (origin, direction) = viewport.pick_ray(x, y);
        let entity_box = |e: &kerosene_map::Entity| self.entity_box(e);
        match crate::tools::hit_3d(&self.document, origin, direction, &entity_box) {
            Some((_, crate::tools::Hit::Entity(id))) => {
                draw::pick_entity(&mut self.document, id, add)
            }
            Some((_, crate::tools::Hit::Face { mesh, .. })) => {
                draw::pick_mesh(&mut self.document, mesh, add)
            }
            None => {}
        }
    }

    /// The right-click menu in a viewport.
    pub(super) fn context_menu(&mut self, ui: &mut egui::Ui) {
        if ui
            .add(egui::Button::new("Object Properties…"))
            .on_hover_text("Every key this object reads, and room to add your own")
            .clicked()
        {
            self.open_property_window();
            ui.close();
        }

        // Meshes are what a designer has under the cursor most of the time,
        // so the same menu offers what one can be.
        if !self.document.selected_mesh_ids().is_empty() {
            ui.separator();
            let classes = self.mesh_classes();
            ui.menu_button("make it a", |ui| {
                if ui.button("part of the world").clicked() {
                    self.document.set_mesh_class(None);
                    ui.close();
                }
                for class in &classes {
                    if ui.button(class).clicked() {
                        self.document.set_mesh_class(Some(class));
                        ui.close();
                    }
                }
            });
        }

        if !self.document.selection.is_empty() {
            ui.separator();
            if ui.button("delete").clicked() {
                self.document.delete_selection();
                ui.close();
            }
        }
    }
}
